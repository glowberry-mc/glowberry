//! A survival run through the cauldron's block and inventory updates.

use azalea::{
    BlockPos,
    core::direction::Direction,
    prelude::*,
    protocol::packets::game::{
        s_interact::InteractionHand,
        s_use_item_on::{BlockHit, ServerboundUseItemOn},
    },
    registry::{builtin::BlockKind, item::components::DyedColor},
};

use super::buckets::{select, wait_for};

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Spawn => match check_cauldron(&bot).await {
            Ok(()) => std::process::exit(0),
            Err(err) => {
                eprintln!("[{}] cauldron test failed: {err}", bot.username());
                std::process::exit(1);
            }
        },
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] cauldron test failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => Ok(()),
    }
}

async fn check_cauldron(bot: &Client) -> eyre::Result<()> {
    let pos = BlockPos::new(42, -60, 40);
    let world = bot.world()?;
    let state = || world.read().get_block_state(pos);
    bot.write_command_packet("tp @s 40.5 -60 40.5");
    wait_for(bot, "Cauldron plot did not load", || {
        Ok(bot.position()?.x == 40.5 && state().is_some())
    })
    .await?;
    bot.write_command_packet("setblock 42 -60 40 cauldron");
    wait_for(bot, "Cauldron did not appear", || {
        Ok(state().map(BlockKind::from) == Some(BlockKind::Cauldron))
    })
    .await?;

    let block_is = |kind, level| {
        state().is_some_and(|state| {
            BlockKind::from(state) == kind && state.to_trait().get_property("level") == level
        })
    };
    let mut seq = 100;
    let mut click = || {
        seq += 1;
        let mut location = pos.center();
        location.y += 0.5;
        bot.write_packet(ServerboundUseItemOn {
            hand: InteractionHand::MainHand,
            block_hit: BlockHit {
                block_pos: pos,
                direction: Direction::Up,
                location,
                inside: false,
                world_border: false,
            },
            seq,
        });
    };
    let held = |slot: usize| Ok::<_, eyre::Report>(bot.menu()?.slots()[slot].kind().to_string());
    for (bucket, kind, level) in [
        ("water_bucket", BlockKind::WaterCauldron, Some("3")),
        ("lava_bucket", BlockKind::LavaCauldron, None),
        (
            "powder_snow_bucket",
            BlockKind::PowderSnowCauldron,
            Some("3"),
        ),
    ] {
        bot.write_command_packet(&format!("give @s {bucket}"));
        let name = format!("minecraft:{bucket}");
        let slot = select(bot, &name).await?;
        click();
        wait_for(bot, &format!("{bucket} did not fill the cauldron"), || {
            Ok(block_is(kind, level) && held(slot)? == "minecraft:bucket")
        })
        .await?;
        click();
        wait_for(bot, &format!("{bucket} did not empty the cauldron"), || {
            Ok(block_is(BlockKind::Cauldron, None) && held(slot)? == name)
        })
        .await?;
    }
    println!(
        "[{}] filled and emptied water, lava and powder snow cauldrons",
        bot.username()
    );

    select(bot, "minecraft:water_bucket").await?;
    click();
    wait_for(bot, "Cauldron did not refill with water", || {
        Ok(block_is(BlockKind::WaterCauldron, Some("3")))
    })
    .await?;
    bot.write_command_packet("give @s glass_bottle");
    let bottle = select(bot, "minecraft:glass_bottle").await?;
    click();
    wait_for(bot, "Bottle did not draw a water level", || {
        Ok(block_is(BlockKind::WaterCauldron, Some("2")) && held(bottle)? == "minecraft:potion")
    })
    .await?;
    click();
    wait_for(bot, "Water bottle did not restore a level", || {
        Ok(block_is(BlockKind::WaterCauldron, Some("3"))
            && held(bottle)? == "minecraft:glass_bottle")
    })
    .await?;
    println!(
        "[{}] drew and restored one water level with a bottle",
        bot.username()
    );

    bot.write_command_packet("give @s leather_boots[dyed_color=16711680]");
    let boots = select(bot, "minecraft:leather_boots").await?;
    let dyed = || {
        let slots = bot.menu()?.slots();
        Ok::<_, eyre::Report>(slots[boots].get_component::<DyedColor>().is_some())
    };
    eyre::ensure!(dyed()?, "Test boots did not start with dye");
    click();
    wait_for(
        bot,
        "Washing did not remove the dye and use one level",
        || {
            Ok(block_is(BlockKind::WaterCauldron, Some("2"))
                && held(boots)? == "minecraft:leather_boots"
                && !dyed()?)
        },
    )
    .await?;
    println!(
        "[{}] washed dye from leather boots and used one water level",
        bot.username()
    );
    Ok(())
}
