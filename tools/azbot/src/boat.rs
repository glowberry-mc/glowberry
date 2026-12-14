//! The observer measures the relative packets independently of the driver.
//! Both visits read the live passenger list and the chest menu.
use std::sync::{LazyLock, Mutex};

use azalea::{
    EntityRef,
    ecs::query::With,
    entity::{
        EntityDataValue,
        metadata::{OakBoat, OakChestBoat},
    },
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket as Packet, c_move_entity_pos_rot::VecDelta,
        s_attack::ServerboundAttack, s_interact::InteractionHand,
        s_paddle_boat::ServerboundPaddleBoat, s_player_input::ServerboundPlayerInput,
        s_use_item::ServerboundUseItem,
    },
    registry::builtin::{EntityKind, ItemKind},
};
use eyre::{Result, ensure, eyre};

use super::{
    buckets::{select, wait_for, wait_for_spawn},
    ride::interact,
};

#[derive(Clone, Copy)]
pub(super) enum Role {
    Driver,
    Observer,
    Restart,
}

#[derive(Default, Debug)]
struct Track {
    boat: i32,
    chest: i32,
    pig: i32,
    riders: Vec<i32>,
    chest_rider: i32,
    both: bool,
    paddles: [bool; 2],
    wobble: [bool; 2],
    first_damage: f32,
    broken: bool,
    z: f64,
    water_speed: f64,
    ice_speed: f64,
}

static TRACK: LazyLock<Mutex<Track>> = LazyLock::new(Default::default);

impl Track {
    fn motion(&mut self, id: i32, delta: &VecDelta) {
        if id != self.boat || id == 0 {
            return;
        }
        if let VecDelta::Linear(delta) = delta {
            let dz = f64::from(delta.za) / 4096.;
            self.z += dz;
            // Straight travel uses a relative position every three ticks.
            if self.z < 11. {
                self.water_speed = self.water_speed.max(dz / 3.);
            } else if self.z > 16. {
                self.ice_speed = self.ice_speed.max(dz / 3.);
            }
        }
    }

    fn packet(&mut self, packet: &Packet) {
        match packet {
            Packet::AddEntity(e) => match e.entity_type {
                EntityKind::OakBoat => {
                    self.boat = e.id.0;
                    self.z = e.position.z;
                }
                EntityKind::OakChestBoat => self.chest = e.id.0,
                EntityKind::Pig => self.pig = e.id.0,
                _ => {}
            },
            Packet::SetPassengers(p) if p.vehicle.0 == self.boat => {
                self.riders = p.passengers.iter().map(|r| r.0).collect();
                self.both |= self.riders.len() == 2 && self.riders[1] == self.pig;
            }
            Packet::SetPassengers(p) if p.vehicle.0 == self.chest => {
                self.chest_rider = p.passengers.first().map_or(0, |r| r.0);
            }
            Packet::EntityPositionSync(p) if p.id.0 == self.boat => {
                self.z = p.position.end_position().z;
            }
            Packet::MoveEntityPos(p) => self.motion(p.entity_id.0, &p.delta),
            Packet::MoveEntityPosRot(p) => self.motion(p.entity_id.0, &p.delta),
            Packet::SetEntityData(p) if p.id.0 == self.boat => {
                let mut timer = 0;
                let mut direction = 0;
                let mut damage = 0.;
                for value in &p.packed_items.0 {
                    match (&value.value, value.index) {
                        (EntityDataValue::Boolean(true), i @ 11..=12) => {
                            self.paddles[usize::from(i - 11)] = true
                        }
                        (EntityDataValue::Int(n), 8) => timer = *n,
                        (EntityDataValue::Int(n), 9) => direction = *n,
                        (EntityDataValue::Float(n), 10) => damage = *n,
                        _ => {}
                    }
                }
                if timer > 0 && damage > 0. {
                    self.wobble[0] |= direction == -1;
                    self.wobble[1] |= direction == 1;
                }
                if self.first_damage == 0. {
                    self.first_damage = damage;
                }
            }
            Packet::RemoveEntities(p) if p.entity_ids.iter().any(|id| id.0 == self.boat) => {
                self.broken = true
            }
            _ => {}
        }
    }

