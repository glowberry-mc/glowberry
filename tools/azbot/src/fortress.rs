use std::sync::{Arc, Mutex};

use azalea::{
    BlockPos, Vec3,
    core::entity_id::MinecraftEntityId,
    ecs::query::With,
    entity::{
        ActiveEffects,
        metadata::{
            AbstractCubeMobSize, Blaze, MagmaCube, OnFire, Skeleton, SmallFireball, WitherSkeleton,
        },
    },
    prelude::*,
    protocol::packets::game::ClientboundGamePacket,
    registry::builtin::{BlockKind, MobEffect},
    world::WorldName,
};

#[derive(Default)]
pub(super) struct HitSources {
    fireball: Option<MinecraftEntityId>,
    melee: Option<MinecraftEntityId>,
    first_blow: Option<f32>,
}

pub(super) type Hits = Arc<Mutex<HitSources>>;

pub(super) async fn handle(bot: Client, event: Event, hits: Hits) -> eyre::Result<()> {
    match event {
        Event::Spawn => {
            if let Err(error) = check(&bot, &hits).await {
                eprintln!("[{}] fortress test failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => {
            // Several health packets can land between client ticks. Keep
            // the first large drop from full health for the skeleton fight.
            if let ClientboundGamePacket::SetHealth(hp) = &*packet
                && hp.health < 18.0
            {
                hits.lock()
                    .unwrap()
                    .first_blow
                    .get_or_insert(20.0 - hp.health);
            }
            if let ClientboundGamePacket::DamageEvent(hit) = &*packet
                && hit.entity_id == bot.minecraft_id()?
                && let Some(direct) = hit.source_direct_id.0
                && let Some(cause) = hit.source_cause_id.0
            {
                let world = bot.world()?;
                let is_damage = |name: &'static str| {
                    world
                        .read()
                        .registries
                        .identifier_to_protocol_id("minecraft:damage_type", name.into())
                        == Some(hit.source_type_id)
                };
                if is_damage("minecraft:fireball") {
                    hits.lock().unwrap().fireball = Some(cause);
                } else if direct == cause && is_damage("minecraft:mob_attack") {
                    hits.lock().unwrap().melee = Some(cause);
                }
            }
        }
        Event::Chat(message) => println!("[{}] chat: {}", bot.username(), message.message()),
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] fortress test failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn check(bot: &Client, hits: &Hits) -> eyre::Result<()> {
    bot.write_command_packet("gamerule spawn_mobs false");
    // Clear slimes that spawned before the game rule took effect.
    bot.write_command_packet("difficulty peaceful");
    bot.write_command_packet("give @s diamond_sword 1");
    // Newly joined players have brief damage protection.
    bot.wait_ticks(65).await;
    bot.write_command_packet("difficulty normal");
    let start = bot.position()?;
    // A missed fireball can light the ground under the drops. Contact
    // starts a fresh 160-tick burn, longer than a direct hit's 100 ticks.
    bot.write_command_packet("gamerule mob_griefing false");
    blaze(bot, hits).await?;
    bot.write_command_packet("gamerule mob_griefing true");
    leave_blaze_arena(bot, start + Vec3::new(32.0, 0.0, 0.0)).await?;
    wither_skeleton(bot, hits).await?;
    magma_cube(bot, hits).await?;
    spawner(bot).await?;
    nether_spawning(bot).await
}

/// A blaze charges, shoots small fireballs that hurt, and drops a rod or XP.
async fn blaze(bot: &Client, hits: &Hits) -> eyre::Result<()> {
    let health = bot.health()?;
    let xp = bot.experience()?.total;
    // At ten blocks the spread can send every shot past a stationary player.
    // Start close enough to catch a shot, outside the blaze's melee range.
    bot.write_command_packet("summon blaze ~ ~ ~3");
    let mut blaze = None;
    for _ in 0..60 {
        blaze = bot.nearest_entity_by::<(), With<Blaze>>(|_| true)?;
        if blaze.is_some() {
            break;
        }
        bot.wait_ticks(1).await;
    }
    let blaze = blaze.ok_or_else(|| eyre::eyre!("summoned blaze was never tracked"))?;
    let id = blaze.minecraft_id()?;
    let (mut charged, mut fireball, mut hurt) = (false, false, false);
    for _ in 0..500 {
        charged |= blaze.component::<azalea::entity::metadata::Charged>()?.0;
        fireball |= bot
            .nearest_entity_by::<(), With<SmallFireball>>(|_| true)?
            .is_some();
        hurt |= hits.lock().unwrap().fireball == Some(id) && bot.health()? < health;
        if charged && fireball && hurt {
            break;
        }
        bot.wait_ticks(1).await;
    }
    eyre::ensure!(charged, "blaze never charged");
    eyre::ensure!(fireball, "blaze never fired a small fireball");
    eyre::ensure!(hurt, "the blaze never landed a direct fireball hit");
    println!(
        "[{}] blaze charged, shot and hurt the player, health {health} -> {}",
        bot.username(),
        bot.health()?
    );

    // Close in and kill it with the sword.
    bot.write_command_packet("effect give @s instant_health 1 3");
    let mut resting = blaze.position()?;
    for _ in 0..40 {
        let Some(blaze) = bot.entity_by_minecraft_id(id)? else {
            break;
        };
        if blaze.health().is_ok_and(|health| health <= 0.0) {
            break;
        }
        resting = blaze.position()?;
        bot.write_command_packet(&format!(
            "tp @s {:.2} {:.2} {:.2}",
            resting.x + 1.2,
            resting.y,
            resting.z
        ));
        bot.wait_ticks(2).await;
        blaze.look_at()?;
        blaze.attack();
        bot.wait_ticks(10).await;
    }
    eyre::ensure!(
        bot.entity_by_minecraft_id(id)?
            .is_none_or(|blaze| blaze.health().is_ok_and(|health| health <= 0.0)),
        "blaze survived the sword"
    );
    bot.write_command_packet(&format!(
        "tp @s {:.5} {:.5} {:.5}",
        resting.x, resting.y, resting.z
    ));
    for _ in 0..60 {
        let rods = bot
            .menu()?
            .slots()
            .iter()
            .filter(|stack| stack.kind().to_string() == "minecraft:blaze_rod")
            .count();
        let gained = bot.experience()?.total - xp;
        if gained >= 10 || rods > 0 {
            println!(
                "[{}] killed the blaze: {gained} XP and {rods} rods",
                bot.username()
            );
            return Ok(());
        }
        bot.wait_ticks(1).await;
    }
    eyre::bail!("killed the blaze but collected neither a rod nor experience")
}

/// Start the next fight on level ground, clear of stray shots and burning.
async fn leave_blaze_arena(bot: &Client, ground: Vec3) -> eyre::Result<()> {
    bot.write_command_packet(&format!(
        "tp @s {:.5} {:.5} {:.5}",
        ground.x, ground.y, ground.z
    ));
    for _ in 0..120 {
        if bot.position()?.distance_to(ground) < 0.01 && !bot.component::<OnFire>()?.0 {
            // A fall or burn just before the teleport can leave a damage cooldown.
            bot.wait_ticks(20).await;
            return Ok(());
        }
        bot.wait_ticks(1).await;
    }
    eyre::bail!("the player never reached the next fight without burning")
}

/// A wither skeleton hits for 8 on Normal (4 and its stone sword's 4), and
/// every hit that lands adds the wither effect. Then it dies to the sword.
async fn wither_skeleton(bot: &Client, hits: &Hits) -> eyre::Result<()> {
    bot.write_command_packet("effect give @s instant_health 1 3");
    super::buckets::wait_for(bot, "did not recover from the blaze", || {
        Ok(bot.health()? == 20.0)
    })
    .await?;
    hits.lock().unwrap().first_blow = None;
    bot.write_command_packet("summon wither_skeleton ~ ~ ~5");
    let mut skeleton = None;
    for _ in 0..60 {
        skeleton = bot.nearest_entity_by::<(), With<WitherSkeleton>>(|_| true)?;
        if skeleton.is_some() {
            break;
        }
        bot.wait_ticks(1).await;
    }
    let skeleton =
        skeleton.ok_or_else(|| eyre::eyre!("summoned wither skeleton was never tracked"))?;
    let id = skeleton.minecraft_id()?;
    let mut blow = None;
    let mut withered = false;
    for _ in 0..200 {
        if blow.is_none() {
            let seen = hits.lock().unwrap();
            if seen.melee == Some(id) {
                blow = seen.first_blow;
            }
            drop(seen);
            if blow.is_some() {
                // The first hit must be unmodified. Protect against follow-up hits.
                bot.write_command_packet("effect give @s resistance 10 4 true");
            }
        }
        withered = bot
            .component::<ActiveEffects>()?
            .get(MobEffect::Wither)
            .is_some();
        if blow.is_some() && withered {
            break;
        }
        bot.wait_ticks(1).await;
    }
    // A point of regeneration can land on the same tick.
    eyre::ensure!(
        blow.is_some_and(|blow| (7.0..=9.0).contains(&blow)),
        "wither skeleton's first blow was {blow:?}, not 8"
    );
    eyre::ensure!(withered, "a wither skeleton's hit gave no wither effect");
    println!(
        "[{}] wither skeleton hit for 8 and withered the player",
        bot.username()
    );

    bot.write_command_packet("effect clear @s wither");
    bot.write_command_packet("effect give @s instant_health 1 3");
    let xp = bot.experience()?.total;
    let mut resting = skeleton.position()?;
    for _ in 0..60 {
        let Some(skeleton) = bot.entity_by_minecraft_id(id)? else {
            break;
        };
        if skeleton.health().is_ok_and(|health| health <= 0.0) {
            break;
        }
        resting = skeleton.position()?;
        bot.write_command_packet(&format!(
            "tp @s {:.2} {:.2} {:.2}",
            resting.x + 1.0,
            resting.y,
            resting.z
        ));
        bot.wait_ticks(2).await;
        skeleton.look_at()?;
        skeleton.attack();
        bot.wait_ticks(10).await;
    }
    eyre::ensure!(
        bot.entity_by_minecraft_id(id)?
            .is_none_or(|skeleton| skeleton.health().is_ok_and(|health| health <= 0.0)),
        "wither skeleton survived the sword"
    );
    bot.write_command_packet(&format!(
        "tp @s {:.5} {:.5} {:.5}",
        resting.x, resting.y, resting.z
    ));
    for _ in 0..60 {
        if bot.experience()?.total - xp >= 5 {
            println!("[{}] killed the wither skeleton for its XP", bot.username());
            return Ok(());
        }
        bot.wait_ticks(1).await;
    }
    eyre::bail!("killed the wither skeleton but collected no experience")
}

/// A size 2 magma cube hops about, bites when it touches the player, and
/// bursts into 2 to 4 size 1 cubes when it dies.
async fn magma_cube(bot: &Client, hits: &Hits) -> eyre::Result<()> {
    bot.write_command_packet("effect clear @s");
    bot.write_command_packet("effect give @s instant_health 1 3");
    // The first hop can take the cube away before it targets us. From five
    // blocks away even vanilla can take over 400 ticks to bite. Start closer
    // but still outside the size 2 cube's reach.
    bot.write_command_packet("summon magma_cube ~ ~ ~2.5 {Size:1}");
    let mut cube = None;
    for _ in 0..60 {
        cube = bot.nearest_entity_by::<(), With<MagmaCube>>(|_| true)?;
        if cube.is_some() {
            break;
        }
        bot.wait_ticks(1).await;
    }
    let cube = cube.ok_or_else(|| eyre::eyre!("summoned magma cube was never tracked"))?;
    eyre::ensure!(
        cube.component::<AbstractCubeMobSize>()?.0 == 2,
        "magma cube with Size:1 isn't size 2"
    );
    let id = cube.minecraft_id()?;
    let health = bot.health()?;
    let (mut low, mut high) = (f64::MAX, f64::MIN);
    // Instant health can arrive after the first reading. Watch for a drop
    // between ticks and the cube's damage packet, in either order.
    let mut hurt = false;
    let mut last = health;
    for _ in 0..400 {
        let y = cube.position()?.y;
        (low, high) = (low.min(y), high.max(y));
        let now = bot.health()?;
        hurt |= now < last;
        if hurt && hits.lock().unwrap().melee == Some(id) {
            break;
        }
        last = now;
        bot.wait_ticks(1).await;
    }
    eyre::ensure!(high - low > 0.5, "magma cube never jumped ({low}..{high})");
    eyre::ensure!(
        hits.lock().unwrap().melee == Some(id),
        "magma cube never bit the player"
    );
    eyre::ensure!(hurt, "the magma cube's bite did not lower health");
    println!(
        "[{}] magma cube hopped by {:.2} blocks and bit the player, health {health} -> {}",
        bot.username(),
        high - low,
        bot.health()?
    );

    bot.write_command_packet("effect give @s instant_health 1 3");
    for _ in 0..40 {
        let Some(cube) = bot.entity_by_minecraft_id(id)? else {
            break;
        };
        if cube.health().is_ok_and(|health| health <= 0.0) {
            break;
        }
        let at = cube.position()?;
        bot.write_command_packet(&format!("tp @s {:.2} {:.2} {:.2}", at.x + 1.2, at.y, at.z));
        bot.wait_ticks(2).await;
        cube.look_at()?;
        cube.attack();
        bot.wait_ticks(12).await;
    }
    let mut pieces = 0;
    for _ in 0..80 {
        pieces = 0;
        for piece in bot.nearest_entities_by::<(), With<MagmaCube>>(|_| true)? {
            if piece.component::<AbstractCubeMobSize>()?.0 == 1
                && piece.health().is_ok_and(|health| health > 0.0)
            {
                pieces += 1;
            }
        }
        // The children can arrive in separate client updates.
        if pieces >= 2 {
            break;
        }
        bot.wait_ticks(1).await;
    }
    eyre::ensure!(
        (2..=4).contains(&pieces),
        "dead magma cube left {pieces} pieces"
    );
    println!(
        "[{}] the dead cube split into {pieces} smaller ones",
        bot.username()
    );
    Ok(())
}

/// A monster spawner with a blaze to spawn places one within a couple of
/// seconds of the player being near.
async fn spawner(bot: &Client) -> eyre::Result<()> {
    // By day it is too bright out here for a blaze.
    bot.write_command_packet("time set midnight");
    bot.write_command_packet("kill @e[type=magma_cube]");
    bot.write_command_packet("effect clear @s");
    bot.write_command_packet("effect give @s instant_health 1 3");
    bot.write_command_packet(
        "setblock ~ ~3 ~8 spawner{SpawnData:{entity:{id:\"minecraft:blaze\"}},MinSpawnDelay:20s,MaxSpawnDelay:20s,Delay:1s,SpawnCount:1s}",
    );
    let mut blaze = None;
    for _ in 0..200 {
        blaze = bot.nearest_entity_by::<(), With<Blaze>>(|_| true)?;
        if blaze.is_some() {
            break;
        }
        bot.wait_ticks(1).await;
    }
    bot.write_command_packet("setblock ~ ~3 ~8 air");
    bot.write_command_packet("kill @e[type=blaze]");
    eyre::ensure!(blaze.is_some(), "the blaze spawner never spawned a blaze");
    println!("[{}] the blaze spawner spawned a blaze", bot.username());
    Ok(())
}

/// Whether any fortress mob stands near the bot.
fn natural_monster(bot: &Client) -> eyre::Result<Option<&'static str>> {
    Ok(
        if bot
            .nearest_entity_by::<(), With<Blaze>>(|_| true)?
            .is_some()
        {
            Some("blaze")
        } else if bot
            .nearest_entity_by::<(), With<WitherSkeleton>>(|_| true)?
            .is_some()
        {
            Some("wither skeleton")
        } else if bot
            .nearest_entity_by::<(), With<MagmaCube>>(|_| true)?
            .is_some()
        {
            Some("magma cube")
        } else if bot
            .nearest_entity_by::<(), With<Skeleton>>(|_| true)?
            .is_some()
        {
            Some("skeleton")
        } else {
            None
        },
    )
}

/// Nether bricks within a few chunks of the bot, which a fortress leaves.
fn fortress_blocks(bot: &Client) -> eyre::Result<u32> {
    let world = bot.world()?;
    let feet = BlockPos::from(bot.position()?);
    let mut found = 0;
    for x in (-32..=32).step_by(2) {
        for z in (-32..=32).step_by(2) {
            for y in (-24..=24).step_by(2) {
                let pos = BlockPos::new(feet.x + x, feet.y + y, feet.z + z);
                let kind = world.read().get_block_state(pos).map(BlockKind::from);
                found += u32::from(kind == Some(BlockKind::NetherBricks));
            }
        }
    }
    Ok(found)
}

/// Standing in a Nether fortress, its blazes and skeletons arrive on their
/// own. Needs a world with structures, whichever level type.
async fn nether_spawning(bot: &Client) -> eyre::Result<()> {
    bot.write_command_packet("gamemode creative");
    bot.write_command_packet("gamerule spawn_mobs true");
    // Setup changed the difficulty with spawning off, which leaves monsters
    // off until this rule changes, as in vanilla.
    bot.write_command_packet("gamerule spawn_monsters false");
    bot.write_command_packet("gamerule spawn_monsters true");
    // The fortress's own blaze spawners would be seen otherwise.
    bot.write_command_packet("gamerule spawner_blocks_work false");
    bot.write_command_packet("difficulty normal");
    for (x, z) in [
        (0, 0),
        (-60, -64),
        (160, -100),
        (-200, 120),
        (300, 300),
        (-400, -300),
    ] {
        bot.write_command_packet(&format!(
            "execute in minecraft:the_nether run tp @s {x} 100 {z}"
        ));
        for _ in 0..300 {
            if bot.component::<WorldName>()?.to_string() == "minecraft:the_nether" {
                break;
            }
            bot.wait_ticks(2).await;
        }
        eyre::ensure!(
            bot.component::<WorldName>()?.to_string() == "minecraft:the_nether",
            "never reached the Nether"
        );
        bot.wait_ticks(200).await;
        let bricks = fortress_blocks(bot)?;
        println!(
            "[{}] {x} {z}: {bricks} nether brick samples",
            bot.username()
        );
        if bricks < 40 {
            continue;
        }
        for kind in ["blaze", "wither_skeleton", "magma_cube", "skeleton"] {
            bot.write_command_packet(&format!("kill @e[type={kind}]"));
        }
        bot.wait_ticks(20).await;
        for tick in 0..3600 {
            if let Some(name) = natural_monster(bot)? {
                println!(
                    "[{}] a {name} spawned in the fortress after {tick} ticks",
                    bot.username()
                );
                return Ok(());
            }
            bot.wait_ticks(1).await;
        }
        eyre::bail!("a fortress at {x} {z} spawned nothing in three minutes");
    }
    eyre::bail!("found no fortress to stand in")
}
