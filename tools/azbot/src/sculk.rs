use azalea::{BlockPos, WalkDirection, prelude::*};

use super::buckets::{select, visit_plot, wait_for, wait_for_spawn};
use azalea::protocol::packets::game::{
    s_interact::InteractionHand, s_use_item::ServerboundUseItem,
};

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Init => match check(&bot).await {
            Ok(()) => {
                println!(
                    "Sculk sensor lit the lamp for footsteps and a goat horn, and stayed quiet while sneaking"
                );
                println!("A death beside a catalyst spread sculk");
                std::process::exit(0)
            }
            Err(error) => {
                eprintln!("sculk test failed: {error:#}");
                std::process::exit(1)
            }
        },
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("sculk test failed: {event:?}");
            std::process::exit(1)
        }
        _ => {}
    }
    Ok(())
}

async fn check(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    visit_plot(bot, 96, 40).await?;
    let world = bot.world()?;
    let property = |z, name: &str| {
        world
            .read()
            .get_block_state(BlockPos::new(99, -60, z))
            .and_then(|state| state.to_trait().get_property(name))
    };
    let quiet = || {
        property(42, "sculk_sensor_phase") == Some("inactive")
            && property(43, "lit") == Some("false")
    };
    bot.write_command_packet("setblock 99 -60 43 redstone_lamp");
    bot.write_command_packet("setblock 99 -60 42 sculk_sensor");
    wait_for(bot, "sensor plot did not load", || Ok(quiet())).await?;
    bot.look_at(BlockPos::new(110, -59, 40).center());
    bot.walk(WalkDirection::Forward);
    wait_for(bot, "walking did not light the lamp", || {
        Ok(bot.position()?.x > 97.0
            && property(42, "sculk_sensor_phase") == Some("active")
            && property(43, "lit") == Some("true"))
    })
    .await?;
    bot.walk(WalkDirection::None);
    wait_for(bot, "sensor did not reset", || Ok(quiet())).await?;
    bot.set_crouching(true)?;
    bot.wait_ticks(4).await;
    bot.look_at(BlockPos::new(90, -59, 40).center());
    let start = bot.position()?.x;
    bot.walk(WalkDirection::Forward);
    for _ in 0..100 {
        bot.wait_ticks(1).await;
        eyre::ensure!(quiet(), "sneaking activated the sensor");
        if bot.position()?.x < start - 3.0 {
            break;
        }
    }
    bot.walk(WalkDirection::None);
    eyre::ensure!(bot.position()?.x < start - 3.0, "bot did not sneak back");
    bot.wait_ticks(9).await;
    eyre::ensure!(quiet(), "late pulse after sneaking");
    let pos = bot.position()?;
    eyre::ensure!(
        (pos.x - 99.5).hypot(pos.z - 42.5) < 7.9,
        "outside sensor range at {pos:?}"
    );
    bot.write_command_packet("give @s goat_horn");
    select(bot, "minecraft:goat_horn").await?;
    bot.write_packet(ServerboundUseItem {
        hand: InteractionHand::MainHand,
        seq: 1,
        y_rot: 0.,
        x_rot: 0.,
    });
    wait_for(bot, "the horn was silent while sneaking", || {
        Ok(property(42, "sculk_sensor_phase") == Some("active")
            && property(43, "lit") == Some("true"))
    })
    .await?;
    spread_sculk(bot).await
}

/// A cow dies on grass two blocks from a catalyst. Its charge sinks into the
/// ground it died on.
async fn spread_sculk(bot: &Client) -> eyre::Result<()> {
    let world = bot.world()?;
    let named = |pos: BlockPos, name: &str| {
        let state = world.read().get_block_state(pos);
        state.is_some_and(|state| state.to_trait().id() == name)
    };
    let catalyst = BlockPos::new(94, -60, 30);
    let bloom = || {
        let state = world.read().get_block_state(catalyst);
        state.and_then(|state| state.to_trait().get_property("bloom"))
    };
    bot.write_command_packet("setblock 94 -60 30 sculk_catalyst");
    wait_for(
        bot,
        "catalyst did not load",
        || Ok(bloom() == Some("false")),
    )
    .await?;
    bot.write_command_packet("summon cow 94.5 -60 32.5 {NoAI:1b}");
    bot.wait_ticks(4).await;
    bot.write_command_packet("kill @e[type=cow]");
    wait_for(bot, "the catalyst did not bloom", || {
        Ok(bloom() == Some("true"))
    })
    .await?;
    wait_for(bot, "no sculk spread", || {
        let mut ground = (91..=97).flat_map(|x| (29..=35).map(move |z| BlockPos::new(x, -61, z)));
        Ok(ground.any(|pos| named(pos, "sculk")))
    })
    .await?;
    wait_for(bot, "the bloom did not fade", || {
        Ok(bloom() == Some("false"))
    })
    .await
}