    fn crossing(&self) -> Result<()> {
        ensure!(
            self.paddles == [true; 2]
                && self.water_speed > 0.29
                && self.water_speed < 0.41
                && self.ice_speed > 0.45
                && (self.z - 24.3125).abs() < 0.01,
            "unexpected crossing {self:?}"
        );
        println!(
            "Reached the wall at {:.3}, water speed {:.3}, blue ice speed {:.3}",
            self.z, self.water_speed, self.ice_speed
        );
        Ok(())
    }
}

pub(super) async fn handle(bot: Client, event: Event, role: Role) -> Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = run(&bot, role).await {
                eprintln!(
                    "Boat test failed for {}: {error:#}, {:?}",
                    bot.username(),
                    TRACK.lock().unwrap()
                );
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => TRACK.lock().unwrap().packet(&packet),
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("Boat test failed: {event:?}");
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn place(bot: &Client, chest: bool) -> Result<EntityRef> {
    let name = if chest {
        "minecraft:oak_chest_boat"
    } else {
        "minecraft:oak_boat"
    };
    bot.write_command_packet(&format!("give @s {name}"));
    let slot = select(bot, name).await?;
    bot.write_packet(ServerboundUseItem {
        hand: InteractionHand::MainHand,
        seq: if chest { 2 } else { 1 },
        y_rot: 0.,
        x_rot: if chest { 45. } else { 35. },
    });
    let boat = || {
        if chest {
            bot.nearest_entity_by::<(), With<OakChestBoat>>(|_| true)
        } else {
            bot.nearest_entity_by::<(), With<OakBoat>>(|_| true)
        }
    };
    wait_for(bot, "boat did not appear", || {
        Ok(boat()?.is_some() && bot.menu()?.slots()[slot].count() == 0)
    })
    .await?;
    Ok(boat()?.unwrap())
}

async fn dismount(bot: &Client) -> Result<()> {
    bot.write_packet(ServerboundPlayerInput {
        shift: true,
        ..Default::default()
    });
    let id = bot.minecraft_id()?.0;
    wait_for(bot, "still riding", || {
        Ok(!TRACK.lock().unwrap().riders.contains(&id))
    })
    .await?;
    bot.write_packet(ServerboundPlayerInput::default());
    bot.wait_ticks(4).await;
    Ok(())
}

async fn sail(bot: &Client) -> Result<()> {
    for cmd in [
        "gamerule spawn_mobs false",
        "fill 6 -60 2 10 -60 11 stone",
        "fill 6 -61 12 10 -61 25 blue_ice",
        "fill 6 -60 12 10 -60 12 oak_sign",
        "fill 6 -60 25 10 -59 25 stone",
        "fill 7 -60 4 9 -60 11 water",
        "tp @s 8.5 -59 2.5 0 0",
    ] {
        bot.write_command_packet(cmd);
    }
    wait_for(bot, "did not reach pool", || Ok(bot.position()?.x > 8.)).await?;
    let boat = place(bot, false).await?;
    let me = bot.minecraft_id()?.0;
    interact(bot, &boat)?;
    wait_for(bot, "did not board", || {
        Ok(TRACK.lock().unwrap().riders == [me])
    })
    .await?;
    bot.write_packet(ServerboundPlayerInput {
        forward: true,
        ..Default::default()
    });
    bot.write_packet(ServerboundPaddleBoat {
        left: true,
        right: true,
    });
    wait_for(bot, "did not cross the ice", || {
        Ok(TRACK.lock().unwrap().z > 24.30)
    })
    .await?;
    bot.write_packet(ServerboundPlayerInput::default());
    bot.write_packet(ServerboundPaddleBoat {
        left: false,
        right: false,
    });
    TRACK.lock().unwrap().crossing()?;
    // A player at the controls prevents collision boarding. Pick up the
    // pig first, then take the front seat again.
    dismount(bot).await?;
    bot.write_command_packet("summon pig 8.5 -60 24.2 {NoAI:1b}");
    wait_for(bot, "pig did not board", || {
        let t = TRACK.lock().unwrap();
        Ok(t.pig != 0 && t.riders == [t.pig])
    })
    .await?;
    interact(bot, &boat)?;
    wait_for(bot, "wrong seat order", || {
        let t = TRACK.lock().unwrap();
        Ok(t.riders == [me, t.pig])
    })
    .await?;
    dismount(bot).await?;
    let hit = ServerboundAttack {
        entity_id: boat.minecraft_id()?,
    };
    // Placing the boat emptied the selected slot, so the first punch is a
    // full fist hit. Later punches land every client tick: each adds more
    // than the one point the boat recovers per tick, however far the
    // client lags, so the budget is in server ticks rather than punches.
    let mut punches = 0;
    bot.write_packet(hit.clone());
    punches += 1;
    wait_for(bot, "missing boat damage update", || {
        Ok(TRACK.lock().unwrap().first_damage > 0.)
    })
    .await?;
    // The boat's own tick takes a point off before the update goes out, so
    // a full fist hit arrives as 9 and a weak one as about 1.
    let first = TRACK.lock().unwrap().first_damage;
    ensure!(first >= 9., "first punch dealt {first}, not a full hit");
    for _ in 0..400 {
        if TRACK.lock().unwrap().broken {
            break;
        }
        bot.write_packet(hit.clone());
        punches += 1;
        bot.wait_ticks(1).await;
    }
    {
        let t = TRACK.lock().unwrap();
        ensure!(t.wobble == [true; 2], "missing damage wobble");
        ensure!(t.broken, "boat survived {punches} punches");
    }
    bot.write_command_packet("tp @s 8.5 -60 24.2");
    select(bot, "minecraft:oak_boat").await?;
    println!("Broke the oak boat with {punches} punches and recovered it");
    Ok(())
}

async fn run(bot: &Client, role: Role) -> Result<()> {
    wait_for_spawn(bot).await?;
    if matches!(role, Role::Observer) {
        println!("Watching for a boat");
        for _ in 0..600 {
            if TRACK.lock().unwrap().broken {
                break;
            }
            bot.wait_ticks(1).await;
        }
        let t = TRACK.lock().unwrap();
        t.crossing()?;
        ensure!(
            t.both && t.wobble == [true; 2] && t.broken,
            "incomplete passenger or damage updates"
        );
        return Ok(());
    }
    let store = matches!(role, Role::Driver);
    if store {
        sail(bot).await?;
        bot.write_command_packet("tp @s 8.5 -60 22.5 0 0");
        bot.wait_ticks(5).await;
        place(bot, true).await?;
        bot.write_command_packet("give @s diamond 7");
        select(bot, "minecraft:diamond").await?;
    }
    wait_for(bot, "chest boat has no pig", || {
        let t = TRACK.lock().unwrap();
        Ok(t.pig != 0 && t.chest != 0 && t.chest_rider == t.pig)
    })
    .await?;
    let boat = bot
        .nearest_entity_by::<(), With<OakChestBoat>>(|_| true)?
        .ok_or_else(|| eyre!("missing chest boat"))?;
    interact(bot, &boat)?;
    wait_for(bot, "missing chest menu", || {
        Ok(bot.menu()?.slots().len() == 63)
    })
    .await?;
    let menu = bot
        .wait_for_container_open(Some(40))
        .await?
        .ok_or_else(|| eyre!("chest menu closed"))?;
    if store {
        let slots = menu.slots().unwrap();
        let source = (27..63)
            .find(|&i| slots[i].kind() == ItemKind::Diamond)
            .ok_or_else(|| eyre!("missing diamonds"))?;
        menu.shift_click(source);
    }
    wait_for(bot, "missing diamonds in chest boat", || {
        Ok(menu
            .slots()
            .is_some_and(|s| s[0].kind() == ItemKind::Diamond && s[0].count() == 7))
    })
    .await?;
    menu.close();
    bot.wait_ticks(5).await;
    println!("Chest boat has a pig and seven diamonds");
    Ok(())
}
