use azalea::protocol::packets::game::ClientboundGamePacket as Packet;
use std::sync::atomic::{AtomicI32, AtomicU8, Ordering::Relaxed};

static ANIMAL: AtomicI32 = AtomicI32::new(0);
static RESULT: AtomicU8 = AtomicU8::new(0);
use super::{
    buckets::{select, wait_for, wait_for_spawn},
    ride::interact,
    spider::summoned,
};
use azalea::{
    EntityRef,
    entity::metadata::{
        Cat, InSittingPose, Parrot, ShoulderParrotLeft, Tame, Wolf, WolfCollarColor,
    },
    prelude::*,
};

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = encounter(&bot).await {
                eprintln!("Companions failed: {error:#}");
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => {
            if let Packet::EntityEvent(p) = &*packet
                && p.entity_id.0 == ANIMAL.load(Relaxed)
                && matches!(p.event_id, 6 | 7)
            {
                RESULT.store(p.event_id, Relaxed);
            }
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            std::process::exit(1)
        }
        _ => {}
    }
    Ok(())
}

async fn tame(bot: &Client, animal: &EntityRef, food: &str) -> eyre::Result<()> {
    select(bot, food).await?;
    ANIMAL.store(animal.minecraft_id()?.0, Relaxed);
    // Sending a second bone before the hearts arrive can undo the sit order.
    for _ in 0..64 {
        RESULT.store(0, Relaxed);
        interact(bot, animal)?;
        wait_for(bot, "missing taming result", || {
            Ok(RESULT.load(Relaxed) != 0)
        })
        .await?;
        if RESULT.load(Relaxed) == 7 {
            // A parrot that took a while to tame can perch at once, which removes it.
            return wait_for(bot, "missing tame flag", || {
                Ok(match animal.component::<Tame>() {
                    Ok(tame) => tame.0,
                    Err(_) => bot.component::<ShoulderParrotLeft>()?.0.0.is_some(),
                })
            })
            .await;
        }
    }
    eyre::bail!("Failed to tame with {food}")
}

async fn encounter(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    for cmd in [
        "gamerule spawn_mobs false",
        "fill 3 -51 0 12 -51 12 stone",
        "tp @s 8.5 -50 3.5",
        "give @s bone 64",
        "give @s blue_dye",
        "give @s wolf_armor",
        "give @s cod 64",
        "give @s wheat_seeds 64",
    ] {
        bot.write_command_packet(cmd);
    }
    let wolf = summoned::<Wolf>(bot, "summon wolf 8.5 -50 5.5 {NoAI:1b}").await?;
    tame(bot, &wolf, "minecraft:bone").await?;
    for sitting in [false, true] {
        interact(bot, &wolf)?;
        wait_for(bot, "wolf pose", || {
            Ok(wolf.component::<InSittingPose>()?.0 == sitting)
        })
        .await?;
    }
    select(bot, "minecraft:blue_dye").await?;
    interact(bot, &wolf)?;
    wait_for(bot, "wolf collar", || {
        Ok(wolf.component::<WolfCollarColor>()?.0 == 11)
    })
    .await?;
    let slot = select(bot, "minecraft:wolf_armor").await?;
    interact(bot, &wolf)?;
    wait_for(bot, "wolf armour", || {
        Ok(bot.menu()?.slots()[slot].count() == 0)
    })
    .await?;
    let cat = summoned::<Cat>(bot, "summon cat 7.5 -50 3.5 {NoAI:1b}").await?;
    tame(bot, &cat, "minecraft:cod").await?;
    let bird = summoned::<Parrot>(bot, "summon parrot 9.5 -50 3.5 {Variant:2}").await?;
    tame(bot, &bird, "minecraft:wheat_seeds").await?;
    bot.wait_ticks(100).await;
    wait_for(bot, "parrot shoulder", || {
        Ok(bot.component::<ShoulderParrotLeft>()?.0.0 == Some(2))
    })
    .await
}
