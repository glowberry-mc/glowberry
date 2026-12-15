use super::buckets::{select, wait_for, wait_for_spawn};
use azalea::{
    BlockPos, Vec3,
    core::direction::Direction,
    prelude::*,
    protocol::packets::game::{
        s_interact::InteractionHand,
        s_player_action::{Action, ServerboundPlayerAction},
        s_use_item_on::{BlockHit, ServerboundUseItemOn},
    },
    registry::{
        builtin::{BlockKind, ItemKind},
        item::components::{Damage, PotDecorations},
    },
};
use azalea_inventory::operations::{PickupClick, QuickMoveClick};
use eyre::{Result, ensure, eyre};

pub(super) async fn handle(bot: Client, event: Event) -> Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = run(&bot).await {
                eprintln!("Archaeology failed: {error:#}");
                std::process::exit(1);
            }
            println!("Checked brush, decay, pot crafting, transfers and sherds");
            std::process::exit(0);
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("Archaeology failed: {event:?}");
            std::process::exit(1);
        }
        _ => Ok(()),
    }
}

async fn craft(bot: &Client) -> Result<()> {
    bot.write_command_packet("setblock 40 -60 41 crafting_table");
    bot.write_command_packet("give @s archer_pottery_sherd 4");
    select(bot, "minecraft:archer_pottery_sherd").await?;
    let table = BlockPos::new(40, -60, 41);
    bot.look_at(table.center());
    // The client can receive the menu contents before it has applied the open packet.
    let menu = match bot.open_container_at(table).await? {
        Some(menu) => menu,
        None => {
            bot.wait_ticks(5).await;
            bot.wait_for_container_open(Some(20))
                .await?
                .ok_or_else(|| eyre!("Table closed"))?
        }
    };
    let slots = menu.slots().ok_or_else(|| eyre!("Table closed"))?;
    let source = slots
        .iter()
        .position(|s| s.kind() == ItemKind::ArcherPotterySherd)
        .ok_or_else(|| eyre!("No sherds"))?;
    menu.click(PickupClick::Left {
        slot: Some(source as u16),
    });
    for slot in [2, 4, 6, 8] {
        menu.click(PickupClick::Right { slot: Some(slot) });
        bot.wait_ticks(2).await;
    }
    wait_for(bot, "Pot missing decorations", || {
        Ok(bot.menu()?.slots()[0]
            .get_component::<PotDecorations>()
            .is_some_and(|d| {
                d.front.is_some() && d.left.is_some() && d.right.is_some() && d.back.is_some()
            }))
    })
    .await?;
    menu.click(QuickMoveClick::Left { slot: 0 });
    bot.wait_ticks(5).await;
    drop(menu);
    bot.wait_ticks(4).await;
    Ok(())
}

async fn run(bot: &Client) -> Result<()> {
    wait_for_spawn(bot).await?;
    let world = bot.world()?;
    let pos = BlockPos::new(42, -60, 42);
    let kind = || world.read().get_block_state(pos).map(BlockKind::from);
    let property = |x, key, value| {
        world
            .read()
            .get_block_state(BlockPos::new(x, -60, 42))
            .is_some_and(|s| s.to_trait().get_property(key) == Some(value))
    };
    let mut seq = 100;
    let mut click = |y| {
        seq += 1;
        bot.write_packet(ServerboundUseItemOn {
            hand: InteractionHand::MainHand,
            seq,
            block_hit: BlockHit {
                block_pos: BlockPos::new(42, y, 42),
                direction: Direction::Up,
                location: Vec3::new(42.5, f64::from(y) + 1., 42.5),
                inside: false,
                world_border: false,
            },
        });
    };
    bot.write_command_packet("tp @s 42.5 -60 40.5 0 29");
    wait_for(bot, "Plot did not load", || {
        Ok(bot.position()?.x == 42.5 && kind().is_some())
    })
    .await?;
    bot.write_command_packet("give @s brush");
    let slot = select(bot, "minecraft:brush").await?;
    bot.write_command_packet("setblock 42 -60 42 suspicious_sand{LootTable:'minecraft:archaeology/ocean_ruin_warm',LootTableSeed:42L}");
    wait_for(bot, "No sand", || {
        Ok(kind() == Some(BlockKind::SuspiciousSand))
    })
    .await?;
    bot.look_at(pos.center());
    bot.wait_ticks(4).await;
    click(-60);
    // A slow client can receive several dust stages in the same tick.
    bot.wait_ticks(70).await;
    wait_for(bot, "Sand did not finish", || {
        Ok(kind() == Some(BlockKind::Sand))
    })
    .await?;
    wait_for(bot, "No brush wear", || {
        Ok(bot.menu()?.slots()[slot]
            .get_component::<Damage>()
            .is_some_and(|d| d.amount == 1))
    })
    .await?;
    bot.write_command_packet("tp @s 42.5 -60 41.5");
    select(bot, "minecraft:emerald").await?;
    bot.write_command_packet("tp @s 42.5 -60 40.5");
    bot.write_command_packet("setblock 42 -60 42 suspicious_gravel");
    select(bot, "minecraft:brush").await?;
    bot.look_at(pos.center());
    bot.wait_ticks(4).await;
    click(-60);
    wait_for(bot, "Gravel did not progress", || {
        Ok(["1", "2", "3"]
            .into_iter()
            .any(|stage| property(42, "dusted", stage)))
    })
    .await?;
    select(bot, "minecraft:emerald").await?;
    wait_for(bot, "Gravel did not decay", || {
        Ok(property(42, "dusted", "0"))
    })
    .await?;
    bot.write_command_packet("setblock 42 -60 42 air");
    craft(bot).await?;
    select(bot, "minecraft:decorated_pot").await?;
    click(-61);
    wait_for(bot, "Pot was not placed", || {
        Ok(kind() == Some(BlockKind::DecoratedPot))
    })
    .await?;
    bot.write_command_packet("setblock 43 -60 42 comparator[facing=west]");
    select(bot, "minecraft:emerald").await?;
    click(-60);
    wait_for(bot, "Pot did not power comparator", || {
        Ok(property(43, "powered", "true"))
    })
    .await?;
    bot.write_command_packet("setblock 42 -61 42 hopper");
    wait_for(bot, "Hopper did not empty pot", || {
        Ok(property(43, "powered", "false"))
    })
    .await?;
    bot.write_command_packet("setblock 42 -61 42 stone");
    bot.write_command_packet("give @s diamond_pickaxe");
    select(bot, "minecraft:diamond_pickaxe").await?;
    bot.look_at(pos.center());
    for (seq, action) in [
        (110, Action::StartDestroyBlock),
        (111, Action::StopDestroyBlock),
    ] {
        bot.write_packet(ServerboundPlayerAction {
            action,
            pos,
            direction: Direction::North,
            seq,
        });
        bot.wait_ticks(8).await;
    }
    ensure!(kind() == Some(BlockKind::Air), "Pot did not break");
    bot.write_command_packet("tp @s 42.5 -60 42.5");
    wait_for(bot, "Did not recover four sherds", || {
        Ok(bot
            .menu()?
            .slots()
            .iter()
            .any(|s| s.kind() == ItemKind::ArcherPotterySherd && s.count() == 4))
    })
    .await
}
