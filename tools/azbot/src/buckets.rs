use azalea::{
    BlockPos, Vec3,
    core::{direction::Direction, position::ChunkPos},
    prelude::*,
    protocol::packets::game::{
        s_interact::InteractionHand,
        s_player_action::{Action, ServerboundPlayerAction},
        s_use_item::ServerboundUseItem,
        s_use_item_on::{BlockHit, ServerboundUseItemOn},
    },
    registry::builtin::{BlockKind, ItemKind},
};

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Init => {
            if let Err(err) = try_buckets(&bot).await {
                eprintln!("[{}] bucket test failed: {err}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] bucket test failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        Event::Chat(message) => {
            println!("[{}] {}", bot.username(), message.message());
            Ok(())
        }
        _ => Ok(()),
    }
}

async fn try_buckets(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    bot.wait_ticks(10).await;
    let feet = bot.position()?;
    let water = BlockPos::new(
        feet.x.floor() as i32 + 2,
        feet.y.floor() as i32,
        feet.z.floor() as i32,
    );
    let lava = BlockPos::new(water.x + 1, water.y, water.z);
    let world = bot.world()?;
    let state = |pos| world.read().get_block_state(pos).map(BlockKind::from);
    bot.write_command_packet("give @s water_bucket 1");
    let water_slot = select(bot, "minecraft:water_bucket").await?;
    let held = |slot: usize| Ok::<_, eyre::Report>(bot.menu()?.slots()[slot].kind().to_string());
    use_at(bot, ground_under(water), 1)?;
    wait_for(
        bot,
        "Pouring water did not place a source and return an empty bucket",
        || Ok(state(water) == Some(BlockKind::Water) && held(water_slot)? == "minecraft:bucket"),
    )
    .await?;

    use_at(bot, water.center(), 2)?;
    wait_for(bot, "Pickup did not remove the source and refill the bucket", || {
        Ok(state(water) == Some(BlockKind::Air) && held(water_slot)? == "minecraft:water_bucket")
    }).await?;

    let slab = |name| format!("setblock {} {} {} {name}", water.x, water.y, water.z);
    let waterlogged = || {
        world
            .read()
            .get_block_state(water)
            .and_then(|state| state.to_trait().get_property("waterlogged"))
    };
    let slab_target = water.center() - Vec3::new(0.0, 0.25, 0.0);
    bot.write_command_packet(&slab("oak_slab"));
    wait_for(bot, "Oak slab did not appear", || {
        Ok(waterlogged() == Some("false"))
    })
    .await?;
    use_at(bot, slab_target, 3)?;
    wait_for(
        bot,
        "Waterlogging did not fill the slab and empty the bucket",
        || Ok(waterlogged() == Some("true") && held(water_slot)? == "minecraft:bucket"),
    )
    .await?;
    use_at(bot, slab_target, 4)?;
    wait_for(
        bot,
        "Pickup did not drain the slab and refill the bucket",
        || Ok(waterlogged() == Some("false") && held(water_slot)? == "minecraft:water_bucket"),
    )
    .await?;
    bot.write_command_packet(&slab("air"));
    wait_for(bot, "Slab was not removed", || {
        Ok(state(water) == Some(BlockKind::Air))
    })
    .await?;

    use_at(bot, ground_under(water), 5)?;
    wait_for(bot, "Second pour did not place water", || {
        Ok(state(water) == Some(BlockKind::Water))
    })
    .await?;
    bot.write_command_packet("give @s lava_bucket 1");
    let lava_slot = select(bot, "minecraft:lava_bucket").await?;
    use_at(bot, ground_under(lava), 6)?;
    wait_for(
        bot,
        "Lava next to water did not make obsidian and return an empty bucket",
        || Ok(state(lava) == Some(BlockKind::Obsidian) && held(lava_slot)? == "minecraft:bucket"),
    )
    .await?;

    let mut items: Vec<_> = bot
        .menu()?
        .slots()
        .into_iter()
        .filter(|stack| stack.is_present())
        .map(|stack| (stack.kind().to_string(), stack.count()))
        .collect();
    items.sort();
    eyre::ensure!(
        items
            == [
                ("minecraft:bucket".to_owned(), 1),
                ("minecraft:bucket".to_owned(), 1)
            ],
        "Expected two empty buckets, got {items:?}",
    );
    println!(
        "[{}] placed and collected water, drained a waterlogged slab, made obsidian, ended with two empty buckets",
        bot.username()
    );
    nether_fluids(bot).await
}

