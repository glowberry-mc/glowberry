//! Bed placement, waking at dawn and both kinds of survival respawn.
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};

use azalea::{
    BlockPos, FormattedText,
    core::direction::Direction,
    entity::{EntityDataValue, Pose},
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket,
        c_game_event::EventType,
        s_interact::InteractionHand,
        s_use_item_on::{BlockHit, ServerboundUseItemOn},
    },
    registry::{builtin::BlockKind, data::WorldClock},
    world::WorldName,
};

use super::{
    buckets::{select, wait_for, wait_for_spawn},
    ghast::nether_platform,
};

const HEAD: BlockPos = BlockPos::new(42, -60, 41);
static ASLEEP: AtomicBool = AtomicBool::new(false);
static WOKE: AtomicBool = AtomicBool::new(false);
static DAY_REFUSAL: AtomicBool = AtomicBool::new(false);
static SPAWNS_SET: AtomicU32 = AtomicU32::new(0);
static IMMEDIATE: AtomicBool = AtomicBool::new(false);
static RESPAWNS: AtomicU32 = AtomicU32::new(0);
static TIME: AtomicU64 = AtomicU64::new(0);

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = check(&bot).await {
                eprintln!("[{}] sleep test failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => match &*packet {
            ClientboundGamePacket::SetEntityData(data) if data.id == bot.minecraft_id()? => {
                let has = |value| data.packed_items.0.iter().any(|item| item.value == value);
                if has(EntityDataValue::Pose(Pose::Sleeping))
                    && has(EntityDataValue::OptionalBlockPos(Some(HEAD)))
                {
                    ASLEEP.store(true, Relaxed);
                }
                if has(EntityDataValue::Pose(Pose::Standing))
                    && has(EntityDataValue::OptionalBlockPos(None))
                {
                    WOKE.store(true, Relaxed);
                }
            }
            ClientboundGamePacket::SystemChat(chat) => {
                if let FormattedText::Translatable(message) = &chat.content {
                    match message.key.as_str() {
                        "block.minecraft.bed.no_sleep" if chat.overlay => {
                            DAY_REFUSAL.store(true, Relaxed)
                        }
                        "block.minecraft.set_spawn" => {
                            SPAWNS_SET.fetch_add(1, Relaxed);
                        }
                        _ => {}
                    }
                }
            }
            ClientboundGamePacket::SetTime(time) => {
                if let Some(clock) = time.clock_updates.get(&WorldClock::Overworld) {
                    TIME.store(clock.total_ticks, Relaxed);
                }
            }
            ClientboundGamePacket::GameEvent(event)
                if event.event == EventType::ImmediateRespawn =>
            {
                IMMEDIATE.store(event.param == 1.0, Relaxed);
            }
            ClientboundGamePacket::Respawn(_) => {
                RESPAWNS.fetch_add(1, Relaxed);
            }
            _ => {}
        },
        Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] sleep test failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

pub(super) fn click(bot: &Client, pos: BlockPos, seq: u32) {
    bot.write_packet(ServerboundUseItemOn {
        hand: InteractionHand::MainHand,
        block_hit: BlockHit {
            block_pos: pos,
            direction: Direction::Up,
            location: pos.center(),
            inside: false,
            world_border: false,
        },
        seq,
    });
}

async fn die(bot: &Client, dimension: &str, site: BlockPos) -> eyre::Result<()> {
    let before = RESPAWNS.load(Relaxed);
    bot.write_command_packet("kill @s");
    wait_for(bot, "Did not respawn beside the saved block", || {
        if RESPAWNS.load(Relaxed) == before {
            return Ok(false);
        }
        let pos = bot.position()?;
        let delta = pos - site.center();
        Ok(bot.component::<WorldName>()?.to_string() == dimension
            && (delta.y + 0.5).abs() < 0.1
            && (delta.x.abs() + delta.z.abs() - 1.0).abs() < 0.1
            && bot.health()? > 0.0)
    })
    .await
    .map_err(|e| {
        eyre::eyre!(
            "{e}: {before} to {} respawns, position {:?}, health {:?}, world {:?}",
            RESPAWNS.load(Relaxed),
            bot.position(),
            bot.health(),
            bot.component::<WorldName>().ok().map(|v| v.to_string())
        )
    })?;
    println!(
        "[{}] respawned at {:?} in {dimension}",
        bot.username(),
        bot.position()?
    );
    Ok(())
}

