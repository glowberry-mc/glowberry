//! Two independent connections check both ends of the fishing line.

use std::sync::atomic::{AtomicI32, Ordering::Relaxed};

use azalea::{
    BlockPos,
    ecs::query::With,
    entity::{
        EntityDataValue,
        metadata::{Biting, FishingBobber, HookedEntity, Pig},
    },
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket, s_interact::InteractionHand, s_use_item::ServerboundUseItem,
    },
    registry::{
        builtin::{BlockKind, EntityKind, ItemKind},
        item::components::Damage,
    },
};

use super::buckets::{select, wait_for, wait_for_spawn};

#[derive(Clone, Copy)]
pub(super) enum Role {
    Angler,
    Observer,
}

pub(super) async fn handle(bot: Client, event: Event, role: Role) -> eyre::Result<()> {
    match event {
        Event::Init => {
            let result = match role {
                Role::Angler => fish(&bot).await,
                Role::Observer => observe(&bot).await,
            };
            if let Err(error) = result {
                eprintln!("[{}] fishing test failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) if matches!(role, Role::Observer) => match &*packet {
            ClientboundGamePacket::AddEntity(entity) => match entity.entity_type {
                EntityKind::Player => PLAYER.store(entity.id.0, Relaxed),
                EntityKind::Pig => PIG.store(entity.id.0, Relaxed),
                EntityKind::FishingBobber
                    if entity.data != 0 && entity.data == PLAYER.load(Relaxed) =>
                {
                    LINE.store(entity.id.0, Relaxed);
                }
                _ => {}
            },
            ClientboundGamePacket::SetEntityData(data) if data.id.0 == LINE.load(Relaxed) => {
                let pig = PIG.load(Relaxed);
                if pig != 0
                    && data.packed_items.0.iter().any(|entry| {
                        entry.index == 8 && entry.value == EntityDataValue::Int(pig + 1)
                    })
                {
                    HOOKED.store(data.id.0, Relaxed);
                }
            }
            ClientboundGamePacket::RemoveEntities(gone) => {
                let hooked = HOOKED.load(Relaxed);
                if hooked != 0 && gone.entity_ids.iter().any(|id| id.0 == hooked) {
                    println!("Saw the other player's line hook the pig and disappear");
                    std::process::exit(0);
                }
            }
            _ => {}
        },
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] fishing test failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

static PLAYER: AtomicI32 = AtomicI32::new(0);
static PIG: AtomicI32 = AtomicI32::new(0);
static LINE: AtomicI32 = AtomicI32::new(0);
static HOOKED: AtomicI32 = AtomicI32::new(0);

async fn observe(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    println!("Watching for a fishing line");
    bot.wait_ticks(600).await;
    eyre::bail!("missing line, attachment or removal")
}

async fn fish(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    bot.write_command_packet("gamerule spawn_mobs false");
    bot.write_command_packet("tp @s 8.5 -60 0.5");
    bot.write_command_packet(
        r#"give @s fishing_rod[enchantments={"minecraft:lure":3,"minecraft:luck_of_the_sea":3}]"#,
    );
    let rod = select(bot, "minecraft:fishing_rod").await?;
    let damage = || {
        let slots = bot.menu()?.slots();
        eyre::ensure!(
            slots[rod].kind() == ItemKind::FishingRod,
            "missing fishing rod"
        );
        Ok::<_, eyre::Report>(slots[rod].get_component::<Damage>().map_or(0, |d| d.amount))
    };
    let mut seq = 0;
    let mut click = |pitch| {
        seq += 1;
        bot.write_packet(ServerboundUseItem {
            hand: InteractionHand::MainHand,
            y_rot: 0.0,
            x_rot: pitch,
            seq,
        });
    };
    let bobber = || bot.nearest_entity_by::<(), With<FishingBobber>>(|_| true);
    bot.write_command_packet("summon pig 8.5 -60 3.5 {NoAI:1b}");
    wait_for(bot, "no pig", || {
        Ok(bot.nearest_entity_by::<(), With<Pig>>(|_| true)?.is_some())
    })
    .await?;
    click(20.0);
    wait_for(bot, "hook missed the pig", || {
        Ok(bot
            .nearest_entity_by::<&HookedEntity, With<FishingBobber>>(|target: &HookedEntity| {
                target.0 != 0
            })?
            .is_some())
    })
    .await?;
    bot.wait_ticks(3).await;
    click(20.0);
    wait_for(bot, "expected five damage from the pig", || {
        Ok(damage()? == 5 && bobber()?.is_none())
    })
    .await?;
    println!("Hooked a pig and spent five durability");
    bot.write_command_packet("tp @s 20.5 -60 0.5");
    bot.write_command_packet("fill 17 -62 2 23 -61 10 air");
    bot.write_command_packet("fill 17 -62 2 23 -61 10 water");
    let world = bot.world()?;
    wait_for(bot, "pool did not fill", || {
        Ok(world
            .read()
            .get_block_state(BlockPos::new(20, -61, 6))
            .map(BlockKind::from)
            == Some(BlockKind::Water))
    })
    .await?;
    click(22.0);
    wait_for(bot, "no bobber", || Ok(bobber()?.is_some())).await?;
    bot.set_selected_hotbar_slot(((rod - 36 + 1) % 9) as u8);
    wait_for(bot, "line survived swapping away from rod", || {
        Ok(bobber()?.is_none())
    })
    .await?;
    select(bot, "minecraft:fishing_rod").await?;
    eyre::ensure!(damage()? == 5, "swapping damaged the rod");
    println!("Changing hotbar slot removed the bobber");

    let xp = bot.experience()?.total;
    click(22.0);
    for _ in 0..600 {
        if bot
            .nearest_entity_by::<&Biting, With<FishingBobber>>(|bite: &Biting| bite.0)?
            .is_some()
        {
            click(22.0);
            wait_for(bot, "missing catch, XP or rod wear", || {
                let caught = bot
                    .menu()?
                    .slots()
                    .iter()
                    .enumerate()
                    .any(|(i, item)| i != rod && item.is_present());
                Ok(caught && bot.experience()?.total > xp && damage()? == 6 && bobber()?.is_none())
            })
            .await?;
            let gain = bot.experience()?.total - xp;
            eyre::ensure!((1..=6).contains(&gain), "unexpected XP {gain}");
            let slots = bot.menu()?.slots();
            let (_, item) = slots
                .iter()
                .enumerate()
                .find(|(i, s)| *i != rod && s.is_present())
                .unwrap();
            println!(
                "Caught {} x{} and {gain} XP, rod damage {}",
                item.kind(),
                item.count(),
                damage()?
            );
            return Ok(());
        }
        bot.wait_ticks(1).await;
    }
    eyre::bail!("no bite in 600 ticks")
}