pub(super) fn use_at(bot: &Client, target: Vec3, seq: u32) -> eyre::Result<()> {
    // Flowing water can move the bot between clicks.
    let eye = bot.position()? + Vec3::new(0.0, f64::from(1.62f32), 0.0);
    let delta = target - eye;
    bot.write_packet(ServerboundUseItem {
        hand: InteractionHand::MainHand,
        y_rot: (-delta.x).atan2(delta.z).to_degrees() as f32,
        x_rot: (-delta.y).atan2(delta.x.hypot(delta.z)).to_degrees() as f32,
        seq,
    });
    Ok(())
}

pub(super) fn ground_under(pos: BlockPos) -> Vec3 {
    pos.center() - Vec3::new(0.0, 0.51, 0.0)
}

async fn nether_fluids(bot: &Client) -> eyre::Result<()> {
    super::ghast::enter_nether(bot).await?;
    // Only the arrival chunk is guaranteed to be loaded when the first fill runs.
    bot.write_command_packet("fill 0 128 0 15 128 15 stone");
    bot.write_command_packet("gamerule spawn_mobs false");
    bot.write_command_packet("gamerule random_tick_speed 0");
    bot.write_command_packet("tp @s 4.5 129 4.5");
    bot.write_command_packet("gamemode survival");
    let world = bot.world()?;
    let state = |pos| world.read().get_block_state(pos).map(BlockKind::from);
    let at = BlockPos::new(6, 129, 4);
    let floor = BlockPos::new(6, 128, 4);
    wait_for(bot, "Nether platform did not load", || {
        Ok(state(floor) == Some(BlockKind::Stone) && (bot.position()?.x - 4.5).abs() < 0.1)
    })
    .await?;

    bot.write_command_packet("give @s water_bucket 1");
    let water = select(bot, "minecraft:water_bucket").await?;
    use_at(bot, ground_under(at), 7)?;
    wait_for(bot, "Water did not evaporate and empty the bucket", || {
        Ok(state(at) == Some(BlockKind::Air)
            && bot.menu()?.slots()[water].kind() == ItemKind::Bucket)
    })
    .await?;

    bot.write_command_packet("setblock 6 129 4 ice");
    wait_for(bot, "Ice was not placed", || {
        Ok(state(at) == Some(BlockKind::Ice))
    })
    .await?;
    bot.look_at(at.center());
    for (seq, action) in [
        (8, Action::StartDestroyBlock),
        (9, Action::StopDestroyBlock),
    ] {
        bot.write_packet(ServerboundPlayerAction {
            action,
            pos: at,
            direction: Direction::West,
            seq,
        });
        bot.wait_ticks(20).await;
    }
    wait_for(bot, "Mined ice did not leave air", || {
        Ok(state(at) == Some(BlockKind::Air))
    })
    .await?;

    bot.write_command_packet("give @s wet_sponge 1");
    let sponge = select(bot, "minecraft:wet_sponge").await?;
    bot.write_packet(ServerboundUseItemOn {
        hand: InteractionHand::MainHand,
        block_hit: BlockHit {
            block_pos: floor,
            direction: Direction::Up,
            location: floor.center() + Vec3::new(0., 0.5, 0.),
            inside: false,
            world_border: false,
        },
        seq: 10,
    });
    wait_for(bot, "Wet sponge did not dry on placement", || {
        Ok(state(at) == Some(BlockKind::Sponge) && !bot.menu()?.slots()[sponge].is_present())
    })
    .await?;

    // Pour from the top of the side wall. Leave space beyond vanilla's seventh step.
    bot.write_command_packet("fill 5 129 3 15 129 5 stone");
    bot.write_command_packet("fill 6 129 4 14 129 4 air");
    bot.write_command_packet("tp @s 6.5 130 3.5");
    bot.write_command_packet("give @s lava_bucket 1");
    let lava = select(bot, "minecraft:lava_bucket").await?;
    wait_for(bot, "Lava channel was not ready", || {
        Ok(state(at) == Some(BlockKind::Air) && (bot.position()?.y - 130.).abs() < 0.1)
    })
    .await?;
    use_at(bot, ground_under(at), 11)?;
    wait_for(bot, "Lava did not empty the bucket", || {
        Ok(state(at) == Some(BlockKind::Lava)
            && bot.menu()?.slots()[lava].kind() == ItemKind::Bucket)
    })
    .await?;
    // Allow for packet batching here. The probe checks the exact tick of each step.
    wait_for(bot, "Lava did not reach seven blocks in 80 ticks", || {
        Ok(state(BlockPos::new(13, 129, 4)) == Some(BlockKind::Lava))
    })
    .await?;
    bot.wait_ticks(15).await;
    eyre::ensure!(
        state(BlockPos::new(14, 129, 4)) == Some(BlockKind::Air),
        "Lava reached an eighth block"
    );
    println!(
        "[{}] Nether water evaporated, ice left air, sponge dried and lava spread seven blocks",
        bot.username()
    );
    Ok(())
}