async fn check(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    bot.write_command_packet("gamerule spawn_mobs false");
    bot.write_command_packet("time set noon");
    bot.write_command_packet("tp @s 40.5 -60 40.5 0 0");
    let foot = BlockPos::new(42, -60, 40);
    let head = HEAD;
    let overworld = bot.world()?;
    wait_for(bot, "Bed plot did not load", || {
        Ok(bot.position()?.x > 40.0 && overworld.read().get_block_state(foot).is_some())
    })
    .await?;
    bot.write_command_packet("give @s red_bed");
    select(bot, "minecraft:red_bed").await?;
    click(bot, BlockPos::new(42, -61, 40), 1);
    wait_for(bot, "Bed was not placed", || {
        Ok(overworld.read().get_block_state(head).map(BlockKind::from) == Some(BlockKind::RedBed))
    })
    .await?;
    click(bot, foot, 2);
    wait_for(
        bot,
        "Expected a daytime refusal and new spawn point",
        || Ok(DAY_REFUSAL.load(Relaxed) && SPAWNS_SET.load(Relaxed) == 1),
    )
    .await?;
    bot.write_command_packet("time set midnight");
    wait_for(bot, "Clock did not reach midnight", || {
        Ok(TIME.load(Relaxed) % 24000 >= 18000)
    })
    .await?;
    click(bot, head, 3);
    wait_for(bot, "Did not sleep in the bed", || Ok(ASLEEP.load(Relaxed))).await?;
    bot.wait_ticks(90).await;
    wait_for(bot, "Did not wake up at dawn", || {
        Ok(WOKE.load(Relaxed) && TIME.load(Relaxed) >= 24000 && TIME.load(Relaxed) % 24000 < 1000)
    })
    .await?;
    println!(
        "[{}] daytime refusal, spawn set, slept until dawn",
        bot.username()
    );
    die(bot, "minecraft:overworld", head).await?;

    nether_platform(bot).await?;
    // Keep the whole floor in the chunk whose arrival we waited for.
    bot.write_command_packet("fill 3 128 2 8 128 6 stone");
    bot.write_command_packet("tp @s 4.5 129 4.5");
    bot.write_command_packet("gamemode survival");
    bot.write_command_packet("setblock 6 129 4 respawn_anchor");
    let anchor = BlockPos::new(6, 129, 4);
    let charges = || {
        bot.world()
            .ok()?
            .read()
            .get_block_state(anchor)?
            .to_trait()
            .get_property("charges")?
            .parse::<u8>()
            .ok()
    };
    wait_for(bot, "Missing empty anchor", || Ok(charges() == Some(0))).await?;
    bot.write_command_packet("give @s glowstone 2");
    let slot = select(bot, "minecraft:glowstone").await?;
    for charge in 1..=2 {
        click(bot, anchor, 3 + u32::from(charge));
        wait_for(bot, "Charging did not consume glowstone", || {
            Ok(charges() == Some(charge)
                && bot.menu()?.slots()[slot].count() == 2 - i32::from(charge))
        })
        .await?;
    }
    click(bot, anchor, 6);
    wait_for(bot, "Anchor did not set spawn", || {
        Ok(SPAWNS_SET.load(Relaxed) == 2)
    })
    .await?;
    bot.write_command_packet("gamerule immediate_respawn true");
    wait_for(bot, "Immediate respawn was not enabled", || {
        Ok(IMMEDIATE.load(Relaxed))
    })
    .await?;
    die(bot, "minecraft:the_nether", anchor).await?;
    wait_for(bot, "Respawn did not spend one charge", || {
        Ok(charges() == Some(1))
    })
    .await?;
    println!("[{}] charged twice and spent one charge", bot.username());
    Ok(())
}
