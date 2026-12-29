use azalea::{
    ecs::query::With,
    entity::metadata::{Aggressive, ExperienceOrb, OnFire, Zombie},
    prelude::*,
};

pub async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = check(&bot).await {
                eprintln!("[{}] zombie test failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Chat(message) => println!("[{}] chat: {}", bot.username(), message.message()),
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] zombie test failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn check(bot: &Client) -> eyre::Result<()> {
    super::buckets::wait_for_spawn(bot).await?;
    bot.write_command_packet("gamerule spawn_mobs false");
    bot.write_command_packet("difficulty normal");
    bot.write_command_packet("time set midnight");
    bot.write_command_packet("give @s iron_sword 1");
    // Newly joined players have brief damage protection.
    bot.wait_ticks(65).await;
    let health = bot.health()?;
    let xp = bot.experience()?.total;
    // A slow client can already see the zombie in melee range on its
    // first poll. Measure the chase from the commanded spawn position.
    let origin = bot.position()? + azalea::Vec3::new(0.0, 0.0, 6.0);
    bot.write_command_packet("summon zombie ~ ~ ~6 {IsBaby:0b}");
    let mut zombie = None;
    for _ in 0..60 {
        zombie = bot.nearest_entity_by::<(), With<Zombie>>(|_| true)?;
        if zombie.is_some() {
            break;
        }
        bot.wait_ticks(1).await;
    }
    let zombie = zombie.ok_or_else(|| eyre::eyre!("summoned zombie was never tracked"))?;
    let id = zombie.minecraft_id()?;
    let mut approached = false;
    let mut raised_arms = false;
    // Spotting the player and setting off are both rolls, so now and then the
    // chase starts seconds late. The loop ends on the first hit.
    for _ in 0..300 {
        raised_arms |= zombie.component::<Aggressive>()?.0;
        approached |= zombie.position()?.distance_to(origin) > 2.0;
        if raised_arms && approached && bot.health()? < health {
            break;
        }
        bot.wait_ticks(1).await;
    }
    eyre::ensure!(raised_arms, "zombie never raised its arms");
    eyre::ensure!(approached, "zombie did not approach");
    eyre::ensure!(bot.health()? < health, "zombie never hit the player");
    println!(
        "[{}] zombie chased and hit, player health {health} -> {}",
        bot.username(),
        bot.health()?
    );
    for _ in 0..6 {
        let Some(zombie) = bot.entity_by_minecraft_id(id)? else {
            break;
        };
        if zombie.health().is_ok_and(|health| health == 0.0) {
            break;
        }
        zombie.look_at()?;
        zombie.attack();
        bot.wait_ticks(18).await;
    }
    // Under load the bot may process removal before its next health poll.
    // The XP check below still requires a kill rather than loss of tracking.
    eyre::ensure!(
        bot.entity_by_minecraft_id(id)?
            .is_none_or(|zombie| zombie.health().is_ok_and(|health| health == 0.0)),
        "zombie survived the sword attacks"
    );
    // The last tracked zombie position can be several blocks from the drop.
    // Follow the orbs as they move and only send a teleport for a new position.
    let mut destination = None;
    for _ in 0..60 {
        if let Some(orb) = bot.nearest_entity_by::<(), With<ExperienceOrb>>(|_| true)? {
            if let Ok(at) = orb.position()
                && destination != Some(at)
            {
                bot.write_command_packet(&format!("tp @s {:.5} {:.5} {:.5}", at.x, at.y, at.z));
                destination = Some(at);
            }
        } else if bot.experience()?.total - xp >= 5 && bot.entity_by_minecraft_id(id)?.is_none() {
            break;
        }
        bot.wait_ticks(1).await;
    }
    eyre::ensure!(
        bot.experience()?.total - xp == 5,
        "expected 5 XP, got {}",
        bot.experience()?.total - xp
    );
    eyre::ensure!(
        bot.entity_by_minecraft_id(id)?.is_none(),
        "dead zombie is still tracked"
    );
    eyre::ensure!(
        bot.nearest_entity_by::<(), With<ExperienceOrb>>(|_| true)?
            .is_none(),
        "experience orb is still tracked"
    );

    bot.write_command_packet("weather clear");
    bot.write_command_packet("time set noon");
    // Each exposed zombie has a 4% chance to ignite per tick.
    for x in [-2, 0, 2] {
        bot.write_command_packet(&format!("summon zombie ~{x} ~ ~4 {{NoAI:1b}}"));
    }
    for _ in 0..200 {
        if bot
            .nearest_entity_by::<&OnFire, With<Zombie>>(|fire: &OnFire| fire.0)?
            .is_some()
        {
            println!(
                "[{}] collected 5 XP and saw a zombie catch fire in daylight",
                bot.username()
            );
            return Ok(());
        }
        bot.wait_ticks(1).await;
    }
    eyre::bail!("zombie did not catch fire in daylight")
}
