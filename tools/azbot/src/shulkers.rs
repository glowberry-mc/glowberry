//! Fight on a flat shelf, then collect an ordinary looking cloud owned by a dragon.
use super::{
    buckets::{select, use_at, wait_for_spawn},
    end::wait,
};
use azalea::{
    Vec3,
    prelude::*,
    protocol::packets::game::{ClientboundGamePacket as Packet, s_attack::ServerboundAttack},
    registry::builtin::{EntityKind, MobEffect},
};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering::Relaxed};

static SHELL: AtomicI32 = AtomicI32::new(0);
static BULLET: AtomicBool = AtomicBool::new(false);
static LIFTED: AtomicBool = AtomicBool::new(false);

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Init => {
            if let Err(err) = fight(&bot).await {
                eprintln!("Shulker fight failed at {:?} with {err:#}", bot.position());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => match &*packet {
            Packet::AddEntity(e) if e.entity_type == EntityKind::Shulker => {
                SHELL.store(e.id.0, Relaxed)
            }
            Packet::AddEntity(e) if e.entity_type == EntityKind::ShulkerBullet => {
                BULLET.store(true, Relaxed)
            }
            Packet::UpdateMobEffect(effect)
                if effect.mob_effect == MobEffect::Levitation
                    && effect.data.amplifier == 0
                    && effect.data.duration == 200 =>
            {
                LIFTED.store(true, Relaxed)
            }
            _ => {}
        },
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("Shulker fight interrupted {event:?}");
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn fight(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    for cmd in [
        "gamerule spawn_mobs false",
        "difficulty normal",
        "tp @s 8.5 -60 8.5",
        "fill 5 -61 5 13 -61 11 stone",
        // Looting VIII makes the shell certain.
        r#"give @s netherite_sword[enchantments={"minecraft:looting":8}]"#,
        "summon shulker 10.5 -60 8.5 {Health:3f,Color:5b}",
    ] {
        bot.write_command_packet(cmd);
    }
    select(bot, "minecraft:netherite_sword").await?;
    wait(bot, "no bullet or Levitation", || {
        Ok(BULLET.load(Relaxed) && LIFTED.load(Relaxed))
    })
    .await?;
    bot.write_command_packet("effect clear @s levitation");
    bot.write_packet(ServerboundAttack {
        entity_id: SHELL.load(Relaxed).into(),
    });
    wait(bot, "shulker survived the attack", || {
        Ok(bot
            .entity_by_minecraft_id(SHELL.load(Relaxed).into())?
            .is_none_or(|mob| mob.health().is_ok_and(|health| health <= 0.)))
    })
    .await?;
    bot.write_command_packet("tp @s 10.5 -60 8.5");
    select(bot, "minecraft:shulker_shell").await?;
    for cmd in [
        "summon ender_dragon 30 -50 8 {NoAI:1b,UUID:[I;0,0,0,81]}",
        "summon area_effect_cloud 10.5 -60 8.5 {Radius:3f}",
        "data merge entity @e[type=area_effect_cloud,limit=1] {Owner:[I;0,0,0,81]}",
        "give @s glass_bottle",
    ] {
        bot.write_command_packet(cmd);
    }
    select(bot, "minecraft:glass_bottle").await?;
    use_at(bot, Vec3::new(10.5, -58., 12.), 1)?;
    select(bot, "minecraft:dragon_breath").await?;
    bot.write_command_packet("execute if data entity @e[type=area_effect_cloud,limit=1] {Radius:2.5f} run give @s emerald");
    select(bot, "minecraft:emerald").await?;
    println!("Took Levitation, collected a shell and bottled dragon's breath");
    Ok(())
}
