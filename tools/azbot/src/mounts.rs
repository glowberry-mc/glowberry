//! Observe server packets directly. Azalea does not predict mount menus or jumps.
use super::{
    buckets::{select, wait_for, wait_for_spawn},
    ride::{interact, take_reins},
    spider::summoned,
};
use azalea::{
    ecs::query::With,
    entity::metadata::{Camel, Donkey, Horse, Llama},
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket as Packet,
        s_container_click::{HashedStack, ServerboundContainerClick},
        s_container_close::ServerboundContainerClose,
        s_player_command::{Action, ServerboundPlayerCommand},
        s_player_input::ServerboundPlayerInput,
    },
    registry::builtin::ItemKind,
};
use azalea_inventory::operations::ClickType;
use eyre::{Result, ensure};
use std::sync::Mutex;

#[derive(Default)]
struct Trace {
    jump: bool,
    dash: bool,
    tame: i32,
    vehicle: i32,
    seats: usize,
    /// The vehicle stands on something, as far as the server has said.
    landed: bool,
    menu: i32,
    source: i16,
    stored: bool,
    leash: i32,
}
static TRACE: Mutex<Trace> = Mutex::new(Trace {
    jump: false,
    dash: false,
    tame: 0,
    vehicle: 0,
    seats: 0,
    landed: false,
    menu: 0,
    source: 0,
    stored: false,
    leash: 0,
});

