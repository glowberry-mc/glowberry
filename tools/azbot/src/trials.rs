//! Fights a trial for its key, spends that key on a vault, then takes a hit
//! from a breeze and kills it for its rods.
use super::buckets::{select, wait_for, wait_for_spawn};
use azalea::{
    BlockPos,
    core::{direction::Direction, entity_id::MinecraftEntityId},
    ecs::query::With,
    entity::metadata::{Breeze, Item, ItemItem, Silverfish},
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket as Packet,
        s_interact::InteractionHand,
        s_use_item_on::{BlockHit, ServerboundUseItemOn},
    },
    registry::builtin::ItemKind,
};
use eyre::{Result, ensure};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

const VAULT: BlockPos = BlockPos::new(41, -60, 34);

static HIT: AtomicBool = AtomicBool::new(false);
static BURST: AtomicBool = AtomicBool::new(false);

pub(super) async fn handle(bot: Client, event: Event) -> Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = check(&bot).await {
                eprintln!("Trial test failed: {error:#}");
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => match &*packet {
            Packet::SetHealth(health) if health.health < 20. => HIT.store(true, Relaxed),
            Packet::Explode(blast) if blast.radius == 3. => BURST.store(true, Relaxed),
            _ => (),
        },
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("Trial test failed: {event:?}");
            std::process::exit(1);
        }
        Event::Chat(message) => println!("[{}] {}", bot.username(), message.message()),
        _ => (),
    }
    Ok(())
}

fn count(bot: &Client, kind: ItemKind) -> Result<i32> {
    let slots = bot.menu()?.slots();
    Ok(slots
        .iter()
        .filter(|slot| slot.kind() == kind)
        .map(|slot| slot.count())
        .sum())
}

fn carried(bot: &Client) -> Result<i32> {
    Ok(bot.menu()?.slots().iter().map(|slot| slot.count()).sum())
}

/// Follows a mob with the sword until it falls, then stands where it fell.
async fn kill(bot: &Client, id: MinecraftEntityId) -> Result<()> {
    for _ in 0..30 {
        let Some(mob) = bot.entity_by_minecraft_id(id)? else {
            return Ok(());
        };
        let at = mob.position()?;
        bot.write_command_packet(&format!("tp @s {:.3} -60 {:.3}", at.x, at.z));
        if mob.health()? <= 0. {
            return Ok(());
        }
        if at.y < -58.5 {
            mob.look_at()?;
            mob.attack();
        }
        bot.wait_ticks(14).await;
    }
    eyre::bail!("a mob survived the sword")
}

async fn open_vault(bot: &Client, seq: u32) -> Result<()> {
    select(bot, "minecraft:trial_key").await?;
    bot.write_packet(ServerboundUseItemOn {
        hand: InteractionHand::MainHand,
        block_hit: BlockHit {
            block_pos: VAULT,
            direction: Direction::South,
            location: VAULT.center(),
            inside: false,
            world_border: false,
        },
        seq,
    });
    Ok(())
}

/// Waits up to five times as long as `wait_for`, enough for a trial or a vault
/// to run its course.
async fn wait_long(
    bot: &Client,
    message: &str,
    mut ready: impl FnMut() -> Result<bool>,
) -> Result<()> {
    for _ in 0..4 {
        if wait_for(bot, message, &mut ready).await.is_ok() {
            return Ok(());
        }
    }
    wait_for(bot, message, ready).await
}

