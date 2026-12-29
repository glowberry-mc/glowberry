//! Edits a pig, an open chest and a storage with `/data`, sets slots with
//! `/item` and empties them with `/clear`. Then it tunes, turns, seats, hurts
//! and enchants with the entity commands. The storage and an attribute are
//! read again after a restart.
use super::{
    buckets::{wait_for, wait_for_spawn},
    storage::open,
};
use azalea::{
    BlockPos, Vec3,
    entity::EntityDataValue,
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket as Packet, c_entity_position_sync::PositionPath,
    },
    registry::builtin::{Attribute, EntityKind, ItemKind},
};
use eyre::Result;
use std::sync::Mutex;

struct Pig {
    id: i32,
    glows: bool,
    name: String,
    at: Vec3,
}

static PIG: Mutex<Option<Pig>> = Mutex::new(None);
/// What the entity commands sent: a changed base, who sits on the pig, a turn
/// and a swing.
static BASE: Mutex<Option<f64>> = Mutex::new(None);
static ABOARD: Mutex<usize> = Mutex::new(0);
static TURN: Mutex<Option<[f32; 2]>> = Mutex::new(None);
static SWUNG: Mutex<bool> = Mutex::new(false);
const CHEST: BlockPos = BlockPos { x: 2, y: -60, z: 0 };

