//! Places a stand by hand, dresses it, checks it after a restart, takes a
//! boot back and knocks it over. A dispenser places and dresses another.
use super::buckets::{select, wait_for, wait_for_spawn};
use azalea::{
    BlockPos, Vec3,
    core::{direction::Direction, entity_id::MinecraftEntityId},
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket as Packet,
        s_attack::ServerboundAttack,
        s_interact::{InteractionHand, ServerboundInteract},
    },
    registry::builtin::{EntityKind, ItemKind},
};
use eyre::Result;
use std::{
    collections::HashMap,
    sync::{Mutex, MutexGuard},
};

#[derive(Default)]
struct Stand {
    id: MinecraftEntityId,
    uuid: String,
    worn: HashMap<u8, String>,
    gone: bool,
}

/// Every stand the server has shown, by the block it stands in.
static STANDS: Mutex<Option<HashMap<(i32, i32), Stand>>> = Mutex::new(None);
const PLACED: (i32, i32) = (0, 3);
const DISPENSED: (i32, i32) = (4, 3);
const BOOTS: u8 = 2;
const HEAD: u8 = 5;

fn stands() -> MutexGuard<'static, Option<HashMap<(i32, i32), Stand>>> {
    let mut stands = STANDS.lock().unwrap();
    stands.get_or_insert_default();
    stands
}

pub(super) async fn handle(bot: Client, event: Event, restart: bool) -> Result<()> {
    match event {
        Event::Init => {
            let done = if restart {
                knock_over(&bot).await
            } else {
                dress(&bot).await
            };
            if let Err(error) = done {
                eprintln!("[{}] armour stands failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => note(&packet),
        Event::Disconnect(_) | Event::ConnectionFailed(_) => eyre::bail!("disconnected: {event:?}"),
        _ => {}
    }
    Ok(())
}

fn note(packet: &Packet) {
    let mut guard = stands();
    let stands = guard.as_mut().unwrap();
    match packet {
        Packet::AddEntity(add) if add.entity_type == EntityKind::ArmorStand => {
            let cell = (add.position.x.floor() as i32, add.position.z.floor() as i32);
            stands.insert(
                cell,
                Stand {
                    id: add.id,
                    uuid: add.uuid.to_string(),
                    ..Default::default()
                },
            );
        }
        Packet::SetEquipment(gear) => {
            if let Some(stand) = stands.values_mut().find(|s| s.id == gear.entity_id) {
                for (slot, stack) in &gear.slots.slots {
                    let name = stack.kind().to_string();
                    stand.worn.insert(*slot as u8, name);
                }
            }
        }
        Packet::RemoveEntities(gone) => {
            for stand in stands.values_mut() {
                stand.gone |= gone.entity_ids.contains(&stand.id);
            }
        }
        _ => {}
    }
}

async fn wait_worn(bot: &Client, cell: (i32, i32), slot: u8, item: ItemKind) -> Result<()> {
    wait_for(bot, &format!("{cell:?} never wore {item}"), || {
        let guard = stands();
        let stand = guard.as_ref().unwrap().get(&cell);
        Ok(stand.is_some_and(|s| s.worn.get(&slot) == Some(&item.to_string())))
    })
    .await
}

/// Uses the held item on a stand at a height above its feet.
fn touch(bot: &Client, cell: (i32, i32), height: f64) {
    bot.write_packet(ServerboundInteract {
        entity_id: stands().as_ref().unwrap()[&cell].id,
        hand: InteractionHand::MainHand,
        location: Vec3::new(0., height, 0.).into(),
        using_secondary_action: false,
    });
}

async fn has(bot: &Client, item: &str) -> Result<()> {
    wait_for(bot, &format!("missing {item}"), || {
        let menu = bot.menu()?;
        Ok(menu.slots()[9..45]
            .iter()
            .any(|stack| stack.kind().to_string() == item))
    })
    .await
}

async fn dress(bot: &Client) -> Result<()> {
    wait_for_spawn(bot).await?;
    for command in [
        "gamerule spawn_mobs false",
        "tp @s 0.5 -60 0.5",
        "give @s armor_stand",
        "give @s iron_helmet",
        "give @s golden_boots",
    ] {
        bot.write_command_packet(command);
    }
    let slot = select(bot, "minecraft:armor_stand").await?;
    let (x, z) = PLACED;
    super::farm::click(bot, BlockPos::new(x, -61, z), Direction::Up, 1);
    wait_for(bot, "the stand was not placed", || {
        Ok(
            bot.menu()?.slots()[slot].is_empty()
                && stands().as_ref().unwrap().contains_key(&PLACED),
        )
    })
    .await?;
    for (item, slot, kind) in [
        ("minecraft:iron_helmet", HEAD, ItemKind::IronHelmet),
        ("minecraft:golden_boots", BOOTS, ItemKind::GoldenBoots),
    ] {
        select(bot, item).await?;
        touch(bot, PLACED, 1.);
        wait_worn(bot, PLACED, slot, kind).await?;
    }

    // The second item goes on the stand that the first one placed.
    let (x, z) = DISPENSED;
    let power = format!("{x} -59 {}", z + 1);
    for item in ["armor_stand", "diamond_helmet"] {
        bot.write_command_packet(&format!(
            "setblock {x} -60 {} dispenser[facing=north]{{Items:[{{Slot:0b,id:\"{item}\",count:1}}]}}",
            z + 1
        ));
        bot.write_command_packet(&format!("setblock {power} redstone_block"));
        wait_for(bot, "the dispenser placed no stand", || {
            Ok(stands().as_ref().unwrap().contains_key(&DISPENSED))
        })
        .await?;
        bot.wait_ticks(10).await;
        bot.write_command_packet(&format!("setblock {power} air"));
        bot.write_command_packet(&format!("setblock {x} -60 {} air", z + 1));
        bot.wait_ticks(4).await;
    }
    wait_worn(bot, DISPENSED, HEAD, ItemKind::DiamondHelmet).await?;
    report("Dressed");
    Ok(())
}

async fn knock_over(bot: &Client) -> Result<()> {
    wait_for_spawn(bot).await?;
    wait_worn(bot, PLACED, HEAD, ItemKind::IronHelmet).await?;
    wait_worn(bot, PLACED, BOOTS, ItemKind::GoldenBoots).await?;
    wait_worn(bot, DISPENSED, HEAD, ItemKind::DiamondHelmet).await?;
    report("Found");

    // An empty hand near the feet takes the boots back.
    bot.write_command_packet("clear @s");
    bot.set_selected_hotbar_slot(0);
    bot.wait_ticks(5).await;
    touch(bot, PLACED, 0.2);
    wait_worn(bot, PLACED, BOOTS, ItemKind::Air).await?;
    has(bot, "minecraft:golden_boots").await?;

    let stand = stands().as_ref().unwrap()[&PLACED].id;
    // Together, as a busy client can let the second one come too late.
    for _ in 0..2 {
        bot.write_packet(ServerboundAttack { entity_id: stand });
    }
    wait_for(bot, "two quick hits left the stand up", || {
        Ok(stands().as_ref().unwrap()[&PLACED].gone)
    })
    .await?;
    bot.write_command_packet("tp @s 0.5 -60 3.5");
    has(bot, "minecraft:armor_stand").await?;
    has(bot, "minecraft:iron_helmet").await?;
    println!("Stands kept their armour over the restart and one broke into its drops");
    Ok(())
}

fn report(what: &str) {
    let guard = stands();
    let mut uuids: Vec<_> = guard.as_ref().unwrap().values().map(|s| &s.uuid).collect();
    uuids.sort();
    println!("{what} stands {uuids:?}");
}
