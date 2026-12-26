//! Meets the dragon and its bar, blows up a crystal, kills it and watches what
//! its death leaves behind. After a restart it goes through the gateway and back.
use std::sync::Mutex;

use azalea::{
    BlockPos, Vec3,
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket as Packet, c_boss_event::Operation, s_attack::ServerboundAttack,
    },
    registry::builtin::{BlockKind, EntityKind},
};
use eyre::Result;

use super::{
    buckets::wait_for_spawn,
    end::{block, dimension, wait},
};

/// The crystal on the north-east spike of seed 42.
const CRYSTAL: Vec3 = Vec3 {
    x: 33.5,
    y: 77.,
    z: -24.5,
};
/// The first gateway that seed opens.
const GATE: BlockPos = BlockPos {
    x: -96,
    y: 75,
    z: -1,
};
/// Where vanilla puts whoever comes back through it, on the island's low edge.
const BACK: Vec3 = Vec3 {
    x: -90.5,
    y: 33.,
    z: -1.5,
};
const DRAGON: &str = "@e[type=ender_dragon,limit=1]";

#[derive(Debug)]
struct Seen {
    dragon: Option<i32>,
    crystal: Option<i32>,
    gone: Vec<i32>,
    /// The bar's title and how full it is.
    bar: Option<(String, f32)>,
    blast: bool,
    cries: usize,
    gateway: Option<BlockPos>,
    orbs: usize,
}

static SEEN: Mutex<Seen> = Mutex::new(Seen {
    dragon: None,
    crystal: None,
    gone: Vec::new(),
    bar: None,
    blast: false,
    cries: 0,
    gateway: None,
    orbs: 0,
});

