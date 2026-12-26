//! Edits a flat world by command and checks what the client was told: sand
//! that a strict fill leaves hanging, repainted biomes, an igloo's cellar
//! turned round, and a chest cloned into the Nether with what it holds.
use super::buckets::{wait_for, wait_for_spawn};
use azalea::{
    BlockPos,
    buf::AzBufVar,
    core::position::ChunkPos,
    prelude::*,
    protocol::packets::game::ClientboundGamePacket as Packet,
    registry::builtin::{BlockKind, ItemKind},
};
use std::{
    io::Cursor,
    sync::atomic::{AtomicBool, Ordering},
};

static STARTED: AtomicBool = AtomicBool::new(false);
static PAINTED: AtomicBool = AtomicBool::new(false);

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Spawn if !STARTED.swap(true, Ordering::Relaxed) => {
            if let Err(error) = run(&bot).await {
                eprintln!("World edit failed: {error:#}");
                std::process::exit(1);
            }
            println!("Strict fill, biomes, template and a clone into the Nether verified");
            std::process::exit(0);
        }
        Event::Disconnect(_) | Event::Death(_) | Event::ConnectionFailed(_) => {
            std::process::exit(1)
        }
        Event::Chat(message) => println!("{}", message.message()),
        Event::Packet(packet) => {
            if let Packet::ChunksBiomes(packet) = &*packet {
                for chunk in &packet.chunk_biome_data {
                    // A uniform bottom section starts with zero bits and one registry id.
                    if chunk.pos == ChunkPos::new(0, 0)
                        && let [0, rest @ ..] = chunk.buffer.as_slice()
                    {
                        let biome =
                            u32::azalea_read_var(Default::default(), &mut Cursor::new(rest))?;
                        let desert = bot.world()?.read().registries.identifier_to_protocol_id(
                            "minecraft:worldgen/biome",
                            "minecraft:desert".into(),
                        );
                        if desert == Some(biome) {
                            PAINTED.store(true, Ordering::Relaxed);
                        }
                    }
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn block(bot: &Client, [x, y, z]: [i32; 3]) -> eyre::Result<Option<BlockKind>> {
    let world = bot.world()?;
    let state = world.read().get_block_state(BlockPos::new(x, y, z));
    Ok(state.map(BlockKind::from))
}

/// Waits for the client to have `kind` everywhere in `cells`.
async fn sees(bot: &Client, kind: BlockKind, cells: &[[i32; 3]]) -> eyre::Result<()> {
    wait_for(bot, &format!("no {kind}"), || {
        for &cell in cells {
            if block(bot, cell)? != Some(kind) {
                return Ok(false);
            }
        }
        Ok(true)
    })
    .await
}

async fn holds(bot: &Client, kind: ItemKind) -> eyre::Result<()> {
    wait_for(bot, &format!("no {kind}"), || {
        let slots = bot.menu()?.slots();
        Ok(slots[9..45].iter().any(|stack| stack.kind() == kind))
    })
    .await
}

async fn run(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    bot.write_command_packet("gamerule spawn_mobs false");
    bot.write_command_packet("forceload add 0 0 31 31");

    // Sand falls unless the fill leaves out its update.
    let sand = [[4, -50, 4], [5, -50, 5], [6, -50, 6]];
    bot.write_command_packet("fill 4 -50 4 6 -50 6 sand strict");
    sees(bot, BlockKind::Sand, &sand).await?;
    bot.wait_ticks(20).await;
    sees(bot, BlockKind::Sand, &sand).await?;

    bot.write_command_packet("fillbiome 0 -64 0 15 -49 15 desert");
    wait_for(bot, "no desert in the chunk update", || {
        Ok(PAINTED.load(Ordering::Relaxed))
    })
    .await?;
    bot.write_command_packet("execute if biome 8 -60 8 desert run give @s sand");
    holds(bot, ItemKind::Sand).await?;

    // Vanilla puts the sign here once the cellar is turned half round.
    bot.write_command_packet("place template igloo/bottom 20 -60 20 180");
    sees(bot, BlockKind::OakWallSign, &[[17, -58, 17]]).await?;

    bot.write_command_packet("setblock 8 -60 8 chest{Items:[{Slot:0b,id:diamond,count:3}]}");
    bot.write_command_packet("setblock 9 -60 8 gold_block");
    super::ghast::enter_nether(bot).await?;
    bot.write_command_packet("clone from overworld 8 -60 8 9 -60 8 2 131 2");
    sees(bot, BlockKind::Chest, &[[2, 131, 2]]).await?;
    sees(bot, BlockKind::GoldBlock, &[[3, 131, 2]]).await?;
    bot.write_command_packet(
        "execute if items block 2 131 2 container.0 diamond[count=3] run give @s diamond",
    );
    holds(bot, ItemKind::Diamond).await
}