async fn check(bot: &Client) -> Result<()> {
    wait_for_spawn(bot).await?;
    for command in [
        // The trial needs spawn_mobs. Keep natural monsters such as slimes away.
        "time set noon",
        "gamerule spawn_monsters false",
        "difficulty normal",
        "tp @s 41.5 -60 40.5 0 0",
        "effect give @s resistance infinite 2",
        r#"give @s netherite_sword[enchantments={"minecraft:sharpness":5}]"#,
    ] {
        bot.write_command_packet(command);
    }
    wait_for(bot, "plot not loaded", || {
        Ok(bot.position()?.x > 41. && bot.world()?.read().get_block_state(VAULT).is_some())
    })
    .await?;

    bot.write_command_packet(
        r#"setblock 41 -60 44 trial_spawner{normal_config:{total_mobs:2,simultaneous_mobs:1,ticks_between_spawn:20,spawn_potentials:[{data:{entity:{id:"minecraft:silverfish"}},weight:1}],loot_tables_to_eject:[{data:"minecraft:spawners/trial_chamber/key",weight:1}]}}"#,
    );
    select(bot, "minecraft:netherite_sword").await?;
    for round in 1..=2 {
        let mut mob = None;
        wait_long(bot, &format!("no mob in round {round}"), || {
            mob = bot
                .nearest_entity_by::<(), With<Silverfish>>(|_| true)?
                .filter(|mob| mob.health().is_ok_and(|health| health > 0.))
                .map(|mob| mob.minecraft_id())
                .transpose()?;
            Ok(mob.is_some())
        })
        .await?;
        kill(bot, mob.unwrap()).await?;
    }
    bot.write_command_packet("tp @s 41.5 -59 44.5");
    wait_long(bot, "the trial paid no key", || {
        Ok(count(bot, ItemKind::TrialKey)? == 1)
    })
    .await?;

    bot.write_command_packet("setblock 41 -60 44 air");
    bot.write_command_packet("gamerule spawn_mobs false");
    bot.write_command_packet("setblock 41 -60 34 vault[facing=south]");
    bot.write_command_packet("tp @s 41.5 -60 36.5 180 20");
    bot.wait_ticks(30).await;
    let before = carried(bot)?;
    open_vault(bot, 1).await?;
    wait_for(bot, "the vault left the key", || {
        Ok(count(bot, ItemKind::TrialKey)? == 0)
    })
    .await?;
    bot.write_command_packet("tp @s 41.5 -60 35.5 180 20");
    // The key itself is gone from the count.
    wait_long(
        bot,
        "the vault paid nothing",
        || Ok(carried(bot)? >= before),
    )
    .await?;
    // It has to finish before it could take another key.
    bot.wait_ticks(200).await;
    let before = carried(bot)?;
    bot.write_command_packet("give @s trial_key 1");
    open_vault(bot, 2).await?;
    bot.wait_ticks(60).await;
    ensure!(
        count(bot, ItemKind::TrialKey)? == 1 && carried(bot)? == before + 1,
        "the vault paid twice"
    );

    for command in [
        "setblock 41 -60 34 air",
        "effect clear @s",
        "effect give @s instant_health 1 3",
        "tp @s 41.5 -60 40.5 0 0",
    ] {
        bot.write_command_packet(command);
    }
    select(bot, "minecraft:netherite_sword").await?;
    bot.wait_ticks(5).await;
    HIT.store(false, Relaxed);
    bot.write_command_packet("summon breeze 41.5 -60 47.5");
    wait_long(bot, "the breeze never hit", || {
        Ok(HIT.load(Relaxed) && BURST.load(Relaxed))
    })
    .await?;
    bot.write_command_packet("effect give @s resistance infinite 4");
    let breeze = bot
        .nearest_entity_by::<(), With<Breeze>>(|_| true)?
        .ok_or_else(|| eyre::eyre!("missing breeze"))?
        .minecraft_id()?;
    kill(bot, breeze).await?;
    wait_for(bot, "the breeze dropped no rod", || {
        // It slides on after a last leap, away from what it dropped.
        let rod = bot.nearest_entity_by::<&ItemItem, With<Item>>(|item: &ItemItem| {
            item.0.kind() == ItemKind::BreezeRod
        })?;
        if let Some(rod) = rod {
            let at = rod.position()?;
            bot.write_command_packet(&format!("tp @s {:.3} -60 {:.3}", at.x, at.z));
        }
        Ok(count(bot, ItemKind::BreezeRod)? > 0)
    })
    .await?;
    println!("Won a key, opened a vault once and beat a breeze");
    Ok(())
}
