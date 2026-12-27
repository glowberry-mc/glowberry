//! The pilot uses Azalea's normal travel and movement packets. The viewer checks
//! the pose and the distance actually broadcast by the server.
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering::Relaxed};

use super::buckets::{select, wait_for, wait_for_spawn};
use azalea::{
    BlockPos, StartWalkEvent, Vec3, WalkDirection,
    bot::JumpEvent,
    entity::{EntityDataValue, Physics, Pose, metadata::FallFlying},
    packet::game::SendGamePacketEvent,
    prelude::*,
    protocol::{
        common::movements::MoveFlags,
        packets::game::{
            ClientboundGamePacket as Packet,
            c_entity_position_sync::PositionPath,
            c_move_entity_pos_rot::VecDelta,
            s_client_tick_end::ServerboundClientTickEnd,
            s_interact::InteractionHand,
            s_move_player_pos::ServerboundMovePlayerPos,
            s_player_command::{Action, ServerboundPlayerCommand},
            s_use_item::ServerboundUseItem,
        },
    },
    registry::{
        builtin::{EntityKind, ItemKind},
        item::components::Damage,
    },
};
use eyre::{Result, ensure};

#[derive(Clone, Copy)]
pub(super) enum Role {
    Pilot,
    Viewer,
}

static PILOT: AtomicI32 = AtomicI32::new(0);
static ROCKET: AtomicI32 = AtomicI32::new(0);
static GLIDING: AtomicBool = AtomicBool::new(false);
static BOOST: AtomicBool = AtomicBool::new(false);
static FAST: AtomicBool = AtomicBool::new(false);
static LANDED: AtomicBool = AtomicBool::new(false);
static IMPACT: AtomicBool = AtomicBool::new(false);
static CORRECTED: AtomicBool = AtomicBool::new(false);
static LAST_Z: AtomicI32 = AtomicI32::new(0);

