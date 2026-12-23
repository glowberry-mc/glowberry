//! Builds a sulphur spring, breathes its gas, then waits for it to erupt and
//! rides the water up. A client lifts itself, so this one does too.
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering::Relaxed};

use azalea::{
    BlockPos, Vec3,
    core::direction::Direction,
    ecs::query::With,
    entity::{Physics, metadata::Item},
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket as Packet,
        s_interact::InteractionHand,
        s_use_item_on::{BlockHit, ServerboundUseItemOn},
    },
    registry::builtin::MobEffect,
};
use eyre::Result;

use super::buckets::{ground_under, select, use_at, wait_for, wait_for_spawn};

const SPRING: BlockPos = BlockPos {
    x: 12,
    y: -62,
    z: 0,
};
/// The top of an eruption through one block of water.
const TOP: f64 = -55.0;

static QUEASY: AtomicBool = AtomicBool::new(false);
static BURSTS: AtomicI32 = AtomicI32::new(0);
static CORRECTED: AtomicBool = AtomicBool::new(false);

pub(super) async fn handle(bot: Client, event: Event) -> Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = check(&bot).await {
                eprintln!(
                    "Sulphur spring test failed: {error:#}, feet {:?}",
                    bot.position()
                );
                std::process::exit(1);
            }
            std::process::exit(0)
        }
        Event::Packet(packet) => match &*packet {
            Packet::UpdateMobEffect(e) if e.mob_effect == MobEffect::Nausea => {
                QUEASY.store(true, Relaxed);
            }
            Packet::BlockEvent(e) if e.pos == SPRING => {
                BURSTS.fetch_add(1, Relaxed);
            }
            Packet::PlayerPosition(_) => CORRECTED.store(true, Relaxed),
            _ => {}
        },
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("Sulphur spring test failed: {event:?}");
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn state(bot: &Client, wanted: &str) -> Result<()> {
    let world = bot.world()?;
    wait_for(bot, &format!("the spring was never {wanted}"), || {
        Ok(world.read().get_block_state(SPRING).is_some_and(|state| {
            state.to_trait().get_property("potent_sulfur_state") == Some(wanted)
        }))
    })
    .await
}

/// Goes up with the water for as long as it is asked to, as a player's own
/// client works it out. Returns the highest it got and the highest it saw a
/// dropped item.
async fn ride(bot: &Client, ticks: usize) -> Result<(f64, f64)> {
    let (mut highest, mut item) = (f64::MIN, f64::MIN);
    for _ in 0..ticks {
        let feet = bot.position()?;
        highest = highest.max(feet.y);
        if let Some(stick) = bot.nearest_entity_by::<(), With<Item>>(|()| true)? {
            item = item.max(stick.position()?.y);
        }
        if feet.y < TOP {
            bot.query_self::<&mut Physics, _>(|mut body| {
                if body.velocity.y <= 0.4 {
                    body.velocity.y += 0.2;
                }
            })?;
        }
        bot.wait_ticks(1).await;
    }
    Ok((highest, item))
}

async fn check(bot: &Client) -> Result<()> {
    wait_for_spawn(bot).await?;
    for command in [
        "gamerule spawn_mobs false",
        "gamemode survival",
        "tp @s 11.5 -60 0.5",
        "setblock 12 -61 0 air",
        "setblock 12 -62 0 air",
        "give @s potent_sulfur",
        "give @s water_bucket",
    ] {
        bot.write_command_packet(command);
    }
    select(bot, "minecraft:potent_sulfur").await?;
    let floor = SPRING.down(1);
    bot.write_packet(ServerboundUseItemOn {
        hand: InteractionHand::MainHand,
        block_hit: BlockHit {
            block_pos: floor,
            direction: Direction::Up,
            location: floor.center() + Vec3::new(0., 0.5, 0.),
            inside: false,
            world_border: false,
        },
        seq: 1,
    });
    state(bot, "dry").await?;
    select(bot, "minecraft:water_bucket").await?;
    use_at(bot, ground_under(SPRING.up(1)), 2)?;
    state(bot, "wet").await?;
    println!("Water woke the spring");

    bot.write_command_packet("tp @s 12.5 -61 0.5");
    wait_for(bot, "the gas did nothing", || Ok(QUEASY.load(Relaxed))).await?;
    println!("Its gas turned the stomach");

    bot.write_command_packet("setblock 12 -63 0 magma_block");
    state(bot, "dormant").await?;
    bot.write_command_packet(
        "summon item 12.5 -59.5 0.5 {PickupDelay:32767s,Item:{id:'minecraft:stick'}}",
    );
    // Up to half a minute's wait for no more to see.
    bot.write_command_packet("data merge block 12 -62 0 {countdown:2}");
    state(bot, "erupting").await?;
    CORRECTED.store(false, Relaxed);
    let (highest, item) = ride(bot, 25).await?;
    eyre::ensure!(highest > -58., "it only got to {highest}");
    eyre::ensure!(!CORRECTED.load(Relaxed), "the server pulled it back");
    eyre::ensure!(item > -58., "the stick only got to {item}");
    eyre::ensure!(BURSTS.load(Relaxed) == 1, "no burst of water");
    println!("Rode an eruption up to {highest:.1}");
    state(bot, "dormant").await?;
    println!("And it died down");
    Ok(())
}
