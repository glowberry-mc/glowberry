use azalea::{
    BlockPos,
    ecs::query::With,
    entity::metadata::{AbstractAgeableBaby, Blaze, Chicken, ChickenVariant},
    prelude::*,
    protocol::packets::game::{s_interact::InteractionHand, s_use_item::ServerboundUseItem},
};

use super::buckets::{select, wait_for, wait_for_spawn};

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = check(&bot).await {
                eprintln!("[{}] throw test failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Chat(message) => println!("[{}] chat: {}", bot.username(), message.message()),
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] throw test failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn check(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    bot.write_command_packet("gamerule spawn_mobs false");
    bot.write_command_packet("gamerule natural_health_regeneration false");
    bot.write_command_packet("difficulty normal");
    bot.write_command_packet("summon blaze ~ ~ ~3 {NoAI:1b}");
    bot.write_command_packet("give @s snowball");
    bot.wait_ticks(65).await;
    let mut seq = 0;
    let mut throw = |pitch| {
        seq += 1;
        bot.write_packet(ServerboundUseItem {
            hand: InteractionHand::MainHand,
            y_rot: 0.0,
            x_rot: pitch,
            seq,
        });
    };
    let blaze = bot
        .nearest_entity_by::<(), With<Blaze>>(|_| true)?
        .ok_or_else(|| eyre::eyre!("missing blaze"))?;
    select(bot, "minecraft:snowball").await?;
    let before = blaze.health()?;
    throw(10.0);
    wait_for(bot, "snowball missed the blaze", || {
        Ok(blaze.health()? == before - 3.0)
    })
    .await?;
    println!("Snowball hit the blaze for 3");
    bot.write_command_packet("tp @s 8.5 -60 0.5");
    let mut hatched = false;
    for _ in 0..8 {
        bot.write_command_packet("give @s blue_egg 16");
        select(bot, "minecraft:blue_egg").await?;
        for _ in 0..16 {
            throw(55.0);
            bot.wait_ticks(4).await;
            hatched = bot
                .nearest_entity_by::<(&AbstractAgeableBaby, &ChickenVariant), With<Chicken>>(
                    |(baby, variant): (&AbstractAgeableBaby, &ChickenVariant)| {
                        baby.0 && variant.0 == azalea::registry::data::ChickenVariant::Cold
                    },
                )?
                .is_some();
            if hatched {
                break;
            }
        }
        if hatched {
            break;
        }
    }
    eyre::ensure!(hatched, "no cold chick after 128 throws");
    println!("A blue egg hatched a cold chick");
    bot.write_command_packet("tp @s 16.5 -60 0.5");
    bot.write_command_packet("give @s experience_bottle");
    select(bot, "minecraft:experience_bottle").await?;
    let xp = bot.experience()?.total;
    throw(90.0);
    wait_for(bot, "bottle released no experience", || {
        Ok(bot.experience()?.total > xp)
    })
    .await?;
    bot.wait_ticks(25).await;
    let gained = bot.experience()?.total - xp;
    eyre::ensure!((3..=11).contains(&gained), "collected {gained} XP");
    println!("Collected {gained} XP from a bottle");

    bot.write_command_packet("give @s ender_pearl");
    select(bot, "minecraft:ender_pearl").await?;
    let start = bot.position()?;
    let health = bot.health()?;
    throw(15.0);
    wait_for(bot, "pearl did not teleport and hurt its owner", || {
        Ok(bot.position()?.z > start.z + 2.0 && bot.health()? == health - 5.0)
    })
    .await?;
    println!("Pearl teleported the player and cost 5 health");

    bot.write_command_packet("tp @s 24.5 -60 0.5");
    bot.write_command_packet("setblock 24 -60 2 oak_door[facing=south,half=lower]");
    bot.write_command_packet("setblock 24 -59 2 oak_door[facing=south,half=upper]");
    bot.write_command_packet("give @s wind_charge");
    select(bot, "minecraft:wind_charge").await?;
    let world = bot.world()?;
    let door = || {
        world
            .read()
            .get_block_state(BlockPos::new(24, -60, 2))
            .and_then(|state| state.to_trait().get_property("open"))
    };
    wait_for(bot, "missing closed door", || Ok(door() == Some("false"))).await?;
    let start = bot.position()?;
    throw(35.0);
    wait_for(bot, "wind charge did not open the door", || {
        Ok(door() == Some("true"))
    })
    .await?;
    wait_for(bot, "no wind knockback", || {
        Ok(bot.position()?.z < start.z - 0.1)
    })
    .await?;
    println!("Wind charge opened the door and knocked the player back");
    Ok(())
}
