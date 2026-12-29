//! Summons a display of each kind, edits, moves and mounts them, clicks an
//! interaction and reads who did it, builds at a marker, and looks for them
//! all again after a restart.
use super::buckets::{wait_for, wait_for_spawn};
use azalea::{
    Vec3,
    entity::EntityDataValue,
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket as Packet,
        c_entity_position_sync::PositionPath,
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

struct Seen {
    id: i32,
    uuid: String,
    at: Vec3,
    /// Metadata by slot, printed.
    data: HashMap<u8, String>,
    riders: Vec<i32>,
}

/// The newest entity of each kind the server has shown.
static SEEN: Mutex<Option<HashMap<EntityKind, Seen>>> = Mutex::new(None);
const KINDS: [EntityKind; 4] = [
    EntityKind::BlockDisplay,
    EntityKind::ItemDisplay,
    EntityKind::TextDisplay,
    EntityKind::Interaction,
];
const SCALE: u8 = 12;
const CONTENT: u8 = 23;

fn seen() -> MutexGuard<'static, Option<HashMap<EntityKind, Seen>>> {
    let mut seen = SEEN.lock().unwrap();
    seen.get_or_insert_default();
    seen
}

pub(super) async fn handle(bot: Client, event: Event, restart: bool) -> Result<()> {
    match event {
        Event::Init => {
            let done = if restart {
                check(&bot).await
            } else {
                build(&bot).await
            };
            if let Err(error) = done {
                eprintln!("[{}] displays failed: {error:#}", bot.username());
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
    let mut guard = seen();
    let seen = guard.as_mut().unwrap();
    match packet {
        Packet::AddEntity(add) => {
            let entity = Seen {
                id: add.id.0,
                uuid: add.uuid.to_string(),
                at: add.position,
                data: HashMap::new(),
                riders: Vec::new(),
            };
            seen.insert(add.entity_type, entity);
        }
        Packet::SetEntityData(data) => {
            if let Some(entity) = seen.values_mut().find(|e| e.id == data.id.0) {
                for item in &data.packed_items.0 {
                    let value = match &item.value {
                        EntityDataValue::FormattedText(text) => text.to_string(),
                        EntityDataValue::BlockState(state) => {
                            azalea::registry::builtin::BlockKind::from(*state).to_string()
                        }
                        EntityDataValue::ItemStack(stack) => stack.kind().to_string(),
                        EntityDataValue::Vector3(at) => format!("{} {} {}", at.x, at.y, at.z),
                        other => format!("{other:?}"),
                    };
                    entity.data.insert(item.index, value);
                }
            }
        }
        Packet::EntityPositionSync(sync) => {
            if let Some(entity) = seen.values_mut().find(|e| e.id == sync.id.0)
                && let PositionPath::Linear(at) = sync.position
            {
                entity.at = at;
            }
        }
        Packet::SetPassengers(seats) => {
            if let Some(entity) = seen.values_mut().find(|e| e.id == seats.vehicle.0) {
                entity.riders = seats.passengers.iter().map(|id| id.0).collect();
            }
        }
        _ => {}
    }
}

async fn wait_data(bot: &Client, kind: EntityKind, slot: u8, want: &str) -> Result<()> {
    wait_for(bot, &format!("{kind} never had {want:?} in {slot}"), || {
        let guard = seen();
        let entity = guard.as_ref().unwrap().get(&kind);
        Ok(entity.is_some_and(|e| e.data.get(&slot).is_some_and(|value| value == want)))
    })
    .await
}

async fn has(bot: &Client, item: ItemKind) -> Result<()> {
    wait_for(bot, &format!("missing {item}"), || {
        Ok(bot.menu()?.slots()[9..45]
            .iter()
            .any(|stack| stack.kind() == item))
    })
    .await
}

async fn wait_contents(bot: &Client, scale: &str) -> Result<()> {
    wait_data(
        bot,
        EntityKind::BlockDisplay,
        CONTENT,
        "minecraft:gold_block",
    )
    .await?;
    wait_data(bot, EntityKind::BlockDisplay, SCALE, scale).await?;
    wait_data(bot, EntityKind::ItemDisplay, CONTENT, "minecraft:diamond").await?;
    wait_data(bot, EntityKind::TextDisplay, CONTENT, "Hello alice").await?;
    wait_for(bot, "no interaction", || {
        Ok(seen()
            .as_ref()
            .unwrap()
            .contains_key(&EntityKind::Interaction))
    })
    .await
}

async fn build(bot: &Client) -> Result<()> {
    wait_for_spawn(bot).await?;
    for command in [
        "gamerule spawn_mobs false",
        "tp @s 0.5 -60 0.5",
        "summon block_display 2.5 -60 3.5 {block_state:\"gold_block\"}",
        "summon item_display 0.5 -59 3.5 {item:{id:\"diamond\"},billboard:\"center\"}",
        "summon text_display 0.5 -58 3.5 {text:[\"Hello \",{selector:\"@p\"}],background:0}",
        "summon interaction 0.5 -60 2.5 {width:1.5f,height:2f,response:1b}",
        "summon marker 4.5 -60 3.5 {data:{kept:1b}}",
    ] {
        bot.write_command_packet(command);
    }
    wait_data(bot, EntityKind::TextDisplay, CONTENT, "Hello alice").await?;

    bot.write_command_packet(
        "data merge entity @e[type=block_display,limit=1] {start_interpolation:0,interpolation_duration:20,transformation:{scale:[2f,3f,2f]}}",
    );
    wait_contents(bot, "2 3 2").await?;
    report();
    bot.write_command_packet("tp @e[type=block_display] 2.5 -60 6.5");
    wait_for(bot, "the block display to move", || {
        Ok(seen().as_ref().unwrap()[&EntityKind::BlockDisplay].at == Vec3::new(2.5, -60., 6.5))
    })
    .await?;

    let entity_id = seen().as_ref().unwrap()[&EntityKind::Interaction].id.into();
    bot.write_packet(ServerboundInteract {
        entity_id,
        hand: InteractionHand::MainHand,
        location: Vec3::new(0., 1., 0.).into(),
        using_secondary_action: false,
    });
    super::input_barrier(bot).await?;
    bot.write_command_packet("execute as @e[type=interaction] on target run give @s emerald");
    has(bot, ItemKind::Emerald).await?;
    bot.write_packet(ServerboundAttack { entity_id });
    super::input_barrier(bot).await?;
    bot.write_command_packet(
        "execute as @e[type=interaction] on attacker run give @s amethyst_shard",
    );
    has(bot, ItemKind::AmethystShard).await?;

    // A label riding a mob, the way packs hang a name over one.
    bot.write_command_packet(
        "summon pig -2.5 -60 3.5 {NoAI:1b,Passengers:[{id:\"minecraft:text_display\",text:\"rider\"}]}",
    );
    wait_for(bot, "nothing rode the pig", || {
        let guard = seen();
        let seen = guard.as_ref().unwrap();
        let rider = seen.get(&EntityKind::TextDisplay).map(|e| e.id);
        let pig = seen.get(&EntityKind::Pig);
        Ok(pig.is_some_and(|pig| pig.riders.first().copied() == rider))
    })
    .await?;
    bot.write_command_packet("kill @e[type=pig]");
    bot.write_command_packet("kill @e[type=text_display,x=-2.5,y=-60,z=3.5,distance=..2]");
    // Its arrival shows the server got this far before the bot leaves.
    bot.write_command_packet("give @s diamond");
    has(bot, ItemKind::Diamond).await?;
    println!("Edited, moved and clicked displays and hung one over a pig");
    Ok(())
}

async fn check(bot: &Client) -> Result<()> {
    wait_for_spawn(bot).await?;
    wait_contents(bot, "2 3 2").await?;
    report();
    bot.write_command_packet("clear @s");
    bot.write_command_packet(
        "execute as @e[type=interaction] on attacker run give @s amethyst_shard",
    );
    has(bot, ItemKind::AmethystShard).await?;
    bot.write_command_packet(
        "execute at @e[type=marker] if entity @e[type=block_display,x=2.5,y=-60,z=6.5,distance=..0.1] run give @s emerald",
    );
    has(bot, ItemKind::Emerald).await?;
    let shown = seen().as_ref().unwrap().contains_key(&EntityKind::Marker);
    eyre::ensure!(!shown, "the marker was sent to a client");
    bot.write_command_packet("kill @e[type=!player]");
    println!("Displays, clicks and the marker survived the restart");
    Ok(())
}

/// The launcher checks both visits saw the same entities.
fn report() {
    let guard = seen();
    let seen = guard.as_ref().unwrap();
    println!("Displays {:?}", KINDS.map(|kind| &seen[&kind].uuid));
}
