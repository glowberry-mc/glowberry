//! The bucket checks exercise the entity and item packets in both directions.
use azalea::{
    BlockPos, Vec3,
    ecs::query::With,
    entity::metadata::{
        Axolotl, Cod, CustomName, PlayingDead, PuffState, Pufferfish, Squid, TropicalFish,
        TropicalFishTypeVariant,
    },
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket as Packet, s_attack::ServerboundAttack, s_interact::InteractionHand,
        s_use_item::ServerboundUseItem,
    },
    registry::{builtin::BlockKind, registry_holder::particle::Particle},
};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use super::{
    buckets::{select, wait_for, wait_for_spawn},
    ride::interact,
    spider::summoned,
};

static INK: AtomicU32 = AtomicU32::new(0);

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = check(&bot).await {
                eprintln!("Aquatic test failed: {error:#}");
                std::process::exit(1);
            }
            std::process::exit(0)
        }
        Event::Packet(packet) => {
            if let Packet::LevelParticles(p) = &*packet
                && matches!(p.particle, Particle::SquidInk)
            {
                INK.fetch_add(1, Relaxed);
            }
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("Aquatic test failed: {event:?}");
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn round_trip<T: Component>(
    bot: &Client,
    species: &str,
    variant: Option<i32>,
    seq: u32,
) -> eyre::Result<()> {
    bot.write_command_packet("give @s water_bucket");
    select(bot, "minecraft:water_bucket").await?;
    let data = variant.map_or(String::new(), |packed| format!(",Variant:{packed}"));
    let fish = summoned::<T>(
        bot,
        &format!("summon {species} 8.5 -61 1.5 {{NoAI:1b,Health:2.0f,CustomName:'Bubbles'{data}}}"),
    )
    .await?;
    let id = fish.minecraft_id()?;
    interact(bot, &fish)?;
    let slot = select(bot, &format!("minecraft:{species}_bucket")).await?;
    wait_for(bot, "caught fish still present", || {
        Ok(bot.nearest_entity_by::<(), With<T>>(|_| true)?.is_none())
    })
    .await?;
    let eye = bot.position()? + Vec3::new(0.0, 1.62, 0.0);
    let delta = Vec3::new(8.5, -61., 3.5) - eye;
    bot.write_packet(ServerboundUseItem {
        hand: InteractionHand::MainHand,
        y_rot: (-delta.x).atan2(delta.z).to_degrees() as f32,
        x_rot: (-delta.y).atan2(delta.x.hypot(delta.z)).to_degrees() as f32,
        seq,
    });
    wait_for(
        bot,
        "released fish lost its metadata or appeared in the wrong place",
        || {
            let Some(fish) = bot.nearest_entity_by::<(), With<T>>(|_| true)? else {
                return Ok(false);
            };
            Ok(
                bot.menu()?.slots()[slot].kind().to_string() == "minecraft:bucket"
                    && fish.minecraft_id()? != id
                    && (fish.position()?.z - 3.5).abs() < 0.1
                    && fish.health()? == 2.0
                    && fish
                        .component::<CustomName>()?
                        .0
                        .as_ref()
                        .is_some_and(|text| text.to_string() == "Bubbles")
                    && variant.is_none_or(|packed| {
                        fish.component::<TropicalFishTypeVariant>()
                            .is_ok_and(|v| v.0 == packed)
                    }),
            )
        },
    )
    .await?;
    println!("Released {species} with its name, health and appearance");
    Ok(())
}

async fn check(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    bot.write_command_packet("gamerule spawn_mobs false");
    bot.write_command_packet("difficulty normal");
    bot.write_command_packet("tp @s 8.5 -60 0.5");
    bot.write_command_packet("fill 6 -61 1 10 -61 4 air");
    bot.write_command_packet("fill 6 -61 1 10 -61 4 water");
    wait_for(bot, "pool did not fill", || {
        Ok(bot
            .world()?
            .read()
            .get_block_state(BlockPos::new(8, -61, 3))
            .map(BlockKind::from)
            == Some(BlockKind::Water))
    })
    .await?;
    round_trip::<Cod>(bot, "cod", None, 1).await?;
    round_trip::<TropicalFish>(bot, "tropical_fish", Some(0x04090300), 2).await?;

    // Stay within the inflation radius but outside the player's extended
    // touch box. A sting can knock the bot away before the second stage.
    bot.write_command_packet("fill 6 -61 1 10 -61 2 stone");
    bot.write_command_packet("setblock 8 -61 1 water");
    bot.write_command_packet("tp @s 8.5 -60 -4.5");
    let puff = summoned::<Pufferfish>(bot, "summon pufferfish 8.5 -61 1.5").await?;
    eyre::ensure!(puff.component::<PuffState>()?.0 == 0, "already inflated");
    bot.write_command_packet("tp @s 8.5 -60 -0.5");
    wait_for(bot, "pufferfish did not inflate", || {
        Ok(puff.component::<PuffState>()?.0 == 2)
    })
    .await?;
    println!("Pufferfish inflated on approach");
    bot.write_command_packet("kill @e[type=pufferfish]");
    bot.write_command_packet("tp @s 8.5 -60 0.5");
    let squid = summoned::<Squid>(bot, "summon squid 8.5 -61 1.5").await?;
    bot.write_packet(ServerboundAttack {
        entity_id: squid.minecraft_id()?,
    });
    wait_for(bot, "missing squid ink cloud", || {
        Ok(INK.load(Relaxed) >= 30)
    })
    .await?;
    println!("Saw the squid's ink cloud");
    bot.write_command_packet("kill @e[type=squid]");
    // A low-health axolotl can still decline to play dead. Give each
    // several independent, non-lethal hits and wait out the damage cooldown.
    for _ in 0..12 {
        let axolotl = summoned::<Axolotl>(bot, "summon axolotl 8.5 -61 1.5 {Health:6.0f}").await?;
        for _ in 0..4 {
            bot.wait_ticks(11).await;
            bot.write_packet(ServerboundAttack {
                entity_id: axolotl.minecraft_id()?,
            });
            bot.wait_ticks(5).await;
            if axolotl.component::<PlayingDead>()?.0 && axolotl.health()? < 6.0 {
                println!("Wounded axolotl played dead");
                return Ok(());
            }
        }
        bot.write_command_packet("kill @e[type=axolotl]");
    }
    eyre::bail!("no wounded axolotl played dead")
}
