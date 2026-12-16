use azalea::{
    core::{direction::Direction, position::Vec3},
    ecs::query::With,
    entity::metadata::{Aggressive, Arrow, Skeleton, Stray, StrayConversion},
    prelude::*,
    protocol::packets::game::{
        s_interact::InteractionHand,
        s_player_action::{Action, ServerboundPlayerAction},
        s_use_item::ServerboundUseItem,
    },
};

pub async fn handle(bot: Client, event: Event, hostiles: bool) -> eyre::Result<()> {
    match event {
        Event::Init => {
            let result = if hostiles {
                conversion(&bot).await
            } else {
                check(&bot).await
            };
            if let Err(error) = result {
                eprintln!("[{}] skeleton test failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Chat(message) => println!("[{}] chat: {}", bot.username(), message.message()),
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] skeleton test failed: {event:?}", bot.username());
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
    bot.wait_ticks(65).await;
    let health = bot.health()?;
    let xp = bot.experience()?.total;
    // Keep the bow AI, but take random strafing out of the exchange. At three
    // blocks the skeleton's spread is small and its arrow is still visible in flight.
    bot.write_command_packet(
        r#"summon skeleton ~ ~ ~3 {attributes:[{id:"minecraft:movement_speed",base:0.0d}]}"#,
    );

    let mut skeleton = None;
    for _ in 0..60 {
        skeleton = bot.nearest_entity_by::<(), With<Skeleton>>(|_| true)?;
        if skeleton.is_some() {
            break;
        }
        bot.wait_ticks(1).await;
    }
    let skeleton = skeleton.ok_or_else(|| eyre::eyre!("summoned skeleton was never tracked"))?;
    let mut aimed = false;
    let mut arrow = false;
    for _ in 0..140 {
        aimed |= skeleton.component::<Aggressive>()?.0;
        arrow |= bot
            .nearest_entity_by::<(), With<Arrow>>(|_| true)?
            .is_some();
        if aimed && arrow && bot.health()? < health {
            break;
        }
        bot.wait_ticks(1).await;
    }
    eyre::ensure!(
        aimed && arrow,
        "missing skeleton attack observations (aimed: {aimed}, arrow in flight: {arrow})"
    );
    eyre::ensure!(
        bot.health()? < health,
        "skeleton's arrows missed the player"
    );
    println!(
        "[{}] saw an arrow in flight and took damage, health {health} -> {}",
        bot.username(),
        bot.health()?
    );

    bot.write_command_packet("give @s bow 1");
    bot.write_command_packet("give @s arrow 8");
    let count = |kind: &str| -> eyre::Result<u32> {
        Ok(bot
            .menu()?
            .slots()
            .iter()
            .filter(|stack| stack.kind().to_string() == kind)
            .map(|stack| stack.count() as u32)
            .sum())
    };
    let mut bow = None;
    for _ in 0..20 {
        let slots = bot.menu()?.slots();
        bow = (36..45).find(|&slot| slots[slot].kind().to_string() == "minecraft:bow");
        if bow.is_some() && count("minecraft:arrow")? == 8 {
            break;
        }
        bot.wait_ticks(1).await;
    }
    let bow = bow.ok_or_else(|| eyre::eyre!("missing bow in hotbar"))?;
    bot.set_selected_hotbar_slot((bow - 36) as u8);
    bot.wait_ticks(2).await;
    let id = skeleton.minecraft_id()?;
    let mut resting = skeleton.position()?;
    let mut shots = 0;
    for seq in 1..=7 {
        let Some(skeleton) = bot.entity_by_minecraft_id(id)? else {
            break;
        };
        let before = skeleton.health()?;
        if before <= 0.0 {
            break;
        }
        let aim = |at: Vec3| -> eyre::Result<(f32, f32)> {
            let eye = bot.position()? + Vec3::new(0.0, f64::from(1.62_f32), 0.0);
            let d = at - eye;
            Ok((
                (-d.x).atan2(d.z).to_degrees() as f32,
                (-d.y).atan2(d.x.hypot(d.z)).to_degrees() as f32,
            ))
        };
        let (y_rot, x_rot) = aim(skeleton.position()? + Vec3::new(0.0, 1.1, 0.0))?;
        bot.write_packet(ServerboundUseItem {
            hand: InteractionHand::MainHand,
            y_rot,
            x_rot,
            seq,
        });
        bot.wait_ticks(21).await;
        // Either shooter may have been knocked back during the draw.
        resting = skeleton.position()?;
        bot.look_at(resting + Vec3::new(0.0, 1.15, 0.0));
        bot.wait_ticks(1).await;
        bot.write_packet(ServerboundPlayerAction {
            action: Action::ReleaseUseItem,
            pos: Default::default(),
            direction: Direction::Down,
            seq: 0,
        });
        shots += 1;
        for _ in 0..8 {
            bot.wait_ticks(1).await;
            if skeleton.health().is_ok_and(|health| health < before) {
                break;
            }
        }
    }
    eyre::ensure!(
        count("minecraft:arrow")? < 8,
        "firing a bow consumed no ammunition"
    );
    eyre::ensure!(
        bot.entity_by_minecraft_id(id)?
            .is_none_or(|entity| entity.health().is_ok_and(|health| health <= 0.0)),
        "skeleton survived {shots} arrows"
    );

    bot.write_command_packet(&format!(
        "tp @s {:.5} {:.5} {:.5}",
        resting.x, resting.y, resting.z
    ));
    for _ in 0..60 {
        let gained = bot.experience()?.total - xp;
        if gained >= 5 || count("minecraft:bone")? > 0 {
            println!(
                "[{}] shot the skeleton dead with {shots} arrows and collected its drops ({gained} XP)",
                bot.username()
            );
            return Ok(());
        }
        bot.wait_ticks(1).await;
    }
    eyre::bail!("killed skeleton but collected neither bones nor XP")
}

async fn conversion(bot: &Client) -> eyre::Result<()> {
    super::buckets::wait_for_spawn(bot).await?;
    for command in [
        "gamerule spawn_mobs false",
        "difficulty normal",
        "time set midnight",
        "gamemode creative",
        "fill ~3 ~ ~ ~3 ~1 ~ powder_snow",
        r#"summon skeleton ~3 ~ ~ {PersistenceRequired:1b,attributes:[{id:"minecraft:movement_speed",base:0.0d}]}"#,
    ] {
        bot.write_command_packet(command);
    }
    let mut shaking = false;
    for _ in 0..500 {
        bot.wait_ticks(1).await;
        if let Some(skeleton) = bot.nearest_entity_by::<(), With<Skeleton>>(|_| true)? {
            shaking |= skeleton.component::<StrayConversion>()?.0;
        } else if bot
            .nearest_entity_by::<(), With<Stray>>(|_| true)?
            .is_some()
        {
            eyre::ensure!(shaking, "skeleton never signalled its conversion");
            println!("Skeleton shook in powder snow and became a stray");
            return Ok(());
        }
    }
    eyre::bail!("no stray after 500 ticks (shaking: {shaking})")
}
