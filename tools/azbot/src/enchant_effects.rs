use super::buckets::{select, wait_for, wait_for_spawn};
use azalea::{
    core::direction::Direction,
    ecs::query::With,
    entity::{EntityDataValue, Position, metadata::Pig},
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket,
        c_game_event::EventType,
        s_interact::InteractionHand,
        s_player_action::{Action, ServerboundPlayerAction},
        s_use_item::ServerboundUseItem,
    },
    registry::builtin::Attribute,
};
use azalea_inventory::operations::{ClickOperation, QuickMoveClick};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

static RAIN: AtomicBool = AtomicBool::new(false);
static SPIN: AtomicBool = AtomicBool::new(false);
static BOOST: AtomicBool = AtomicBool::new(false);

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = check(&bot).await {
                eprintln!("Enchantment effects failed: {error:#}");
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => {
            match &*packet {
                ClientboundGamePacket::GameEvent(event)
                    if event.event == EventType::RainLevelChange =>
                {
                    RAIN.store(event.param > 0.2, Relaxed);
                }
                // A short spin can start and finish between two client ticks.
                ClientboundGamePacket::SetEntityData(data) if data.id == bot.minecraft_id()? => {
                    if data.packed_items.0.iter().any(|item| {
                        item.index == 8
                            && matches!(item.value, EntityDataValue::Byte(flags) if flags & 4 != 0)
                    }) {
                        SPIN.store(true, Relaxed);
                    }
                }
                ClientboundGamePacket::UpdateAttributes(update) => {
                    for value in &update.values {
                        if value.attribute == Attribute::MovementSpeed
                            && value
                                .modifiers
                                .iter()
                                .any(|m| (m.amount - 0.0615).abs() < 0.00001)
                        {
                            BOOST.store(true, Relaxed);
                        }
                    }
                }
                _ => (),
            }
        }
        Event::Chat(message) => println!("{}", message.message()),
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            std::process::exit(1)
        }
        _ => {}
    }
    Ok(())
}

async fn check(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    for cmd in [
        "gamerule spawn_mobs false",
        "setblock 8 -61 4 soul_sand",
        "tp @s 8.5 -59 4.5",
        r#"give @s iron_boots[enchantments={"minecraft:soul_speed":3}]"#,
    ] {
        bot.write_command_packet(cmd);
    }
    let slot = select(bot, "minecraft:iron_boots").await?;
    let menu = bot
        .open_inventory()?
        .ok_or_else(|| eyre::eyre!("missing inventory"))?;
    menu.click(ClickOperation::QuickMove(QuickMoveClick::Left {
        slot: slot as u16,
    }));
    wait_for(bot, "no Soul Speed modifier", || Ok(BOOST.load(Relaxed))).await?;
    menu.close();
    println!("Soul Speed III on soul sand");
    for cmd in [
        "tp @s 8.5 -60 8.5 0 0",
        r#"give @s iron_sword[enchantments={"minecraft:sweeping_edge":3}]"#,
        "summon pig 8.5 -60 10.5 {NoAI:1b}",
        "summon pig 9.5 -60 10.5 {NoAI:1b}",
    ] {
        bot.write_command_packet(cmd);
    }
    select(bot, "minecraft:iron_sword").await?;
    bot.wait_ticks(25).await;
    let pig = bot
        .nearest_entity_by::<(), With<Pig>>(|_| true)?
        .ok_or_else(|| eyre::eyre!("missing target"))?;
    let other = bot
        .nearest_entity_by::<&Position, With<Pig>>(|p: &Position| p.x > 9.)?
        .ok_or_else(|| eyre::eyre!("missing second pig"))?;
    pig.look_at()?;
    pig.attack();
    wait_for(bot, "incorrect sweep damage", || {
        Ok(pig.health()? == 4. && other.health()? == 4.5)
    })
    .await?;
    println!("Sweeping Edge III hit both pigs");
    bot.write_command_packet("kill @e[type=pig]");
    bot.write_command_packet(r#"give @s mace[enchantments={"minecraft:breach":4}]"#);
    select(bot, "minecraft:mace").await?;
    bot.wait_ticks(40).await;
    let armoured = super::spider::summoned::<Pig>(
        bot,
        r#"summon pig 8.5 -60 10.5 {NoAI:1b,attributes:[{id:"minecraft:armor",base:20d}]}"#,
    )
    .await?;
    wait_for(
        bot,
        "mace still charging",
        || Ok(!bot.has_attack_cooldown()),
    )
    .await?;
    armoured.look_at()?;
    armoured.attack();
    wait_for(bot, "incorrect Breach damage", || {
        Ok((armoured.health()? - 4.48).abs() < 0.001)
    })
    .await
    .map_err(|error| eyre::eyre!("{error}, pig health {:?}", armoured.health()))?;
    println!("Breach IV against 20 armour");
    bot.write_command_packet("weather rain");
    bot.write_command_packet(r#"give @s trident[enchantments={"minecraft:riptide":3}]"#);
    select(bot, "minecraft:trident").await?;
    wait_for(bot, "rain never reached the player", || {
        Ok(RAIN.load(Relaxed))
    })
    .await?;
    bot.write_packet(ServerboundUseItem {
        hand: InteractionHand::MainHand,
        seq: 1,
        y_rot: 180.,
        x_rot: 0.,
    });
    bot.wait_ticks(20).await;
    bot.write_packet(ServerboundPlayerAction {
        action: Action::ReleaseUseItem,
        pos: Default::default(),
        direction: Direction::Down,
        seq: 0,
    });
    wait_for(bot, "no Riptide spin in rain", || Ok(SPIN.load(Relaxed))).await?;
    println!("Riptide III in rain");
    Ok(())
}
