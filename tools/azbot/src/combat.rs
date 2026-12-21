//! Two independent clients. The attacker checks the response to each action,
//! the defender checks the resulting health, velocity and item cooldown.
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicI32, Ordering::Relaxed},
};

use super::buckets::{select, wait_for, wait_for_spawn};
use azalea::{
    BlockPos, Vec3,
    core::{direction::Direction, entity_id::MinecraftEntityId},
    ecs::query::With,
    entity::metadata::Pig,
    prelude::*,
    protocol::{
        common::movements::MoveFlags,
        packets::game::{
            ClientboundGamePacket as Packet,
            s_attack::ServerboundAttack,
            s_client_tick_end::ServerboundClientTickEnd,
            s_interact::InteractionHand,
            s_move_player_pos::ServerboundMovePlayerPos,
            s_player_action::{Action, ServerboundPlayerAction},
            s_player_command::{self, ServerboundPlayerCommand},
            s_punch::ServerboundPunch,
            s_use_item::ServerboundUseItem,
        },
    },
    registry::{
        Holder,
        builtin::{EntityKind, SoundEvent},
    },
};

#[derive(Clone, Copy)]
pub(super) enum Role {
    Attacker,
    Defender,
}

static OTHER: AtomicI32 = AtomicI32::new(0);
static SOUNDS: Mutex<Vec<SoundEvent>> = Mutex::new(Vec::new());
static HEALTH: Mutex<Vec<f32>> = Mutex::new(Vec::new());
static GUARD: AtomicBool = AtomicBool::new(false);
static SPRINT: AtomicBool = AtomicBool::new(false);
static DISABLED: AtomicBool = AtomicBool::new(false);
static KILLED: AtomicBool = AtomicBool::new(false);

