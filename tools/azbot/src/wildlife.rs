use crate::buckets::{wait_for, wait_for_spawn};
use azalea::{
    BlockPos, Vec3,
    ecs::query::With,
    entity::metadata::{AbstractAgeableBaby, Bat, Rabbit, RabbitKind, Resting},
    prelude::*,
    protocol::packets::game::s_interact::{InteractionHand, ServerboundInteract},
    registry::builtin::{BlockKind, ItemKind},
};

pub async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = check(&bot).await {
                eprintln!("Wildlife test failed: {error:#}");
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("Wildlife test interrupted: {event:?}");
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn check(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    bot.write_command_packet("gamerule spawn_mobs false");
    bot.write_command_packet("tp @s 40.5 -60 0.5");
    let roof = BlockPos::new(46, -58, 0);
    let world = bot.world()?;
    let ceiling = || world.read().get_block_state(roof).map(BlockKind::from);
    wait_for(bot, "plot not loaded", || {
        Ok(bot.position()?.x > 40. && ceiling().is_some())
    })
    .await?;
    bot.write_command_packet("setblock 46 -58 0 stone");
    wait_for(bot, "ceiling missing", || {
        Ok(ceiling() == Some(BlockKind::Stone))
    })
    .await?;
    bot.write_command_packet("summon bat 46.5 -59 0.5");
    wait_for(bot, "bat did not roost", || {
        let Some(bat) = bot.nearest_entity_by::<(), With<Bat>>(|_| true)? else {
            return Ok(false);
        };
        Ok(bat.component::<Resting>()?.0 && (bat.position()?.y + 58.9).abs() < 0.002)
    })
    .await?;
    bot.write_command_packet("setblock 46 -58 0 air");
    wait_for(bot, "bat did not take flight", || {
        let Some(bat) = bot.nearest_entity_by::<(), With<Bat>>(|_| true)? else {
            return Ok(false);
        };
        Ok(!bat.component::<Resting>()?.0
            && (bat.position()?.x - 46.5).hypot(bat.position()?.z - 0.5) > 0.1)
    })
    .await?;
    println!("Bat roosted and took flight when the ceiling was removed");
    bot.write_command_packet("give @s carrot 2");
    for x in [39, 41] {
        bot.write_command_packet(&format!("summon rabbit {x}.5 -60 2.5 {{RabbitType:5}}"));
    }
    let carrots = || -> eyre::Result<i32> {
        Ok(bot
            .menu()?
            .slots()
            .iter()
            .filter(|s| s.kind() == ItemKind::Carrot)
            .map(|s| s.count())
            .sum())
    };
    let adults =
        || bot.nearest_entities_by::<&RabbitKind, With<Rabbit>>(|kind: &RabbitKind| kind.0 == 5);
    wait_for(bot, "missing carrots or salt and pepper rabbits", || {
        Ok(carrots()? == 2 && adults()?.len() == 2)
    })
    .await?;
    for rabbit in adults()?.iter() {
        bot.write_packet(ServerboundInteract {
            entity_id: rabbit.minecraft_id()?,
            hand: InteractionHand::MainHand,
            location: Vec3::new(0., 0.25, 0.).into(),
            using_secondary_action: false,
        });
    }
    wait_for(bot, "rabbits did not breed", || {
        Ok(carrots()? == 0
            && bot
                .nearest_entity_by::<&AbstractAgeableBaby, With<Rabbit>>(
                    |baby: &AbstractAgeableBaby| baby.0,
                )?
                .is_some())
    })
    .await?;
    println!("Fed two salt and pepper rabbits and tracked their baby");
    Ok(())
}
