use azalea::{
    ecs::query::With,
    entity::metadata::{Blaze, SmallFireball},
    prelude::*,
};

pub async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Spawn => {
            if let Err(error) = check(&bot).await {
                eprintln!("[{}] fortress test failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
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

async fn check(bot: &Client) -> eyre::Result<()> {
    bot.write_command_packet("gamerule spawn_mobs false");
    bot.write_command_packet("difficulty normal");
    bot.write_command_packet("give @s diamond_sword 1");
    // Newly joined players have brief damage protection.
    bot.wait_ticks(65).await;
    blaze(bot).await
}

/// A blaze charges, shoots small fireballs that hurt, and drops a rod or XP.
async fn blaze(bot: &Client) -> eyre::Result<()> {
    let health = bot.health()?;
    let xp = bot.experience()?.total;
    bot.write_command_packet("summon blaze ~ ~ ~10");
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
    let (mut charged, mut fireball) = (false, false);
    for _ in 0..200 {
        charged |= blaze.component::<azalea::entity::metadata::Charged>()?.0;
        fireball |= bot
            .nearest_entity_by::<(), With<SmallFireball>>(|_| true)?
            .is_some();
        if bot.health()? < health {
            break;
        }
        bot.wait_ticks(1).await;
    }
    eyre::ensure!(charged, "blaze never charged");
    eyre::ensure!(fireball, "blaze never fired a small fireball");
    eyre::ensure!(bot.health()? < health, "fireballs never hurt the player");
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
