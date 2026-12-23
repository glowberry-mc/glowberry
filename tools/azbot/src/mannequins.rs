//! Summons a mannequin with a profile and equipment, crouches it, finds it by
//! where it stands and what it saved, reads its pose out in chat and hits it.
//! After a restart it should be the same one, as hurt as it was.
use super::buckets::{wait_for, wait_for_spawn};
use azalea::{
    prelude::*,
    protocol::packets::game::{ClientboundGamePacket as Packet, s_attack::ServerboundAttack},
    registry::builtin::{EntityKind, ItemKind},
};
use eyre::Result;
use std::{collections::BTreeMap, sync::Mutex};

#[derive(Default)]
struct Seen {
    id: i32,
    uuid: String,
    /// Metadata by slot, printed.
    data: BTreeMap<u8, String>,
    gear: BTreeMap<String, String>,
    said: String,
}

static SEEN: Mutex<Option<Seen>> = Mutex::new(None);
const POSE: u8 = 6;
const HEALTH: u8 = 9;
const PROFILE: u8 = 17;
const DESCRIPTION: u8 = 19;

pub(super) async fn handle(bot: Client, event: Event, restart: bool) -> Result<()> {
    match event {
        Event::Init => {
            let done = if restart {
                check(&bot).await
            } else {
                build(&bot).await
            };
            if let Err(error) = done {
                eprintln!("[{}] mannequin failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => note(&packet),
        Event::Chat(message) => {
            if let Some(seen) = SEEN.lock().unwrap().as_mut() {
                seen.said = message.message().to_string();
            }
        }
        Event::Disconnect(_) | Event::ConnectionFailed(_) => eyre::bail!("disconnected: {event:?}"),
        _ => {}
    }
    Ok(())
}

fn note(packet: &Packet) {
    let mut guard = SEEN.lock().unwrap();
    if let Packet::AddEntity(add) = packet
        && add.entity_type == EntityKind::Mannequin
    {
        *guard = Some(Seen {
            id: add.id.0,
            uuid: add.uuid.to_string(),
            ..Seen::default()
        });
    }
    let Some(seen) = guard.as_mut() else { return };
    match packet {
        Packet::SetEntityData(data) if data.id.0 == seen.id => {
            for item in &data.packed_items.0 {
                seen.data.insert(item.index, format!("{:?}", item.value));
            }
        }
        Packet::SetEquipment(gear) if gear.entity_id.0 == seen.id => {
            for (slot, stack) in &gear.slots.slots {
                let (slot, stack) = (format!("{slot:?}"), stack.kind().to_string());
                seen.gear.insert(slot, stack);
            }
        }
        _ => {}
    }
}

async fn wait_seen(bot: &Client, what: &str, test: impl Fn(&Seen) -> bool) -> Result<()> {
    wait_for(bot, what, || {
        Ok(SEEN.lock().unwrap().as_ref().is_some_and(&test))
    })
    .await
}

async fn wait_data(bot: &Client, slot: u8, want: &str) -> Result<()> {
    wait_seen(bot, &format!("never had {want:?} in {slot}"), |seen| {
        seen.data
            .get(&slot)
            .is_some_and(|value| value.contains(want))
    })
    .await
}

async fn wait_dressed(bot: &Client) -> Result<()> {
    wait_data(bot, PROFILE, "Model").await?;
    wait_data(bot, DESCRIPTION, "Shopkeeper").await?;
    wait_data(bot, POSE, "Crouching").await?;
    wait_seen(bot, "no helmet and sword", |seen| {
        let has = |item| seen.gear.values().any(|worn| worn == item);
        has("minecraft:golden_helmet") && has("minecraft:iron_sword")
    })
    .await
}

/// Finds it by the block it stands in and the pose it saved.
async fn find(bot: &Client, item: ItemKind) -> Result<()> {
    for (z, item) in [(6, "barrier".to_owned()), (3, item.to_string())] {
        bot.write_command_packet(&format!(
            "execute as @e[x=0,y=-60,z={z},dx=0,nbt={{pose:\"crouching\"}}] run give {} {item}",
            bot.username()
        ));
    }
    wait_for(bot, &format!("missing {item}"), || {
        let slots = &bot.menu()?.slots()[9..45];
        let has = |kind| slots.iter().any(|stack| stack.kind() == kind);
        eyre::ensure!(!has(ItemKind::Barrier), "found one in an empty volume");
        Ok(has(item))
    })
    .await
}

async fn build(bot: &Client) -> Result<()> {
    wait_for_spawn(bot).await?;
    for command in [
        "gamerule spawn_mobs false",
        "tp @s 0.5 -60 0.5",
        "summon mannequin 0.5 -60 3.5 {profile:{name:\"Model\",id:[I;1,2,3,4],properties:[{name:\"textures\",value:\"e30=\"}]},description:\"Shopkeeper\",equipment:{head:{id:\"minecraft:golden_helmet\"},mainhand:{id:\"minecraft:iron_sword\"}}}",
        "data merge entity @e[type=mannequin,limit=1] {pose:\"crouching\"}",
        // The hit mustn't push it out of its block.
        "attribute @e[type=mannequin,limit=1] knockback_resistance base set 1",
    ] {
        bot.write_command_packet(command);
    }
    wait_dressed(bot).await?;
    find(bot, ItemKind::Emerald).await?;
    bot.write_command_packet("tellraw @s {nbt:\"pose\",entity:\"@e[type=mannequin]\"}");
    wait_seen(bot, "chat never said its pose", |seen| {
        seen.said.contains("crouching")
    })
    .await?;
    let entity_id = SEEN.lock().unwrap().as_ref().unwrap().id.into();
    bot.write_packet(ServerboundAttack { entity_id });
    wait_seen(bot, "the hit did nothing", hurt).await?;
    report();
    println!("Posed, found and hit a mannequin");
    Ok(())
}

async fn check(bot: &Client) -> Result<()> {
    wait_for_spawn(bot).await?;
    wait_dressed(bot).await?;
    wait_seen(bot, "it healed", hurt).await?;
    report();
    find(bot, ItemKind::Diamond).await?;
    bot.write_command_packet("kill @e[type=!player]");
    println!("The mannequin survived the restart");
    Ok(())
}

fn hurt(seen: &Seen) -> bool {
    let health = seen.data.get(&HEALTH);
    health.is_some_and(|health| health != "Float(20.0)")
}

/// The launcher checks both visits saw the same one.
fn report() {
    let guard = SEEN.lock().unwrap();
    let seen = guard.as_ref().unwrap();
    let data = [POSE, HEALTH, PROFILE, DESCRIPTION].map(|slot| &seen.data[&slot]);
    println!("Mannequin {} {data:?} {:?}", seen.uuid, seen.gear);
}
