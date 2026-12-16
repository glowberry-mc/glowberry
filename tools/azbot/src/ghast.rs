use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

use azalea::{
    BlockPos,
    ecs::query::With,
    entity::{
        EntityDataValue,
        metadata::{Fireball, Ghast},
    },
    prelude::*,
    protocol::packets::game::{ClientboundGamePacket, s_attack::ServerboundAttack},
    registry::builtin::BlockKind,
    world::WorldName,
};

use super::buckets::wait_for;

static GHAST: AtomicI32 = AtomicI32::new(0);
static CHARGED: AtomicBool = AtomicBool::new(false);
static STARTED: AtomicBool = AtomicBool::new(false);

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Spawn if !STARTED.swap(true, Ordering::Relaxed) => {
            if let Err(error) = check(&bot).await {
                eprintln!("[{}] ghast test failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => {
            // The entire charging animation can pass between two client ticks.
            if let ClientboundGamePacket::SetEntityData(data) = &*packet
                && data.id.0 == GHAST.load(Ordering::Relaxed)
                && data
                    .packed_items
                    .0
                    .iter()
                    .any(|item| item.index == 16 && item.value == EntityDataValue::Boolean(true))
            {
                CHARGED.store(true, Ordering::Relaxed);
            }
            Ok(())
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] ghast test failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => Ok(()),
    }
}

pub(super) async fn nether_platform(bot: &Client) -> eyre::Result<()> {
    enter_nether(bot).await?;
    // The platform crosses nine chunks. A fill is rejected if any is missing.
    let world = bot.world()?;
    wait_for(bot, "Nether platform chunks did not load", || {
        let world = world.read();
        Ok([-4, 0, 16].into_iter().all(|x| {
            [-4, 0, 16]
                .into_iter()
                .all(|z| world.get_block_state(BlockPos::new(x, 127, z)).is_some())
        }))
    })
    .await?;
    bot.write_command_packet("fill -4 128 -4 23 128 16 stone");
    bot.write_command_packet("gamerule spawn_mobs false");
    bot.write_command_packet("difficulty normal");
    Ok(())
}

pub(super) async fn enter_nether(bot: &Client) -> eyre::Result<()> {
    bot.write_command_packet("gamemode creative");
    bot.write_command_packet("execute in minecraft:the_nether run tp @s 0.5 130 0.5");
    for _ in 0..400 {
        if bot.component::<WorldName>()?.to_string() == "minecraft:the_nether"
            && bot
                .world()?
                .read()
                .get_block_state(BlockPos::new(0, 127, 0))
                .is_some()
        {
            return Ok(());
        }
        bot.wait_ticks(2).await;
    }
    eyre::bail!("Nether chunks did not load")
}

async fn check(bot: &Client) -> eyre::Result<()> {
    nether_platform(bot).await?;
    bot.write_command_packet("gamerule mob_griefing false");
    bot.write_command_packet("fill 9 129 0 9 135 9 stone");
    let world = bot.world()?;
    wait_for(bot, "ghast wall did not load", || {
        Ok(world
            .read()
            .get_block_state(BlockPos::new(9, 131, 4))
            .map(BlockKind::from)
            == Some(BlockKind::Stone))
    })
    .await?;
    bot.write_command_packet("tp @s 4.5 129 4.5");
    bot.write_command_packet("gamemode survival");
    bot.write_command_packet(
        "summon ghast 16.5 129 4.5 {attributes:[{id:\"minecraft:flying_speed\",base:0.0d}]}",
    );
    wait_for(bot, "no ghast tracked", || {
        Ok(bot
            .nearest_entity_by::<(), With<Ghast>>(|_| true)?
            .is_some())
    })
    .await?;
    let ghast = bot.nearest_entity_by::<(), With<Ghast>>(|_| true)?.unwrap();
    GHAST.store(ghast.minecraft_id()?.0, Ordering::Relaxed);
    bot.wait_ticks(60).await;
    eyre::ensure!(
        !CHARGED.load(Ordering::Relaxed),
        "ghast charged through the wall"
    );
    bot.write_command_packet("effect give @s resistance 30 4 true");
    // The ghast is due east. A level reflection stays inside its four-block body.
    bot.set_direction(-90.0, 0.0)?;
    bot.wait_ticks(2).await;
    bot.write_command_packet("fill 9 129 0 9 135 9 air");
    let xp = bot.experience()?.total;
    let target = ghast.position()?;
    let mut saw_shot = false;
    for _ in 0..360 {
        if ghast.health().is_ok_and(|health| health <= 0.0) {
            break;
        }
        if let Some(shot) = bot.nearest_entity_by::<(), With<Fireball>>(|_| true)? {
            saw_shot = true;
            // The server checks reach against its own projectile position.
            bot.write_packet(ServerboundAttack {
                entity_id: shot.minecraft_id()?,
            });
        }
        bot.wait_ticks(1).await;
    }
    eyre::ensure!(
        CHARGED.load(Ordering::Relaxed),
        "ghast's charging face did not arrive"
    );
    eyre::ensure!(saw_shot, "ghast did not fire");
    eyre::ensure!(
        ghast.health().is_ok_and(|health| health <= 0.0),
        "returned fireball did not kill the ghast"
    );
    bot.write_command_packet(&format!("tp @s {} {} {}", target.x, target.y, target.z));
    wait_for(bot, "the ghast did not drop experience or a tear", || {
        Ok(bot.experience()?.total - xp >= 5
            || bot
                .menu()?
                .slots()
                .iter()
                .any(|stack| stack.kind().to_string() == "minecraft:ghast_tear"))
    })
    .await?;
    println!(
        "[{}] ghast could not see through stone, charged in sight and died to its returned fireball",
        bot.username()
    );
    Ok(())
}
