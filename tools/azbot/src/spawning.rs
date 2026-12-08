use azalea::{ecs::query::With, entity::metadata::Zombie, prelude::*};

pub async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Spawn => {
            if let Err(error) = check(&bot).await {
                eprintln!("[{}] spawning test failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Chat(message) => println!("[{}] chat: {}", bot.username(), message.message()),
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] spawning test failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn check(bot: &Client) -> eyre::Result<()> {
    bot.write_command_packet("difficulty peaceful");
    bot.write_command_packet("gamemode creative");
    bot.write_command_packet("gamerule advance_time false");
    bot.write_command_packet("gamerule spawn_mobs true");
    bot.write_command_packet("gamerule spawn_monsters true");
    bot.write_command_packet("time set midnight");
    bot.wait_ticks(40).await;
    bot.write_command_packet("difficulty normal");

    let mut seen = None;
    for _ in 0..600 {
        if let Some(zombie) = bot.nearest_entity_by::<(), With<Zombie>>(|_| true)? {
            seen = Some(zombie.position()?.distance_to(bot.position()?));
            break;
        }
        bot.wait_ticks(1).await;
    }
    let distance =
        seen.ok_or_else(|| eyre::eyre!("no naturally spawned zombie within 30 seconds"))?;
    println!(
        "[{}] saw a natural zombie at {distance:.1} blocks",
        bot.username()
    );

    bot.write_command_packet("difficulty peaceful");
    bot.wait_ticks(20).await;
    for _ in 0..300 {
        eyre::ensure!(
            bot.nearest_entity_by::<(), With<Zombie>>(|_| true)?
                .is_none(),
            "tracked a zombie on peaceful"
        );
        bot.wait_ticks(1).await;
    }
    println!("[{}] saw no zombies for 300 peaceful ticks", bot.username());
    bot.write_command_packet("gamerule spawn_mobs false");
    bot.write_command_packet("difficulty normal");
    for _ in 0..200 {
        eyre::ensure!(
            bot.nearest_entity_by::<(), With<Zombie>>(|_| true)?
                .is_none(),
            "tracked a zombie with spawn_mobs disabled"
        );
        bot.wait_ticks(1).await;
    }
    println!(
        "[{}] saw no zombies for 200 ticks with spawn_mobs false",
        bot.username()
    );
    Ok(())
}
