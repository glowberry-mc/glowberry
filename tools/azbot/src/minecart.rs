use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicI32, Ordering::Relaxed},
};

use azalea::{
    BlockPos,
    core::direction::Direction,
    ecs::query::With,
    entity::metadata::Minecart,
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket as Packet,
        c_move_entity_pos_rot::VecDelta,
        s_interact::InteractionHand,
        s_player_input::ServerboundPlayerInput,
        s_use_item_on::{BlockHit, ServerboundUseItemOn},
    },
};

use super::{
    buckets::{select, wait_for, wait_for_spawn},
    ride::interact,
};

static VEHICLE: AtomicI32 = AtomicI32::new(0);
static LAP: Mutex<Lap> = Mutex::new(Lap {
    x: 99.5,
    z: 40.5,
    corner: 0,
    speed: 0.,
});
static PRIMED: AtomicBool = AtomicBool::new(false);
static EXPLODED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug)]
struct Lap {
    x: f64,
    z: f64,
    corner: u8,
    speed: f64,
}

// Several updates can arrive between client ticks. Follow the relative packets
// from the launch rail so a slow client still observes all four corners.
fn track(id: i32, delta: &VecDelta) {
    if id == 0 || id != VEHICLE.load(Relaxed) {
        return;
    }
    let VecDelta::Linear(delta) = delta else {
        return;
    };
    let mut lap = LAP.lock().unwrap();
    let dx = f64::from(delta.xa) / 4096.;
    let dz = f64::from(delta.za) / 4096.;
    lap.x += dx;
    lap.z += dz;
    if dx == 0. || dz == 0. {
        // A standard cart sends a position every three ticks.
        lap.speed = lap.speed.max((dx.abs() + dz.abs()) / 3.);
    }
    let reached = match lap.corner {
        0 => lap.x > 106. && lap.z < 43.,
        1 => lap.x > 106. && lap.z > 46.,
        2 => lap.x < 99. && lap.z > 46.,
        3 => lap.x < 99. && lap.z < 43.,
        4 => lap.x >= 99.5 && lap.z < 41.,
        _ => false,
    };
    if reached {
        lap.corner += 1;
    }
}

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = check(&bot).await {
                eprintln!("Minecart test failed: {error:#}");
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => match &*packet {
            Packet::SetPassengers(p) => {
                if p.passengers.contains(&bot.minecraft_id()?) {
                    VEHICLE.store(p.vehicle.0, Relaxed);
                } else if p.vehicle.0 == VEHICLE.load(Relaxed) {
                    VEHICLE.store(0, Relaxed);
                }
            }
            Packet::MoveEntityPos(p) => track(p.entity_id.0, &p.delta),
            Packet::MoveEntityPosRot(p) => track(p.entity_id.0, &p.delta),
            Packet::EntityEvent(p) if p.event_id == 10 => PRIMED.store(true, Relaxed),
            Packet::Explode(p) if p.radius == 4. => EXPLODED.store(true, Relaxed),
            _ => {}
        },
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("Minecart test failed: {event:?}");
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn check(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    let world = bot.world()?;
    let rail = BlockPos::new(99, -60, 40);
    let lamp = BlockPos::new(104, -60, 39);
    let lit = || {
        world
            .read()
            .get_block_state(lamp)
            .and_then(|s| s.to_trait().get_property("lit"))
    };
    bot.write_command_packet("gamerule spawn_mobs false");
    bot.write_command_packet("tp @s 99.5 -60 38.5");
    wait_for(bot, "loop did not load", || {
        Ok(bot.position()?.x > 99. && world.read().get_block_state(rail).is_some())
    })
    .await?;
    for command in [
        "fill 96 -61 40 108 -61 48 redstone_block",
        "fill 97 -60 40 107 -60 40 powered_rail[shape=east_west]",
        "fill 97 -60 48 107 -60 48 powered_rail[shape=east_west]",
        "fill 96 -60 41 96 -60 47 powered_rail",
        "fill 108 -60 41 108 -60 47 powered_rail",
        "setblock 96 -60 40 rail[shape=south_east]",
        "setblock 108 -60 40 rail[shape=south_west]",
        "setblock 108 -60 48 rail[shape=north_west]",
        "setblock 96 -60 48 rail[shape=north_east]",
        "setblock 104 -60 40 detector_rail[shape=east_west]",
        "setblock 104 -60 39 redstone_lamp",
        "give @s minecart",
    ] {
        bot.write_command_packet(command);
    }
    let slot = select(bot, "minecraft:minecart").await?;
    eyre::ensure!(lit() == Some("false"), "lamp started lit or missing");
    bot.write_packet(ServerboundUseItemOn {
        hand: InteractionHand::MainHand,
        block_hit: BlockHit {
            block_pos: rail,
            direction: Direction::Up,
            location: rail.center(),
            inside: false,
            world_border: false,
        },
        seq: 1,
    });
    let placed = || bot.nearest_entity_by::<(), With<Minecart>>(|_| true);
    wait_for(bot, "cart did not appear", || {
        Ok(placed()?.is_some() && bot.menu()?.slots()[slot].count() == 0)
    })
    .await?;
    let cart = placed()?.unwrap();
    interact(bot, &cart)?;
    let id = cart.minecraft_id()?.0;
    wait_for(bot, "no passenger packet", || {
        Ok(VEHICLE.load(Relaxed) == id)
    })
    .await?;
    bot.write_command_packet("setblock 98 -60 40 stone");
    wait_for(bot, "powered launch failed", || {
        Ok(cart.position()?.x > 100.)
    })
    .await?;
    bot.write_command_packet("setblock 98 -60 40 powered_rail[shape=east_west]");
    let mut saw_light = false;
    for _ in 0..180 {
        bot.wait_ticks(1).await;
        eyre::ensure!(VEHICLE.load(Relaxed) == id, "lost the seat");
        saw_light |= lit() == Some("true");
        if saw_light && LAP.lock().unwrap().corner == 5 {
            break;
        }
    }
    let lap = *LAP.lock().unwrap();
    eyre::ensure!(
        lap.corner == 5 && saw_light && (0.39..0.41).contains(&lap.speed),
        "loop ended at {lap:?}, lamp {saw_light}"
    );
    println!(
        "Rode the loop at {:.2} blocks per tick and lit the detector lamp",
        lap.speed
    );
    bot.write_packet(ServerboundPlayerInput {
        shift: true,
        ..Default::default()
    });
    wait_for(bot, "could not dismount", || Ok(VEHICLE.load(Relaxed) == 0)).await?;
    bot.write_packet(ServerboundPlayerInput::default());

    for command in [
        "tp @s 103.5 -60 53.5",
        "setblock 103 -61 55 hopper",
        "fill 97 -60 55 108 -60 55 rail[shape=east_west]",
        r#"setblock 100 -59 55 chest{Items:[{Slot:0b,id:"minecraft:iron_ingot",count:1}]}"#,
        "summon hopper_minecart 98.5 -60 55.5 {Motion:[0.25d,0.0d,0.0d]}",
    ] {
        bot.write_command_packet(command);
    }
    bot.wait_ticks(30).await;
    let hopper = BlockPos::new(103, -61, 55);
    bot.look_at(hopper.center());
    let menu = bot
        .open_container_at(hopper)
        .await?
        .ok_or_else(|| eyre::eyre!("could not open hopper"))?;
    wait_for(bot, "iron did not reach the hopper", || {
        Ok(menu.slots().is_some_and(|slots| {
            slots[0].kind().to_string() == "minecraft:iron_ingot" && slots[0].count() == 1
        }))
    })
    .await?;
    drop(menu);
    println!("Transferred one iron ingot from chest to cart to hopper");

    bot.write_command_packet("setblock 115 -61 55 redstone_block");
    bot.write_command_packet("setblock 115 -60 55 activator_rail");
    bot.write_command_packet("summon tnt_minecart 115.5 -60 55.5");
    wait_for(bot, "TNT cart did not prime", || Ok(PRIMED.load(Relaxed))).await?;
    bot.wait_ticks(60).await;
    wait_for(bot, "TNT cart did not explode", || {
        Ok(EXPLODED.load(Relaxed))
    })
    .await?;
    println!("The activator rail primed the TNT cart and it exploded");
    Ok(())
}
