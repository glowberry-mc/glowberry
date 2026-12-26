use std::sync::{LazyLock, Mutex};

use azalea::{
    core::{
        direction::Direction,
        position::{BlockPos, Vec3},
    },
    ecs::query::With,
    entity::metadata::{Aggressive, Arrow, Skeleton, Stray, StrayConversion, Zombie},
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket,
        s_interact::InteractionHand,
        s_player_action::{Action, ServerboundPlayerAction},
        s_use_item::ServerboundUseItem,
    },
    registry::{builtin::BlockKind, item::components::EquipmentSlot},
};

#[derive(Default)]
struct HostilePackets {
    cracks: Vec<(BlockPos, u8)>,
    door_break_event: bool,
    take_count: usize,
    equipped_sword: bool,
    equipped_helmet: bool,
}

static HOSTILES: LazyLock<Mutex<HostilePackets>> = LazyLock::new(Default::default);

pub async fn handle(bot: Client, event: Event, hostiles: bool) -> eyre::Result<()> {
    match event {
        Event::Init => {
            let result = if hostiles {
                hostiles_check(&bot).await
            } else {
                check(&bot).await
            };
            if let Err(error) = result {
                eprintln!("[{}] skeleton test failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) if hostiles => {
            let mut seen = HOSTILES.lock().unwrap();
            match &*packet {
                ClientboundGamePacket::BlockDestruction(p) => {
                    seen.cracks.push((p.pos, p.progress));
                }
                ClientboundGamePacket::LevelEvent(e) if e.event_type == 1021 => {
                    seen.door_break_event = true;
                }
                ClientboundGamePacket::TakeItemEntity(_) => {
                    seen.take_count += 1;
                }
                ClientboundGamePacket::SetEquipment(e) => {
                    for (slot, stack) in &e.slots.slots {
                        let name = stack.kind().to_string();
                        if *slot == EquipmentSlot::Mainhand && name.ends_with("iron_sword") {
                            seen.equipped_sword = true;
                        }
                        if *slot == EquipmentSlot::Head && name.ends_with("diamond_helmet") {
                            seen.equipped_helmet = true;
                        }
                    }
                }
                _ => {}
            }
        }
        Event::Chat(message) => println!("[{}] chat: {}", bot.username(), message.message()),
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] skeleton test failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn check(bot: &Client) -> eyre::Result<()> {
    super::buckets::wait_for_spawn(bot).await?;
    bot.write_command_packet("gamerule spawn_mobs false");
    bot.write_command_packet("difficulty normal");
    bot.write_command_packet("time set midnight");
    bot.wait_ticks(65).await;
    let health = bot.health()?;
    let xp = bot.experience()?.total;
    // Keep the bow AI, but take random strafing out of the exchange. At three
    // blocks the skeleton's spread is small and its arrow is still visible in flight.
    bot.write_command_packet(
        r#"summon skeleton ~ ~ ~3 {equipment:{mainhand:{id:bow}},attributes:[{id:"minecraft:movement_speed",base:0.0d}]}"#,
    );

    let mut skeleton = None;
    for _ in 0..60 {
        skeleton = bot.nearest_entity_by::<(), With<Skeleton>>(|_| true)?;
        if skeleton.is_some() {
            break;
        }
        bot.wait_ticks(1).await;
    }
    let skeleton = skeleton.ok_or_else(|| eyre::eyre!("summoned skeleton was never tracked"))?;
    let mut aimed = false;
    let mut arrow = false;
    for _ in 0..140 {
        aimed |= skeleton.component::<Aggressive>()?.0;
        arrow |= bot
            .nearest_entity_by::<(), With<Arrow>>(|_| true)?
            .is_some();
        if aimed && arrow && bot.health()? < health {
            break;
        }
        bot.wait_ticks(1).await;
    }
    eyre::ensure!(
        aimed && arrow,
        "missing skeleton attack observations (aimed: {aimed}, arrow in flight: {arrow})"
    );
    eyre::ensure!(
        bot.health()? < health,
        "skeleton's arrows missed the player"
    );
    println!(
        "[{}] saw an arrow in flight and took damage, health {health} -> {}",
        bot.username(),
        bot.health()?
    );

    bot.write_command_packet("give @s bow 1");
    bot.write_command_packet("give @s arrow 8");
    let count = |kind: &str| -> eyre::Result<u32> {
        Ok(bot
            .menu()?
            .slots()
            .iter()
            .filter(|stack| stack.kind().to_string() == kind)
            .map(|stack| stack.count() as u32)
            .sum())
    };
    let mut bow = None;
    for _ in 0..20 {
        let slots = bot.menu()?.slots();
        bow = (36..45).find(|&slot| slots[slot].kind().to_string() == "minecraft:bow");
        if bow.is_some() && count("minecraft:arrow")? == 8 {
            break;
        }
        bot.wait_ticks(1).await;
    }
    let bow = bow.ok_or_else(|| eyre::eyre!("missing bow in hotbar"))?;
    bot.set_selected_hotbar_slot((bow - 36) as u8);
    bot.wait_ticks(2).await;
    let id = skeleton.minecraft_id()?;
    let mut resting = skeleton.position()?;
    let mut shots = 0;
    for seq in 1..=7 {
        let Some(skeleton) = bot.entity_by_minecraft_id(id)? else {
            break;
        };
        let before = skeleton.health()?;
        if before <= 0.0 {
            break;
        }
        let aim = |at: Vec3| -> eyre::Result<(f32, f32)> {
            let eye = bot.position()? + Vec3::new(0.0, f64::from(1.62_f32), 0.0);
            let d = at - eye;
            Ok((
                (-d.x).atan2(d.z).to_degrees() as f32,
                (-d.y).atan2(d.x.hypot(d.z)).to_degrees() as f32,
            ))
        };
        let (y_rot, x_rot) = aim(skeleton.position()? + Vec3::new(0.0, 1.1, 0.0))?;
        bot.write_packet(ServerboundUseItem {
            hand: InteractionHand::MainHand,
            y_rot,
            x_rot,
            seq,
        });
        bot.wait_ticks(21).await;
        // Either shooter may have been knocked back during the draw.
        resting = skeleton.position()?;
        bot.look_at(resting + Vec3::new(0.0, 1.15, 0.0));
        bot.wait_ticks(1).await;
        bot.write_packet(ServerboundPlayerAction {
            action: Action::ReleaseUseItem,
            pos: Default::default(),
            direction: Direction::Down,
            seq: 0,
        });
        shots += 1;
        for _ in 0..8 {
            bot.wait_ticks(1).await;
            if skeleton.health().is_ok_and(|health| health < before) {
                break;
            }
        }
    }
    eyre::ensure!(
        count("minecraft:arrow")? < 8,
        "firing a bow consumed no ammunition"
    );
    eyre::ensure!(
        bot.entity_by_minecraft_id(id)?
            .is_none_or(|entity| entity.health().is_ok_and(|health| health <= 0.0)),
        "skeleton survived {shots} arrows"
    );

    bot.write_command_packet(&format!(
        "tp @s {:.5} {:.5} {:.5}",
        resting.x, resting.y, resting.z
    ));
    for _ in 0..60 {
        let gained = bot.experience()?.total - xp;
        if gained >= 5 || count("minecraft:bone")? > 0 {
            println!(
                "[{}] shot the skeleton dead with {shots} arrows and collected its drops ({gained} XP)",
                bot.username()
            );
            return Ok(());
        }
        bot.wait_ticks(1).await;
    }
    eyre::bail!("killed skeleton but collected neither bones nor XP")
}

async fn hostiles_check(bot: &Client) -> eyre::Result<()> {
    conversion(bot).await?;
    zombie_door_and_pickup(bot).await
}

async fn conversion(bot: &Client) -> eyre::Result<()> {
    super::buckets::wait_for_spawn(bot).await?;
    for command in [
        "gamerule spawn_mobs false",
        "difficulty normal",
        "time set midnight",
        "gamemode creative",
        "fill ~3 ~ ~ ~3 ~1 ~ powder_snow",
        r#"summon skeleton ~3 ~ ~ {equipment:{mainhand:{id:bow}},PersistenceRequired:1b,attributes:[{id:"minecraft:movement_speed",base:0.0d}]}"#,
    ] {
        bot.write_command_packet(command);
    }
    let mut shaking = false;
    for _ in 0..500 {
        bot.wait_ticks(1).await;
        if let Some(skeleton) = bot.nearest_entity_by::<(), With<Skeleton>>(|_| true)? {
            shaking |= skeleton.component::<StrayConversion>()?.0;
        } else if bot
            .nearest_entity_by::<(), With<Stray>>(|_| true)?
            .is_some()
        {
            eyre::ensure!(shaking, "skeleton never signalled its conversion");
            println!("Skeleton shook in powder snow and became a stray");
            return Ok(());
        }
    }
    eyre::bail!("no stray after 500 ticks (shaking: {shaking})")
}

async fn zombie_door_and_pickup(bot: &Client) -> eyre::Result<()> {
    let base = bot.position()?.to_block_pos_floor();
    let (bx, by, bz) = (base.x, base.y, base.z);

    // 1. Zombie picking up an iron sword and a diamond helmet, visible to the client.
    *HOSTILES.lock().unwrap() = HostilePackets::default();
    let px = bx + 6;
    for command in [
        "kill @e[type=!player]".to_string(),
        "difficulty hard".to_string(),
        "gamerule mob_griefing true".to_string(),
        format!(
            "summon zombie {}.5 {} {}.5 {{CanPickUpLoot:1b,NoAI:1b,equipment:{{}}}}",
            px, by, bz
        ),
    ] {
        bot.write_command_packet(&command);
    }
    let mut tracked = false;
    for _ in 0..40 {
        bot.wait_ticks(1).await;
        if bot
            .nearest_entity_by::<(), With<Zombie>>(|_| true)?
            .is_some()
        {
            tracked = true;
            break;
        }
    }
    eyre::ensure!(tracked, "pickup zombie was never tracked");
    bot.write_command_packet(&format!(
        r#"summon item {}.5 {} {}.5 {{PickupDelay:2s,Item:{{id:"minecraft:iron_sword",count:1}}}}"#,
        px, by, bz
    ));
    bot.write_command_packet(&format!(
        r#"summon item {}.5 {} {}.5 {{PickupDelay:2s,Item:{{id:"minecraft:diamond_helmet",count:1}}}}"#,
        px, by, bz
    ));
    let mut picked = false;
    for _ in 0..60 {
        bot.wait_ticks(1).await;
        let seen = HOSTILES.lock().unwrap();
        if seen.take_count >= 2 && seen.equipped_sword && seen.equipped_helmet {
            picked = true;
            break;
        }
    }
    let (take_count, equipped_sword, equipped_helmet) = {
        let seen = HOSTILES.lock().unwrap();
        (seen.take_count, seen.equipped_sword, seen.equipped_helmet)
    };
    eyre::ensure!(
        picked,
        "zombie never picked up both iron_sword and diamond_helmet (take={take_count}, sword={equipped_sword}, helmet={equipped_helmet})"
    );
    println!("Zombie picked up iron sword and diamond helmet");

    // 2. Zombie with CanBreakDoors:1b breaking a closed oak door on Hard to reach a villager.
    *HOSTILES.lock().unwrap() = HostilePackets::default();
    let door_x = bx + 10;
    let door_lower = BlockPos::new(door_x, by, bz);
    let door_upper = BlockPos::new(door_x, by + 1, bz);
    for command in [
        "kill @e[type=!player]".to_string(),
        format!(
            "fill {} {} {} {} {} {} stone",
            bx + 5,
            by - 1,
            bz - 3,
            bx + 15,
            by - 1,
            bz + 3
        ),
        format!(
            "fill {} {} {} {} {} {} air",
            bx + 5,
            by,
            bz - 3,
            bx + 15,
            by + 3,
            bz + 3
        ),
        format!(
            "fill {} {} {} {} {} {} stone",
            door_x,
            by,
            bz - 2,
            door_x + 4,
            by + 3,
            bz + 2
        ),
        format!(
            "fill {} {} {} {} {} {} air",
            door_x + 1,
            by,
            bz - 1,
            door_x + 3,
            by + 2,
            bz + 1
        ),
        format!("setblock {door_x} {by} {bz} oak_door[facing=east,half=lower,open=false]"),
        format!(
            "setblock {door_x} {} {bz} oak_door[facing=east,half=upper,open=false]",
            by + 1
        ),
        format!("summon villager {}.5 {by} {}.5 {{NoAI:1b}}", door_x + 2, bz),
        format!(
            "summon zombie {}.2 {by} {}.5 {{CanBreakDoors:1b}}",
            door_x - 1,
            bz
        ),
    ] {
        bot.write_command_packet(&command);
    }
    let world = bot.world()?;
    let mut door_seen = false;
    let mut broken = false;
    for _ in 0..400 {
        bot.wait_ticks(1).await;
        let lower_air = world
            .read()
            .get_block_state(door_lower)
            .is_some_and(|s| BlockKind::from(s) == BlockKind::Air);
        let upper_air = world
            .read()
            .get_block_state(door_upper)
            .is_some_and(|s| BlockKind::from(s) == BlockKind::Air);
        if !lower_air && !upper_air {
            door_seen = true;
        } else if door_seen && lower_air && upper_air {
            broken = true;
            break;
        }
    }
    // The bot's world changes before its handler sees the packets sent with the break.
    for _ in 0..40 {
        if HOSTILES.lock().unwrap().door_break_event {
            break;
        }
        bot.wait_ticks(1).await;
    }
    let seen = HOSTILES.lock().unwrap();
    eyre::ensure!(broken, "zombie never broke the oak door on Hard");
    eyre::ensure!(
        seen.cracks
            .iter()
            .any(|&(pos, p)| pos == door_upper && p == 0)
            && seen
                .cracks
                .iter()
                .any(|&(pos, p)| pos == door_upper && p == 9),
        "expected door crack progress packets at upper half, saw {:?}",
        seen.cracks
    );
    eyre::ensure!(
        seen.door_break_event,
        "missing level event 1021 on door break"
    );
    println!("Zombie broke oak door on Hard with cracking progress and level event");
    Ok(())
}