pub(super) async fn select(bot: &Client, item: &str) -> eyre::Result<usize> {
    let mut slot = None;
    wait_for(bot, &format!("Missing {item} in hotbar"), || {
        let slots = bot.menu()?.slots();
        slot = (36..45).find(|&i| slots[i].kind().to_string() == item);
        Ok(slot.is_some())
    })
    .await?;
    let slot = slot.expect("found hotbar slot");
    bot.set_selected_hotbar_slot((slot - 36) as u8);
    bot.wait_ticks(2).await;
    Ok(slot)
}

/// Approach a distant flat-world plot in two hops so the survival client
/// has solid ground at both landings, even at the edge of the spawn view.
pub(super) async fn visit_plot(bot: &Client, x: i32, z: i32) -> eyre::Result<()> {
    let world = bot.world()?;
    for x in [x / 2, x] {
        wait_for(bot, "Missing floor at destination", || {
            Ok(world
                .read()
                .get_block_state(BlockPos::new(x, -61, z))
                .is_some_and(|state| !state.is_air()))
        })
        .await?;
        bot.write_command_packet(&format!("tp @s {x}.5 -60 {z}.5"));
    }
    Ok(())
}

/// Call from Init. Under load the spawn chunk can already be loaded by the
/// time Azalea attaches the event receiver, so there may be no Spawn event.
pub(super) async fn wait_for_spawn(bot: &Client) -> eyre::Result<()> {
    // Setup commands can cross a chunk boundary as soon as the bot joins.
    wait_for(bot, "Spawn chunks did not load", || {
        if bot.component::<azalea::entity::InLoadedChunk>().is_err() {
            return Ok(false);
        }
        let centre = ChunkPos::from(bot.position()?);
        let world = bot.world()?;
        let world = world.read();
        for x in -1..=1 {
            for z in -1..=1 {
                if world.chunks.get(&(centre + ChunkPos::new(x, z))).is_none() {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    })
    .await
}

pub(super) async fn wait_for(
    bot: &Client,
    message: &str,
    ready: impl FnMut() -> eyre::Result<bool>,
) -> eyre::Result<()> {
    wait_for_ticks(bot, 80, message, ready).await
}

pub(super) async fn wait_for_ticks(
    bot: &Client,
    ticks: usize,
    message: &str,
    mut ready: impl FnMut() -> eyre::Result<bool>,
) -> eyre::Result<()> {
    for _ in (0..ticks).step_by(2) {
        if ready()? {
            return Ok(());
        }
        bot.wait_ticks(2).await;
    }
    eyre::bail!("{message}")
}
