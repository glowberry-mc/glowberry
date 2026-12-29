use azalea::{
    core::entity_id::MinecraftEntityId,
    ecs::query::With,
    entity::metadata::{AbstractCubeMobSize, Item, ItemItem, Slime},
    prelude::*,
    registry::builtin::ItemKind,
};

use crate::spider::summoned;

pub async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Spawn => {
            if let Err(error) = check(&bot).await {
                eprintln!("[{}] slime test failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Chat(message) => println!("[{}] chat: {}", bot.username(), message.message()),
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] slime test failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn check(bot: &Client) -> eyre::Result<()> {
    bot.write_command_packet("gamerule spawn_mobs false");
    bot.write_command_packet("difficulty peaceful");
    bot.write_command_packet("give @s diamond_sword 1");
    // Clear any natural slimes and let join protection expire.
    bot.wait_ticks(65).await;
    bot.write_command_packet("difficulty normal");
    let health = bot.health()?;
    let floor = bot.position()?.y;
    let large = summoned::<Slime>(bot, "summon slime ~ ~ ~5 {Size:3}").await?;
    eyre::ensure!(
        large.component::<AbstractCubeMobSize>()?.0 == 4 && large.health()? == 16.0,
        "expected a size 4 slime with 16 health"
    );
    let mut hopped = false;
    for _ in 0..400 {
        hopped |= large.position()?.y > floor + 0.5;
        if bot.health()? < health {
            break;
        }
        bot.wait_ticks(1).await;
    }
    eyre::ensure!(
        hopped && bot.health()? < health,
        "the large slime did not hop and bite"
    );
    println!(
        "[{}] size 4 slime hopped and dealt {} damage",
        bot.username(),
        health - bot.health()?
    );
    bot.write_command_packet("effect give @s resistance 120 4 true");
    kill(bot, large.minecraft_id()?, floor).await?;
    let mut halves = pieces(bot, 2).await?;
    kill(bot, halves.pop().unwrap(), floor).await?;
    let mut small = pieces(bot, 1).await?;
    // The last size can legitimately drop nothing. Try the other branches
    // before summoning more in the unlikely event that none drops a ball.
    for _ in 0..20 {
        if small.is_empty()
            && let Some(half) = halves.pop()
        {
            kill(bot, half, floor).await?;
            small = pieces(bot, 1).await?;
        }
        let tiny = match small.pop() {
            Some(piece) => piece,
            None => summoned::<Slime>(bot, "summon slime ~ ~ ~ {Size:0}")
                .await?
                .minecraft_id()?,
        };
        kill(bot, tiny, floor).await?;
        if let Some(ball) = bot.nearest_entity_by::<&ItemItem, With<Item>>(|item: &ItemItem| {
            item.0.kind() == ItemKind::SlimeBall
        })? && let Ok(at) = ball.position()
        {
            bot.write_command_packet(&format!("tp @s {} {} {}", at.x, floor, at.z));
            bot.wait_ticks(12).await;
        }
        if bot
            .menu()?
            .slots()
            .iter()
            .any(|item| item.kind() == ItemKind::SlimeBall)
        {
            println!("[{}] collected a slimeball", bot.username());
            return harmless(bot).await;
        }
    }
    eyre::bail!("no slimeball reached the inventory")
}

async fn pieces(bot: &Client, size: i32) -> eyre::Result<Vec<MinecraftEntityId>> {
    for _ in 0..80 {
        let pieces = bot.nearest_entities_by::<&AbstractCubeMobSize, With<Slime>>(
            |value: &AbstractCubeMobSize| value.0 == size,
        )?;
        if pieces.len() >= 2 {
            eyre::ensure!(pieces.len() <= 4, "too many size {size} slimes");
            println!(
                "[{}] split into {} size {size} slimes",
                bot.username(),
                pieces.len()
            );
            // A sweeping hit on one sibling can also kill the next.
            // Save the ids now, while the split is still visible.
            return pieces
                .iter()
                .map(|piece| Ok(piece.minecraft_id()?))
                .collect();
        }
        bot.wait_ticks(1).await;
    }
    eyre::bail!("expected two to four size {size} slimes")
}

async fn kill(bot: &Client, id: MinecraftEntityId, floor: f64) -> eyre::Result<()> {
    for _ in 0..12 {
        let Some(slime) = bot.entity_by_minecraft_id(id)? else {
            return Ok(());
        };
        if slime.health()? <= 0.0 {
            bot.wait_ticks(20).await;
            return Ok(());
        }
        let at = slime.position()?;
        bot.write_command_packet(&format!("tp @s {} {floor} {}", at.x, at.z));
        bot.wait_ticks(2).await;
        let Some(slime) = bot.entity_by_minecraft_id(id)? else {
            return Ok(());
        };
        slime.look_at()?;
        slime.attack();
        bot.wait_ticks(14).await;
    }
    eyre::bail!("slime survived the sword")
}

async fn harmless(bot: &Client) -> eyre::Result<()> {
    bot.write_command_packet("difficulty peaceful");
    bot.write_command_packet("effect clear @s");
    bot.write_command_packet("effect give @s instant_health 1 3");
    bot.wait_ticks(30).await;
    bot.write_command_packet("difficulty normal");
    let health = bot.health()?;
    let tiny = summoned::<Slime>(bot, "summon slime ~ ~ ~ {Size:0}").await?;
    eyre::ensure!(
        tiny.component::<AbstractCubeMobSize>()?.0 == 1 && tiny.health()? == 1.0,
        "expected a size 1 slime with one health point"
    );
    for _ in 0..60 {
        bot.wait_ticks(1).await;
        eyre::ensure!(bot.health()? == health, "a size 1 slime dealt damage");
    }
    println!("[{}] size 1 slime left the player unharmed", bot.username());
    Ok(())
}
