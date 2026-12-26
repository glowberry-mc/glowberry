//! Takes a ram from a goat, watches a fox pick something up, brushes an
//! armadillo and sits a panda down to a meal. Finds the goat, the fox and the
//! panda as they were after a restart.
use std::{collections::HashMap, sync::Mutex};

use azalea::{
    EntityRef,
    ecs::query::With,
    entity::metadata::{
        Armadillo, Fox, Goat, HasLeftHorn, HasRightHorn, HiddenGene, Item, ItemItem, Panda,
        PandaFlags,
    },
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket as Packet, s_player_input::ServerboundPlayerInput,
    },
    registry::builtin::ItemKind,
};
use eyre::{Result, ensure};

use super::{
    buckets::{select, visit_plot, wait_for, wait_for_spawn},
    ride::interact,
    spider::summoned,
};

/// A panda's hidden gene and the flag for one that sits. This Azalea reads the
/// main gene as if it were the flags.
const WEAK: u8 = 5;
const SITTING: u8 = 8;

/// What each mob was last seen to hold in its first slot, by network id.
static HELD: Mutex<Option<HashMap<i32, ItemKind>>> = Mutex::new(None);

pub(super) async fn handle(bot: Client, event: Event, restart: bool) -> Result<()> {
    match event {
        Event::Init => {
            let done = if restart {
                find(&bot).await
            } else {
                meet(&bot).await
            };
            if let Err(error) = done {
                eprintln!("Goats and foxes failed: {error:#}");
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => {
            if let Packet::SetEquipment(p) = &*packet {
                let mut held = HELD.lock().unwrap();
                for (slot, stack) in &p.slots.slots {
                    if format!("{slot:?}") == "Mainhand" {
                        let held = held.get_or_insert_default();
                        held.insert(p.entity_id.0, stack.kind());
                    }
                }
            }
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("Goats and foxes failed: {event:?}");
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

fn carries_emerald(fox: &EntityRef) -> Result<bool> {
    let id = fox.minecraft_id()?.0;
    let held = HELD.lock().unwrap();
    Ok(held.as_ref().and_then(|held| held.get(&id)) == Some(&ItemKind::Emerald))
}

/// Foxes keep away from anyone who isn't sneaking.
fn sneak(bot: &Client) {
    bot.write_packet(ServerboundPlayerInput {
        shift: true,
        ..Default::default()
    });
}

async fn wait_longer(
    bot: &Client,
    message: &str,
    mut done: impl FnMut() -> Result<bool>,
) -> Result<()> {
    for _ in 0..6 {
        if wait_for(bot, message, &mut done).await.is_ok() {
            return Ok(());
        }
    }
    eyre::bail!("{message}")
}

async fn meet(bot: &Client) -> Result<()> {
    wait_for_spawn(bot).await?;
    bot.write_command_packet("gamerule spawn_mobs false");
    visit_plot(bot, 96, 40).await?;
    wait_for(bot, "It never got to the plot", || {
        Ok(bot.position()?.x > 95. && bot.position()?.z < 41.)
    })
    .await?;
    // Nothing hurts a player for their first three seconds.
    bot.wait_ticks(60).await;
    let (before, health) = (bot.position()?, bot.health()?);
    let ready = "{HasLeftHorn:0b,Brain:{memories:{'minecraft:ram_cooldown_ticks':{value:30}}}}";
    let [x, y, z] = [before.x, before.y, before.z + 6.];
    // A stroll first could take it out of line, so a cage holds it until it is
    // about ready.
    let cage = |block| {
        let [west, north] = [x, z].map(|n| n.floor() as i32 - 1);
        let (east, south) = (west + 2, north + 2);
        bot.write_command_packet(&format!(
            "fill {west} -60 {north} {east} -58 {south} {block}"
        ));
    };
    cage("glass hollow");
    let goat = summoned::<Goat>(bot, &format!("summon goat {x} {y} {z} {ready}")).await?;
    ensure!(!**goat.component::<HasLeftHorn>()?, "it has both horns");
    bot.wait_ticks(20).await;
    cage("air");
    let mut hurt = false;
    wait_longer(bot, "The goat never rammed", || {
        let at = bot.position()?;
        // It heals again on the way.
        hurt |= bot.health()? < health;
        Ok(hurt && (at.x - before.x).hypot(at.z - before.z) > 1.)
    })
    .await?;
    println!("A goat rammed the bot off its feet");

    sneak(bot);
    bot.wait_ticks(2).await;
    let at = bot.position()?;
    let fox = summoned::<Fox>(
        bot,
        &format!("summon fox {} {y} {} {{CanPickUpLoot:1b}}", at.x + 8., at.z),
    )
    .await?;
    let emerald = "{Item:{id:'minecraft:emerald'}}";
    bot.write_command_packet(&format!(
        "summon item {} {y} {} {emerald}",
        at.x + 8.,
        at.z + 5.
    ));
    // It may sit down first.
    wait_longer(bot, "The fox left the emerald", || carries_emerald(&fox)).await?;
    println!("A fox fetched an emerald and carries it");

    let at = bot.position()?;
    bot.write_command_packet("give @s brush");
    select(bot, "minecraft:brush").await?;
    // It stays out of its shell for somebody who sneaks up to it.
    let still = "{attributes:[{id:'minecraft:movement_speed',base:0.0d}]}";
    let summon = format!("summon armadillo {} {y} {} {still}", at.x, at.z - 2.);
    let armadillo = summoned::<Armadillo>(bot, &summon).await?;
    interact(bot, &armadillo)?;
    wait_for(bot, "No scute", || {
        let scute = |stack: &ItemItem| stack.0.kind() == ItemKind::ArmadilloScute;
        let dropped = bot.nearest_entity_by::<&ItemItem, With<Item>>(scute)?;
        let mut kept = bot.menu()?.slots().into_iter().map(|stack| stack.kind());
        Ok(dropped.is_some() || kept.any(|kind| kind == ItemKind::ArmadilloScute))
    })
    .await?;
    println!("Brushed a scute off an armadillo");

    let panda = summoned::<Panda>(
        bot,
        &format!(
            "summon panda {} {y} {} {{MainGene:normal,HiddenGene:weak,CanPickUpLoot:1b}}",
            at.x - 6.,
            at.z
        ),
    )
    .await?;
    // Food that is there before it has touched the ground leaves it standing.
    bot.wait_ticks(20).await;
    let bamboo = "{Item:{id:'minecraft:bamboo',count:16}}";
    bot.write_command_packet(&format!(
        "summon item {} {y} {} {bamboo}",
        at.x - 6.,
        at.z - 3.
    ));
    wait_longer(bot, "The panda never sat down to eat", || {
        Ok(**panda.component::<PandaFlags>()? & SITTING != 0)
    })
    .await?;
    println!("A panda sat down with its bamboo");
    Ok(())
}

async fn find(bot: &Client) -> Result<()> {
    wait_for_spawn(bot).await?;
    sneak(bot);
    wait_for(bot, "They were lost over the restart", || {
        let goat = bot.nearest_entity_by::<(), With<Goat>>(|_: ()| true)?;
        let fox = bot.nearest_entity_by::<(), With<Fox>>(|_: ()| true)?;
        let panda = bot.nearest_entity_by::<(), With<Panda>>(|_: ()| true)?;
        let (Some(goat), Some(fox), Some(panda)) = (goat, fox, panda) else {
            return Ok(false);
        };
        let horns = (
            **goat.component::<HasLeftHorn>()?,
            **goat.component::<HasRightHorn>()?,
        );
        let weak = **panda.component::<HiddenGene>()? == WEAK;
        Ok(horns == (false, true) && weak && carries_emerald(&fox)?)
    })
    .await?;
    println!("Found the goat with one horn and the fox with its emerald after the restart");
    println!("Found the panda and its hidden gene after the restart");
    Ok(())
}
