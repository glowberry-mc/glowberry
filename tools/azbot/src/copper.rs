//! A survival player builds a sorter, watches its output and mines its statue.
use azalea::{
    BlockPos,
    core::direction::Direction,
    entity::metadata::CopperGolem,
    prelude::*,
    protocol::packets::game::{
        s_interact::InteractionHand,
        s_player_action::{Action, ServerboundPlayerAction},
        s_use_item_on::{BlockHit, ServerboundUseItemOn},
    },
    registry::{
        builtin::{BlockKind, ItemKind},
        item::components::Damage,
    },
};
use azalea_inventory::operations::QuickMoveClick;
use eyre::{Result, ensure, eyre};

use super::{
    buckets::{select, wait_for, wait_for_spawn},
    ride::interact,
    spider::summoned,
};

const BLOCK: BlockPos = BlockPos::new(41, -60, 42);
const INPUT: BlockPos = BlockPos::new(39, -60, 42);
const OUTPUT: BlockPos = BlockPos::new(43, -60, 42);

pub(super) async fn handle(bot: Client, event: Event) -> Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = check(&bot).await {
                eprintln!("Copper test failed: {error:#}");
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("Copper test failed: {event:?}");
            std::process::exit(1);
        }
        _ => Ok(()),
    }
}

async fn expect(bot: &Client, pos: BlockPos, kind: BlockKind) -> Result<()> {
    wait_for(bot, &format!("expected {kind:?} at {pos:?}"), || {
        Ok(bot
            .world()?
            .read()
            .get_block_state(pos)
            .map(BlockKind::from)
            == Some(kind))
    })
    .await
}

async fn use_on(bot: &Client, seq: u32, pos: BlockPos, expected: BlockKind) -> Result<()> {
    let hit = if expected == BlockKind::CopperChest {
        BlockPos::new(pos.x, pos.y - 1, pos.z)
    } else {
        pos
    };
    bot.write_packet(ServerboundUseItemOn {
        hand: InteractionHand::MainHand,
        block_hit: BlockHit {
            block_pos: hit,
            direction: Direction::Up,
            location: hit.center(),
            inside: false,
            world_border: false,
        },
        seq,
    });
    expect(bot, pos, expected).await
}