pub(super) async fn handle(bot: Client, event: Event, restarted: bool) -> Result<()> {
    match event {
        Event::Init => {
            let result = if restarted {
                through_the_gateway(&bot).await
            } else {
                fight(&bot).await
            };
            if let Err(error) = result {
                eprintln!(
                    "Dragon test failed: {error:#}, feet {:?}, {:?}",
                    bot.position(),
                    SEEN.lock().unwrap()
                );
                std::process::exit(1);
            }
            std::process::exit(0)
        }
        Event::Packet(packet) => {
            let mut seen = SEEN.lock().unwrap();
            match &*packet {
                Packet::AddEntity(e) => match e.entity_type {
                    EntityKind::EnderDragon => seen.dragon = Some(e.id.0),
                    EntityKind::EndCrystal if e.position == CRYSTAL => seen.crystal = Some(e.id.0),
                    EntityKind::ExperienceOrb => seen.orbs += 1,
                    _ => {}
                },
                Packet::RemoveEntities(e) => seen.gone.extend(e.entity_ids.iter().map(|id| id.0)),
                Packet::BossEvent(e) => match &e.operation {
                    Operation::Add(add) => seen.bar = Some((add.name.to_string(), add.progress)),
                    Operation::UpdateProgress(left) => {
                        if let Some(bar) = &mut seen.bar {
                            bar.1 = *left;
                        }
                    }
                    Operation::Remove => seen.bar = None,
                    _ => {}
                },
                Packet::Explode(_) => seen.blast = true,
                Packet::LevelEvent(e) => match e.event_type {
                    1028 if e.global_event => seen.cries += 1,
                    3000 => seen.gateway = Some(e.pos),
                    _ => {}
                },
                _ => {}
            }
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("Dragon test failed: {event:?}");
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

fn seen<T>(look: impl FnOnce(&Seen) -> T) -> T {
    look(&SEEN.lock().unwrap())
}

/// Whether the fountain holds a portal, once its chunks are here.
fn exit_is_open(bot: &Client) -> Result<Option<bool>> {
    for y in 50..80 {
        if block(bot, BlockPos::new(0, y + 3, 0))? == Some(BlockKind::Bedrock)
            && block(bot, BlockPos::new(3, y, 0))? == Some(BlockKind::Bedrock)
        {
            return Ok(Some(
                block(bot, BlockPos::new(2, y, 0))? == Some(BlockKind::EndPortal),
            ));
        }
    }
    Ok(None)
}

async fn fight(bot: &Client) -> Result<()> {
    wait_for_spawn(bot).await?;
    bot.write_command_packet("gamerule spawn_mobs false");
    // Out of the dragon's sight, but not of its wings.
    bot.write_command_packet("gamemode creative @s");
    bot.write_command_packet("execute in the_end run tp @s 12.5 72 12.5");
    wait(bot, "no dragon met the bot", || {
        Ok(seen(|s| s.dragon.is_some() && s.bar.is_some()))
    })
    .await?;
    let bar = seen(|s| s.bar.clone());
    eyre::ensure!(
        bar == Some(("Ender Dragon".to_owned(), 1.)),
        "wrong bar {bar:?}"
    );
    wait(bot, "the fountain was missing or already open", || {
        Ok(exit_is_open(bot)? == Some(false))
    })
    .await?;
    println!("Met the dragon, its bar and a closed exit");

    bot.write_command_packet("tp @s 35.5 77 -24.5");
    wait(bot, "no crystal on the spike", || {
        Ok(seen(|s| s.crystal.is_some()) && (bot.position()? - CRYSTAL).length() < 3.)
    })
    .await?;
    let crystal = seen(|s| s.crystal).unwrap();
    bot.write_packet(ServerboundAttack {
        entity_id: crystal.into(),
    });
    wait(bot, "the crystal took a punch", || {
        Ok(seen(|s| s.blast && s.gone.contains(&crystal)))
    })
    .await?;
    println!("Blew up a crystal");

    // Between the fountain and where the gateway opens, to hear of both.
    bot.write_command_packet("tp @s -40.5 75 0.5");
    let dragon = seen(|s| s.dragon).unwrap();
    bot.write_command_packet(&format!("damage {DRAGON} 50 player_attack by @s"));
    wait(bot, "the bar did not fall", || {
        Ok(seen(|s| s.bar.as_ref().is_some_and(|bar| bar.1 < 1.)))
    })
    .await?;
    bot.write_command_packet(&format!("damage {DRAGON} 5000 player_attack by @s"));
    wait(bot, "the dragon never died", || {
        Ok(seen(|s| s.gone.contains(&dragon) && s.bar.is_none()))
    })
    .await?;
    wait(bot, "the exit stayed closed", || {
        Ok(exit_is_open(bot)? == Some(true))
    })
    .await?;
    let (cries, orbs, gateway) = seen(|s| (s.cries, s.orbs, s.gateway));
    eyre::ensure!(cries == 1 && orbs > 0, "{cries} cries, {orbs} orbs");
    eyre::ensure!(gateway == Some(GATE), "a gateway at {gateway:?}");
    let egg = (60..80).any(|y| {
        matches!(
            block(bot, BlockPos::new(0, y, 0)),
            Ok(Some(BlockKind::DragonEgg))
        )
    });
    eyre::ensure!(egg, "no egg on the fountain");
    println!("Killed the dragon for its experience, an egg, the exit and a gateway");
    Ok(())
}

async fn through_the_gateway(bot: &Client) -> Result<()> {
    wait_for_spawn(bot).await?;
    eyre::ensure!(
        dimension(bot)? == "minecraft:the_end",
        "the bot left the End over the restart"
    );
    wait(bot, "the exit closed over the restart", || {
        Ok(exit_is_open(bot)? == Some(true))
    })
    .await?;
    bot.wait_ticks(40).await;
    eyre::ensure!(
        seen(|s| s.dragon.is_none() && s.bar.is_none()),
        "the dragon came back"
    );
    println!("The dragon stayed dead");

    bot.write_command_packet("tp @s -95.5 75 -0.5");
    let mut far = None;
    wait(bot, "the gateway led nowhere", || {
        let at = bot.position()?;
        if at.x.hypot(at.z) < 500. {
            return Ok(false);
        }
        let at = BlockPos::from(at);
        for (x, y, z) in
            (-6..=6).flat_map(|x| (-12..=24).flat_map(move |y| (-6..=6).map(move |z| (x, y, z))))
        {
            let pos = BlockPos::new(at.x + x, at.y + y, at.z + z);
            if block(bot, pos)? == Some(BlockKind::EndGateway) {
                far = Some(pos);
            }
        }
        Ok(far.is_some())
    })
    .await?;
    let far = far.unwrap();
    println!("Went out to the islands at {far}");
    // Both ends rest for two seconds.
    bot.wait_ticks(50).await;
    bot.write_command_packet(&format!("tp @s {}.0 {} {}.0", far.x, far.y, far.z));
    wait(bot, "no way back", || {
        Ok((bot.position()? - BACK).length() < 1.)
    })
    .await?;
    println!("Came back beside the first gateway");
    Ok(())
}
