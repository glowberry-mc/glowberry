use std::sync::atomic::{AtomicBool, Ordering};

use azalea::{
    BlockPos, SprintDirection, Vec3, WalkDirection,
    core::{delta::LpVec3, entity_id::MinecraftEntityId},
    ecs::query::With,
    entity::metadata::{Creeper, SwellDir},
    prelude::*,
    protocol::packets::game::ClientboundGamePacket,
    registry::builtin::BlockKind,
};

static SAW_EXPLOSION: AtomicBool = AtomicBool::new(false);
static SAW_KNOCKBACK: AtomicBool = AtomicBool::new(false);

pub async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Spawn => {
            if let Err(error) = check(&bot).await {
                eprintln!("[{}] creeper test failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => {
            if let ClientboundGamePacket::Explode(explode) = &*packet
                && explode.radius == 3.0
                && explode.block_count > 0
            {
                SAW_EXPLOSION.store(true, Ordering::Relaxed);
            }
            if let ClientboundGamePacket::AddEntityMotion(motion) = &*packet
                && motion.impulse != LpVec3::Zero
                && bot
                    .entity()
                    .get_component::<MinecraftEntityId>()
                    .is_some_and(|id| *id == motion.entity_id)
            {
                SAW_KNOCKBACK.store(true, Ordering::Relaxed);
            }
        }
        Event::Chat(message) => println!("[{}] chat: {}", bot.username(), message.message()),
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] creeper test failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn check(bot: &Client) -> eyre::Result<()> {
    bot.write_command_packet("gamerule spawn_mobs false");
    bot.write_command_packet("difficulty normal");
    bot.write_command_packet("time set noon");
    bot.write_command_packet("tp @s 0.5 -60 0.5");
    bot.wait_ticks(65).await;
    let health = bot.health()?;
    let turf = BlockPos::new(3, -61, 0);
    let block = |pos| -> eyre::Result<Option<BlockKind>> {
        Ok(bot
            .world()?
            .read()
            .get_block_state(pos)
            .map(BlockKind::from))
    };
    eyre::ensure!(
        block(turf)? == Some(BlockKind::GrassBlock),
        "expected fresh flat ground"
    );
    bot.write_command_packet("summon creeper 3.45 -60 0.5");
    let first = wait_for_swell(bot).await?;
    bot.set_direction(90.0, 0.0)?;
    bot.walk(WalkDirection::Forward);
    bot.wait_ticks(9).await;
    bot.walk(WalkDirection::None);
    let received_blast =
        || SAW_EXPLOSION.load(Ordering::Relaxed) && SAW_KNOCKBACK.load(Ordering::Relaxed);
    for _ in 0..50 {
        if bot.health()? < health && block(turf)? == Some(BlockKind::Air) && received_blast() {
            break;
        }
        bot.wait_ticks(1).await;
    }
    eyre::ensure!(bot.health()? < health, "creeper did not damage the bot");
    eyre::ensure!(
        block(turf)? == Some(BlockKind::Air),
        "blast did not leave a crater"
    );
    eyre::ensure!(
        received_blast(),
        "missing explosion packet or player knockback"
    );
    eyre::ensure!(
        bot.entity_by_minecraft_id(first)?.is_none(),
        "creeper is still tracked"
    );
    println!(
        "[{}] blast made a crater and lowered health from {health} to {}",
        bot.username(),
        bot.health()?
    );

    bot.write_command_packet("tp @s 32.5 -60 0.5");
    for _ in 0..80 {
        if bot.position()?.distance_to(Vec3::new(32.5, -60.0, 0.5)) < 0.2 {
            break;
        }
        bot.wait_ticks(1).await;
    }
    let second_turf = BlockPos::new(35, -61, 0);
    for _ in 0..80 {
        if block(second_turf)? == Some(BlockKind::GrassBlock) {
            break;
        }
        bot.wait_ticks(1).await;
    }
    bot.write_command_packet("summon creeper 35.45 -60 0.5");
    let id = wait_for_swell(bot).await?;
    bot.set_direction(90.0, 0.0)?;
    bot.sprint(SprintDirection::Forward);
    let mut defused = false;
    for _ in 0..30 {
        let creeper = bot
            .entity_by_minecraft_id(id)?
            .ok_or_else(|| eyre::eyre!("second creeper exploded before defusing"))?;
        if bot.position()?.distance_to(creeper.position()?) > 7.0
            && creeper.component::<SwellDir>()?.0 == -1
        {
            defused = true;
            break;
        }
        bot.wait_ticks(1).await;
    }
    eyre::ensure!(defused, "second creeper kept swelling");
    bot.wait_ticks(35).await;
    bot.walk(WalkDirection::None);
    eyre::ensure!(
        bot.entity_by_minecraft_id(id)?.is_some(),
        "defused creeper still exploded"
    );
    eyre::ensure!(
        block(second_turf)? == Some(BlockKind::GrassBlock),
        "defused creeper damaged the ground"
    );
    println!(
        "[{}] second creeper defused beyond seven blocks",
        bot.username()
    );
    Ok(())
}

async fn wait_for_swell(bot: &Client) -> eyre::Result<MinecraftEntityId> {
    for _ in 0..100 {
        if let Some(creeper) = bot.nearest_entity_by::<(), With<Creeper>>(|_| true)?
            && creeper.component::<SwellDir>()?.0 == 1
        {
            return Ok(creeper.minecraft_id()?);
        }
        bot.wait_ticks(1).await;
    }
    eyre::bail!("creeper never swelled");
}
