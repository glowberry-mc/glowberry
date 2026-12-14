//! Exercise the same use, release and swap packets as a survival player.
use super::buckets::{select, wait_for, wait_for_spawn};
use azalea::{
    Vec3,
    core::direction::Direction,
    ecs::query::With,
    entity::metadata::{AbstractLivingUsingItem, Cow, CurrentlyGlowing},
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket,
        s_interact::InteractionHand,
        s_player_action::{Action, ServerboundPlayerAction},
        s_use_item::ServerboundUseItem,
    },
    registry::{
        builtin::{EntityKind, ItemKind},
        item::components::{ChargedProjectiles, Damage},
    },
};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering::Relaxed};

static ARROWS: AtomicUsize = AtomicUsize::new(0);
static TRIDENT: AtomicBool = AtomicBool::new(false);
static ROCKET: AtomicI32 = AtomicI32::new(0);
static BURST: AtomicBool = AtomicBool::new(false);

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = check(&bot).await {
                eprintln!("Projectile test failed: {error:#}");
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => match &*packet {
            ClientboundGamePacket::AddEntity(entity) => match entity.entity_type {
                EntityKind::Arrow => {
                    ARROWS.fetch_add(1, Relaxed);
                }
                EntityKind::Trident => TRIDENT.store(true, Relaxed),
                EntityKind::FireworkRocket => ROCKET.store(entity.id.0, Relaxed),
                _ => {}
            },
            ClientboundGamePacket::EntityEvent(event)
                if event.event_id == 17 && event.entity_id.0 == ROCKET.load(Relaxed) =>
            {
                BURST.store(true, Relaxed)
            }
            _ => {}
        },
        Event::Chat(message) => println!("{}", message.message()),
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("Projectile test failed: {event:?}");
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

fn action(bot: &Client, action: Action) {
    bot.write_packet(ServerboundPlayerAction {
        action,
        pos: Default::default(),
        direction: Direction::Down,
        seq: 0,
    });
}

async fn check(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    bot.write_command_packet("gamerule spawn_mobs false");
    bot.write_command_packet("tp @s 8.5 -60 0.5");
    bot.write_command_packet("give @s crossbow");
    bot.write_command_packet("give @s arrow 2");
    // Use the same target for both hits, even if the first one is a critical hit.
    bot.write_command_packet(r#"summon cow 8.5 -60 6.5 {NoAI:1b,Health:100f,attributes:[{id:"minecraft:max_health",base:100d}]}"#);
    bot.wait_ticks(40).await;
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
    let loaded = |slot: usize, n: usize| -> eyre::Result<bool> {
        Ok(bot.menu()?.slots()[slot]
            .get_component::<ChargedProjectiles>()
            .is_some_and(|c| c.items.len() == n))
    };
    let worn = |slot: usize, n: i32| -> eyre::Result<bool> {
        Ok(bot.menu()?.slots()[slot]
            .get_component::<Damage>()
            .is_some_and(|d| d.amount == n))
    };
    let bow = select(bot, "minecraft:crossbow").await?;
    let cow = bot
        .nearest_entity_by::<(), With<Cow>>(|_| true)?
        .ok_or_else(|| eyre::eyre!("missing cow"))?;
    let health = cow.health()?;
    click(7.0);
    wait_for(bot, "crossbow never loaded", || loaded(bow, 1)).await?;
    action(bot, Action::ReleaseUseItem);
    click(7.0);
    wait_for(bot, "no crossbow hit or wear", || {
        Ok(worn(bow, 1)? && cow.health().is_ok_and(|h| h < health))
    })
    .await?;
    println!("Crossbow hit the cow and lost one durability");

    bot.write_command_packet(r#"give @s crossbow[enchantments={"minecraft:multishot":1}]"#);
    let mut multi = 0;
    wait_for(bot, "missing Multishot crossbow", || {
        let slots = bot.menu()?.slots();
        multi = (36..45)
            .find(|&i| i != bow && slots[i].kind() == ItemKind::Crossbow)
            .unwrap_or_default();
        Ok(multi != 0)
    })
    .await?;
    bot.set_selected_hotbar_slot((multi - 36) as u8);
    bot.wait_ticks(2).await;
    click(-30.0);
    wait_for(bot, "missing Multishot copies", || loaded(multi, 3)).await?;
    action(bot, Action::ReleaseUseItem);
    let before = ARROWS.load(Relaxed);
    click(-30.0);
    wait_for(bot, "Multishot did not fire three arrows", || {
        Ok(ARROWS.load(Relaxed) == before + 3 && worn(multi, 3)?)
    })
    .await?;
    println!("Multishot fired three arrows");

    bot.write_command_packet("give @s spectral_arrow");
    wait_for(bot, "missing spectral arrow", || {
        Ok(bot
            .menu()?
            .slots()
            .iter()
            .any(|s| s.kind() == ItemKind::SpectralArrow))
    })
    .await?;
    bot.set_selected_hotbar_slot((bow - 36) as u8);
    bot.wait_ticks(2).await;
    click(7.0);
    wait_for(bot, "spectral arrow never loaded", || loaded(bow, 1)).await?;
    action(bot, Action::ReleaseUseItem);
    click(7.0);
    wait_for(bot, "spectral arrow did not cause Glowing", || {
        Ok(cow.component::<CurrentlyGlowing>()?.0)
    })
    .await?;
    println!("Spectral arrow caused Glowing");

    bot.write_command_packet(r#"give @s trident[enchantments={"minecraft:loyalty":3}]"#);
    let slot = select(bot, "minecraft:trident").await?;
    bot.look_at(Vec3::new(8.5, -60.0, 7.5));
    click(13.0);
    wait_for(bot, "trident charge did not start", || {
        Ok(bot.component::<AbstractLivingUsingItem>()?.0)
    })
    .await?;
    bot.wait_ticks(25).await;
    action(bot, Action::ReleaseUseItem);
    wait_for(bot, "trident never left the hand", || {
        Ok(bot.menu()?.slots()[slot].kind() != ItemKind::Trident)
    })
    .await?;
    wait_for(bot, "Loyalty did not return the worn trident", || {
        Ok(TRIDENT.load(Relaxed)
            && bot.menu()?.slots().iter().any(|s| {
                s.kind() == ItemKind::Trident
                    && s.get_component::<Damage>().is_some_and(|d| d.amount == 1)
            }))
    })
    .await?;
    println!("Loyalty returned the worn trident");

    bot.write_command_packet(r#"give @s firework_rocket[fireworks={flight_duration:1b,explosions:[{shape:"star",colors:[16711680]}]}]"#);
    select(bot, "minecraft:firework_rocket").await?;
    action(bot, Action::SwapItemWithOffhand);
    bot.set_selected_hotbar_slot((bow - 36) as u8);
    bot.wait_ticks(3).await;
    click(12.0);
    wait_for(bot, "rocket never loaded", || loaded(bow, 1)).await?;
    action(bot, Action::ReleaseUseItem);
    click(12.0);
    wait_for(bot, "no rocket explosion packet", || {
        Ok(BURST.load(Relaxed) && worn(bow, 5)?)
    })
    .await?;
    println!("Firework rocket exploded");
    Ok(())
}
