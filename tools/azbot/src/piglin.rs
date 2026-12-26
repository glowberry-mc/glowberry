use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};

use azalea::{
    BlockPos, EntityRef,
    core::direction::Direction,
    ecs::query::With,
    entity::metadata::{Aggressive, Item, ItemItem, Piglin, ZombifiedPiglin},
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket as Packet,
        s_player_action::{Action, ServerboundPlayerAction},
    },
    registry::{
        Holder,
        builtin::{ItemKind, SoundEvent},
    },
    world::WorldName,
};
use azalea_inventory::operations::{ClickOperation, QuickMoveClick};

use super::buckets::{select, wait_for};

static STARTED: AtomicBool = AtomicBool::new(false);
/// Where each zombie footstep was heard, in blocks.
static STEPS: Mutex<Vec<(f64, f64)>> = Mutex::new(Vec::new());

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Spawn if !STARTED.swap(true, Ordering::Relaxed) => match check(&bot).await {
            Ok(()) => std::process::exit(0),
            Err(error) => {
                eprintln!("[{}] piglin test failed: {error:#}", bot.username());
                std::process::exit(1);
            }
        },
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] piglin test failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        Event::Packet(packet) => {
            if let Packet::Sound(sound) = &*packet
                && matches!(sound.sound, Holder::Reference(SoundEvent::EntityZombieStep))
            {
                let at = (f64::from(sound.x) / 8.0, f64::from(sound.z) / 8.0);
                STEPS.lock().unwrap().push(at);
            }
            Ok(())
        }
        Event::Chat(message) => {
            println!("[{}] chat: {}", bot.username(), message.message());
            Ok(())
        }
        _ => Ok(()),
    }
}

