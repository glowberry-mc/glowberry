//! A pair eats and fails to breed without a spare bed, then breeds after another
//! feeding when there is a spare bed.

use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
};

use azalea::{
    core::{entity_id::MinecraftEntityId, position::BlockPos},
    ecs::query::With,
    entity::{
        Position,
        metadata::{AbstractAgeableBaby, SleepingPos, Villager},
    },
    prelude::*,
    protocol::packets::game::ClientboundGamePacket,
};

#[derive(Default)]
pub(super) struct Trace {
    pickups: HashSet<i32>,
    angry: HashSet<i32>,
    hearts: HashSet<i32>,
    retried: HashSet<i32>,
}

pub(super) type Wire = Arc<Mutex<Trace>>;

pub(super) async fn handle(bot: Client, event: Event, wire: Wire) -> eyre::Result<()> {
    match event {
        Event::Spawn => {
            if let Err(error) = check(&bot, &wire).await {
                eprintln!(
                    "[{}] villager breeding test failed: {error:#}",
                    bot.username()
                );
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => match &*packet {
            ClientboundGamePacket::TakeItemEntity(packet) => {
                wire.lock()
                    .expect("trace")
                    .pickups
                    .insert(packet.player_id.0);
            }
            ClientboundGamePacket::EntityEvent(packet) => {
                let mut trace = wire.lock().expect("trace");
                let id = packet.entity_id.0;
                match packet.event_id {
                    12 => {
                        trace.hearts.insert(id);
                    }
                    13 => {
                        if !trace.angry.insert(id) {
                            trace.retried.insert(id);
                        }
                    }
                    // The next courtship can start in the same server tick as the rejection.
                    18 if !trace.angry.is_empty() => {
                        trace.retried.insert(id);
                    }
                    _ => {}
                }
            }
            _ => {}
        },
        Event::Chat(message) => println!("[{}] chat: {}", bot.username(), message.message()),
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!(
                "[{}] villager breeding test ended early: {event:?}",
                bot.username()
            );
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

fn villagers(bot: &Client, baby: bool) -> Vec<(i32, azalea::Vec3)> {
    let mut ecs = bot.ecs.write();
    let mut query = ecs
        .query_filtered::<(&MinecraftEntityId, &Position, &AbstractAgeableBaby), With<Villager>>();
    query
        .iter(&ecs)
        .filter(|(_, _, age)| age.0 == baby)
        .map(|(id, pos, _)| (id.0, **pos))
        .collect()
}

fn feed(bot: &Client, parents: &[(i32, azalea::Vec3)]) {
    for ((_, pos), (food, count)) in parents.iter().zip([("bread", 3), ("carrot", 12)]) {
        drop_food(bot, *pos, food, count);
    }
}

fn drop_food(bot: &Client, pos: azalea::Vec3, food: &str, count: i32) {
    let [x, y, z] = [pos.x, pos.y, pos.z];
    bot.write_command_packet(&format!(
        r#"summon item {x} {y} {z} {{PickupDelay:10s,Item:{{id:"minecraft:{food}",count:{count}}}}}"#
    ));
}

async fn wait_for(
    bot: &Client,
    ticks: usize,
    error: &str,
    condition: impl Fn() -> bool,
) -> eyre::Result<()> {
    for _ in 0..ticks {
        if condition() {
            return Ok(());
        }
        bot.wait_ticks(1).await;
    }
    eyre::bail!("{error}");
}

fn place_bed(bot: &Client, x: i32) {
    bot.write_command_packet(&format!(
        "setblock {x} -60 45 red_bed[facing=south,part=foot]"
    ));
    bot.write_command_packet(&format!(
        "setblock {x} -60 46 red_bed[facing=south,part=head]"
    ));
}

fn sleeping(bot: &Client, baby: bool) -> usize {
    let mut ecs = bot.ecs.write();
    let mut query = ecs.query_filtered::<(&AbstractAgeableBaby, &SleepingPos), With<Villager>>();
    query
        .iter(&ecs)
        .filter(|(age, bed)| age.0 == baby && bed.0.is_some())
        .count()
}

async fn check(bot: &Client, wire: &Wire) -> eyre::Result<()> {
    for command in [
        "gamerule spawn_mobs false",
        "gamerule advance_time false",
        "time set 13000",
        "gamemode creative",
        "tp @s 43.5 -60 38.5",
    ] {
        bot.write_command_packet(command);
    }
    wait_for(bot, 200, "arena chunk did not load", || {
        bot.world().is_ok_and(|world| {
            world
                .read()
                .get_block_state(BlockPos::new(43, -61, 43))
                .is_some()
        })
    })
    .await?;
    bot.write_command_packet("fill 40 -61 40 47 -56 47 stone hollow");
    place_bed(bot, 41);
    place_bed(bot, 46);
    for command in [
        "summon villager 42.5 -60 43.5 {CanPickUpLoot:1b}",
        "summon villager 45.5 -60 43.5 {CanPickUpLoot:1b}",
    ] {
        bot.write_command_packet(command);
    }
    wait_for(bot, 80, "two adult villagers were not tracked", || {
        villagers(bot, false).len() == 2
    })
    .await?;
    wait_for(bot, 600, "both adults did not claim their beds", || {
        sleeping(bot, false) == 2
    })
    .await?;
    bot.write_command_packet("time set 1000");
    wait_for(bot, 100, "the adults did not wake", || {
        sleeping(bot, false) == 0
    })
    .await?;
    let parents = villagers(bot, false);
    feed(bot, &parents);
    wait_for(bot, 200, "both adults did not pick up their food", || {
        let trace = wire.lock().expect("trace");
        parents.iter().all(|(id, _)| trace.pickups.contains(id))
    })
    .await?;
    println!("[{}] both adults picked up their food", bot.username());
    wait_for(
        bot,
        800,
        "both villagers did not reject the lack of a spare bed",
        || {
            let trace = wire.lock().expect("trace");
            parents.iter().all(|(id, _)| trace.angry.contains(id))
        },
    )
    .await?;
    eyre::ensure!(
        villagers(bot, true).is_empty(),
        "villagers bred without a spare bed"
    );
    println!(
        "[{}] both adults showed angry particles and no baby appeared",
        bot.username()
    );

    for _ in 0..450 {
        bot.wait_ticks(1).await;
        let trace = wire.lock().expect("trace");
        eyre::ensure!(
            parents.iter().all(|(id, _)| !trace.retried.contains(id)),
            "villagers courted again without fresh food after the failed attempt"
        );
    }
    eyre::ensure!(
        villagers(bot, true).is_empty(),
        "villagers bred without fresh food after the failed attempt"
    );
    println!(
        "[{}] neither adult courted again without fresh food",
        bot.username()
    );

    place_bed(bot, 43);
    wire.lock().expect("trace").pickups.clear();
    // Both adults can see the centre from anywhere in the pen. A stack left
    // at a moving adult's last position can end up outside both search radii.
    drop_food(bot, azalea::Vec3::new(44., -60., 44.), "bread", 64);
    wait_for(bot, 600, "the adults did not share the bread", || {
        let trace = wire.lock().expect("trace");
        parents.iter().all(|(id, _)| trace.pickups.contains(id))
    })
    .await?;
    println!("[{}] the adults shared one stack of bread", bot.username());
    wait_for(
        bot,
        1000,
        "no baby with the spare bed and a fresh meal",
        || !villagers(bot, true).is_empty(),
    )
    .await?;
    let id = villagers(bot, true)[0].0;
    wait_for(bot, 40, "the baby did not receive the heart event", || {
        wire.lock().expect("trace").hearts.contains(&id)
    })
    .await?;
    println!(
        "[{}] a baby villager appeared with heart particles",
        bot.username()
    );

    bot.write_command_packet("time set 13000");
    wait_for(bot, 600, "the baby never slept in its bed", || {
        sleeping(bot, true) == 1
    })
    .await?;
    println!("[{}] the baby slept in its bed", bot.username());
    Ok(())
}
