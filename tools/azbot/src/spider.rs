use std::sync::atomic::{AtomicI32, Ordering};

use azalea::{
    EntityRef,
    core::entity_id::MinecraftEntityId,
    ecs::query::With,
    entity::{
        ActiveEffects, EntityDataValue,
        metadata::{Aggressive, CaveSpider, ExperienceOrb, Spider},
    },
    prelude::*,
    protocol::packets::game::ClientboundGamePacket,
    registry::builtin::MobEffect,
};

static CLIMBED: AtomicI32 = AtomicI32::new(0);

pub async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Spawn => {
            if let Err(error) = check(&bot).await {
                eprintln!("[{}] spider test failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => {
            // A whole climb can pass between two client ticks.
            if let ClientboundGamePacket::SetEntityData(data) = &*packet
                && data.packed_items.0.iter().any(|item| {
                    item.index == 16
                        && matches!(item.value, EntityDataValue::Byte(bits) if bits & 1 != 0)
                })
            {
                CLIMBED.store(data.id.0, Ordering::Relaxed);
            }
        }
        Event::Chat(message) => println!("[{}] chat: {}", bot.username(), message.message()),
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] spider test failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn check(bot: &Client) -> eyre::Result<()> {
    bot.write_command_packet("gamerule spawn_mobs false");
    bot.write_command_packet("difficulty normal");
    bot.write_command_packet("weather clear");
    // Newly joined players have brief damage protection.
    bot.wait_ticks(65).await;
    daylight(bot).await?;
    climbing(bot).await?;
    cave_spider(bot).await
}

/// The newest entity id `summoned` has handed out. The server numbers
/// entities in order, so a dead mob Azalea still holds is never taken for a
/// new one.
static NEWEST: AtomicI32 = AtomicI32::new(0);

/// Runs a summon command and waits for the new entity with marker `T`.
pub async fn summoned<T: Component>(bot: &Client, command: &str) -> eyre::Result<EntityRef> {
    bot.write_command_packet(command);
    let newest = NEWEST.load(Ordering::Relaxed);
    for _ in 0..60 {
        if let Some(entity) =
            bot.nearest_entity_by::<&MinecraftEntityId, With<T>>(|id: &MinecraftEntityId| {
                id.0 > newest
            })?
        {
            NEWEST.store(entity.minecraft_id()?.0, Ordering::Relaxed);
            return Ok(entity);
        }
        bot.wait_ticks(1).await;
    }
    eyre::bail!("`{command}` never showed up")
}

/// Target selection is random. Wait for the attack goal before timing the
/// attack itself. Keep melee mobs out of reach until they raise their arms.
pub(super) async fn summon_attacker<T: Component>(
    bot: &Client,
    command: &str,
) -> eyre::Result<EntityRef> {
    let mob = summoned::<T>(bot, command).await?;
    super::buckets::wait_for_ticks(bot, 200, &format!("no target after `{command}`"), || {
        Ok(mob.component::<Aggressive>()?.0)
    })
    .await?;
    Ok(mob)
}

/// Waits up to `ticks` for the player's health to drop.
async fn bitten(bot: &Client, ticks: u32) -> eyre::Result<bool> {
    let health = bot.health()?;
    for _ in 0..ticks {
        bot.wait_ticks(1).await;
        if bot.health()? < health {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Swings the sword until the mob dies, then stands where it fell.
async fn kill(bot: &Client, mob: &EntityRef) -> eyre::Result<()> {
    let id = mob.minecraft_id()?;
    let mut resting = mob.position()?;
    for _ in 0..10 {
        let Some(mob) = bot.entity_by_minecraft_id(id)? else {
            break;
        };
        if let Ok(position) = mob.position() {
            resting = position;
        }
        if mob.health().is_ok_and(|health| health <= 0.0) {
            break;
        }
        mob.look_at()?;
        mob.attack();
        bot.wait_ticks(15).await;
    }
    eyre::ensure!(
        bot.entity_by_minecraft_id(id)?
            .is_none_or(|mob| mob.health().is_ok_and(|health| health <= 0.0)),
        "the spider survived the sword"
    );
    bot.write_command_packet(&format!(
        "tp @s {:.5} {:.5} {:.5}",
        resting.x, resting.y, resting.z
    ));
    Ok(())
}

/// At noon a spider leaves the player be, until the player hits it.
async fn daylight(bot: &Client) -> eyre::Result<()> {
    bot.write_command_packet("time set noon");
    let spider = summoned::<Spider>(bot, "summon spider ~ ~ ~4").await?;
    eyre::ensure!(
        !bitten(bot, 100).await?,
        "a spider in daylight attacked unprovoked"
    );
    // It may have strolled out of reach while it was calm, so close in and
    // hit again until it bites back. Keep an empty hand so it survives every try.
    let mut bit = false;
    for _ in 0..4 {
        if spider.distance_to_client()? > 2.5 {
            let at = spider.position()?;
            bot.write_command_packet(&format!("tp @s {:.5} {:.5} {:.5}", at.x, at.y, at.z + 2.0));
            bot.wait_ticks(5).await;
        }
        spider.look_at()?;
        spider.attack();
        if bitten(bot, 100).await? {
            bit = true;
            break;
        }
    }
    eyre::ensure!(bit, "a spider hit in daylight never bit back");
    println!(
        "[{}] daylight spider stayed calm until hit, then bit back",
        bot.username()
    );
    bot.write_command_packet("give @s iron_sword 1");
    crate::buckets::select(bot, "minecraft:iron_sword").await?;
    kill(bot, &spider).await?;
    // Pick up its drops now, so they don't count for the next spider.
    bot.wait_ticks(40).await;
    Ok(())
}

/// At midnight a spider climbs a three high pillar to bite the player on
/// top, and dies for its string or experience.
async fn climbing(bot: &Client) -> eyre::Result<()> {
    bot.write_command_packet("time set midnight");
    bot.write_command_packet("effect give @s instant_health 1 3");
    bot.wait_ticks(5).await;
    let feet = bot.position()?;
    let [x, floor, z] = [feet.x.floor(), feet.y.floor(), feet.z.floor()];
    bot.write_command_packet(&format!(
        "fill {x} {floor} {z} {x} {} {z} stone",
        floor + 2.0
    ));
    bot.write_command_packet(&format!("tp @s {} {} {}", x + 0.5, floor + 3.0, z + 0.5));
    bot.wait_ticks(5).await;
    let xp = bot.experience()?.total;
    let strings = string_count(bot);
    let spider = summoned::<Spider>(
        bot,
        &format!("summon spider {} {floor} {}", x + 0.5, z + 6.5),
    )
    .await?;
    let id = spider.minecraft_id()?.0;
    let mut highest = floor;
    // At the bite the spider's 0.9-block body overlaps the player's feet.
    // Damage and movement arrive independently, so remember both observations.
    let health = bot.health()?;
    let mut bit = false;
    let reach = floor + 3.0 - 0.9;
    for _ in 0..400 {
        let climbed = CLIMBED.load(Ordering::Relaxed) == id;
        highest = highest.max(spider.position()?.y);
        bit |= bot.health()? < health;
        if bit && climbed && highest >= reach {
            break;
        }
        bot.wait_ticks(1).await;
    }
    eyre::ensure!(
        CLIMBED.load(Ordering::Relaxed) == id,
        "the spider never climbed"
    );
    eyre::ensure!(
        highest >= reach,
        "the spider only got {:.2} up the wall",
        highest - floor
    );
    eyre::ensure!(bit, "the spider never bit the player in its pen");
    println!(
        "[{}] spider climbed {:.2} blocks up the pillar and bit",
        bot.username(),
        highest - floor
    );
    kill(bot, &spider).await?;
    // Orbs that land against the pillar or a few blocks off drift over only
    // slowly, so now and then go and stand on the nearest.
    for tick in 1..=200 {
        let gained = bot.experience()?.total - xp;
        let string = string_count(bot) - strings;
        if gained >= 5 || string > 0 {
            // Chasing an orb can leave the next summon inside the pillar.
            bot.write_command_packet(&format!("fill {x} {floor} {z} {x} {} {z} air", floor + 2.0));
            println!(
                "[{}] killed the spider: {gained} XP and {string} string",
                bot.username()
            );
            return Ok(());
        }
        if tick % 40 == 0
            && let Some(orb) = bot.nearest_entity_by::<(), With<ExperienceOrb>>(|_: ()| true)?
            && let Ok(at) = orb.position()
        {
            bot.write_command_packet(&format!("tp @s {:.5} {:.5} {:.5}", at.x, at.y, at.z));
        }
        bot.wait_ticks(1).await;
    }
    eyre::bail!("killed the spider but collected neither string nor experience")
}

/// On Normal a cave spider's bite poisons the player.
async fn cave_spider(bot: &Client) -> eyre::Result<()> {
    bot.write_command_packet("effect clear @s");
    bot.write_command_packet("effect give @s instant_health 1 3");
    let spider = summoned::<CaveSpider>(bot, "summon cave_spider ~ ~ ~2").await?;
    for _ in 0..200 {
        if bot
            .component::<ActiveEffects>()?
            .get(MobEffect::Poison)
            .is_some()
        {
            println!(
                "[{}] a cave spider's bite poisoned the player",
                bot.username()
            );
            return kill(bot, &spider).await;
        }
        bot.wait_ticks(1).await;
    }
    eyre::bail!("a cave spider never poisoned the player")
}

fn string_count(bot: &Client) -> i32 {
    bot.menu().map_or(0, |menu| {
        menu.slots()
            .into_iter()
            .filter(|stack| stack.kind().to_string() == "minecraft:string")
            .map(|stack| stack.count())
            .sum()
    })
}