pub(super) async fn handle(bot: Client, event: Event, role: Role) -> eyre::Result<()> {
    match event {
        Event::Init => {
            let result = match role {
                Role::Attacker => attack(&bot).await,
                Role::Defender => defend(&bot).await,
            };
            if let Err(error) = result {
                eprintln!("[{}] combat test failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Chat(message) if message.message().to_string().contains("guard up") => {
            GUARD.store(true, Relaxed)
        }
        Event::Packet(packet) => match &*packet {
            Packet::AddEntity(entity) if entity.entity_type == EntityKind::Player => {
                OTHER.store(entity.id.0, Relaxed)
            }
            Packet::SetHealth(hp) => {
                let mut health = HEALTH.lock().unwrap();
                if health.last().copied() != Some(hp.health) {
                    health.push(hp.health);
                }
            }
            Packet::Sound(sound) => {
                if let Holder::Reference(id) = sound.sound {
                    SOUNDS.lock().unwrap().push(id);
                }
            }
            Packet::SetEntityMotion(motion) if motion.id == bot.minecraft_id()? => {
                if (motion.delta.to_vec3().z - 0.7).abs() < 0.002 {
                    SPRINT.store(true, Relaxed);
                }
            }
            Packet::Cooldown(c)
                if c.group.to_string() == "minecraft:shield" && c.duration == 100 =>
            {
                DISABLED.store(true, Relaxed)
            }
            Packet::PlayerCombatKill(kill) => {
                println!("Death message {}", kill.message);
                KILLED.store(kill.message.to_string().contains("alice"), Relaxed);
            }
            _ => {}
        },
        Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] combat test failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn defend(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    println!("Ready for combat");
    for _ in 0..800 {
        if bot.menu()?.slots()[36].is_present() {
            break;
        }
        bot.wait_ticks(1).await;
    }
    select(bot, "minecraft:shield").await?;
    bot.set_direction(180., 0.)?;
    bot.write_packet(ServerboundUseItem {
        hand: InteractionHand::MainHand,
        y_rot: 180.,
        x_rot: 0.,
        seq: 1,
    });
    bot.chat("guard up");
    for _ in 0..600 {
        if KILLED.load(Relaxed) {
            break;
        }
        bot.wait_ticks(1).await;
    }
    let health = HEALTH.lock().unwrap();
    println!("Defender health {health:?}");
    eyre::ensure!(KILLED.load(Relaxed), "missing kill credit");
    eyre::ensure!(SPRINT.load(Relaxed), "no sprint impulse");
    eyre::ensure!(DISABLED.load(Relaxed), "shield was not disabled");
    let expected = [20., 14., 12.79, 6.79, 5.79, 2.79];
    eyre::ensure!(
        health.len() >= expected.len()
            && health
                .iter()
                .zip(expected)
                .all(|(a, b)| (a - b).abs() < 0.15),
        "unexpected combat damage"
    );
    Ok(())
}

async fn heard(bot: &Client, expected: SoundEvent) -> eyre::Result<()> {
    wait_for(bot, &format!("missing {expected:?}"), || {
        Ok(SOUNDS.lock().unwrap().contains(&expected))
    })
    .await?;
    println!("Received {expected:?}");
    SOUNDS.lock().unwrap().clear();
    Ok(())
}

async fn attack(bot: &Client) -> eyre::Result<()> {
    use SoundEvent::*;
    wait_for_spawn(bot).await?;
    for cmd in [
        "gamerule spawn_mobs false",
        "gamerule natural_health_regeneration false",
        "gamerule pvp false",
        "tp @s 8.5 -60 4.5 0 0",
        "tp observer 8.5 -60 6.5 180 0",
        "give @s iron_sword",
        "give @s iron_axe",
        "give @s iron_spear",
        "give @s mace",
    ] {
        bot.write_command_packet(cmd);
    }
    select(bot, "minecraft:iron_sword").await?;
    bot.wait_ticks(65).await;
    let entity_id = MinecraftEntityId(OTHER.load(Relaxed));
    eyre::ensure!(entity_id.0 != 0, "defender never appeared");
    let hit = || bot.write_packet(ServerboundAttack { entity_id });
    hit();
    heard(bot, EntityPlayerAttackNodamage).await?;
    hit();
    heard(bot, EntityPlayerAttackNodamage).await?;
    bot.write_command_packet("gamerule pvp true");
    bot.write_command_packet("summon pig 9.5 -60 6.5 {NoAI:1b}");
    bot.wait_ticks(16).await;
    hit();
    heard(bot, EntityPlayerAttackSweep).await?;
    wait_for(bot, "sweep missed the pig", || {
        let pig = bot
            .nearest_entity_by::<(), With<Pig>>(|_| true)?
            .ok_or_else(|| eyre::eyre!("missing pig"))?;
        Ok(pig.health()? == 9.)
    })
    .await?;
    bot.write_command_packet("kill @e[type=pig]");
    bot.wait_ticks(14).await;
    let reset = || bot.write_command_packet("tp observer 8.5 -60 6.5 180 0");
    reset();
    bot.wait_ticks(3).await;
    bot.write_packet(ServerboundPunch);
    hit();
    heard(bot, EntityPlayerAttackWeak).await?;
    bot.wait_ticks(16).await;
    reset();
    bot.wait_ticks(3).await;
    bot.write_packet(ServerboundPlayerCommand {
        id: bot.minecraft_id()?,
        action: s_player_command::Action::StartSprinting,
        data: 0,
    });
    hit();
    heard(bot, EntityPlayerAttackKnockback).await?;
    bot.wait_ticks(14).await;
    reset();
    bot.write_command_packet("give observer shield");
    wait_for(bot, "defender did not raise the shield", || {
        Ok(GUARD.load(Relaxed))
    })
    .await?;
    bot.wait_ticks(7).await;
    hit();
    heard(bot, ItemShieldBlock).await?;
    bot.set_selected_hotbar_slot(8);
    bot.write_command_packet("tp @s 8.5 -60 8.5 180 0");
    bot.wait_ticks(14).await;
    hit();
    heard(bot, EntityPlayerAttackStrong).await?;
    bot.write_command_packet("tp @s 8.5 -60 4.5 0 0");
    select(bot, "minecraft:iron_axe").await?;
    bot.wait_ticks(24).await;
    reset();
    bot.wait_ticks(3).await;
    hit();
    heard(bot, ItemShieldBreak).await?;
    select(bot, "minecraft:iron_spear").await?;
    bot.write_command_packet("tp observer 8.5 -60 7.5 180 0");
    bot.set_direction(0., 0.)?;
    bot.wait_ticks(22).await;
    bot.write_packet(ServerboundPlayerAction {
        action: Action::Stab,
        pos: BlockPos::new(0, 0, 0),
        direction: Direction::Down,
        seq: 2,
    });
    heard(bot, ItemSpearHit).await?;
    select(bot, "minecraft:mace").await?;
    bot.wait_ticks(36).await;
    reset();
    bot.wait_ticks(3).await;
    // Send the two airborne moves together so the two clients' tick rates
    // cannot move the attack across the landing.
    for y in [-55., -58.] {
        bot.write_packet(ServerboundClientTickEnd {});
        bot.write_packet(ServerboundMovePlayerPos {
            pos: Vec3::new(8.5, y, 4.5),
            flags: MoveFlags {
                on_ground: false,
                horizontal_collision: false,
            },
        });
    }
    bot.write_packet(ServerboundClientTickEnd {});
    hit();
    heard(bot, ItemMaceSmashGround).await?;
    bot.wait_ticks(5).await;
    Ok(())
}
