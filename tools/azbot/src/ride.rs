//! Azalea does not move a passenger locally. Observe the seat and leash
//! packets as well as the tracked animals and the dismount teleport.
use std::sync::atomic::{AtomicI32, Ordering::Relaxed};

use azalea::{
    BlockPos, EntityRef, Vec3, WalkDirection,
    core::direction::Direction,
    ecs::query::With,
    entity::metadata::{Cow, Item, LeashKnot, Pig},
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket as Packet,
        s_interact::{InteractionHand, ServerboundInteract},
        s_move_vehicle::ServerboundMoveVehicle,
        s_player_input::ServerboundPlayerInput,
        s_use_item::ServerboundUseItem,
        s_use_item_on::{BlockHit, ServerboundUseItemOn},
    },
    registry::{builtin::ItemKind, item::components::Damage},
};

use super::{
    buckets::{select, wait_for, wait_for_spawn},
    spider::summoned,
};

static VEHICLE: AtomicI32 = AtomicI32::new(0);
static HOLDER: AtomicI32 = AtomicI32::new(0);

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = ride(&bot).await {
                eprintln!("Riding failed: {error:#}");
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => match &*packet {
            Packet::SetPassengers(p) => {
                if p.passengers.contains(&bot.minecraft_id()?) {
                    VEHICLE.store(p.vehicle.0, Relaxed);
                } else if p.vehicle.0 == VEHICLE.load(Relaxed) {
                    VEHICLE.store(0, Relaxed);
                }
            }
            Packet::SetEntityLink(p) => HOLDER.store(p.dest_id.0, Relaxed),
            _ => {}
        },
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("Riding failed: {event:?}");
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

pub(super) fn interact(bot: &Client, mob: &EntityRef) -> eyre::Result<()> {
    bot.write_packet(ServerboundInteract {
        entity_id: mob.minecraft_id()?,
        hand: InteractionHand::MainHand,
        location: Vec3::new(0., 0.25, 0.).into(),
        using_secondary_action: false,
    });
    Ok(())
}

/// Has the server steer the mount. It waits for a new driver's client to
/// either move the mount or press a key, and Azalea never moves one itself.
pub(super) async fn take_reins(bot: &Client) {
    bot.write_packet(ServerboundPlayerInput {
        forward: true,
        ..Default::default()
    });
    bot.wait_ticks(2).await;
    bot.write_packet(ServerboundPlayerInput::default());
}

async fn ride(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    bot.write_command_packet("gamerule spawn_mobs false");
    bot.write_command_packet("gamerule natural_health_regeneration false");
    bot.write_command_packet("fill 7 -51 0 9 -51 12 stone");
    bot.write_command_packet("tp @s 8.5 -50 1.5 0 0");
    bot.write_command_packet("give @s saddle");
    bot.write_command_packet("give @s carrot_on_a_stick");
    bot.write_command_packet("give @s lead");
    let pig = summoned::<Pig>(bot, "summon pig 8.5 -50 3.5 {NoAI:1b}").await?;
    let saddle = select(bot, "minecraft:saddle").await?;
    interact(bot, &pig)?;
    wait_for(bot, "pig did not take the saddle", || {
        Ok(bot.menu()?.slots()[saddle].count() == 0)
    })
    .await?;
    let stick = select(bot, "minecraft:carrot_on_a_stick").await?;
    bot.set_direction(0., 0.)?;
    interact(bot, &pig)?;
    wait_for(bot, "did not mount pig", || {
        Ok(VEHICLE.load(Relaxed) == pig.minecraft_id()?.0)
    })
    .await?;
    take_reins(bot).await;
    bot.write_packet(ServerboundUseItem {
        hand: InteractionHand::MainHand,
        y_rot: 0.,
        x_rot: 0.,
        seq: 1,
    });
    wait_for(bot, "no steering or incorrect boost damage", || {
        let slots = bot.menu()?.slots();
        Ok(slots[stick]
            .get_component::<Damage>()
            .is_some_and(|d| d.amount == 7)
            && pig.position()?.z > 5.5)
    })
    .await?;
    // Take over from server steering and report the drop off the platform.
    for y in [-50., -52., -55., -58., -60.] {
        bot.write_packet(ServerboundMoveVehicle {
            pos: Vec3::new(8.5, y, 14.5),
            look_direction: Default::default(),
            on_ground: y == -60.,
        });
        bot.wait_ticks(2).await;
    }
    wait_for(
        bot,
        "the ten block fall should hurt both pig and rider",
        || Ok(pig.health()? == 3. && bot.health()? == 13.),
    )
    .await?;
    println!("Reported a ten block fall, leaving the pig on 3 health and the rider on 13");
    bot.write_packet(ServerboundPlayerInput {
        shift: true,
        ..Default::default()
    });
    wait_for(bot, "wrong dismount position", || {
        let p = bot.position()?;
        Ok(VEHICLE.load(Relaxed) == 0
            && (p.x - 7.5).abs() < 0.01
            && (p.y + 60.).abs() < 0.01
            && (p.z - pig.position()?.z).abs() < 1.5)
    })
    .await?;
    bot.write_packet(ServerboundPlayerInput::default());
    println!("Saddled, steered and boosted a pig, spent seven durability and landed beside it");

    bot.write_command_packet("tp @s 12.5 -60 5.5 0 0");
    bot.write_command_packet("setblock 14 -60 12 oak_fence");
    // Prevent wandering. Disabling AI would also stop the lead moving the cow.
    let cow = summoned::<Cow>(
        bot,
        r#"summon cow 12.5 -60 3.5 {attributes:[{id:"minecraft:movement_speed",base:0.0d}]}"#,
    )
    .await?;
    let lead = select(bot, "minecraft:lead").await?;
    interact(bot, &cow)?;
    let held = || {
        Ok(HOLDER.load(Relaxed) == bot.minecraft_id()?.0 && bot.menu()?.slots()[lead].count() == 0)
    };
    wait_for(bot, "cow did not take the lead", held).await?;
    bot.set_direction(0., 0.)?;
    bot.walk(WalkDirection::Forward);
    wait_for(bot, "did not reach the fence", || {
        Ok(bot.position()?.z >= 11.8)
    })
    .await?;
    bot.walk(WalkDirection::None);
    wait_for(bot, "cow did not follow the lead", || {
        Ok(cow.position()?.z > 5.)
    })
    .await?;
    let pos = BlockPos::new(14, -60, 12);
    bot.write_packet(ServerboundUseItemOn {
        hand: InteractionHand::MainHand,
        seq: 2,
        block_hit: BlockHit {
            block_pos: pos,
            direction: Direction::Up,
            location: pos.center(),
            inside: false,
            world_border: false,
        },
    });
    let knot = || bot.nearest_entity_by::<(), With<LeashKnot>>(|_| true);
    wait_for(bot, "no knot on the fence", || {
        let Some(k) = knot()? else {
            return Ok(false);
        };
        Ok(HOLDER.load(Relaxed) == k.minecraft_id()?.0)
    })
    .await?;
    // Walking away from a tied cow leaves it tied. Take the lead back
    // before walking out of range, and hold the cow still for the snap.
    interact(bot, &knot()?.unwrap())?;
    wait_for(bot, "lead did not return to player", held).await?;
    bot.write_command_packet("setblock 12 -60 10 stone");
    bot.write_command_packet("setblock 12 -59 10 stone");
    bot.set_direction(0., 0.)?;
    bot.walk(WalkDirection::Forward);
    wait_for(bot, "lead did not snap", || Ok(HOLDER.load(Relaxed) == 0)).await?;
    bot.walk(WalkDirection::None);
    wait_for(bot, "missing lead drop", || {
        Ok(bot.nearest_entity_by::<(), With<Item>>(|_| true)?.is_some())
    })
    .await?;
    let drop = bot
        .nearest_entity_by::<(), With<Item>>(|_| true)?
        .ok_or_else(|| eyre::eyre!("missing lead drop"))?;
    bot.wait_ticks(14).await;
    if let Ok(at) = drop.position() {
        bot.write_command_packet(&format!("tp @s {} {} {}", at.x, at.y, at.z));
    }
    wait_for(bot, "did not recover exactly one lead", || {
        Ok(bot
            .menu()?
            .slots()
            .iter()
            .filter(|s| s.kind() == ItemKind::Lead)
            .map(|s| s.count())
            .sum::<i32>()
            == 1)
    })
    .await?;
    println!("Tied a cow, took back the lead, walked until it snapped and collected one lead");
    Ok(())
}
