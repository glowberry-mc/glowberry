use std::sync::atomic::{AtomicBool, Ordering};

use azalea::{
    EntityRef, Vec3,
    ecs::query::With,
    entity::metadata::{AbstractAgeableBaby, Strider, Suffocating},
    prelude::*,
    protocol::packets::game::s_interact::{InteractionHand, ServerboundInteract},
    registry::builtin::ItemKind,
};

use super::{
    buckets::{select, wait_for},
    ghast::nether_platform,
};

static STARTED: AtomicBool = AtomicBool::new(false);

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Spawn if !STARTED.swap(true, Ordering::Relaxed) => {
            if let Err(error) = check(&bot).await {
                eprintln!("[{}] strider test failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] strider test failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => Ok(()),
    }
}

fn click(bot: &Client, strider: &EntityRef) -> eyre::Result<()> {
    bot.write_packet(ServerboundInteract {
        entity_id: strider.minecraft_id()?,
        hand: InteractionHand::MainHand,
        location: Vec3::new(0.0, 0.25, 0.0).into(),
        using_secondary_action: false,
    });
    Ok(())
}

async fn check(bot: &Client) -> eyre::Result<()> {
    nether_platform(bot).await?;
    bot.write_command_packet("fill 1 129 1 7 129 7 stone");
    bot.write_command_packet("fill 2 129 2 6 129 6 lava");
    bot.write_command_packet("tp @s 8.5 129 4.5");
    bot.write_command_packet("gamemode survival");
    bot.write_command_packet("summon strider 4.5 130 4.5");
    wait_for(bot, "no strider tracked above the lava", || {
        Ok(bot
            .nearest_entity_by::<(), With<Strider>>(|_| true)?
            .is_some())
    })
    .await?;
    let warm = bot
        .nearest_entity_by::<(), With<Strider>>(|_| true)?
        .unwrap();
    wait_for(bot, "strider did not settle on the lava", || {
        Ok((warm.position()?.y - 129.5).abs() < 0.01)
    })
    .await?;
    for _ in 0..15 {
        eyre::ensure!(
            !warm.component::<Suffocating>()?.0,
            "strider shivered in lava"
        );
        eyre::ensure!(
            (warm.position()?.y - 129.5).abs() < 0.01,
            "strider sank below the lava surface"
        );
        bot.wait_ticks(1).await;
    }

    bot.write_command_packet("summon strider 12.5 129 4.5");
    wait_for(bot, "strider on stone did not shiver", || {
        Ok(bot
            .nearest_entity_by::<&Suffocating, With<Strider>>(|state: &Suffocating| state.0)?
            .is_some())
    })
    .await?;
    let first = bot
        .nearest_entity_by::<&Suffocating, With<Strider>>(|state: &Suffocating| state.0)?
        .unwrap();
    bot.write_command_packet("give @s warped_fungus 2");
    select(bot, "minecraft:warped_fungus").await?;
    let before = first.distance_to_client()?;
    wait_for(bot, "strider did not walk towards warped fungus", || {
        Ok(first.distance_to_client()? < before - 0.5)
    })
    .await?;

    bot.write_command_packet("summon strider ~1 ~ ~1");
    wait_for(bot, "second strider on stone did not arrive", || {
        Ok(bot
            .nearest_entities_by::<&Suffocating, With<Strider>>(|state: &Suffocating| state.0)?
            .len()
            >= 2)
    })
    .await?;
    let id = first.minecraft_id()?;
    let other = bot
        .nearest_entities_by::<&Suffocating, With<Strider>>(|state: &Suffocating| state.0)?
        .into_vec()
        .into_iter()
        .find(|strider| strider.minecraft_id().is_ok_and(|other| id != other))
        .unwrap();
    click(bot, &first)?;
    click(bot, &other)?;
    wait_for(bot, "two striders fed warped fungus had no baby", || {
        Ok(bot
            .nearest_entity_by::<&AbstractAgeableBaby, With<Strider>>(
                |baby: &AbstractAgeableBaby| baby.0,
            )?
            .is_some())
    })
    .await?;
    eyre::ensure!(
        !bot.menu()?
            .slots()
            .iter()
            .any(|stack| stack.kind() == ItemKind::WarpedFungus && stack.is_present()),
        "feeding did not consume the warped fungi"
    );
    println!(
        "[{}] strider stood on lava, shivered on stone, followed warped fungus and bred",
        bot.username()
    );
    Ok(())
}
