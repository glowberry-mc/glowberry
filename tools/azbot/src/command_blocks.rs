//! Places a command block by hand, fills in its editor, reads it back, runs a
//! chain past a comparator and a command cart, then loses the right to edit.
use std::sync::Mutex;

use azalea::{
    BlockPos,
    core::direction::Direction,
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket as Packet,
        s_interact::InteractionHand,
        s_set_command_block::{Flags, Mode, ServerboundSetCommandBlock},
        s_use_item_on::{BlockHit, ServerboundUseItemOn},
    },
    registry::builtin::ItemKind,
};

use super::buckets::{select, visit_plot, wait_for, wait_for_spawn};

const BLOCK: BlockPos = BlockPos::new(40, -60, 40);
/// The command in the last editor the server filled in.
static EDITOR: Mutex<Option<String>> = Mutex::new(None);

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = run(&bot).await {
                eprintln!("Command blocks failed: {error:#}");
                std::process::exit(1);
            }
            println!("Editor, chain, comparator, cart and refusal verified");
            std::process::exit(0);
        }
        Event::Chat(message) => println!("{}", message.message()),
        Event::Packet(packet) => {
            if let Packet::BlockEntityData(data) = &*packet
                && data.pos == BLOCK
            {
                *EDITOR.lock().unwrap() = data
                    .tag
                    .string("Command")
                    .map(|command| command.to_string());
            }
        }
        Event::Disconnect(_) | Event::Death(_) | Event::ConnectionFailed(_) => {
            std::process::exit(1)
        }
        _ => {}
    }
    Ok(())
}

fn click(bot: &Client, pos: BlockPos, seq: u32) {
    bot.write_packet(ServerboundUseItemOn {
        hand: InteractionHand::MainHand,
        block_hit: BlockHit {
            block_pos: pos,
            direction: Direction::Up,
            location: pos.center(),
            inside: false,
            world_border: false,
        },
        seq,
    });
}

fn edit(bot: &Client, command: &str, mode: Mode, automatic: bool) {
    bot.write_packet(ServerboundSetCommandBlock {
        pos: BLOCK,
        command: command.into(),
        mode,
        flags: Flags {
            track_output: true,
            conditional: false,
            automatic,
        },
    });
}

async fn run(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    let world = bot.world()?;
    let block = |pos: BlockPos| {
        world
            .read()
            .get_block_state(pos)
            .map(|state| state.to_trait().id().to_string())
    };
    bot.write_command_packet("gamerule spawn_mobs false");
    visit_plot(bot, 40, 38).await?;
    bot.write_command_packet("gamemode creative");
    bot.write_command_packet("give @s command_block");
    select(bot, "minecraft:command_block").await?;
    click(bot, BLOCK.down(1), 1);
    wait_for(bot, "the block was not placed", || {
        Ok(block(BLOCK).as_deref() == Some("command_block"))
    })
    .await?;
    edit(bot, "give alice emerald 2", Mode::Redstone, true);
    holds(bot, ItemKind::Emerald, 2).await?;
    click(bot, BLOCK, 2);
    wait_for(bot, "the editor did not open", || {
        Ok(EDITOR.lock().unwrap().as_deref() == Some("give alice emerald 2"))
    })
    .await?;

    // A chain past a failure, with the comparator on its last block.
    for command in [
        "setblock 50 -60 40 command_block[facing=east]{Command:\"say head\"}",
        "setblock 51 -60 40 chain_command_block[facing=east]{Command:\"kill @e[type=pig]\",auto:1b}",
        "setblock 52 -60 40 chain_command_block[facing=east,conditional=true]{Command:\"give alice dirt\",auto:1b}",
        "setblock 53 -60 40 chain_command_block[facing=east]{Command:\"give alice diamond 3\",auto:1b}",
        "setblock 53 -60 41 comparator[facing=north]",
        "setblock 53 -60 42 redstone_wire",
        "setblock 49 -60 40 redstone_block",
    ] {
        bot.write_command_packet(command);
    }
    holds(bot, ItemKind::Diamond, 3).await?;
    for _ in 0..20 {
        bot.write_command_packet(
            "execute if block 53 -60 42 redstone_wire[power=1] run give @s clock",
        );
        if has(bot, ItemKind::Clock, 1)? {
            break;
        }
        bot.wait_ticks(4).await;
    }
    holds(bot, ItemKind::Clock, 1).await?;
    eyre::ensure!(!has(bot, ItemKind::Dirt, 1)?, "the condition was ignored");

    // Repeating, until its data says otherwise.
    for command in [
        "scoreboard objectives add runs dummy",
        "setblock 45 -60 45 activator_rail[shape=east_west]",
        "summon command_block_minecart 45.5 -59.9 45.5 {Command:\"give alice iron_ingot 5\"}",
        "setblock 45 -60 44 redstone_block",
    ] {
        bot.write_command_packet(command);
    }
    edit(bot, "scoreboard players add ticks runs 1", Mode::Auto, true);
    wait_for(bot, "the mode did not change", || {
        Ok(block(BLOCK).as_deref() == Some("repeating_command_block"))
    })
    .await?;
    wait_for(bot, "no cart command", || {
        Ok(bot.menu()?.slots()[9..45]
            .iter()
            .any(|stack| stack.kind() == ItemKind::IronIngot))
    })
    .await?;
    bot.wait_ticks(20).await;
    bot.write_command_packet("execute if score ticks runs matches 15.. run give @s compass");
    holds(bot, ItemKind::Compass, 1).await?;

    // Survival loses the editor, the block and the click.
    bot.write_command_packet("gamemode survival");
    bot.wait_ticks(4).await;
    EDITOR.lock().unwrap().take();
    edit(bot, "say taken over", Mode::Redstone, false);
    click(bot, BLOCK, 3);
    super::input_barrier(bot).await?;
    eyre::ensure!(
        block(BLOCK).as_deref() == Some("repeating_command_block"),
        "a survival player changed the block"
    );
    eyre::ensure!(
        EDITOR.lock().unwrap().is_none(),
        "a survival player read the command"
    );
    bot.write_command_packet(
        "execute if data block 40 -60 40 {Command:\"scoreboard players add ticks runs 1\"} run give @s paper",
    );
    holds(bot, ItemKind::Paper, 1).await
}

fn has(bot: &Client, kind: ItemKind, count: i32) -> eyre::Result<bool> {
    Ok(bot.menu()?.slots()[9..45]
        .iter()
        .any(|stack| stack.kind() == kind && stack.count() == count))
}

async fn holds(bot: &Client, kind: ItemKind, count: i32) -> eyre::Result<()> {
    wait_for(bot, &format!("no {kind}"), || has(bot, kind, count)).await
}