pub(super) async fn handle(bot: Client, event: Event, restart: bool) -> Result<()> {
    match event {
        Event::Init => {
            if let Err(e) = run(&bot, restart).await {
                eprintln!("Mounts failed: {e:#}");
                std::process::exit(1)
            }
            std::process::exit(0)
        }
        Event::Packet(packet) => {
            let mut t = TRACE.lock().unwrap();
            match &*packet {
                Packet::EntityEvent(p) if p.event_id == 7 => t.tame = p.entity_id.0,
                Packet::SetPassengers(p) => {
                    if p.passengers.contains(&bot.minecraft_id()?) {
                        t.landed &= t.vehicle == p.vehicle.0;
                        t.vehicle = p.vehicle.0;
                        t.seats = p.passengers.len();
                    } else if t.vehicle == p.vehicle.0 {
                        t.vehicle = 0;
                        t.seats = 0;
                    }
                }
                Packet::EntityPositionSync(p) if p.id.0 == t.vehicle => {
                    let at = p.position.end_position();
                    t.landed = p.on_ground;
                    t.jump |= at.y > -59.5 && p.id.0 == t.tame;
                    t.dash |= at.z > 24. && t.seats == 2;
                }
                Packet::SetEntityLink(p) => t.leash = p.dest_id.0,
                Packet::ContainerSetContent(p) if p.container_id > 0 && p.items.len() == 53 => {
                    t.menu = p.container_id;
                    t.source = p
                        .items
                        .iter()
                        .position(|s| s.kind() == ItemKind::Diamond)
                        .map_or(-1, |i| i as i16);
                    t.stored = p.items[2].kind() == ItemKind::Diamond && p.items[2].count() == 7;
                }
                Packet::ContainerSetSlot(p) if p.container_id == t.menu && p.slot == 2 => {
                    t.stored =
                        p.item_stack.kind() == ItemKind::Diamond && p.item_stack.count() == 7;
                }
                _ => {}
            }
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            std::process::exit(1)
        }
        _ => {}
    }
    Ok(())
}
fn command(bot: &Client, action: Action) -> Result<()> {
    bot.write_packet(ServerboundPlayerCommand {
        id: bot.minecraft_id()?,
        action,
        data: 90,
    });
    Ok(())
}
async fn dismount(bot: &Client) -> Result<()> {
    bot.write_packet(ServerboundPlayerInput {
        shift: true,
        ..Default::default()
    });
    wait_for(bot, "still seated", || {
        Ok(TRACE.lock().unwrap().vehicle == 0)
    })
    .await?;
    bot.write_packet(ServerboundPlayerInput::default());
    bot.wait_ticks(3).await;
    Ok(())
}
async fn run(bot: &Client, restart: bool) -> Result<()> {
    wait_for_spawn(bot).await?;
    if restart {
        wait_for(bot, "second camel seat lost", || {
            Ok(TRACE.lock().unwrap().seats == 2)
        })
        .await?;
        let camel = bot.nearest_entity_by::<(), With<Camel>>(|_| true)?.unwrap();
        ensure!(camel.minecraft_id()?.0 == TRACE.lock().unwrap().vehicle);
        dismount(bot).await?;
    } else {
        bot.write_command_packet("gamerule spawn_mobs false");
        // Keep the horse within reach between dismounting and fitting the saddle.
        bot.write_command_packet("fill 6 -60 1 10 -59 5 stone");
        bot.write_command_packet("fill 7 -60 2 9 -59 4 air");
        bot.write_command_packet("tp @s 8.5 -60 2.5 0 0");
        let horse = summoned::<Horse>(bot, "summon horse 8.5 -60 3.5 {Temper:100}").await?;
        interact(bot, &horse)?;
        for _ in 0..300 {
            if TRACE.lock().unwrap().tame == horse.minecraft_id()?.0 {
                break;
            }
            bot.wait_ticks(2).await;
        }
        ensure!(
            TRACE.lock().unwrap().tame == horse.minecraft_id()?.0,
            "horse did not tame"
        );
        dismount(bot).await?;
        bot.write_command_packet("give @s saddle");
        let saddle = select(bot, "minecraft:saddle").await?;
        interact(bot, &horse)?;
        wait_for(bot, "saddle not equipped", || {
            Ok(bot.menu()?.slots()[saddle].count() == 0)
        })
        .await?;
        interact(bot, &horse)?;
        wait_for(bot, "no horse seat", || {
            Ok(TRACE.lock().unwrap().vehicle == horse.minecraft_id()?.0)
        })
        .await?;
        command(bot, Action::StartRidingJump)?;
        wait_for(bot, "horse did not jump", || {
            Ok(TRACE.lock().unwrap().jump || horse.position()?.y > -59.5)
        })
        .await?;
        bot.wait_ticks(25).await;
        dismount(bot).await?;
        println!("Tamed, saddled and jumped a horse");
    }
    bot.write_command_packet("tp @s 8.5 -60 7.5 0 0");
    bot.wait_ticks(5).await;
    let donkey = if restart {
        bot.nearest_entity_by::<(), With<Donkey>>(|_| true)?
            .unwrap()
    } else {
        let donkey = summoned::<Donkey>(bot, "summon donkey 8.5 -60 9.5 {Tame:1b,NoAI:1b}").await?;
        bot.write_command_packet("give @s chest");
        let chest = select(bot, "minecraft:chest").await?;
        interact(bot, &donkey)?;
        wait_for(bot, "donkey did not take the chest", || {
            Ok(bot.menu()?.slots()[chest].is_empty())
        })
        .await?;
        bot.write_command_packet("give @s diamond 7");
        select(bot, "minecraft:diamond").await?;
        donkey
    };
    interact(bot, &donkey)?;
    wait_for(bot, "no donkey seat", || {
        Ok(TRACE.lock().unwrap().vehicle == donkey.minecraft_id()?.0)
    })
    .await?;
    command(bot, Action::OpenInventory)?;
    wait_for(bot, "no pack menu", || Ok(TRACE.lock().unwrap().menu > 0)).await?;
    let menu = TRACE.lock().unwrap().menu;
    if !restart {
        let slot = TRACE.lock().unwrap().source;
        ensure!(slot >= 17, "missing diamonds");
        bot.write_packet(ServerboundContainerClick {
            container_id: menu,
            state_id: 0,
            slot_num: slot,
            button_num: 0,
            click_type: ClickType::QuickMove,
            changed_slots: Default::default(),
            carried_item: HashedStack(None),
        });
    }
    wait_for(bot, "wrong pack contents", || {
        Ok(TRACE.lock().unwrap().stored)
    })
    .await?;
    bot.write_packet(ServerboundContainerClose { container_id: menu });
    dismount(bot).await?;
    if restart {
        println!("Both seats and seven diamonds survived restart");
        return Ok(());
    }
    bot.write_command_packet("tp @s 8.5 -60 16.5 0 0");
    let leader = summoned::<Llama>(bot, "summon llama 8.5 -60 14.5").await?;
    let tail = summoned::<Llama>(bot, "summon llama 8.5 -60 8.5").await?;
    bot.write_command_packet("give @s lead");
    select(bot, "minecraft:lead").await?;
    interact(bot, &leader)?;
    wait_for(bot, "lead missing", || {
        Ok(TRACE.lock().unwrap().leash == bot.minecraft_id()?.0)
    })
    .await?;
    wait_for(bot, "caravan did not follow", || {
        Ok(tail.position()?.z > 11.)
    })
    .await?;
    bot.write_command_packet("tp @s 8.5 -60 20.5 0 0");
    bot.write_command_packet("give @s saddle");
    let camel = summoned::<Camel>(
        bot,
        "summon camel 8.5 -60 22.5 {NoAI:1b,Passengers:[{id:'minecraft:pig',NoAI:1b}]}",
    )
    .await?;
    select(bot, "minecraft:saddle").await?;
    interact(bot, &camel)?;
    bot.wait_ticks(3).await;
    interact(bot, &camel)?;
    wait_for(bot, "camel seats", || Ok(TRACE.lock().unwrap().seats == 2)).await?;
    take_reins(bot).await;
    // It touches down once somebody drives it, and a dash before that is lost.
    wait_for(bot, "camel did not land", || {
        Ok(TRACE.lock().unwrap().landed)
    })
    .await?;
    command(bot, Action::StartRidingJump)?;
    wait_for(bot, "camel did not dash", || {
        Ok(TRACE.lock().unwrap().dash || camel.position()?.z > 24.)
    })
    .await?;
    bot.wait_ticks(25).await;
    println!("Led a caravan and dashed with a second passenger");
    Ok(())
}