pub(super) async fn handle(bot: Client, event: Event, role: Role) -> Result<()> {
    match event {
        Event::Init => {
            let result = match role {
                Role::Pilot => fly(&bot).await,
                Role::Viewer => watch(&bot).await,
            };
            if let Err(error) = result {
                eprintln!("[{}] glide test failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => {
            match &*packet {
                Packet::AddEntity(e)
                    if e.entity_type == EntityKind::Player && matches!(role, Role::Viewer) =>
                {
                    LAST_Z.store((e.position.z * 4096.) as i32, Relaxed);
                    PILOT.store(e.id.0, Relaxed)
                }
                Packet::AddEntity(e) if e.entity_type == EntityKind::FireworkRocket => {
                    ROCKET.store(e.id.0, Relaxed)
                }
                Packet::SetEntityData(data) if data.id.0 == ROCKET.load(Relaxed) => {
                    for item in &data.packed_items.0 {
                        if item.index == 9
                            && let EntityDataValue::OptionalUnsignedInt(target) = &item.value
                            && target.0 == Some(PILOT.load(Relaxed) as u32)
                        {
                            BOOST.store(true, Relaxed);
                        }
                    }
                }
                Packet::SetEntityData(data) if data.id.0 == PILOT.load(Relaxed) => {
                    let items = &data.packed_items.0;
                    let flying = items
                        .iter()
                        .any(|i| i.value == EntityDataValue::Pose(Pose::FallFlying));
                    if flying && items.iter().any(|i| {
                        i.index == 0
                            && matches!(i.value, EntityDataValue::Byte(flags) if flags & 128 != 0)
                    }) {
                        GLIDING.store(true, Relaxed);
                    }
                    if GLIDING.load(Relaxed)
                        && items
                            .iter()
                            .any(|i| i.value == EntityDataValue::Pose(Pose::Standing))
                    {
                        LANDED.store(true, Relaxed);
                    }
                }
                Packet::EntityPositionSync(p) if p.id.0 == PILOT.load(Relaxed) => {
                    let ticks = match &p.position {
                        PositionPath::Linear(_) => 1,
                        PositionPath::Stepped { steps, .. } => {
                            steps.iter().map(|s| s.tick_offset).sum()
                        }
                    };
                    let z = (p.position.end_position().z * 4096.) as i32;
                    travelled(z - LAST_Z.swap(z, Relaxed), ticks);
                }
                Packet::MoveEntityPos(p) => follow(p.entity_id.0, &p.delta),
                Packet::MoveEntityPosRot(p) => follow(p.entity_id.0, &p.delta),
                Packet::RemoveEntities(p)
                    if p.entity_ids.iter().any(|id| id.0 == ROCKET.load(Relaxed)) =>
                {
                    BOOST.store(false, Relaxed)
                }
                Packet::DamageEvent(hit) if hit.entity_id == bot.minecraft_id()? => {
                    let damage = bot.world()?.read().registries.identifier_to_protocol_id(
                        "minecraft:damage_type",
                        "minecraft:fly_into_wall".into(),
                    );
                    if damage == Some(hit.source_type_id) {
                        IMPACT.store(true, Relaxed);
                    }
                }
                Packet::PlayerPosition(p) if (p.change.pos.y + 60.).abs() < 0.01 => {
                    CORRECTED.store(true, Relaxed)
                }
                _ => {}
            }
        }
        // Azalea flies the wings but does not predict attached fireworks.
        // Both launches face south with level pitch. Only drive a rocket
        // the server paired to this player, until the server removes it.
        Event::Tick if matches!(role, Role::Pilot) && BOOST.load(Relaxed) => {
            bot.query_self::<(&FallFlying, &mut Physics), _>(|(flight, mut body)| {
                if flight.0 {
                    body.velocity = body.velocity * 0.5 + Vec3::new(0., 0., 0.85);
                }
            })?;
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] glide test failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

/// Adds up relative steps, so the next absolute position measures one update.
fn follow(id: i32, delta: &VecDelta) {
    if id == 0 || id != PILOT.load(Relaxed) {
        return;
    }
    let (step, ticks) = match delta {
        VecDelta::Linear(step) => (i32::from(step.za), 1),
        VecDelta::Stepped { steps, .. } => steps.iter().fold((0, 0), |(z, ticks), step| {
            (z + i32::from(step.pos.za), ticks + step.ticks)
        }),
    };
    LAST_Z.fetch_add(step, Relaxed);
    travelled(step, ticks);
}

/// A rocket carries the pilot one to two blocks a tick. `step` is in 4096ths.
fn travelled(step: i32, ticks: i32) {
    if BOOST.load(Relaxed) && ticks > 0 && (4096..8192).contains(&(step / ticks)) {
        FAST.store(true, Relaxed);
    }
}

async fn watch(bot: &Client) -> Result<()> {
    wait_for_spawn(bot).await?;
    println!("Watching for a glider");
    for _ in 0..800 {
        if FAST.load(Relaxed) && LANDED.load(Relaxed) {
            println!("Saw gliding, boosted travel and landing");
            return Ok(());
        }
        bot.wait_ticks(1).await;
    }
    eyre::bail!(
        "missing flight updates, gliding {}, fast {}, landed {}",
        GLIDING.load(Relaxed),
        FAST.load(Relaxed),
        LANDED.load(Relaxed)
    )
}

async fn launch(bot: &Client, seq: u32) -> Result<()> {
    bot.write_command_packet("tp @s 8.5 -49 0.5 0 0");
    wait_for(bot, "tower", || {
        Ok((bot.position()?.y + 49.).abs() < 0.01 && bot.component::<Physics>()?.on_ground())
    })
    .await?;
    bot.set_direction(0., 0.)?;
    // Decoding the initial chunk batches can stall the pilot for a whole jump.
    let world = bot.world()?;
    wait_for(bot, "flight path", || {
        let world = world.read();
        Ok((0..=5).all(|z| {
            world
                .get_block_state(BlockPos::new(8, -61, z * 16))
                .is_some()
        }))
    })
    .await?;
    // Start both inputs on the same tick so we cannot walk off before jumping.
    {
        let mut ecs = bot.ecs.write();
        ecs.write_message(StartWalkEvent {
            entity: bot.entity,
            direction: WalkDirection::Forward,
        });
        ecs.write_message(JumpEvent { entity: bot.entity });
    }
    wait_for(bot, "jump never cleared the tower", || {
        Ok(bot.position()?.z > 1.3 && !bot.component::<Physics>()?.on_ground())
    })
    .await?;
    bot.walk(WalkDirection::None);
    bot.write_packet(ServerboundPlayerCommand {
        id: bot.minecraft_id()?,
        action: Action::StartFallFlying,
        data: 0,
    });
    wait_for(bot, "gliding flag", || Ok(bot.component::<FallFlying>()?.0)).await?;
    // Fire on the gliding flag, before the pilot can coast into the wall.
    let before = bot.component::<Physics>()?.velocity.z;
    bot.write_packet(ServerboundUseItem {
        hand: InteractionHand::MainHand,
        y_rot: 0.,
        x_rot: 0.,
        seq,
    });
    wait_for(bot, "attached rocket did not accelerate glider", || {
        Ok(bot.component::<Physics>()?.velocity.z > before + 0.6)
    })
    .await?;
    println!(
        "Boosted from {before:.2} to {:.2}",
        bot.component::<Physics>()?.velocity.z
    );
    Ok(())
}

async fn fly(bot: &Client) -> Result<()> {
    wait_for_spawn(bot).await?;
    PILOT.store(bot.minecraft_id()?.0, Relaxed);
    bot.write_command_packet("gamerule spawn_mobs false");
    bot.write_command_packet("gamerule natural_health_regeneration false");
    bot.write_command_packet("fill 8 -60 0 8 -50 0 stone");
    bot.write_command_packet("give @s elytra");
    let slot = select(bot, "minecraft:elytra").await?;
    let menu = bot
        .open_inventory()?
        .ok_or_else(|| eyre::eyre!("inventory unavailable"))?;
    menu.shift_click(slot);
    wait_for(bot, "elytra did not equip", || {
        Ok(bot.menu()?.slots()[6].kind() == ItemKind::Elytra)
    })
    .await?;
    menu.close();
    bot.write_command_packet("give @s firework_rocket 2");
    select(bot, "minecraft:firework_rocket").await?;
    launch(bot, 1).await?;
    wait_for(bot, "rocket removal", || Ok(!BOOST.load(Relaxed))).await?;
    bot.set_direction(0., 45.)?;
    wait_for(bot, "landing", || {
        Ok(bot.component::<Physics>()?.on_ground() && !bot.component::<FallFlying>()?.0)
    })
    .await?;
    ensure!(
        bot.menu()?.slots()[6]
            .get_component::<Damage>()
            .is_some_and(|d| d.amount >= 1),
        "missing wing wear"
    );
    bot.wait_ticks(10).await;
    CORRECTED.store(false, Relaxed);
    let pos = bot.position()?;
    let illegal = ServerboundMovePlayerPos {
        pos: pos + Vec3::new(40., 0., 0.),
        flags: MoveFlags {
            on_ground: true,
            horizontal_collision: false,
        },
    };
    // Queue one complete tick so normal movement cannot take its position slot.
    {
        let mut ecs = bot.ecs.write();
        let mut commands = ecs.commands();
        commands.trigger(SendGamePacketEvent::new(
            bot.entity,
            ServerboundClientTickEnd {},
        ));
        commands.trigger(SendGamePacketEvent::new(bot.entity, illegal));
        commands.trigger(SendGamePacketEvent::new(
            bot.entity,
            ServerboundClientTickEnd {},
        ));
    }
    wait_for(bot, "illegal move was not corrected", || {
        Ok(CORRECTED.load(Relaxed) && (bot.position()?.x - pos.x).abs() < 0.1)
    })
    .await?;
    // Leave room for the rocket to burn out. Thrust against a nearby wall
    // can cause a second hit once the damage cooldown ends.
    bot.write_command_packet("fill 6 -60 48 10 -42 48 stone");
    let health = bot.health()?;
    launch(bot, 2).await?;
    wait_for(bot, "wall impact", || {
        Ok(IMPACT.load(Relaxed) && bot.health()? < health)
    })
    .await?;
    println!("Checked wing wear, movement correction and wall damage");
    Ok(())
}
