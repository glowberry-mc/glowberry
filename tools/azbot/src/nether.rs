use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

use azalea::{
    BlockPos, Vec3, WalkDirection,
    core::{direction::Direction, entity_id::MinecraftEntityId},
    ecs::query::With,
    entity::metadata::{Item, Pig},
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket as Packet,
        s_interact::InteractionHand,
        s_move_vehicle::ServerboundMoveVehicle,
        s_use_item_on::{BlockHit, ServerboundUseItemOn},
    },
    registry::builtin::BlockKind,
    world::WorldName,
};

use super::buckets::{select, wait_for};

/// A change of dimension looks like a second spawn.
static STARTED: AtomicBool = AtomicBool::new(false);

static SEAT: AtomicI32 = AtomicI32::new(0);

pub(super) async fn handle(bot: Client, event: Event, entities: bool) -> eyre::Result<()> {
    match event {
        Event::Spawn if !STARTED.swap(true, Ordering::Relaxed) => {
            match check_nether(&bot, entities).await {
                Ok(()) => std::process::exit(0),
                Err(error) => {
                    eprintln!("[{}] nether test failed: {error}", bot.username());
                    std::process::exit(1)
                }
            }
        }
        Event::Packet(packet) if entities => {
            if let Packet::SetPassengers(p) = &*packet
                && p.passengers.contains(&bot.minecraft_id()?)
            {
                SEAT.store(p.vehicle.0, Ordering::Relaxed);
            }
            Ok(())
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] nether test failed: {event:?}", bot.username());
            std::process::exit(1)
        }
        _ => Ok(()),
    }
}

fn dimension(bot: &Client) -> eyre::Result<String> {
    Ok(bot.component::<WorldName>()?.to_string())
}

/// Portal travel waits on the far side's chunks, so this is patient.
async fn wait_long(
    bot: &Client,
    message: &str,
    mut ready: impl FnMut() -> eyre::Result<bool>,
) -> eyre::Result<()> {
    for _ in 0..600 {
        if ready()? {
            return Ok(());
        }
        bot.wait_ticks(2).await;
    }
    eyre::bail!("{message}")
}

/// The portal blocks within a few blocks of the bot.
fn portal_near(bot: &Client) -> eyre::Result<Vec<BlockPos>> {
    let world = bot.world()?;
    let feet = BlockPos::from(bot.position()?);
    let mut found = Vec::new();
    for x in -4..=4 {
        for y in -4..=4 {
            for z in -4..=4 {
                let pos = BlockPos::new(feet.x + x, feet.y + y, feet.z + z);
                let kind = world.read().get_block_state(pos).map(BlockKind::from);
                if kind == Some(BlockKind::NetherPortal) {
                    found.push(pos);
                }
            }
        }
    }
    Ok(found)
}

/// Walks south, or backs north, as far as `z`, and returns where the bot
/// came to rest: it slides about a quarter of a block after it stops.
async fn walk_to(bot: &Client, z: f64, direction: WalkDirection) -> eyre::Result<f64> {
    bot.set_direction(0.0, 0.0)?;
    bot.walk(direction);
    let forward = matches!(direction, WalkDirection::Forward);
    for _ in 0..100 {
        let at = bot.position()?.z;
        if if forward { at >= z } else { at <= z } {
            break;
        }
        bot.wait_ticks(1).await;
    }
    bot.walk(WalkDirection::None);
    bot.wait_ticks(10).await;
    Ok(bot.position()?.z)
}

/// Walks into the pane of the portal in block `gate`, letting go at `z`.
/// A busy machine can wake the bot a few ticks after it passes `z`, which
/// carries it through the pane or short of it, so it steps back in from
/// whichever side it ended up on.
async fn walk_into(bot: &Client, z: f64, direction: WalkDirection, gate: f64) -> eyre::Result<f64> {
    let mut stopped = walk_to(bot, z, direction).await?;
    for _ in 0..3 {
        if in_pane(stopped, gate) {
            break;
        }
        println!(
            "[{}] stopped at z {stopped:.3}, stepping back into the portal",
            bot.username()
        );
        stopped = if stopped < gate + 0.5 {
            walk_to(bot, gate + 0.23, WalkDirection::Forward).await?
        } else {
            walk_to(bot, gate + 0.78, WalkDirection::Backward).await?
        };
    }
    Ok(stopped)
}

/// Whether a bot at `z` touches the portal in block `gate`: a thin pane in
/// the middle of the block.
fn in_pane(z: f64, gate: f64) -> bool {
    (gate + 0.15..gate + 0.85).contains(&z)
}

