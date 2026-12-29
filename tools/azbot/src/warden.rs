use azalea::{
    BlockPos, Vec3, WalkDirection,
    ecs::query::With,
    entity::{
        ActiveEffects, Pose,
        metadata::{ClientAngerLevel, Warden},
    },
    prelude::*,
    registry::builtin::MobEffect,
};

use super::buckets::{select, visit_plot, wait_for, wait_for_spawn};

const PLACED: BlockPos = BlockPos::new(99, -60, 42);
const NATURAL: BlockPos = BlockPos::new(99, -60, 46);

/// The launcher raises the saved warning between the two visits, so the
/// second visit starts one shriek away from a warden.
pub(super) async fn handle(bot: Client, event: Event, restart: bool) -> eyre::Result<()> {
    match event {
        Event::Init => {
            let result = if restart {
                meet(&bot).await
            } else {
                warn(&bot).await
            };
            if let Err(error) = result {
                eprintln!("[{}] warden test failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] warden test failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

fn shrieks(bot: &Client, pos: BlockPos) -> eyre::Result<bool> {
    let world = bot.world()?;
    let state = world.read().get_block_state(pos);
    Ok(state.and_then(|state| state.to_trait().get_property("shrieking")) == Some("true"))
}

fn darkened(bot: &Client) -> eyre::Result<bool> {
    let effects = bot.component::<ActiveEffects>()?;
    Ok(effects.get(MobEffect::Darkness).is_some())
}

/// Steps on a shrieker and off again before it could shriek twice.
async fn set_off(bot: &Client, pos: BlockPos) -> eyre::Result<()> {
    bot.write_command_packet(&format!("tp @s {}.5 -59.5 {}.5", pos.x, pos.z));
    wait_for(bot, "stepping on it did not set it off", || {
        shrieks(bot, pos)
    })
    .await?;
    bot.write_command_packet(&format!("tp @s {}.5 -60 {}.5", pos.x - 3, pos.z));
    Ok(())
}

async fn quieten(bot: &Client, pos: BlockPos) -> eyre::Result<()> {
    for _ in 0..120 {
        if !shrieks(bot, pos)? {
            bot.wait_ticks(4).await;
            return Ok(());
        }
        bot.wait_ticks(1).await;
    }
    eyre::bail!("it never stopped shrieking")
}

async fn warn(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    for command in ["gamerule spawn_mobs false", "difficulty normal"] {
        bot.write_command_packet(command);
    }
    visit_plot(bot, 96, 42).await?;
    bot.write_command_packet("setblock 99 -60 42 sculk_shrieker");
    bot.write_command_packet("setblock 99 -60 46 sculk_shrieker[can_summon=true]");
    set_off(bot, PLACED).await?;
    quieten(bot, PLACED).await?;
    eyre::ensure!(!darkened(bot)?, "a placed shrieker brought Darkness");
    set_off(bot, NATURAL).await?;
    quieten(bot, NATURAL).await?;
    eyre::ensure!(darkened(bot)?, "a warning brought no Darkness");
    println!("Only the shrieker that can summon gave a warning");
    Ok(())
}

async fn meet(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    bot.write_command_packet("difficulty normal");
    bot.write_command_packet("effect give @s resistance infinite 3");
    bot.wait_ticks(20).await;
    set_off(bot, NATURAL).await?;
    let find = || bot.nearest_entity_by::<(), With<Warden>>(|_| true);
    let mut poses = Vec::new();
    let mut anger = 0;
    let mut struck = false;
    for tick in 0..900 {
        if let Some(warden) = find()? {
            let pose = *warden.component::<Pose>()?;
            if poses.last() != Some(&pose) {
                poses.push(pose);
            }
            anger = anger.max(warden.component::<ClientAngerLevel>()?.0);
        }
        if poses.contains(&Pose::Roaring) && bot.health()? < 20. {
            struck = true;
            break;
        }
        // Footsteps for it to follow.
        bot.look_at(Vec3::new(
            96.5,
            -59.,
            if tick / 20 % 2 == 0 { 52. } else { 40. },
        ));
        bot.walk(WalkDirection::Forward);
        bot.wait_ticks(1).await;
    }
    bot.walk(WalkDirection::None);
    // One that catches a scent on its first turn sniffs for a tick before it
    // climbs out, as in vanilla.
    let climbed_out = matches!(
        poses[..],
        [Pose::Emerging, ..] | [Pose::Sniffing, Pose::Emerging, ..]
    );
    eyre::ensure!(
        climbed_out && struck && anger >= 80,
        "saw {poses:?}, anger {anger}, struck {struck}"
    );
    let at = find()?.expect("the warden is still here").position()?;
    bot.write_command_packet("kill @e[type=warden]");
    bot.wait_ticks(30).await;
    bot.write_command_packet(&format!("tp @s {} {} {}", at.x, at.y, at.z));
    select(bot, "minecraft:sculk_catalyst").await?;
    println!("A warden climbed out, followed the footsteps, roared and struck");
    Ok(())
}
