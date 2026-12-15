//! Azalea has no moving piston simulation. Sample server-side feet with
//! relative commands and predict the slime impulse from the block event.
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering::Relaxed};

use azalea::{
    BlockPos,
    entity::Physics,
    prelude::*,
    protocol::packets::game::ClientboundGamePacket as Packet,
    registry::{
        builtin::{BlockKind, EntityKind, ItemKind},
        item::components::Container,
    },
};
use eyre::{Result, ensure};

use super::buckets::{select, wait_for, wait_for_spawn};

static EXTENDED: AtomicI32 = AtomicI32::new(0);
static ITEM: AtomicI32 = AtomicI32::new(-1);
static AIRBORNE: AtomicBool = AtomicBool::new(false);
static LAUNCHED: AtomicBool = AtomicBool::new(false);

pub(super) async fn handle(bot: Client, event: Event) -> Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = check(&bot).await {
                eprintln!("Piston test failed: {error:#}, feet {:?}", bot.position());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => match &*packet {
            Packet::BlockEvent(e) if e.block == BlockKind::Piston && e.action_id == 0 => {
                EXTENDED.store(e.pos.x, Relaxed);
                if e.pos.x == 72 {
                    bot.query_self::<&mut Physics, _>(|mut body| body.velocity.y = 1.)?;
                }
            }
            Packet::AddEntity(e)
                if e.entity_type == EntityKind::Item
                    && (e.position.x - 72.5).abs() < 0.2
                    && (e.position.z - 40.5).abs() < 0.2 =>
            {
                ITEM.store(e.id.0, Relaxed)
            }
            Packet::SetEntityMotion(e)
                if e.id.0 == ITEM.load(Relaxed) && e.delta.to_vec3().y > 0.8 =>
            {
                LAUNCHED.store(true, Relaxed);
            }
            Packet::EntityPositionSync(e)
                if e.id.0 == ITEM.load(Relaxed) && e.position.end_position().y > -56. =>
            {
                LAUNCHED.store(true, Relaxed);
            }
            _ => {}
        },
        // The two clients of the block event (local physics and the
        // server's item tracker) can be several ticks apart under load.
        Event::Tick if EXTENDED.load(Relaxed) == 72 && bot.position()?.y > -55. => {
            AIRBORNE.store(true, Relaxed);
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("Piston test failed: {event:?}");
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn check(bot: &Client) -> Result<()> {
    wait_for_spawn(bot).await?;
    let world = bot.world()?;
    let block = |x, y, z| {
        world
            .read()
            .get_block_state(BlockPos::new(x, y, z))
            .map(BlockKind::from)
    };
    let cmd = |command: &str| bot.write_command_packet(command);
    cmd("tp @s 64.5 -60 44.5");
    wait_for(bot, "plot did not load", || {
        Ok(bot.position()?.x > 64. && block(64, -60, 40).is_some())
    })
    .await?;
    cmd("setblock 64 -60 40 piston[facing=up]");
    cmd("setblock 64 -59 40 stone");
    cmd("setblock 67 -60 40 piston[facing=east]");
    cmd("setblock 68 -61 40 obsidian");
    cmd("setblock 68 -60 40 honey_block");
    cmd("setblock 72 -60 40 piston[facing=up]");
    cmd("setblock 72 -59 40 slime_block");
    for (base, x, y, target_x, target_y) in [
        (64, 64.5, -58., 64, -57),
        (67, 68.5, -59.0625, 69, -60),
        (72, 72.5, -58., 72, -58),
    ] {
        cmd(&format!("tp @s {x} {y} 40.5"));
        wait_for(bot, "did not stand on the load", || {
            let p = bot.position()?;
            Ok((p.x - x).abs() < 0.01
                && (p.y - y).abs() < 0.01
                && bot.component::<Physics>()?.on_ground())
        })
        .await?;
        bot.wait_ticks(3).await;
        if base == 72 {
            cmd(
                r#"summon item 72.5 -58 40.5 {Item:{id:"minecraft:diamond",count:1},PickupDelay:32767s,Motion:[0d,0d,0d]}"#,
            );
            wait_for(
                bot,
                "missing slime witness",
                || Ok(ITEM.load(Relaxed) != -1),
            )
            .await?;
        }
        cmd(&format!("setblock {} -60 40 redstone_block", base - 1));
        wait_for(bot, "no extension event", || {
            Ok(EXTENDED.load(Relaxed) == base)
        })
        .await?;
        if base == 72 {
            wait_for(bot, "player did not rise after slime extension", || {
                Ok(AIRBORNE.load(Relaxed) || bot.position()?.y > -55.)
            })
            .await?;
            wait_for(bot, "server did not launch the item", || {
                Ok(LAUNCHED.load(Relaxed))
            })
            .await?;
        } else {
            bot.wait_ticks(3).await;
            cmd("setblock ~ ~ ~3 gold_block");
            wait_for(
                bot,
                &format!("server feet missed {target_x} {target_y}"),
                || Ok(block(target_x, target_y, 43) == Some(BlockKind::GoldBlock)),
            )
            .await?;
        }
    }
    cmd("tp @s 76.5 -60 43.5");
    cmd("setblock 76 -60 40 piston[facing=east]");
    cmd(
        r#"setblock 77 -60 40 blue_shulker_box{Items:[{Slot:0b,id:"minecraft:emerald",count:13}]}"#,
    );
    wait_for(bot, "box was not placed", || {
        Ok(block(77, -60, 40) == Some(BlockKind::BlueShulkerBox))
    })
    .await?;
    cmd("setblock 75 -60 40 redstone_block");
    wait_for(bot, "box piston did not fire", || {
        Ok(EXTENDED.load(Relaxed) == 76)
    })
    .await?;
    bot.wait_ticks(4).await;
    cmd("tp @s 78.5 -60 40.5");
    let slot = select(bot, "minecraft:blue_shulker_box").await?;
    let slots = bot.menu()?.slots();
    ensure!(
        slots
            .iter()
            .filter(|s| s.kind() == ItemKind::BlueShulkerBox)
            .count()
            == 1
            && slots[slot].get_component::<Container>().is_some_and(|c| c
                .items
                .first()
                .and_then(Option::as_ref)
                .is_some_and(|s| s.kind == ItemKind::Emerald && s.count == 13)),
        "expected one box with 13 emeralds"
    );
    println!("Checked piston lift, honey drag, slime launch and packed shulker");
    Ok(())
}