async fn check_nether(bot: &Client, entities: bool) -> eyre::Result<()> {
    super::buckets::wait_for_spawn(bot).await?;
    eyre::ensure!(
        dimension(bot)? == "minecraft:overworld",
        "Not in the overworld"
    );
    let start = bot.position()?;
    let feet = BlockPos::from(start);
    // A frame along x two blocks to the south, on a floor of its own with
    // the ground cleared around it.
    let gate = feet.z + 2;
    // The frame straddles a chunk boundary at spawn. A fill fails in
    // full if even one of its chunks is still loading.
    let world = bot.world()?;
    wait_for(bot, "portal plot did not load", || {
        let world = world.read();
        Ok([feet.x - 1, feet.x + 2].into_iter().all(|x| {
            [feet.z, gate + 2]
                .into_iter()
                .all(|z| world.get_block_state(BlockPos::new(x, feet.y, z)).is_some())
        }))
    })
    .await?;
    let command = |text: String| bot.write_command_packet(&text);
    // In the middle of the block, clear of the frame's sides.
    command(format!(
        "tp @s {} {} {}",
        f64::from(feet.x) + 0.5,
        feet.y,
        f64::from(feet.z) + 0.5
    ));
    command(format!(
        "fill {} {} {} {} {} {} air",
        feet.x - 1,
        feet.y,
        feet.z,
        feet.x + 2,
        feet.y + 3,
        gate + 2
    ));
    command(format!(
        "fill {} {} {} {} {} {} obsidian",
        feet.x - 1,
        feet.y - 1,
        feet.z,
        feet.x + 2,
        feet.y - 1,
        gate + 2
    ));
    for (x0, y0, x1, y1) in [(-1, 0, -1, 2), (2, 0, 2, 2), (0, 3, 1, 3)] {
        command(format!(
            "fill {} {} {gate} {} {} {gate} obsidian",
            feet.x + x0,
            feet.y + y0,
            feet.x + x1,
            feet.y + y1
        ));
    }
    command("give @s flint_and_steel 1".into());
    select(bot, "minecraft:flint_and_steel").await?;
    let floor = BlockPos::new(feet.x, feet.y - 1, gate);
    bot.write_packet(ServerboundUseItemOn {
        hand: InteractionHand::MainHand,
        block_hit: BlockHit {
            block_pos: floor,
            direction: Direction::Up,
            location: floor.center() + Vec3::new(0.0, 0.5, 0.0),
            inside: false,
            world_border: false,
        },
        seq: 400,
    });
    wait_for(bot, "The frame did not light", || {
        Ok(portal_near(bot)?.len() == 6)
    })
    .await?;
    println!("[{}] lit a 2x3 portal with flint and steel", bot.username());

    if entities {
        return ride_through(bot, feet, gate).await;
    }
    let stopped = walk_into(
        bot,
        f64::from(gate) + 0.23,
        WalkDirection::Forward,
        f64::from(gate),
    )
    .await?;
    eyre::ensure!(
        in_pane(stopped, f64::from(gate)),
        "Stopped at z {stopped}, outside the portal"
    );
    wait_long(bot, "Standing in the portal led nowhere", || {
        Ok(dimension(bot)? == "minecraft:the_nether")
    })
    .await?;
    wait_long(bot, "No portal at the Nether end", || {
        Ok(portal_near(bot)?.len() == 6)
    })
    .await?;
    let arrived = bot.position()?;
    // One block in the Nether is eight in the overworld, and a new portal
    // stands within sixteen blocks of where that lands.
    let off = |here: f64, there: f64| (here - (there / 8.0).floor()).abs();
    eyre::ensure!(
        off(arrived.x, start.x) <= 18.0 && off(arrived.z, start.z) <= 18.0,
        "Came out at {arrived:?}, too far from {start:?} scaled down"
    );
    println!(
        "[{}] arrived in minecraft:the_nether at {:.1} {:.1} {:.1} inside a new portal",
        bot.username(),
        arrived.x,
        arrived.y,
        arrived.z
    );

    // Out of the portal for long enough to be let back in, then back.
    let portal = f64::from(BlockPos::from(arrived).z);
    let beside = BlockPos::new(
        arrived.x.floor() as i32,
        arrived.y.floor() as i32 - 1,
        portal as i32 + 1,
    );
    command(format!(
        "fill {} {} {} {} {} {} obsidian",
        beside.x,
        beside.y,
        beside.z,
        beside.x,
        beside.y,
        beside.z + 1
    ));
    command(format!(
        "fill {} {} {} {} {} {} air",
        beside.x,
        beside.y + 1,
        beside.z,
        beside.x,
        beside.y + 2,
        beside.z + 1
    ));
    bot.wait_ticks(10).await;
    walk_to(bot, portal + 1.4, WalkDirection::Forward).await?;
    bot.wait_ticks(20).await;
    eyre::ensure!(
        dimension(bot)? == "minecraft:the_nether",
        "Left the Nether without going back into the portal"
    );
    let stopped = walk_into(bot, portal + 0.78, WalkDirection::Backward, portal).await?;
    eyre::ensure!(
        in_pane(stopped, portal),
        "Stopped at z {stopped}, outside the portal"
    );
    wait_long(bot, "The portal back led nowhere", || {
        Ok(dimension(bot)? == "minecraft:overworld")
    })
    .await?;
    wait_long(bot, "No portal at the overworld end", || {
        Ok(portal_near(bot)?.len() == 6)
    })
    .await?;
    let back = bot.position()?;
    let home = BlockPos::from(back);
    eyre::ensure!(
        home.z == gate && (feet.x..=feet.x + 1).contains(&home.x) && home.y == feet.y,
        "Came back at {back:?}, not in the portal at {} {} {gate}",
        feet.x,
        feet.y
    );
    println!(
        "[{}] walked back through and returned to the first portal at {:.1} {:.1} {:.1}",
        bot.username(),
        back.x,
        back.y,
        back.z
    );
    Ok(())
}

