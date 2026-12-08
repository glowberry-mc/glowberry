//! Trades with a farmer: the offers arrive when the menu opens, picking a
//! trade fills the payment slots, and taking the result pays for it.

use std::sync::{Arc, Mutex};

use azalea::{
    Vec3,
    ecs::query::With,
    entity::metadata::{AbstractAgeableBaby, Villager},
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket,
        c_merchant_offers::ClientboundMerchantOffers,
        s_interact::{InteractionHand, ServerboundInteract},
        s_select_trade::ServerboundSelectTrade,
    },
    registry::builtin::ItemKind,
};

pub(super) type Wire = Arc<Mutex<Option<ClientboundMerchantOffers>>>;

pub(super) async fn handle(bot: Client, event: Event, wire: Wire) -> eyre::Result<()> {
    match event {
        Event::Spawn => {
            if let Err(error) = check(&bot, &wire).await {
                eprintln!("[{}] villager test failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => {
            if let ClientboundGamePacket::MerchantOffers(offers) = &*packet {
                *wire.lock().expect("offers") = Some(offers.clone());
            }
        }
        Event::Chat(message) => println!("[{}] chat: {}", bot.username(), message.message()),
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] villager test failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

fn count(bot: &Client, kind: ItemKind) -> eyre::Result<i32> {
    Ok(bot
        .menu()?
        .slots()
        .iter()
        .filter(|stack| stack.kind() == kind)
        .map(|stack| stack.count())
        .sum())
}

fn interact(bot: &Client, entity_id: i32) {
    bot.write_packet(ServerboundInteract {
        entity_id: entity_id.into(),
        hand: InteractionHand::MainHand,
        location: Vec3::new(0.0, 1.0, 0.0).into(),
        using_secondary_action: false,
    });
}

/// Opens the villager's menu and waits for its offers.
async fn open(
    bot: &Client,
    wire: &Wire,
    entity_id: i32,
) -> eyre::Result<ClientboundMerchantOffers> {
    *wire.lock().expect("offers") = None;
    interact(bot, entity_id);
    for _ in 0..40 {
        if let Some(offers) = wire.lock().expect("offers").take() {
            return Ok(offers);
        }
        bot.wait_ticks(1).await;
    }
    eyre::bail!("no offers arrived")
}

async fn check(bot: &Client, wire: &Wire) -> eyre::Result<()> {
    bot.write_command_packet("gamerule spawn_mobs false");
    for item in ["wheat", "potato", "carrot", "beetroot", "emerald"] {
        bot.write_command_packet(&format!("give @s {item} 64"));
    }
    bot.write_command_packet(
        "summon villager ~ ~ ~2 {NoAI:1b,VillagerData:{profession:\"minecraft:farmer\",level:1}}",
    );
    bot.write_command_packet("summon villager ~3 ~ ~2 {NoAI:1b,Age:-24000}");
    let mut farmer = None;
    let mut baby = None;
    for _ in 0..60 {
        farmer = bot.nearest_entity_by::<&AbstractAgeableBaby, With<Villager>>(
            |baby: &AbstractAgeableBaby| !baby.0,
        )?;
        baby = bot.nearest_entity_by::<&AbstractAgeableBaby, With<Villager>>(
            |baby: &AbstractAgeableBaby| baby.0,
        )?;
        if farmer.is_some() && baby.is_some() && count(bot, ItemKind::Emerald)? == 64 {
            break;
        }
        bot.wait_ticks(1).await;
    }
    let farmer = farmer.ok_or_else(|| eyre::eyre!("farmer was never tracked"))?;
    let baby = baby.ok_or_else(|| eyre::eyre!("baby villager was never tracked"))?;

    // A baby shakes its head and opens nothing.
    interact(bot, baby.minecraft_id()?.0);
    bot.wait_ticks(10).await;
    eyre::ensure!(
        wire.lock().expect("offers").is_none() && bot.get_inventory()?.id() == 0,
        "a baby villager opened a trade"
    );

    let offers = open(bot, wire, farmer.minecraft_id()?.0).await?;
    eyre::ensure!(
        offers.villager_level == 1,
        "farmer level {}",
        offers.villager_level
    );
    eyre::ensure!(
        offers.offers.len() == 2,
        "expected 2 offers, got {}",
        offers.offers.len()
    );
    let crops = [
        ItemKind::Wheat,
        ItemKind::Potato,
        ItemKind::Carrot,
        ItemKind::Beetroot,
        ItemKind::Emerald,
    ];
    for offer in &offers.offers {
        eyre::ensure!(
            crops.contains(&offer.base_cost_a.item) && offer.uses == 0 && !offer.out_of_stock,
            "unexpected farmer offer {offer:?}"
        );
    }
    let offer = &offers.offers[0];
    let (cost, cost_count) = (offer.base_cost_a.item, offer.base_cost_a.count);
    let result = offer.result.kind();
    let result_count = offer.result.count();
    println!(
        "[{}] farmer offers {} x{cost_count} for {} x{result_count}",
        bot.username(),
        cost,
        result
    );
    let menu = bot.get_inventory()?;
    eyre::ensure!(
        menu.id() == offers.container_id,
        "the merchant menu isn't open"
    );
    let before_cost = count(bot, cost)?;
    let before_result = count(bot, result)?;
    let xp = bot.experience()?.total;
    bot.write_packet(ServerboundSelectTrade { item: 0 });
    bot.wait_ticks(5).await;
    let slots = menu
        .slots()
        .ok_or_else(|| eyre::eyre!("merchant menu closed"))?;
    eyre::ensure!(
        slots[0].kind() == cost && slots[2].kind() == result,
        "picking the trade left {:?} and {:?}",
        slots[0],
        slots[2]
    );
    menu.shift_click(2_usize);
    bot.wait_ticks(5).await;
    menu.close();
    bot.wait_ticks(5).await;
    // Closing hands back what was left in the payment slot.
    let spent = before_cost - count(bot, cost)?;
    let gained = count(bot, result)? - before_result;
    eyre::ensure!(
        spent > 0 && spent % cost_count == 0,
        "paid {spent} {cost}, not a multiple of {cost_count}"
    );
    let trades = spent / cost_count;
    eyre::ensure!(
        gained == trades * result_count,
        "{trades} trades gave {gained} {result}"
    );
    for _ in 0..60 {
        if bot.experience()?.total > xp {
            break;
        }
        bot.wait_ticks(1).await;
    }
    eyre::ensure!(bot.experience()?.total > xp, "no experience from trading");

    let again = open(bot, wire, farmer.minecraft_id()?.0).await?;
    let traded = &again.offers[0];
    eyre::ensure!(
        traded.uses == trades && again.villager_xp > 0,
        "the farmer forgot the trade: {} uses, {} xp",
        traded.uses,
        again.villager_xp
    );
    bot.get_inventory()?.close();
    println!(
        "[{}] traded {trades} times for {gained} {result}, farmer xp {}, offer uses {}",
        bot.username(),
        again.villager_xp,
        traded.uses
    );
    Ok(())
}
