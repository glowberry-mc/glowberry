//! Feeds a sulphur cube a block by hand, rolls it with a punch, catches it in
//! a bucket and checks that the block is still inside once it is let go.
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
};

use azalea::{
    Vec3,
    ecs::query::With,
    entity::metadata::{CustomName, SulfurCube},
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket as Packet, s_attack::ServerboundAttack, s_interact::InteractionHand,
        s_use_item::ServerboundUseItem,
    },
};
use eyre::Result;

use super::{
    buckets::{select, wait_for, wait_for_spawn},
    ride::interact,
    spider::summoned,
};

/// What each entity was last seen wearing on its body.
static BODIES: LazyLock<Mutex<HashMap<i32, String>>> = LazyLock::new(Default::default);

pub(super) async fn handle(bot: Client, event: Event) -> Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = check(&bot).await {
                eprintln!("Sulphur cube test failed: {error:#}");
                std::process::exit(1);
            }
            std::process::exit(0)
        }
        Event::Packet(packet) => {
            if let Packet::SetEquipment(gear) = &*packet {
                for (slot, stack) in &gear.slots.slots {
                    if *slot as u8 == 6 {
                        let item = stack.kind().to_string();
                        BODIES.lock().unwrap().insert(gear.entity_id.0, item);
                    }
                }
            }
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("Sulphur cube test failed: {event:?}");
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn holds(bot: &Client, id: i32, item: &str) -> Result<()> {
    wait_for(bot, &format!("cube {id} never held {item}"), || {
        Ok(BODIES.lock().unwrap().get(&id).is_some_and(|b| b == item))
    })
    .await
}

async fn check(bot: &Client) -> Result<()> {
    wait_for_spawn(bot).await?;
    bot.write_command_packet("gamerule spawn_mobs false");
    bot.write_command_packet("gamemode survival");
    bot.write_command_packet("tp @s 8.5 -60 0.5");
    bot.write_command_packet("give @s blue_ice 2");
    bot.write_command_packet("give @s bucket");
    let cube = summoned::<SulfurCube>(
        bot,
        "summon sulfur_cube 8.5 -60 2.5 {Size:1,CustomName:'Bubbles'}",
    )
    .await?;
    let id = cube.minecraft_id()?;
    let slot = select(bot, "minecraft:blue_ice").await?;
    interact(bot, &cube)?;
    holds(bot, id.0, "minecraft:blue_ice").await?;
    wait_for(bot, "the block was not used up", || {
        Ok(bot.menu()?.slots()[slot].count() == 1)
    })
    .await?;
    println!("The cube took the block in");

    // It rolls to a stop now instead of hopping.
    let before = cube.position()?;
    bot.write_packet(ServerboundAttack { entity_id: id });
    wait_for(bot, "a punch did not send it sliding", || {
        // It may have hopped off to one side before it was full.
        let moved = cube.position()? - before;
        Ok(moved.x.hypot(moved.z) > 0.5)
    })
    .await?;
    println!("A punch sent it sliding over the ground");
    bot.write_command_packet("tp @e[type=sulfur_cube] 8.5 -60 2.5");
    wait_for(bot, "the cube did not come back", || {
        Ok((cube.position()?.z - 2.5).abs() < 1.)
    })
    .await?;

    select(bot, "minecraft:bucket").await?;
    interact(bot, &cube)?;
    select(bot, "minecraft:sulfur_cube_bucket").await?;
    wait_for(bot, "the caught cube is still there", || {
        Ok(bot
            .nearest_entity_by::<(), With<SulfurCube>>(|_| true)?
            .is_none())
    })
    .await?;
    println!("Caught it in a bucket");

    let eye = bot.position()? + Vec3::new(0.0, 1.62, 0.0);
    let delta = Vec3::new(8.5, -60., 2.5) - eye;
    bot.write_packet(ServerboundUseItem {
        hand: InteractionHand::MainHand,
        y_rot: (-delta.x).atan2(delta.z).to_degrees() as f32,
        x_rot: (-delta.y).atan2(delta.x.hypot(delta.z)).to_degrees() as f32,
        seq: 1,
    });
    let mut freed = None;
    wait_for(bot, "the bucket let nothing out", || {
        freed = bot.nearest_entity_by::<(), With<SulfurCube>>(|_| true)?;
        Ok(freed.is_some())
    })
    .await?;
    let freed = freed.expect("found above");
    eyre::ensure!(freed.minecraft_id()? != id, "it never left");
    holds(bot, freed.minecraft_id()?.0, "minecraft:blue_ice").await?;
    wait_for(bot, "it lost its name", || {
        Ok(freed
            .component::<CustomName>()?
            .0
            .as_ref()
            .is_some_and(|text| text.to_string() == "Bubbles"))
    })
    .await?;
    select(bot, "minecraft:bucket").await?;
    println!("Let it go with its name and block");
    Ok(())
}
