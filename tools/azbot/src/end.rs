use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
};

use azalea::{
    BlockPos, Vec3, WalkDirection,
    core::direction::Direction,
    entity::Physics,
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket,
        c_game_event::EventType,
        s_client_command::{Action, ServerboundClientCommand},
        s_interact::InteractionHand,
        s_use_item::ServerboundUseItem,
        s_use_item_on::{BlockHit, ServerboundUseItemOn},
    },
    registry::builtin::{BlockKind, EntityKind},
    world::WorldName,
};

use super::buckets::select;

static STARTED: AtomicBool = AtomicBool::new(false);
static FILLS: AtomicU32 = AtomicU32::new(0);
static OPENS: AtomicU32 = AtomicU32::new(0);
static CREDITS: AtomicU32 = AtomicU32::new(0);
static EYES: AtomicU32 = AtomicU32::new(0);
static CRYSTAL: AtomicBool = AtomicBool::new(false);
static SENTRY: AtomicBool = AtomicBool::new(false);
static FRAME: AtomicBool = AtomicBool::new(false);
static CITY: AtomicBool = AtomicBool::new(false);
static DRAGON: AtomicBool = AtomicBool::new(false);
static SHATTERED: AtomicBool = AtomicBool::new(false);
static DROPPED: AtomicBool = AtomicBool::new(false);
static ARRIVAL: Mutex<Option<Vec3>> = Mutex::new(None);

pub(super) async fn handle(bot: Client, event: Event, check_eye: bool) -> eyre::Result<()> {
    match event {
        Event::Packet(packet) => match &*packet {
            ClientboundGamePacket::PlayerPosition(packet) => {
                let pos = packet.change.pos;
                if (95.0..=105.0).contains(&pos.x) && pos.z.abs() <= 5.0 {
                    ARRIVAL.lock().unwrap().get_or_insert(pos);
                    bot.walk(WalkDirection::None);
                }
            }
            ClientboundGamePacket::GameEvent(event) if event.event == EventType::WinGame => {
                CREDITS.fetch_add(1, Relaxed);
            }
            ClientboundGamePacket::UpdateAdvancements(update) => {
                if update.progress.iter().any(|(id, criteria)| {
                    id.to_string() == "minecraft:end/find_end_city"
                        && criteria.values().any(|c| c.date.is_some())
                }) {
                    CITY.store(true, Relaxed);
                }
            }
            ClientboundGamePacket::LevelEvent(event) => match event.event_type {
                1503 => {
                    FILLS.fetch_add(1, Relaxed);
                }
                1038 if event.global_event => {
                    OPENS.fetch_add(1, Relaxed);
                }
                2003 => {
                    SHATTERED.store(true, Relaxed);
                }
                _ => {}
            },
            ClientboundGamePacket::AddEntity(entity) => match entity.entity_type {
                EntityKind::EndCrystal if entity.position == Vec3::new(33.5, 77.0, -24.5) => {
                    CRYSTAL.store(true, Relaxed);
                }
                EntityKind::Shulker => SENTRY.store(true, Relaxed),
                EntityKind::ItemFrame => FRAME.store(true, Relaxed),
                EntityKind::EnderDragon => DRAGON.store(true, Relaxed),
                EntityKind::EyeOfEnder => {
                    EYES.fetch_add(1, Relaxed);
                }
                EntityKind::Item if EYES.load(Relaxed) != 0 => {
                    DROPPED.store(true, Relaxed);
                }
                _ => {}
            },
            _ => {}
        },
        Event::Spawn if !STARTED.swap(true, Relaxed) => match check_end(&bot, check_eye).await {
            Ok(()) => std::process::exit(0),
            Err(error) => {
                eprintln!("[{}] End test failed: {error}", bot.username());
                std::process::exit(1);
            }
        },
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] End test failed: {event:?}", bot.username());
            std::process::exit(1)
        }
        _ => {}
    }
    Ok(())
}

pub(super) fn dimension(bot: &Client) -> eyre::Result<String> {
    Ok(bot.component::<WorldName>()?.to_string())
}

pub(super) fn block(bot: &Client, pos: BlockPos) -> eyre::Result<Option<BlockKind>> {
    Ok(bot
        .world()?
        .read()
        .get_block_state(pos)
        .map(BlockKind::from))
}

pub(super) async fn wait(
    bot: &Client,
    message: &str,
    mut condition: impl FnMut() -> eyre::Result<bool>,
) -> eyre::Result<()> {
    for _ in 0..300 {
        if condition()? {
            return Ok(());
        }
        bot.wait_ticks(2).await;
    }
    eyre::bail!("{message}")
}

