//! Place the seven parts in survival and watch the charge turn into a health bar.
use super::buckets::{select, wait_for, wait_for_spawn};
use azalea::{
    BlockPos,
    core::direction::Direction,
    entity::EntityDataValue,
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket as Packet,
        c_boss_event::Operation,
        s_interact::InteractionHand,
        s_use_item_on::{BlockHit, ServerboundUseItemOn},
    },
    registry::builtin::{BlockKind, EntityKind},
};
use eyre::Result;
use std::sync::Mutex;

#[derive(Default)]
struct Seen {
    boss: Option<i32>,
    uuid: String,
    fired: bool,
    invulnerable: bool,
    bar: bool,
    charging: bool,
    blast: bool,
    hurt: bool,
    damaged: bool,
}

static SEEN: std::sync::LazyLock<Mutex<Seen>> = std::sync::LazyLock::new(Default::default);

pub(super) async fn handle(bot: Client, event: Event, restarted: bool) -> Result<()> {
    match event {
        Event::Init => {
            if let Err(e) = check(&bot, restarted).await {
                eprintln!("Wither test failed: {e:#}");
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(p) => {
            let mut seen = SEEN.lock().unwrap();
            match &*p {
                Packet::AddEntity(add) if add.entity_type == EntityKind::Wither => {
                    seen.boss = Some(add.id.0);
                    seen.uuid = add.uuid.to_string();
                }
                Packet::LevelEvent(e) if e.event_type == 1024 => seen.fired = true,
                Packet::SetEntityData(data) if seen.boss == Some(data.id.0) => {
                    seen.invulnerable |= data.packed_items.0.iter().any(|field| {
                        field.index == 19 && matches!(field.value, EntityDataValue::Int(1..=220))
                    });
                }
                Packet::BossEvent(b) => match &b.operation {
                    Operation::Add(add) if add.progress < 1. => seen.bar = true,
                    Operation::UpdateProgress(value) if seen.bar && *value < 1. => {
                        if seen.blast {
                            seen.damaged = true;
                        } else {
                            seen.charging = true;
                        }
                    }
                    _ => (),
                },
                Packet::SetHealth(h) if seen.charging && h.health < 20. => seen.hurt = true,
                Packet::Explode(blast) if seen.charging && blast.radius == 7. => seen.blast = true,
                _ => (),
            }
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("Wither test failed: {event:?}");
            std::process::exit(1);
        }
        _ => (),
    }
    Ok(())
}

async fn check(bot: &Client, restarted: bool) -> Result<()> {
    wait_for_spawn(bot).await?;
    if restarted {
        let uuid = std::fs::read_to_string("wither.uuid")?;
        wait_for(bot, "damaged Wither and fresh shot after restart", || {
            let seen = SEEN.lock().unwrap();
            Ok(seen.uuid == uuid && seen.bar && !seen.invulnerable && seen.fired)
        })
        .await?;
        println!("The same damaged Wither fired again after the restart");
        return Ok(());
    }
    for command in [
        "gamerule spawn_mobs false",
        "difficulty normal",
        "tp @s 41.5 -60 40.5 0 0",
        "give @s soul_sand 4",
        "give @s wither_skeleton_skull 3",
    ] {
        bot.write_command_packet(command);
    }
    wait_for(bot, "plot", || {
        Ok(bot.position()?.x > 41.
            && bot
                .world()?
                .read()
                .get_block_state(BlockPos::new(41, -61, 42))
                .is_some())
    })
    .await?;
    use Direction::{East, Up, West};
    select(bot, "minecraft:soul_sand").await?;
    for (i, (x, y, face)) in [
        (41, -61, Up),
        (41, -60, Up),
        (41, -59, West),
        (41, -59, East),
        (40, -59, Up),
        (42, -59, Up),
        (41, -59, Up),
    ]
    .into_iter()
    .enumerate()
    {
        if i == 4 {
            select(bot, "minecraft:wither_skeleton_skull").await?;
        }
        let pos = BlockPos::new(x, y, 42);
        bot.write_packet(ServerboundUseItemOn {
            hand: InteractionHand::MainHand,
            block_hit: BlockHit {
                block_pos: pos,
                direction: face,
                location: pos.center(),
                inside: false,
                world_border: false,
            },
            seq: i as u32 + 1,
        });
        if i < 6 {
            let placed = match face {
                West => BlockPos::new(40, y, 42),
                East => BlockPos::new(42, y, 42),
                _ => BlockPos::new(x, y + 1, 42),
            };
            wait_for(bot, &format!("placement {i}"), || {
                Ok(bot
                    .world()?
                    .read()
                    .get_block_state(placed)
                    .is_some_and(|b| BlockKind::from(b) != BlockKind::Air))
            })
            .await?;
        }
    }
    wait_for(bot, "charging bossbar", || {
        let seen = SEEN.lock().unwrap();
        Ok(seen.charging && seen.invulnerable)
    })
    .await?;
    bot.write_command_packet("tp @s 41.5 -60 30.5");
    for _ in 0..60 {
        if SEEN.lock().unwrap().blast {
            break;
        }
        bot.wait_ticks(5).await;
    }
    wait_for(bot, "spawn explosion damage", || {
        let seen = SEEN.lock().unwrap();
        Ok(seen.blast && seen.hurt)
    })
    .await?;
    bot.write_command_packet("effect give @e[type=wither,limit=1] instant_health 1 2");
    wait_for(bot, "boss health", || Ok(SEEN.lock().unwrap().damaged)).await?;
    bot.write_command_packet("effect give @s resistance infinite 4 true");
    std::fs::write("wither.uuid", &SEEN.lock().unwrap().uuid)?;
    println!("Wither charged, exploded and took damage");
    Ok(())
}