async fn ride_through(bot: &Client, feet: BlockPos, gate: i32) -> eyre::Result<()> {
    use super::ride::interact;
    let x = f64::from(feet.x) + 0.5;
    let y = feet.y;
    let z = f64::from(gate) + 0.5;
    bot.write_command_packet("gamerule spawn_mobs false");
    bot.write_command_packet("give @s carrot_on_a_stick");
    bot.write_command_packet(&format!(r#"summon pig {x} {y} {} {{NoAI:1b,equipment:{{saddle:{{id:"minecraft:saddle",count:1}}}}}}"#,z-1.));
    let nearby = || bot.nearest_entity_by::<(), With<Pig>>(|_| true);
    wait_for(bot, "missing saddled pig", || {
        let Some(pig) = nearby()? else {
            return Ok(false);
        };
        let at = pig.position()?;
        Ok((at.x - x).abs() < 0.25 && (at.z - (z - 1.)).abs() < 0.25)
    })
    .await?;
    let mount = nearby()?.unwrap();
    select(bot, "minecraft:carrot_on_a_stick").await?;
    interact(bot, &mount)?;
    let id = mount.minecraft_id()?.0;
    wait_for(bot, "no seat before crossing", || {
        Ok(SEAT.load(Ordering::Relaxed) == id)
    })
    .await?;
    // Start outside the pane and push both entities through it.
    bot.write_command_packet(&format!(
        "summon pig {} {y} {} {{Motion:[0d,0d,0.6d]}}",
        x + 1.,
        z - 0.8
    ));
    bot.write_command_packet(&format!(
        "summon item {} {y} {} {{Motion:[0d,0d,0.6d],Item:{{id:\"minecraft:diamond\",count:1}},PickupDelay:32767s}}",
        x + 1., z - 0.8
    ));
    bot.wait_ticks(5).await;
    SEAT.store(0, Ordering::Relaxed);
    bot.write_packet(ServerboundMoveVehicle {
        pos: Vec3::new(x, f64::from(y), z),
        look_direction: Default::default(),
        on_ground: true,
    });
    wait_long(bot, "mounted pig did not cross", || {
        Ok(dimension(bot)? == "minecraft:the_nether")
    })
    .await?;
    wait_long(bot, "seat not restored", || {
        Ok(SEAT.load(Ordering::Relaxed) == id)
    })
    .await?;
    wait_long(bot, "missing pig or item at exit", || {
        let Some(pig) =
            bot.nearest_entity_by::<&MinecraftEntityId, With<Pig>>(|other: &MinecraftEntityId| {
                other.0 != id
            })?
        else {
            return Ok(false);
        };
        let Some(item) = bot.nearest_entity_by::<(), With<Item>>(|_| true)? else {
            return Ok(false);
        };
        Ok([pig.position()?, item.position()?, bot.position()?]
            .iter()
            .all(|p| {
                (p.x - (x / 8.).floor()).abs() <= 18. && (p.z - (z / 8.).floor()).abs() <= 18.
            }))
    })
    .await?;
    println!("Both pigs, rider and item arrived at the scaled Nether exit");
    Ok(())
}
