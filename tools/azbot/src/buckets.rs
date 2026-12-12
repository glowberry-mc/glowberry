use azalea::{
    BlockPos, Vec3,
    prelude::*,
    protocol::packets::game::{s_interact::InteractionHand, s_use_item::ServerboundUseItem},
    registry::builtin::BlockKind,
};

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Spawn => {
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
        _ => Ok(()),
    }
}

async fn try_buckets(bot: &Client) -> eyre::Result<()> {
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
    let use_at = |target: Vec3, seq| -> eyre::Result<()> {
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
    };
    let ground_under = |pos: BlockPos| pos.center() - Vec3::new(0.0, 0.51, 0.0);
    bot.write_command_packet("give @s water_bucket 1");
    let water_slot = select(bot, "minecraft:water_bucket").await?;
    let held = |slot: usize| Ok::<_, eyre::Report>(bot.menu()?.slots()[slot].kind().to_string());
    use_at(ground_under(water), 1)?;
    wait_for(
        bot,
        "Pouring water did not place a source and return an empty bucket",
        || Ok(state(water) == Some(BlockKind::Water) && held(water_slot)? == "minecraft:bucket"),
    )
    .await?;

    use_at(water.center(), 2)?;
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
    use_at(slab_target, 3)?;
    wait_for(
        bot,
        "Waterlogging did not fill the slab and empty the bucket",
        || Ok(waterlogged() == Some("true") && held(water_slot)? == "minecraft:bucket"),
    )
    .await?;
    use_at(slab_target, 4)?;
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

    use_at(ground_under(water), 5)?;
    wait_for(bot, "Second pour did not place water", || {
        Ok(state(water) == Some(BlockKind::Water))
    })
    .await?;
    bot.write_command_packet("give @s lava_bucket 1");
    let lava_slot = select(bot, "minecraft:lava_bucket").await?;
    use_at(ground_under(lava), 6)?;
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

/// Call from Init. Under load the spawn chunk can already be loaded by the
/// time Azalea attaches the event receiver, so there may be no Spawn event.
pub(super) async fn wait_for_spawn(bot: &Client) -> eyre::Result<()> {
    wait_for(bot, "Spawn chunk did not load", || {
        Ok(bot.component::<azalea::entity::InLoadedChunk>().is_ok())
    })
    .await
}

pub(super) async fn wait_for(
    bot: &Client,
    message: &str,
    mut ready: impl FnMut() -> eyre::Result<bool>,
) -> eyre::Result<()> {
    for _ in 0..40 {
        if ready()? {
            return Ok(());
        }
        bot.wait_ticks(2).await;
    }
    eyre::bail!("{message}")
}
