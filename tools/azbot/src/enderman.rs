use azalea::{
    BlockPos,
    entity::metadata::{CarryState, Creepy, Enderman, StaredAt},
    prelude::*,
};

use crate::spider::summoned;

pub async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Spawn => {
            if let Err(error) = check(&bot).await {
                eprintln!("[{}] enderman test failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Chat(message) => println!("[{}] chat: {}", bot.username(), message.message()),
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] enderman test failed: {event:?}", bot.username());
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
    bot.write_command_packet("time set midnight");
    bot.write_command_packet("tp @s 40.5 -60 0.5");
    // Newly joined players have brief damage protection.
    bot.wait_ticks(65).await;
    stare(bot).await?;
    leave_block(bot).await?;
    water(bot).await
}

/// Looking an enderman in the face makes it scream and stare back, and once
/// the player looks away it comes for them.
async fn stare(bot: &Client) -> eyre::Result<()> {
    let enderman = summoned::<Enderman>(bot, "summon enderman 40.5 -60 -7.5").await?;
    bot.wait_ticks(5).await;
    let mut turned = false;
    for _ in 0..60 {
        enderman.look_at()?;
        bot.wait_ticks(1).await;
        if enderman.component::<Creepy>()?.0 {
            turned = true;
            break;
        }
    }
    eyre::ensure!(turned, "staring at an enderman never angered it");
    eyre::ensure!(
        enderman.component::<StaredAt>()?.0,
        "an angry enderman never marked the stare"
    );
    println!("[{}] the stare made the enderman creepy", bot.username());
    bot.set_direction(0.0, 0.0)?;
    let health = bot.health()?;
    let mut hit = false;
    for _ in 0..300 {
        bot.wait_ticks(1).await;
        if bot.health()? < health {
            hit = true;
            break;
        }
    }
    eyre::ensure!(hit, "the angry enderman never hit the player");
    println!(
        "[{}] the enderman hit for {:.1}",
        bot.username(),
        health - bot.health()?
    );
    // Glowberry's `kill` only takes players. A creative player is forgiven,
    // and stays safe from the endermen still about for the rest of the test.
    bot.write_command_packet("gamemode creative");
    for _ in 0..40 {
        bot.wait_ticks(1).await;
        if !enderman.component::<Creepy>()?.0 {
            println!("[{}] going creative calmed the enderman", bot.username());
            return Ok(());
        }
    }
    eyre::bail!("the enderman stayed angry at a creative player")
}

/// Endermen given sand in their summon data set it down on the ground
/// sooner or later. With a few of them, one does within a minute.
async fn leave_block(bot: &Client) -> eyre::Result<()> {
    let mut endermen = Vec::new();
    for i in 0..24 {
        let (x, z) = (24.5 + f64::from(i % 6) * 6.0, 12.5 + f64::from(i / 6) * 6.0);
        endermen.push(
            summoned::<Enderman>(
                bot,
                &format!("summon enderman {x} -60 {z} {{carriedBlockState:\"minecraft:sand\"}}"),
            )
            .await?,
        );
    }
    bot.wait_ticks(5).await;
    // One of 24 may already have set its sand down by now, so this only
    // checks that the carried block reached the client at all.
    let carrying = endermen
        .iter()
        .filter(|enderman| {
            enderman
                .component::<CarryState>()
                .is_ok_and(|state| !state.0.is_air())
        })
        .count();
    eyre::ensure!(
        carrying >= endermen.len() - 4,
        "only {carrying} of {} summoned endermen showed the sand they carry",
        endermen.len()
    );
    let world = bot.world()?;
    for _ in 0..2400 {
        bot.wait_ticks(1).await;
        for enderman in &endermen {
            if enderman.component::<CarryState>()?.0.is_air() {
                let at = enderman.position()?;
                let centre = BlockPos::new(
                    at.x.floor() as i32,
                    at.y.floor() as i32,
                    at.z.floor() as i32,
                );
                let placed = (-2..=2).any(|dx| {
                    (-1..=2).any(|dy| {
                        (-2..=2).any(|dz| {
                            world
                                .read()
                                .get_block_state(centre + BlockPos::new(dx, dy, dz))
                                .is_some_and(|state| {
                                    azalea::registry::builtin::BlockKind::from(state).to_string()
                                        == "minecraft:sand"
                                })
                        })
                    })
                });
                eyre::ensure!(placed, "an enderman let go of its sand but none appeared");
                println!("[{}] an enderman set its sand down", bot.username());
                return Ok(());
            }
        }
    }
    eyre::bail!("no enderman set its sand down")
}

/// Water hurts an enderman, and it teleports out of it.
async fn water(bot: &Client) -> eyre::Result<()> {
    let enderman = summoned::<Enderman>(bot, "summon enderman 46.5 -60 0.5").await?;
    bot.wait_ticks(10).await;
    let before = enderman.position()?;
    bot.write_command_packet(&format!(
        "setblock {} {} {} water",
        before.x.floor(),
        before.y.floor(),
        before.z.floor()
    ));
    for _ in 0..60 {
        bot.wait_ticks(1).await;
        let now = enderman.position()?;
        if now.distance_to(before) > 2.0 {
            println!(
                "[{}] water sent the enderman {:.1} blocks away",
                bot.username(),
                now.distance_to(before)
            );
            return Ok(());
        }
    }
    eyre::bail!("the enderman stayed in the water")
}
