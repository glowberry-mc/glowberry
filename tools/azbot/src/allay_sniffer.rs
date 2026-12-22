use azalea::{
    BlockPos,
    ecs::query::With,
    entity::metadata::{Allay, Dancing, Item, ItemItem},
    prelude::*,
    registry::builtin::ItemKind,
};

use super::{
    buckets::{select, visit_plot, wait_for, wait_for_spawn},
    ride::interact,
    spider::summoned,
};

const NOTE_BLOCK: BlockPos = BlockPos::new(99, -60, 40);
const JUKEBOX: BlockPos = BlockPos::new(96, -60, 43);

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = check(&bot).await {
                eprintln!("Allays failed: {error:#}");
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
    bot.wait_ticks(20).await;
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