pub(super) async fn handle(bot: Client, event: Event, restart: bool) -> Result<()> {
    match event {
        Event::Init => {
            let done = if restart {
                check(&bot).await
            } else {
                edit(&bot).await
            };
            if let Err(error) = done {
                eprintln!("[{}] data failed: {error:#}", bot.username());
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
    let mut pig = PIG.lock().unwrap();
    match packet {
        Packet::AddEntity(add) if add.entity_type == EntityKind::Pig => {
            *pig = Some(Pig {
                id: add.id.0,
                glows: false,
                name: String::new(),
                at: add.position,
            });
        }
        Packet::SetEntityData(data) => {
            let Some(pig) = pig.as_mut().filter(|pig| pig.id == data.id.0) else {
                return;
            };
            for item in &data.packed_items.0 {
                match (&item.value, item.index) {
                    (EntityDataValue::Byte(flags), 0) => pig.glows = flags & 0x40 != 0,
                    (EntityDataValue::OptionalFormattedText(name), 2) => {
                        pig.name = name.as_ref().map(ToString::to_string).unwrap_or_default();
                    }
                    _ => {}
                }
            }
        }
        Packet::UpdateAttributes(update) => {
            let health = update
                .values
                .iter()
                .find(|v| v.attribute == Attribute::MaxHealth);
            if let Some(health) = health {
                *BASE.lock().unwrap() = Some(health.base);
            }
        }
        Packet::SetPassengers(seats) if pig.as_ref().is_some_and(|p| p.id == seats.vehicle.0) => {
            *ABOARD.lock().unwrap() = seats.passengers.len();
        }
        Packet::PlayerRotation(turn) => {
            *TURN.lock().unwrap() = Some([turn.y_rot, turn.x_rot]);
        }
        Packet::SwingAnimation(swing)
            if pig.as_ref().is_some_and(|p| p.id == swing.entity_id.0) =>
        {
            *SWUNG.lock().unwrap() = true;
        }
        Packet::EntityPositionSync(sync) => {
            if let Some(pig) = pig.as_mut().filter(|pig| pig.id == sync.id.0)
                && let PositionPath::Linear(at) = sync.position
            {
                pig.at = at;
            }
        }
        _ => {}
    }
}

async fn pig(bot: &Client, what: &str, test: impl Fn(&Pig) -> bool) -> Result<()> {
    wait_for(bot, what, || {
        Ok(PIG.lock().unwrap().as_ref().is_some_and(&test))
    })
    .await
}

/// Waits for exactly this many of an item in the bot's own slots.
async fn holds(bot: &Client, item: ItemKind, count: i32) -> Result<()> {
    wait_for(bot, &format!("never held {count} {item}"), || {
        let slots = bot.menu()?.slots();
        let held = slots[5..46].iter().filter(|stack| stack.kind() == item);
        Ok(held.map(|stack| stack.count()).sum::<i32>() == count)
    })
    .await
}

fn run(bot: &Client, commands: &[&str]) {
    for command in commands {
        bot.write_command_packet(command);
    }
}

async fn edit(bot: &Client) -> Result<()> {
    wait_for_spawn(bot).await?;
    run(
        bot,
        &[
            "gamerule spawn_mobs false",
            "tp @s 0.5 -60 0.5",
            "clear @s",
            "summon pig 4.5 -60 4.5 {Tags:[\"p\"],NoAI:1b}",
        ],
    );
    pig(bot, "no pig", |_| true).await?;
    run(
        bot,
        &[
            "data merge entity @n[tag=p] {Glowing:1b,CustomName:{text:\"Hamlet\"}}",
            "data modify entity @n[tag=p] Pos[0] set value -8.5d",
        ],
    );
    pig(bot, "the pig wasn't edited", |pig| {
        pig.glows && pig.name == "Hamlet" && (pig.at.x + 8.5).abs() < 0.01
    })
    .await?;
    println!("Pig named, lit and moved");

    run(
        bot,
        &[
            "item replace entity @s hotbar.0 with diamond 3",
            "item replace entity @s armor.head with iron_helmet",
            "item replace entity @s weapon.offhand with shield",
            "setblock 2 -60 0 chest",
        ],
    );
    holds(bot, ItemKind::Diamond, 3).await?;
    holds(bot, ItemKind::IronHelmet, 1).await?;
    holds(bot, ItemKind::Shield, 1).await?;
    let chest = open(bot, CHEST).await?;
    run(
        bot,
        &["data merge block 2 -60 0 {Items:[{Slot:4b,id:\"emerald\",count:9}]}"],
    );
    wait_for(bot, "the open chest never filled", || {
        let slots = chest.contents();
        Ok(
            slots
                .is_some_and(|slots| slots[4].kind() == ItemKind::Emerald && slots[4].count() == 9),
        )
    })
    .await?;
    chest.shift_click(4_usize);
    bot.wait_ticks(4).await;
    chest.close();
    holds(bot, ItemKind::Emerald, 9).await?;
    println!("Slots set and an open chest filled and emptied");

    run(
        bot,
        &[
            "data modify storage bot:kit name set value \"Kit\"",
            "data modify storage bot:kit sum set compute default integer {type:\"add\",inputs:[2,3]}",
            "data modify storage bot:kit list append from entity @s SelectedItem.count",
            "execute if data storage bot:kit {name:\"Kit\",sum:5,list:[3]} run give @s gold_ingot",
            "clear @s diamond 2",
        ],
    );
    holds(bot, ItemKind::GoldIngot, 1).await?;
    holds(bot, ItemKind::Diamond, 1).await?;
    run(bot, &["clear @s"]);
    wait_for(bot, "slots weren't cleared", || {
        Ok(bot.menu()?.slots()[1..46]
            .iter()
            .all(|stack| stack.is_empty()))
    })
    .await?;
    println!("Storage written and slots cleared");
    command_entities(bot).await
}

async fn command_entities(bot: &Client) -> Result<()> {
    run(
        bot,
        &[
            "attribute @s max_health base set 30",
            "attribute @s max_health modifier add bot:more 4 add_value",
            "effect give @s instant_health 1 5 true",
        ],
    );
    wait_for(bot, "health never rose to 34", || {
        Ok(*BASE.lock().unwrap() == Some(30.) && bot.health()? == 34.)
    })
    .await?;
    run(bot, &["damage @s 4 magic"]);
    wait_for(bot, "damage never landed", || Ok(bot.health()? == 30.)).await?;
    // Too much health for the new maximum is lost.
    run(
        bot,
        &[
            "attribute @s max_health modifier remove bot:more",
            "attribute @s max_health base set 24",
        ],
    );
    wait_for(bot, "health stayed above its maximum", || {
        Ok(bot.health()? == 24.)
    })
    .await?;

    run(bot, &["rotate @s 90 20"]);
    wait_for(bot, "never turned", || {
        Ok(*TURN.lock().unwrap() == Some([90., 20.]))
    })
    .await?;
    run(bot, &["swing @n[tag=p]", "ride @s mount @n[tag=p]"]);
    wait_for(bot, "never sat on the pig", || {
        Ok(*ABOARD.lock().unwrap() == 1 && *SWUNG.lock().unwrap())
    })
    .await?;
    run(bot, &["ride @s dismount"]);
    wait_for(bot, "never got off the pig", || {
        Ok(*ABOARD.lock().unwrap() == 0)
    })
    .await?;

    run(
        bot,
        &[
            "item replace entity @s weapon with diamond_sword",
            "enchant @s sharpness 3",
            "execute if data entity @s SelectedItem.components.\"minecraft:enchantments\"{\"minecraft:sharpness\":3} run give @s emerald",
            "execute store result storage bot:kit computed int 1 run compute default integer {type:\"add\",inputs:[20,22]}",
            "execute if data storage bot:kit {computed:42} run give @s emerald",
        ],
    );
    holds(bot, ItemKind::Emerald, 2).await?;
    println!("Attributes, damage, turns, seats, enchanting and sums checked");
    Ok(())
}

async fn check(bot: &Client) -> Result<()> {
    wait_for_spawn(bot).await?;
    run(
        bot,
        &[
            "execute if data storage bot:kit {name:\"Kit\",sum:5} if data entity @n[tag=p] {Glowing:1b} if data entity @s attributes[{id:\"minecraft:max_health\",base:24d}] run give @s nether_star",
        ],
    );
    holds(bot, ItemKind::NetherStar, 1).await?;
    println!("Storage, the edited pig and an attribute survived restart");
    Ok(())
}
