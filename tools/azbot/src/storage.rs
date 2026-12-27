//! Follow a shulker through its dropped stack and an ender inventory across worlds.
use azalea::{
    BlockPos,
    container::ContainerHandle,
    core::direction::Direction,
    prelude::*,
    protocol::packets::game::{
        s_interact::InteractionHand,
        s_player_action::{Action, ServerboundPlayerAction},
        s_use_item_on::{BlockHit, ServerboundUseItemOn},
    },
    registry::{
        builtin::{BlockKind, ItemKind},
        item::components::Container,
    },
    world::WorldName,
};
use azalea_inventory::operations::QuickMoveClick;
use eyre::{Result, ensure, eyre};

use super::{
    buckets::{select, wait_for, wait_for_spawn},
    ghast::nether_platform,
};

const OVERWORLD: BlockPos = BlockPos::new(40, -60, 42);
const BOX: BlockPos = BlockPos::new(42, -60, 40);
const NETHER: BlockPos = BlockPos::new(6, 129, 4);

#[derive(Clone, Copy)]
pub(super) enum Visit {
    Store,
    Restart,
}

pub(super) async fn handle(bot: Client, event: Event, visit: Visit) -> Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = check(&bot, visit).await {
                eprintln!("[{}] storage test failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] storage test failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => Ok(()),
    }
}

pub(super) async fn open(bot: &Client, pos: BlockPos) -> Result<ContainerHandle> {
    open_menu(bot, pos, 63).await
}

pub(super) async fn open_menu(bot: &Client, pos: BlockPos, size: usize) -> Result<ContainerHandle> {
    // A teleport can still be awaiting acknowledgement after the chunk arrives.
    let mut attempts = 0;
    let handle = loop {
        bot.look_at(pos.center());
        if let Some(menu) = bot.open_container_at(pos).await? {
            break menu;
        }
        attempts += 1;
        if attempts == 3 {
            return Err(eyre!("no menu at {pos:?}"));
        }
        bot.wait_ticks(5).await;
    };
    wait_for(bot, "unexpected menu size", || {
        Ok(handle.slots().is_some_and(|slots| slots.len() == size))
    })
    .await?;
    Ok(handle)
}

async fn deposit(bot: &Client, pos: BlockPos, kind: ItemKind, count: i32) -> Result<()> {
    bot.write_command_packet(&format!("give @s {kind} {count}"));
    select(bot, &kind.to_string()).await?;
    let menu = open(bot, pos).await?;
    let slots = menu.slots().unwrap();
    let slot = (27..63)
        .find(|&i| slots[i].kind() == kind)
        .ok_or_else(|| eyre!("no {kind}"))?;
    menu.click(QuickMoveClick::Left { slot: slot as u16 });
    bot.wait_ticks(5).await;
    ensure!(
        menu.slots()
            .is_some_and(|s| s[0].kind() == kind && s[0].count() == count),
        "failed to deposit {kind}"
    );
    drop(menu);
    bot.wait_ticks(3).await;
    Ok(())
}

async fn place(bot: &Client, seq: u32) -> Result<()> {
    select(bot, "minecraft:blue_shulker_box").await?;
    let floor = BlockPos::new(BOX.x, BOX.y - 1, BOX.z);
    bot.write_packet(ServerboundUseItemOn {
        hand: InteractionHand::MainHand,
        block_hit: BlockHit {
            block_pos: floor,
            direction: Direction::Up,
            location: floor.center(),
            inside: false,
            world_border: false,
        },
        seq,
    });
    wait_for(bot, "shulker did not appear", || {
        Ok(bot
            .world()?
            .read()
            .get_block_state(BOX)
            .map(BlockKind::from)
            == Some(BlockKind::BlueShulkerBox))
    })
    .await
}

