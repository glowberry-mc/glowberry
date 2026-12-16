//! Follow the three bottles from a water source to three different deliveries.
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use azalea::{
    BlockPos,
    core::direction::Direction,
    ecs::query::With,
    entity::metadata::{AreaEffectCloud, EffectParticles, Pig, Radius},
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket,
        s_interact::InteractionHand,
        s_use_item::ServerboundUseItem,
        s_use_item_on::{BlockHit, ServerboundUseItemOn},
    },
    registry::{
        builtin::{MobEffect, Potion},
        item::{ItemStack, components::PotionContents},
        registry_holder::particle::Particle,
    },
};
use azalea_inventory::operations::{ClickOperation, PickupClick, QuickMoveClick};

use super::buckets::{select, wait_for, wait_for_spawn};

pub(super) async fn handle(bot: Client, event: Event, drank: Arc<AtomicBool>) -> eyre::Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = check(&bot, &drank).await {
                eprintln!("Brewing failed: {error:#}");
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => {
            if let ClientboundGamePacket::UpdateMobEffect(effect) = &*packet
                && effect.mob_effect == MobEffect::Speed
                && effect.data.amplifier == 0
                && effect.data.duration == 3600
            {
                drank.store(true, Ordering::Relaxed);
            }
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("Brewing failed: {event:?}");
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

fn contents(stack: &ItemStack) -> Option<Potion> {
    stack.get_component::<PotionContents>()?.potion
}

async fn check(bot: &Client, drank: &AtomicBool) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    bot.write_command_packet("gamerule spawn_mobs false");
    let feet = bot.position()?.to_block_pos_floor();
    let ground = BlockPos::new(feet.x - 2, feet.y - 1, feet.z);
    let stand = BlockPos::new(ground.x, ground.y + 1, ground.z);
    bot.write_command_packet("setblock ~2 ~-1 ~ water");
    for item in [
        "brewing_stand",
        "glass_bottle 3",
        "blaze_powder",
        "nether_wart",
        "sugar",
        "gunpowder",
        "dragon_breath",
    ] {
        bot.write_command_packet(&format!("give @s {item}"));
    }
    select(bot, "minecraft:brewing_stand").await?;
    let mut location = ground.center();
    location.y += 0.5;
    bot.write_packet(ServerboundUseItemOn {
        hand: InteractionHand::MainHand,
        block_hit: BlockHit {
            block_pos: ground,
            direction: Direction::Up,
            location,
            inside: false,
            world_border: false,
        },
        seq: 1,
    });
    let use_item = |seq, yaw, pitch| {
        bot.write_packet(ServerboundUseItem {
            hand: InteractionHand::MainHand,
            seq,
            y_rot: yaw,
            x_rot: pitch,
        });
    };
    for filled in 1..=3 {
        select(bot, "minecraft:glass_bottle").await?;
        use_item(filled + 1, -90.0, 45.0);
        wait_for(bot, "water bottle missing", || {
            Ok(bot
                .menu()?
                .slots()
                .iter()
                .filter(|s| contents(s) == Some(Potion::Water))
                .count()
                == filled as usize)
        })
        .await?;
    }
    bot.look_at(stand.center());
    let menu = bot
        .open_container_at(stand)
        .await?
        .ok_or_else(|| eyre::eyre!("stand did not open"))?;
    let slots = || menu.slots().ok_or_else(|| eyre::eyre!("stand closed"));
    let insert = |target, item| -> eyre::Result<()> {
        let slots = slots()?;
        let from = (5..slots.len())
            .find(|&i| slots[i].kind().to_string() == item)
            .ok_or_else(|| eyre::eyre!("missing {item}"))?;
        for slot in [u16::try_from(from)?, target] {
            menu.click(ClickOperation::Pickup(PickupClick::Left {
                slot: Some(slot),
            }));
        }
        Ok(())
    };
    for i in 0..3 {
        insert(i, "minecraft:potion")?;
        wait_for(bot, "water bottle did not enter the stand", || {
            Ok(contents(&slots()?[usize::from(i)]) == Some(Potion::Water))
        })
        .await?;
    }
    insert(4, "minecraft:blaze_powder")?;
    for (ingredient, bottle, potion, first) in [
        (
            "minecraft:nether_wart",
            "minecraft:potion",
            Potion::Awkward,
            0,
        ),
        ("minecraft:sugar", "minecraft:potion", Potion::Swiftness, 0),
        (
            "minecraft:gunpowder",
            "minecraft:splash_potion",
            Potion::Swiftness,
            1,
        ),
        (
            "minecraft:dragon_breath",
            "minecraft:lingering_potion",
            Potion::Swiftness,
            2,
        ),
    ] {
        insert(3, ingredient)?;
        let mut complete = false;
        for _ in 0..110 {
            bot.wait_ticks(5).await;
            let slots = slots()?;
            if slots[first..3]
                .iter()
                .all(|s| s.kind().to_string() == bottle && contents(s) == Some(potion))
            {
                complete = true;
                break;
            }
        }
        eyre::ensure!(complete, "{ingredient} did not brew {bottle} {potion:?}");
        println!("Brewed {} {bottle} {potion:?}", 3 - first);
        if potion == Potion::Swiftness {
            menu.click(ClickOperation::QuickMove(QuickMoveClick::Left {
                slot: first as u16,
            }));
            wait_for(bot, "brewed bottle did not leave the stand", || {
                Ok(!slots()?[first].is_present())
            })
            .await?;
        }
    }
    eyre::ensure!(
        slots()?[3].kind().to_string() == "minecraft:glass_bottle",
        "missing dragon breath remainder"
    );
    drop(menu);
    bot.wait_ticks(5).await;
    select(bot, "minecraft:potion").await?;
    use_item(6, 0.0, 0.0);
    wait_for(bot, "missing Speed packet after drinking", || {
        Ok(drank.load(Ordering::Relaxed))
    })
    .await?;
    println!("Drank swiftness and received 3600 ticks of Speed");
    for (seq, bottle) in [
        (7, "minecraft:splash_potion"),
        (8, "minecraft:lingering_potion"),
    ] {
        bot.write_command_packet("summon pig ~ ~ ~1.5 {NoAI:1b}");
        select(bot, bottle).await?;
        wait_for(bot, "missing pig", || {
            Ok(bot.nearest_entity_by::<(), With<Pig>>(|_| true)?.is_some())
        })
        .await?;
        let pig = bot.nearest_entity_by::<(), With<Pig>>(|_| true)?.unwrap();
        eyre::ensure!(
            pig.component::<EffectParticles>()?.0.is_empty(),
            "pig already affected"
        );
        use_item(seq, 0.0, 90.0);
        if seq == 8 {
            wait_for(bot, "missing lingering cloud", || {
                Ok(bot
                    .nearest_entity_by::<&Radius, With<AreaEffectCloud>>(|r: &Radius| r.0 > 1.0)?
                    .is_some())
            })
            .await?;
        }
        wait_for(bot, "pig did not receive Speed", || {
            Ok(pig.component::<EffectParticles>()?.0.iter().any(|particle| {
                matches!(&particle.0, Particle::EntityEffect(effect)
                    if [effect.color.red(), effect.color.green(), effect.color.blue()] == [0x33, 0xeb, 0xff])
            }))
        })
        .await?;
        println!("{bottle} gave the pig Speed");
        bot.write_command_packet("kill @e[type=pig]");
        bot.wait_ticks(30).await;
    }
    Ok(())
}