async fn check(bot: &Client) -> eyre::Result<()> {
    bot.write_command_packet("gamerule spawn_mobs false");
    bot.write_command_packet("difficulty normal");
    bot.write_command_packet("gamemode creative");
    bot.write_command_packet("execute in minecraft:the_nether run tp @s 0.5 129 0.5");
    let mut loaded = false;
    for _ in 0..400 {
        if bot.component::<WorldName>()?.to_string() == "minecraft:the_nether"
            && bot
                .world()?
                .read()
                .get_block_state(BlockPos::new(0, 127, 0))
                .is_some()
        {
            loaded = true;
            break;
        }
        bot.wait_ticks(2).await;
    }
    eyre::ensure!(loaded, "Nether chunks did not load");
    // Work on a flat platform above the roof so terrain cannot block sight.
    bot.write_command_packet("fill 0 128 0 14 132 15 stone hollow");
    bot.write_command_packet("tp @s 4.5 129 4.5");
    bot.write_command_packet("gamerule spawn_mobs false");
    bot.write_command_packet("gamemode survival");
    bot.write_command_packet("give @s golden_boots 1");
    let slot = select(bot, "minecraft:golden_boots").await?;
    let menu = bot
        .open_inventory()?
        .ok_or_else(|| eyre::eyre!("could not open inventory"))?;
    menu.click(ClickOperation::QuickMove(QuickMoveClick::Left {
        slot: slot as u16,
    }));
    wait_for(bot, "golden boots did not equip", || {
        Ok(bot.menu()?.slots()[8].kind() == ItemKind::GoldenBoots)
    })
    .await?;
    menu.close();
    bot.write_command_packet("give @s gold_ingot 1");
    select(bot, "minecraft:gold_ingot").await?;
    bot.write_command_packet(
        "summon piglin 4.5 129 7.5 {IsBaby:0b,equipment:{mainhand:{id:golden_sword}}}",
    );
    wait_for(bot, "no piglin tracked", || {
        Ok(bot
            .nearest_entity_by::<(), With<Piglin>>(|_| true)?
            .is_some())
    })
    .await?;
    let piglin = bot
        .nearest_entity_by::<(), With<Piglin>>(|_| true)?
        .unwrap();
    let health = bot.health()?;
    for _ in 0..30 {
        eyre::ensure!(
            !piglin.component::<Aggressive>()?.0,
            "piglin ignored gold boots"
        );
        bot.wait_ticks(1).await;
    }
    let delta = piglin.position()? - bot.position()?;
    let yaw = if delta.x.hypot(delta.z) > 2.0 {
        (-delta.x).atan2(delta.z).to_degrees() as f32
    } else {
        0.0
    };
    bot.set_direction(yaw, 0.0)?;
    bot.wait_ticks(3).await;
    bot.write_packet(ServerboundPlayerAction {
        action: Action::DropItem,
        pos: BlockPos::new(0, 0, 0),
        direction: Direction::Down,
        seq: 0,
    });

    let mut bartered = None;
    for _ in 0..180 {
        bartered = bot.menu()?.slots().into_iter().find(|stack| {
            stack.is_present()
                && !matches!(stack.kind(), ItemKind::GoldenBoots | ItemKind::GoldIngot)
        });
        if bartered.is_some() {
            break;
        }
        if let Some(reward) =
            bot.nearest_entity_by::<&ItemItem, With<Item>>(|item: &ItemItem| {
                item.0.is_present() && item.0.kind() != ItemKind::GoldIngot
            })?
            && reward.distance_to_client()? > 1.0
        {
            let at = reward.position()?;
            bot.write_command_packet(&format!("tp @s {} 129 {}", at.x, at.z));
        }
        bot.wait_ticks(2).await;
    }
    let reward = bartered.ok_or_else(|| eyre::eyre!("no barter reward reached the inventory"))?;
    eyre::ensure!(
        bot.health()? == health,
        "piglin hit the player in gold boots"
    );
    println!(
        "[{}] piglin returned {} x{}",
        bot.username(),
        reward.kind(),
        reward.count()
    );

    bot.write_command_packet("tp @s 4.5 129 4.5");
    bot.write_command_packet("summon zombified_piglin 7.0 129 4.5");
    bot.write_command_packet("summon zombified_piglin 12.0 129 4.5");
    wait_for(bot, "no zombified piglin tracked", || {
        Ok(bot
            .nearest_entity_by::<(), With<ZombifiedPiglin>>(|_| true)?
            .is_some())
    })
    .await?;
    let first = bot
        .nearest_entity_by::<(), With<ZombifiedPiglin>>(|_| true)?
        .unwrap();
    let id = first.minecraft_id()?;
    wait_for(bot, "no second zombified piglin tracked", || {
        Ok(bot.nearest_entities::<With<ZombifiedPiglin>>()?.len() >= 2)
    })
    .await?;
    let neighbour = bot
        .nearest_entities::<With<ZombifiedPiglin>>()?
        .into_vec()
        .into_iter()
        .find(|other| other.minecraft_id().is_ok_and(|other| other != id))
        .ok_or_else(|| eyre::eyre!("no second zombified piglin tracked"))?;

    for _ in 0..20 {
        eyre::ensure!(
            !first.component::<Aggressive>()?.0 && !neighbour.component::<Aggressive>()?.0,
            "zombified piglins attacked before taking damage"
        );
        bot.wait_ticks(1).await;
    }
    first.look_at()?;
    first.attack();
    wait_for(bot, "a hit did not anger both zombified piglins", || {
        Ok(first.component::<Aggressive>()?.0 && neighbour.component::<Aggressive>()?.0)
    })
    .await?;
    println!(
        "[{}] both zombified piglins became aggressive after one hit",
        bot.username()
    );

    STEPS.lock().unwrap().clear();
    wait_for(bot, "no footsteps from the zombified piglins", || {
        let heard = STEPS.lock().unwrap().pop();
        let Some((x, z)) = heard else {
            return Ok(false);
        };
        let near = |mob: &EntityRef| {
            mob.position()
                .is_ok_and(|at| (at.x - x).hypot(at.z - z) < 1.5)
        };
        Ok(near(&first) || near(&neighbour))
    })
    .await?;
    println!("[{}] heard a zombified piglin's footsteps", bot.username());
    Ok(())
}