async fn check(bot: &Client, visit: Visit) -> Result<()> {
    wait_for_spawn(bot).await?;
    if matches!(visit, Visit::Store) {
        bot.write_command_packet("gamerule spawn_mobs false");
        bot.write_command_packet("tp @s 40.5 -60 40.5");
        wait_for(bot, "storage plot not loaded", || {
            Ok(bot.position()?.x > 40.0 && bot.world()?.read().get_block_state(BOX).is_some())
        })
        .await?;
        bot.write_command_packet("setblock 40 -60 42 ender_chest");
        wait_for(bot, "Overworld ender chest not loaded", || {
            Ok(bot
                .world()?
                .read()
                .get_block_state(OVERWORLD)
                .map(BlockKind::from)
                == Some(BlockKind::EnderChest))
        })
        .await?;
        deposit(bot, OVERWORLD, ItemKind::Diamond, 7).await?;
        bot.write_command_packet("give @s blue_shulker_box");
        place(bot, 1).await?;
        bot.write_command_packet("setblock 42 -59 40 stone");
        wait_for(bot, "missing lid obstruction", || {
            Ok(bot
                .world()?
                .read()
                .get_block_state(BlockPos::new(42, -59, 40))
                .map(BlockKind::from)
                == Some(BlockKind::Stone))
        })
        .await?;
        bot.write_packet(ServerboundUseItemOn {
            hand: InteractionHand::MainHand,
            block_hit: BlockHit {
                block_pos: BOX,
                direction: Direction::West,
                location: BOX.center(),
                inside: false,
                world_border: false,
            },
            seq: 2,
        });
        super::input_barrier(bot).await?;
        ensure!(bot.get_inventory()?.id() == 0, "blocked shulker opened");
        bot.write_command_packet("setblock 42 -59 40 air");
        wait_for(bot, "lid obstruction still present", || {
            Ok(bot
                .world()?
                .read()
                .get_block_state(BlockPos::new(42, -59, 40))
                .map(BlockKind::from)
                == Some(BlockKind::Air))
        })
        .await?;
        deposit(bot, BOX, ItemKind::Emerald, 13).await?;
        bot.write_command_packet("give @s diamond_pickaxe");
        select(bot, "minecraft:diamond_pickaxe").await?;
        bot.look_at(BOX.center());
        for (seq, action) in [
            (3, Action::StartDestroyBlock),
            (4, Action::StopDestroyBlock),
        ] {
            bot.write_packet(ServerboundPlayerAction {
                action,
                pos: BOX,
                direction: Direction::West,
                seq,
            });
            bot.wait_ticks(12).await;
        }
        wait_for(bot, "shulker was not mined", || {
            Ok(bot
                .world()?
                .read()
                .get_block_state(BOX)
                .map(BlockKind::from)
                == Some(BlockKind::Air))
        })
        .await?;
        bot.write_command_packet("tp @s 42.5 -60 40.5");
        let slot = select(bot, "minecraft:blue_shulker_box").await?;
        ensure!(
            bot.menu()?.slots()[slot]
                .get_component::<Container>()
                .is_some_and(|contents| {
                    contents
                        .items
                        .first()
                        .and_then(Option::as_ref)
                        .is_some_and(|s| s.kind == ItemKind::Emerald && s.count == 13)
                }),
            "dropped shulker lost its contents"
        );
        bot.write_command_packet("tp @s 40.5 -60 40.5");
        wait_for(bot, "still standing inside placement", || {
            Ok(bot.position()?.x < 41.0)
        })
        .await?;
        place(bot, 5).await?;
        let menu = open(bot, BOX).await?;
        ensure!(
            menu.slots()
                .is_some_and(|s| s[0].kind() == ItemKind::Emerald && s[0].count() == 13),
            "replaced box lost its emeralds"
        );
        drop(menu);
        println!(
            "[{}] blocked lid, mined stack and replaced box checked",
            bot.username()
        );
        nether_platform(bot).await?;
        bot.write_command_packet("fill 3 128 2 8 128 6 stone");
        bot.write_command_packet("tp @s 4.5 129 4.5");
        bot.write_command_packet("gamemode survival");
        bot.write_command_packet("setblock 6 129 4 ender_chest");
    }
    wait_for(bot, "Nether ender chest not loaded", || {
        Ok(
            bot.component::<WorldName>()?.to_string() == "minecraft:the_nether"
                && bot
                    .world()?
                    .read()
                    .get_block_state(NETHER)
                    .map(BlockKind::from)
                    == Some(BlockKind::EnderChest),
        )
    })
    .await?;
    let menu = open(bot, NETHER).await?;
    ensure!(
        menu.slots()
            .is_some_and(|s| s[0].kind() == ItemKind::Diamond && s[0].count() == 7),
        "Nether ender chest lost its diamonds"
    );
    drop(menu);
    bot.wait_ticks(4).await;
    println!(
        "[{}] found 7 diamonds in the Nether ender chest",
        bot.username()
    );
    Ok(())
}