async fn check(bot: &Client) -> Result<()> {
    wait_for_spawn(bot).await?;
    bot.write_command_packet("gamerule spawn_mobs false");
    bot.write_command_packet("gamerule random_tick_speed 0");
    bot.write_command_packet("tp @s 41.5 -60 40.5 0 0");
    wait_for(bot, "copper plot not loaded", || {
        Ok(bot.position()?.x > 41.0 && bot.world()?.read().get_block_state(BLOCK).is_some())
    })
    .await?;
    bot.write_command_packet("setblock 41 -60 42 weathered_copper");
    bot.write_command_packet("give @s honeycomb 2");
    bot.write_command_packet("give @s iron_axe");
    bot.write_command_packet("give @s copper_chest 2");
    bot.write_command_packet("give @s diamond 7");
    bot.write_command_packet("give @s diamond_pickaxe");
    expect(bot, BLOCK, BlockKind::WeatheredCopper).await?;
    select(bot, "minecraft:honeycomb").await?;
    use_on(bot, 1, BLOCK, BlockKind::WaxedWeatheredCopper).await?;
    let axe = select(bot, "minecraft:iron_axe").await?;
    use_on(bot, 2, BLOCK, BlockKind::WeatheredCopper).await?;
    use_on(bot, 3, BLOCK, BlockKind::ExposedCopper).await?;
    wait_for(bot, "expected two points of axe wear", || {
        Ok(bot.menu()?.slots()[axe]
            .get_component::<Damage>()
            .is_some_and(|d| d.amount == 2))
    })
    .await?;

    bot.set_direction(0., 0.)?;
    select(bot, "minecraft:copper_chest").await?;
    use_on(bot, 4, INPUT, BlockKind::CopperChest).await?;
    use_on(bot, 5, BlockPos::new(40, -60, 42), BlockKind::CopperChest).await?;
    bot.look_at(INPUT.center());
    let input = bot
        .open_container_at(INPUT)
        .await?
        .ok_or_else(|| eyre!("no copper chest menu"))?;
    wait_for(bot, "copper chests did not pair", || {
        Ok(input.slots().is_some_and(|s| s.len() == 90))
    })
    .await?;
    let slots = input.slots().unwrap();
    let slot = (54..90)
        .find(|&i| slots[i].kind() == ItemKind::Diamond)
        .ok_or_else(|| eyre!("no diamonds"))?;
    input.click(QuickMoveClick::Left { slot: slot as u16 });
    wait_for(bot, "could not store diamonds", || {
        Ok(input
            .slots()
            .is_some_and(|s| s[0].kind() == ItemKind::Diamond && s[0].count() == 7))
    })
    .await?;
    drop(input);
    bot.wait_ticks(4).await;

    // Leave a two-block-wide aisle. Glass above the lids keeps the golem
    // on the floor without obstructing either inventory.
    for command in [
        "tp @s 41.5 -60 39.5",
        "fill 38 -60 40 38 -59 43 glass",
        "fill 44 -60 40 44 -59 43 glass",
        "fill 39 -60 43 43 -59 43 glass",
        "fill 39 -60 40 43 -59 40 glass",
        "fill 39 -59 42 40 -59 42 glass",
        "setblock 43 -60 42 chest",
        "setblock 43 -59 42 glass",
        "setblock 41 -60 42 oxidized_copper",
    ] {
        bot.write_command_packet(command);
    }
    expect(bot, OUTPUT, BlockKind::Chest).await?;
    let wax = select(bot, "minecraft:honeycomb").await?;
    // An oxidised base skips three long weathering intervals. Keep the
    // golem waxed until it has finished its delivery.
    let golem = summoned::<CopperGolem>(bot, "setblock 41 -59 42 carved_pumpkin").await?;
    expect(bot, BLOCK, BlockKind::OxidizedCopperChest).await?;
    interact(bot, &golem)?;
    wait_for(bot, "golem did not take the wax", || {
        Ok(bot.menu()?.slots()[wax].count() == 0)
    })
    .await?;
    bot.write_command_packet("setblock 41 -60 42 air");
    bot.look_at(OUTPUT.center());
    let output = bot
        .open_container_at(OUTPUT)
        .await?
        .ok_or_else(|| eyre!("no output menu"))?;
    let delivered = || {
        output
            .slots()
            .is_some_and(|s| s[0].kind() == ItemKind::Diamond && s[0].count() == 7)
    };
    for _ in 0..200 {
        if delivered() {
            break;
        }
        bot.wait_ticks(4).await;
    }
    ensure!(delivered(), "no delivery, golem at {:?}", golem.position());
    drop(output);
    bot.wait_ticks(4).await;
    select(bot, "minecraft:iron_axe").await?;
    interact(bot, &golem)?;
    wait_for(bot, "wax stayed on the golem", || {
        Ok(bot.menu()?.slots()[axe]
            .get_component::<Damage>()
            .is_some_and(|d| d.amount == 3))
    })
    .await?;
    select(bot, "minecraft:diamond_pickaxe").await?;
    let mut statue = None;
    for _ in 0..500 {
        let world = bot.world()?;
        statue = (39..=43)
            .flat_map(|x| (41..=42).map(move |z| BlockPos::new(x, -60, z)))
            .find(|&p| {
                world.read().get_block_state(p).map(BlockKind::from)
                    == Some(BlockKind::OxidizedCopperGolemStatue)
            });
        if statue.is_some() {
            break;
        }
        bot.wait_ticks(4).await;
    }
    let pos = statue.ok_or_else(|| eyre!("the golem never became a statue"))?;
    bot.write_command_packet("fill 39 -60 40 43 -59 40 air");
    bot.look_at(pos.center());
    for (seq, action) in [
        (6, Action::StartDestroyBlock),
        (7, Action::StopDestroyBlock),
    ] {
        bot.write_packet(ServerboundPlayerAction {
            action,
            pos,
            direction: Direction::North,
            seq,
        });
        bot.wait_ticks(16).await;
    }
    expect(bot, pos, BlockKind::Air).await?;
    bot.write_command_packet(&format!("tp @s {}.5 -60 {}.5", pos.x, pos.z));
    select(bot, "minecraft:oxidized_copper_golem_statue").await?;
    println!("Delivered seven diamonds and recovered the oxidised statue");
    Ok(())
}