async fn check_end(bot: &Client, check_eye: bool) -> eyre::Result<()> {
    bot.wait_ticks(12).await;
    bot.write_command_packet("gamerule spawn_mobs false");
    bot.write_command_packet("gamemode creative @s");
    bot.write_command_packet("tp @s 32.5 161 29.5");
    wait(bot, "Test site did not load", || {
        for x in [28, 42] {
            for z in [26, 36] {
                if block(bot, BlockPos::new(x, 159, z))?.is_none() {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    })
    .await?;
    bot.write_command_packet("fill 28 159 26 42 159 36 stone");
    bot.write_command_packet("fill 31 160 26 33 160 29 stone");
    bot.write_command_packet("fill 31 160 31 33 160 33 air");
    let path = BlockPos::new(32, 160, 29);
    wait(bot, "The approach to the test portal did not load", || {
        Ok(block(bot, path)? == Some(BlockKind::Stone))
    })
    .await?;
    bot.write_command_packet("tp @s 32.5 162 29.5");
    wait(bot, "Bot did not land on the test platform", || {
        let at = bot.position()?;
        Ok((at.x - 32.5).abs() < 0.1
            && (at.y - 161.0).abs() < 0.1
            && bot.component::<Physics>()?.on_ground())
    })
    .await?;
    bot.wait_ticks(5).await;
    bot.write_command_packet("gamemode survival @s");
    bot.write_command_packet("spawnpoint @s 39 160 27");
    bot.wait_ticks(5).await;
    if check_eye {
        bot.write_command_packet("give @s ender_eye 1");
        let slot = select(bot, "minecraft:ender_eye").await?;
        bot.write_packet(ServerboundUseItem {
            hand: InteractionHand::MainHand,
            y_rot: 0.0,
            x_rot: -45.0,
            seq: 399,
        });
        wait(bot, "No eye of ender flew towards a stronghold", || {
            Ok(EYES.load(Relaxed) == 1 && bot.menu()?.slots()[slot].is_empty())
        })
        .await?;
        wait(bot, "The flying eye neither dropped nor shattered", || {
            Ok(SHATTERED.load(Relaxed) || DROPPED.load(Relaxed))
        })
        .await?;
        let result = if SHATTERED.load(Relaxed) {
            "shattered"
        } else {
            "dropped"
        };
        println!("[{}] threw an eye of ender and it {result}", bot.username());
    }

    let mut frames = Vec::new();
    for (dx, dz, facing) in [
        (0, -2, "south"),
        (0, 2, "north"),
        (-2, 0, "east"),
        (2, 0, "west"),
    ] {
        for along in -1..=1 {
            let x = 32 + dx + if dx == 0 { along } else { 0 };
            let z = 32 + dz + if dz == 0 { along } else { 0 };
            bot.write_command_packet(&format!(
                "setblock {x} 160 {z} end_portal_frame[facing={facing}]"
            ));
            frames.push(BlockPos::new(x, 160, z));
        }
    }

    bot.write_command_packet("give @s ender_eye 12");
    select(bot, "minecraft:ender_eye").await?;
    for (index, pos) in frames.into_iter().enumerate() {
        bot.write_packet(ServerboundUseItemOn {
            hand: InteractionHand::MainHand,
            block_hit: BlockHit {
                block_pos: pos,
                direction: Direction::Up,
                location: pos.center() + Vec3::new(0.0, 0.3125, 0.0),
                inside: false,
                world_border: false,
            },
            seq: 400 + index as u32,
        });
        wait(bot, "The frame did not take its eye", || {
            Ok(FILLS.load(Relaxed) > index as u32)
        })
        .await?;
    }
    wait(bot, "The completed ring did not light a 3x3 portal", || {
        for x in 31..=33 {
            for z in 31..=33 {
                if block(bot, BlockPos::new(x, 160, z))? != Some(BlockKind::EndPortal) {
                    return Ok(false);
                }
            }
        }
        Ok(OPENS.load(Relaxed) == 1)
    })
    .await?;
    println!(
        "[{}] filled 12 frames and opened a 3x3 End portal",
        bot.username()
    );

    for trip in 0..2 {
        *ARRIVAL.lock().unwrap() = None;
        bot.set_direction(0.0, 0.0)?;
        bot.walk(WalkDirection::Forward);
        wait(bot, "Walking into the End portal led nowhere", || {
            Ok(dimension(bot)? == "minecraft:the_end")
        })
        .await?;
        bot.walk(WalkDirection::None);
        wait(bot, "The End arrival platform was missing", || {
            for x in 98..=102 {
                for z in -2..=2 {
                    if block(bot, BlockPos::new(x, 48, z))? != Some(BlockKind::Obsidian) {
                        return Ok(false);
                    }
                }
            }
            Ok(true)
        })
        .await?;
        wait(bot, "No teleport to the End platform arrived", || {
            Ok(ARRIVAL.lock().unwrap().is_some())
        })
        .await?;
        let at = ARRIVAL.lock().unwrap().unwrap();
        eyre::ensure!(
            at == Vec3::new(100.5, 49.0, 0.5),
            "Unexpected End arrival position in the server packet {at:?}"
        );
        println!(
            "[{}] arrived on the obsidian platform at {:.1} {:.1} {:.1}",
            bot.username(),
            at.x,
            at.y,
            at.z
        );

        wait(
            bot,
            "No central island west of the arrival platform",
            || Ok(block(bot, BlockPos::new(64, 55, 0))? == Some(BlockKind::EndStone)),
        )
        .await?;
        // Let the portal cooldown expire even when the second trip
        // reuses loaded chunks.
        bot.wait_ticks(12).await;
        // Bring the origin into the bot's small view, then find the
        // fountain from the received chunks before stepping into it.
        CRYSTAL.store(false, Relaxed);
        // The dragon leaves a creative player alone.
        bot.write_command_packet("gamemode creative @s");
        if trip == 0 && !check_eye {
            // The seed 42 city at chunk (3, -115) has a westbound ship.
            bot.write_command_packet("tp @s 12.5 130 -1831.5");
            wait(bot, "Missing city ship, frame or shulker", || {
                Ok(SENTRY.load(Relaxed)
                    && FRAME.load(Relaxed)
                    && block(bot, BlockPos::new(28, 131, -1832))? == Some(BlockKind::BrewingStand))
            })
            .await?;
            wait(bot, "Missing End city advancement", || {
                Ok(CITY.load(Relaxed))
            })
            .await?;
            println!(
                "[{}] visited the ship and earned the End city advancement",
                bot.username()
            );
        }
        bot.write_command_packet("tp @s 5.5 68 0.5");
        let mut exit = None;
        wait(bot, "No generated exit on the central island", || {
            for y in 32..96 {
                if block(bot, BlockPos::new(0, y + 3, 0))? == Some(BlockKind::Bedrock)
                    && block(bot, BlockPos::new(3, y, 0))? == Some(BlockKind::Bedrock)
                    && block(bot, BlockPos::new(5, y - 2, 0))? == Some(BlockKind::EndStone)
                {
                    exit = Some(y);
                    return Ok(true);
                }
            }
            Ok(false)
        })
        .await?;
        wait(bot, "Missing crystal on the north-east spike", || {
            Ok(CRYSTAL.load(Relaxed)
                && block(bot, BlockPos::new(33, 76, -25))? == Some(BlockKind::Bedrock))
        })
        .await?;
        let y = exit.unwrap();
        let is_open = || Ok(block(bot, BlockPos::new(2, y, 0))? == Some(BlockKind::EndPortal));
        if trip == 0 {
            eyre::ensure!(!is_open()?, "The exit was open before the dragon died");
            wait(
                bot,
                "No dragon over the island",
                || Ok(DRAGON.load(Relaxed)),
            )
            .await?;
            bot.write_command_packet(
                "damage @e[type=ender_dragon,limit=1] 5000 player_attack by @s",
            );
        }
        wait(bot, "The exit did not open", is_open).await?;
        println!(
            "[{}] saw the spike crystal and found the open exit at 2 {y} 0",
            bot.username()
        );
        bot.write_command_packet(&format!("tp @s 2.5 {} 0.5", y + 1));
        if trip == 0 {
            wait(bot, "No win game packet arrived on first exit", || {
                Ok(CREDITS.load(Relaxed) == 1)
            })
            .await?;
            bot.walk(WalkDirection::None);
            eyre::ensure!(
                dimension(bot)? == "minecraft:the_end",
                "The server skipped the credits acknowledgement"
            );
            bot.write_packet(ServerboundClientCommand {
                action: Action::PerformRespawn,
            });
        }
        wait(bot, "The exit portal did not return the bot", || {
            Ok(dimension(bot)? == "minecraft:overworld")
        })
        .await?;
        bot.walk(WalkDirection::None);
        wait(
            bot,
            "The exit portal ignored the saved respawn point",
            || {
                let at = bot.position()?;
                Ok((at.x - 39.5).abs() < 0.5
                    && (at.y - 160.0).abs() < 0.2
                    && (at.z - 27.5).abs() < 0.5)
            },
        )
        .await?;
        bot.wait_ticks(15).await;
        eyre::ensure!(CREDITS.load(Relaxed) == 1, "The credits played twice");
        println!(
            "[{}] returned to the saved respawn point {}",
            bot.username(),
            if trip == 0 {
                "after the credits"
            } else {
                "without replaying the credits"
            }
        );
        if trip == 0 {
            wait(
                bot,
                "The approach to the portal did not load after returning",
                || Ok(block(bot, path)? == Some(BlockKind::Stone)),
            )
            .await?;
            bot.write_command_packet("tp @s 32.5 162 29.5");
            wait(bot, "Could not return to the entry path", || {
                let at = bot.position()?;
                Ok((at.x - 32.5).abs() < 0.1
                    && (at.y - 161.0).abs() < 0.1
                    && bot.component::<Physics>()?.on_ground())
            })
            .await?;
        }
    }
    Ok(())
}
