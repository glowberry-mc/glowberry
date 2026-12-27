use azalea::{
    BlockPos, EntityRef,
    ecs::query::With,
    entity::metadata::{AbstractAgeableBaby, Allay, Dancing, Item, ItemItem, Sniffer},
    prelude::*,
    registry::builtin::{BlockKind, ItemKind},
};

use super::{
    buckets::{select, visit_plot, wait_for, wait_for_spawn},
    ride::interact,
    spider::summoned,
};

const NOTE_BLOCK: BlockPos = BlockPos::new(99, -60, 40);
const JUKEBOX: BlockPos = BlockPos::new(96, -60, 43);
const MOSS: BlockPos = BlockPos::new(98, -60, 38);
const PLOT: BlockPos = BlockPos::new(95, -61, 39);

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = check(&bot).await {
                eprintln!("Allays failed: {error:#}");
                std::process::exit(1);
            }
            if let Err(error) = sniffers(&bot).await {
                eprintln!("Sniffers failed: {error:#}");
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("Allays failed: {event:?}");
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

fn carried(bot: &Client, kind: ItemKind) -> eyre::Result<i32> {
    let menu = bot.menu()?;
    let slots = menu.slots();
    Ok(slots
        .iter()
        .filter(|stack| stack.kind() == kind)
        .map(|stack| stack.count())
        .sum())
}

/// An errand takes a few seconds, longer than one wait.
async fn errand(
    bot: &Client,
    message: &str,
    mut done: impl FnMut() -> eyre::Result<bool>,
) -> eyre::Result<()> {
    for _ in 0..4 {
        if wait_for(bot, message, &mut done).await.is_ok() {
            return Ok(());
        }
    }
    eyre::bail!("{message}")
}

async fn check(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    bot.write_command_packet("gamerule spawn_mobs false");
    visit_plot(bot, 96, 40).await?;
    bot.write_command_packet("give @s diamond");
    let allay = summoned::<Allay>(bot, "summon allay 97.5 -59 41.5").await?;
    select(bot, "minecraft:diamond").await?;
    interact(bot, &allay)?;
    wait_for(bot, "It took no diamond", || {
        Ok(carried(bot, ItemKind::Diamond)? == 0)
    })
    .await?;
    bot.write_command_packet("summon item 96.5 -60 48.5 {Item:{id:'minecraft:diamond',count:3}}");
    errand(bot, "It brought no diamonds back", || {
        Ok(carried(bot, ItemKind::Diamond)? == 3)
    })
    .await?;

    bot.write_command_packet("setblock 99 -60 40 note_block");
    wait_for(bot, "No note block", || {
        let world = bot.world()?;
        let state = world.read().get_block_state(NOTE_BLOCK);
        Ok(state.is_some_and(|state| !state.is_air()))
    })
    .await?;
    bot.block_interact(NOTE_BLOCK);
    wait_for(bot, "note block did not play", || {
        Ok(bot
            .world()?
            .read()
            .get_block_state(NOTE_BLOCK)
            .is_some_and(|s| s.to_trait().get_property("note") == Some("1")))
    })
    .await?;
    bot.write_command_packet("clear @s diamond");
    bot.write_command_packet("summon item 99.5 -60 48.5 {Item:{id:'minecraft:diamond',count:2}}");
    errand(bot, "Nothing arrived at the note block", || {
        let dropped = bot.nearest_entity_by::<&ItemItem, With<Item>>(|stack: &ItemItem| {
            stack.0.kind() == ItemKind::Diamond
        })?;
        Ok(match dropped {
            Some(item) => {
                let at = item.position()?;
                (at.x - 99.5).abs() < 1.5 && (at.z - 40.5).abs() < 1.5
            }
            None => false,
        })
    })
    .await?;

    bot.write_command_packet("setblock 96 -60 43 jukebox");
    for item in ["music_disc_cat", "amethyst_shard"] {
        bot.write_command_packet(&format!("give @s {item}"));
    }
    select(bot, "minecraft:music_disc_cat").await?;
    bot.block_interact(JUKEBOX);
    let dancing = || {
        let allays = bot.nearest_entities_by::<&Dancing, With<Allay>>(|dance: &Dancing| dance.0)?;
        eyre::Ok(allays.len())
    };
    wait_for(bot, "It didn't dance", || Ok(dancing()? == 1)).await?;
    select(bot, "minecraft:amethyst_shard").await?;
    // It drifts while it dances, so bring it within reach first.
    bot.write_command_packet("tp @e[type=allay] 97.5 -59 41.5");
    bot.wait_ticks(5).await;
    interact(bot, &allay)?;
    wait_for(bot, "The shard made no second allay", || {
        Ok(bot.nearest_entities_by::<(), With<Allay>>(|_| true)?.len() == 2)
    })
    .await?;
    bot.write_command_packet("setblock 96 -60 43 air");
    wait_for(bot, "The dance went on without music", || {
        Ok(dancing()? == 0)
    })
    .await?;
    println!("An allay fetched diamonds for a player and a note block, danced and was copied");
    Ok(())
}

fn block(bot: &Client, at: BlockPos) -> eyre::Result<Option<BlockKind>> {
    let world = bot.world()?;
    let state = world.read().get_block_state(at);
    Ok(state.map(BlockKind::from))
}

/// A pair lays an egg, the egg hatches and an adult digs up a seed to plant.
async fn sniffers(bot: &Client) -> eyre::Result<()> {
    bot.write_command_packet("kill @e[type=!player]");
    bot.write_command_packet("clear @s");
    visit_plot(bot, 96, 40).await?;
    bot.write_command_packet("give @s torchflower_seeds 2");
    let first = summoned::<Sniffer>(bot, "summon sniffer 94.5 -60 43.5").await?;
    interact_with(bot, &first).await?;
    bot.write_command_packet("tp @e[type=sniffer] 98.5 -60 43.5");
    bot.write_command_packet("summon sniffer 94.5 -60 43.5");
    let mut second = None;
    wait_for(bot, "No second sniffer", || {
        let all = bot.nearest_entities_by::<(), With<Sniffer>>(|_| true)?;
        let known = first.minecraft_id()?;
        for sniffer in all {
            if sniffer.minecraft_id()? != known {
                second = Some(sniffer);
            }
        }
        Ok(second.is_some())
    })
    .await?;
    interact_with(bot, &second.expect("a second sniffer")).await?;
    wait_for(bot, "They ate nothing", || {
        Ok(carried(bot, ItemKind::TorchflowerSeeds)? == 0)
    })
    .await?;
    errand(bot, "They laid no egg", || {
        bot.write_command_packet("tp @e[type=item] 96.5 -60 40.5");
        Ok(carried(bot, ItemKind::SnifferEgg)? == 1)
    })
    .await?;

    // Nothing can be placed where one of them stands.
    let aside = "tp @e[type=sniffer] 96.5 -60 47.5";
    bot.write_command_packet(aside);
    bot.write_command_packet("setblock 98 -60 38 moss_block");
    wait_for(bot, "No moss", || {
        Ok(block(bot, MOSS)? == Some(BlockKind::MossBlock))
    })
    .await?;
    select(bot, "minecraft:sniffer_egg").await?;
    bot.block_interact(MOSS);
    // The click can land on any side of the moss.
    wait_for(bot, "The egg wasn't placed", || {
        Ok(carried(bot, ItemKind::SnifferEgg)? == 0)
    })
    .await?;
    bot.write_command_packet("setblock 98 -59 38 sniffer_egg[hatch=2]");
    bot.write_command_packet("tick sprint 4400");
    errand(bot, "The egg never hatched", || {
        let babies = bot.nearest_entities_by::<&AbstractAgeableBaby, With<Sniffer>>(
            |baby: &AbstractAgeableBaby| baby.0,
        )?;
        Ok(!babies.is_empty())
    })
    .await?;

    let mut seed = None;
    for _ in 0..6 {
        bot.write_command_packet("tp @e[type=item] 96.5 -60 40.5");
        let dug = wait_for(bot, "No seed", || {
            for kind in [ItemKind::TorchflowerSeeds, ItemKind::PitcherPod] {
                if carried(bot, kind)? > 0 {
                    seed = Some(kind);
                }
            }
            Ok(seed.is_some())
        });
        if dug.await.is_ok() {
            break;
        }
        bot.write_command_packet("tick sprint 1000");
    }
    let seed = seed.ok_or_else(|| eyre::eyre!("Nothing was dug up"))?;
    bot.write_command_packet(aside);
    bot.write_command_packet("setblock 95 -61 39 farmland[moisture=7]");
    wait_for(bot, "No farmland", || {
        Ok(block(bot, PLOT)? == Some(BlockKind::Farmland))
    })
    .await?;
    select(bot, &seed.to_string()).await?;
    bot.look_at(PLOT.up(1).center().down(0.5));
    bot.wait_ticks(5).await;
    bot.block_interact(PLOT);
    wait_for(bot, "The seed wouldn't grow", || {
        let planted = block(bot, PLOT.up(1))?;
        Ok(matches!(
            planted,
            Some(BlockKind::TorchflowerCrop | BlockKind::PitcherCrop)
        ))
    })
    .await?;
    println!("Two sniffers bred, their egg hatched on moss and a seed they dug up was planted");
    Ok(())
}

async fn interact_with(bot: &Client, sniffer: &EntityRef) -> eyre::Result<()> {
    select(bot, "minecraft:torchflower_seeds").await?;
    let before = carried(bot, ItemKind::TorchflowerSeeds)?;
    interact(bot, sniffer)?;
    wait_for(bot, "sniffer did not eat a seed", || {
        Ok(carried(bot, ItemKind::TorchflowerSeeds)? == before - 1)
    })
    .await
}
