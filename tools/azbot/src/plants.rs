use azalea::{
    BlockPos,
    core::direction::Direction,
    ecs::query::With,
    entity::metadata::{Item, ItemItem},
    prelude::*,
    protocol::packets::game::{
        s_interact::InteractionHand,
        s_player_action::{Action, ServerboundPlayerAction},
        s_use_item_on::{BlockHit, ServerboundUseItemOn},
    },
    registry::builtin::BlockKind,
};

use super::buckets::{select, wait_for, wait_for_spawn};

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Init => match check_columns(&bot).await {
            Ok(()) => std::process::exit(0),
            Err(err) => {
                eprintln!("[{}] plant test failed: {err}", bot.username());
                std::process::exit(1);
            }
        },
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] plant test failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => Ok(()),
    }
}

async fn check_columns(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    // Let the bot place both segments before the kelp can grow into the upper cell.
    bot.write_command_packet("gamerule random_tick_speed 0");
    // Each plot is outside spawn protection and the other modes' build spots.
    bot.write_command_packet("tp @s 40.5 -60 40.5");
    wait_for(bot, "Could not teleport to the plant plots", || {
        Ok(bot.position()?.x >= 40.0)
    })
    .await?;
    let world = bot.world()?;
    let state = |pos| world.read().get_block_state(pos).map(BlockKind::from);
    let edit = |p: BlockPos, block: &str| {
        bot.write_command_packet(&format!("setblock {} {} {} {block}", p.x, p.y, p.z));
    };
    let count = |item: &str| -> eyre::Result<i32> {
        Ok(bot
            .menu()?
            .slots()
            .into_iter()
            .filter(|stack| stack.kind().to_string() == item)
            .map(|stack| stack.count())
            .sum())
    };

    let mut seq = 200;
    for (x, item, base_kind, tip_kind, remains) in [
        (
            42,
            "sugar_cane",
            BlockKind::SugarCane,
            BlockKind::SugarCane,
            BlockKind::Air,
        ),
        (
            48,
            "cactus",
            BlockKind::Cactus,
            BlockKind::Cactus,
            BlockKind::Air,
        ),
        (
            54,
            "kelp",
            BlockKind::KelpPlant,
            BlockKind::Kelp,
            BlockKind::Water,
        ),
    ] {
        let support = BlockPos::new(x, -61, 40);
        let lower = BlockPos::new(x, -60, 40);
        let upper = BlockPos::new(x, -59, 40);
        bot.write_command_packet(&format!("tp @s {} -60 40.5", x as f64 - 1.5));
        wait_for(bot, "Plant plot did not load", || {
            Ok((bot.position()?.x - (x as f64 - 1.5)).abs() < 0.5 && state(support).is_some())
        })
        .await?;
        edit(support, "sand");
        if item == "sugar_cane" {
            edit(BlockPos::new(x, -61, 41), "water");
        }
        if item == "kelp" {
            for y in -60..=-59 {
                for (dx, dz) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                    edit(BlockPos::new(x + dx, y, 40 + dz), "glass");
                }
                edit(BlockPos::new(x, y, 40), "water");
            }
        }
        wait_for(bot, "Sand support did not appear", || {
            Ok(state(support) == Some(BlockKind::Sand))
        })
        .await?;

        let item_id = format!("minecraft:{item}");
        let initial = count(&item_id)?;
        bot.write_command_packet(&format!("give @s {item} 2"));
        let slot = select(bot, &item_id).await?;
        for (clicked, target) in [(support, lower), (lower, upper)] {
            let mut location = clicked.center();
            location.y += 0.5;
            bot.write_packet(ServerboundUseItemOn {
                hand: InteractionHand::MainHand,
                block_hit: BlockHit {
                    block_pos: clicked,
                    direction: Direction::Up,
                    location,
                    inside: false,
                    world_border: false,
                },
                seq,
            });
            seq += 1;
            wait_for(bot, &format!("{item} did not place at {target:?}"), || {
                Ok(state(target) == Some(tip_kind))
            })
            .await?;
        }
        wait_for(bot, &format!("{item} did not make a column"), || {
            Ok(state(lower) == Some(base_kind) && count(&item_id)? == initial)
        })
        .await?;

        // Mine the support by hand.
        bot.set_selected_hotbar_slot((slot - 36) as u8);
        bot.look_at(support.center());
        bot.wait_ticks(3).await;
        for action in [Action::StartDestroyBlock, Action::StopDestroyBlock] {
            bot.write_packet(ServerboundPlayerAction {
                action,
                pos: support,
                direction: Direction::West,
                seq,
            });
            seq += 1;
            if action == Action::StartDestroyBlock {
                bot.wait_ticks(20).await;
            }
        }
        wait_for(bot, &format!("{item} column did not collapse"), || {
            Ok(state(lower) == Some(remains) && state(upper) == Some(remains))
        })
        .await?;
        // Drops can scatter beyond pickup range or float up out of the kelp tank.
        let mut destination = None;
        wait_for(bot, &format!("Did not collect both {item} drops"), || {
            if count(&item_id)? == initial + 2 {
                return Ok(true);
            }
            if let Some(drop) =
                bot.nearest_entity_by::<&ItemItem, With<Item>>(|stack: &ItemItem| {
                    stack.0.kind().to_string() == item_id
                })?
                && let Ok(at) = drop.position()
                && destination != Some(at)
            {
                bot.write_command_packet(&format!("tp @s {} {} {}", at.x, at.y, at.z));
                destination = Some(at);
            }
            Ok(false)
        })
        .await?;
        let remains = if remains == BlockKind::Water {
            "water"
        } else {
            "air"
        };
        println!(
            "[{}] {item}: placed two, mined the support, collected two drops, both cells left {remains}",
            bot.username()
        );
    }
    Ok(())
}
