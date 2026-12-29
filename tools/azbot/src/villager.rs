//! Trades with a farmer: the offers arrive when the menu opens, picking a
//! trade fills the payment slots, and taking the result pays for it. Then
//! an unemployed villager claims a composter and becomes a farmer, and at
//! night a villager sleeps in a bed and wakes in the morning.

use std::sync::{Arc, Mutex};

use azalea::{
    Vec3,
    ecs::query::With,
    entity::{
        Pose, Position,
        metadata::{AbstractAgeableBaby, SleepingPos, Villager, VillagerVillagerData},
    },
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket,
        c_map_item_data::{ClientboundMapItemData, DecorationType},
        c_merchant_offers::ClientboundMerchantOffers,
        s_interact::{InteractionHand, ServerboundInteract},
        s_select_trade::ServerboundSelectTrade,
    },
    registry::builtin::{ItemKind, VillagerProfession},
};

#[derive(Default)]
pub(super) struct Packets {
    offers: Option<ClientboundMerchantOffers>,
    map: Option<ClientboundMapItemData>,
}

pub(super) type Wire = Arc<Mutex<Packets>>;

#[derive(Clone, Copy, Debug)]
pub(super) enum Visit {
    Trade,
    Mobs,
    Claim,
    Return,
}

pub(super) async fn handle(
    bot: Client,
    event: Event,
    wire: Wire,
    visit: Visit,
) -> eyre::Result<()> {
    match event {
        Event::Spawn => {
            let result = match visit {
                Visit::Trade => check(&bot, &wire).await,
                Visit::Mobs => village_mobs(&bot, &wire).await,
                Visit::Claim => claim(&bot).await,
                Visit::Return => return_visit(&bot, &wire).await,
            };
            if let Err(error) = result {
                eprintln!("[{}] villager test failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => match &*packet {
            ClientboundGamePacket::MerchantOffers(offers) => {
                wire.lock().expect("offers").offers = Some(offers.clone());
            }
            // A terrain patch without decorations leaves the last icons intact.
            ClientboundGamePacket::MapItemData(map) if map.decorations.is_some() => {
                wire.lock().expect("map").map = Some(map.clone());
            }
            _ => {}
        },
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
    wire.lock().expect("offers").offers = None;
    interact(bot, entity_id);
    for _ in 0..40 {
        if let Some(offers) = wire.lock().expect("offers").offers.take() {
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
        wire.lock().expect("offers").offers.is_none() && bot.get_inventory()?.id() == 0,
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
    job_site(bot).await
}

/// An unemployed villager walks to a composter beside it and takes the
/// farmer's profession.
async fn job_site(bot: &Client) -> eyre::Result<()> {
    // Social visits take priority over walking to a job site. Keep this
    // plot outside the previous trade partners' eight-block social range.
    bot.write_command_packet("setblock ~-15 ~ ~6 composter");
    bot.write_command_packet("summon villager ~-12 ~ ~4");
    let x = bot.position()?.x;
    let unemployed = |villager: &VillagerVillagerData, position: &Position| {
        position.x < x - 2.0 && villager.0.profession == VillagerProfession::None
    };
    let mut villager = None;
    for _ in 0..60 {
        villager = bot.nearest_entity_by::<(&VillagerVillagerData, &Position), With<Villager>>(
            |(data, position): (&VillagerVillagerData, &Position)| unemployed(data, position),
        )?;
        if villager.is_some() {
            break;
        }
        bot.wait_ticks(1).await;
    }
    let villager = villager.ok_or_else(|| eyre::eyre!("unemployed villager was never tracked"))?;
    for tick in 0..600 {
        if villager.component::<VillagerVillagerData>()?.0.profession == VillagerProfession::Farmer
        {
            println!(
                "[{}] the villager took the composter and became a farmer after {tick} ticks",
                bot.username()
            );
            return sleep(bot).await;
        }
        bot.wait_ticks(1).await;
    }
    eyre::bail!("the villager never took the composter")
}

/// At night the new farmer claims a bed and sleeps in it, and wakes when the
/// schedule moves on in the morning.
async fn sleep(bot: &Client) -> eyre::Result<()> {
    // A command places one half of a bed at a time.
    bot.write_command_packet("setblock ~-11 ~ ~8 red_bed[facing=south,part=foot]");
    bot.write_command_packet("setblock ~-11 ~ ~9 red_bed[facing=south,part=head]");
    bot.write_command_packet("time set 13000");
    let mut sleeper = None;
    for tick in 0..600 {
        sleeper = bot.nearest_entity_by::<(&Pose, &SleepingPos), With<Villager>>(
            |(pose, bed): (&Pose, &SleepingPos)| *pose == Pose::Sleeping && bed.0.is_some(),
        )?;
        if let Some(sleeper) = &sleeper {
            let bed = sleeper.component::<SleepingPos>()?.0;
            println!(
                "[{}] a villager went to sleep in the bed at {bed:?} after {tick} ticks",
                bot.username()
            );
            break;
        }
        bot.wait_ticks(1).await;
    }
    let sleeper = sleeper.ok_or_else(|| eyre::eyre!("no villager slept at night"))?;
    bot.write_command_packet("time set 1000");
    for _ in 0..100 {
        if *sleeper.component::<Pose>()? == Pose::Standing
            && sleeper.component::<SleepingPos>()?.0.is_none()
        {
            println!("[{}] the villager woke in the morning", bot.username());
            return Ok(());
        }
        bot.wait_ticks(1).await;
    }
    eyre::bail!("the villager slept on into the day")
}

/// Stay within the current view. A survival player needs the floor before
/// teleporting, even when the server is still generating the view edges.
async fn visit(bot: &Client, x: i32, z: i32) -> eyre::Result<()> {
    let floor = azalea::core::position::BlockPos::new(x, -61, z);
    super::buckets::wait_for(bot, "missing floor at destination", || {
        Ok(bot.world()?.read().get_block_state(floor).is_some())
    })
    .await?;
    bot.write_command_packet(&format!("tp @s {x}.5 -60 {z}.5"));
    Ok(())
}

/// A composter on the western edge of chunk two, one adult either side.
async fn claim(bot: &Client) -> eyre::Result<()> {
    bot.write_command_packet("gamerule spawn_mobs false");
    bot.write_command_packet("time set 3000");
    visit(bot, 32, 8).await?;
    bot.wait_ticks(35).await;
    for command in [
        "fill 30 -61 9 34 -58 11 glass",
        "fill 31 -60 10 33 -59 10 air",
        "setblock 32 -60 10 composter",
        "setblock 32 -59 10 glass",
        "summon villager 31.5 -60 10.5",
        "summon villager 33.5 -60 10.5",
    ] {
        bot.write_command_packet(command);
    }
    bot.wait_ticks(100).await;
    for (x, expected) in [
        (31.5, VillagerProfession::Farmer),
        (33.5, VillagerProfession::None),
    ] {
        let villager = bot
            .nearest_entity_by::<&Position, With<Villager>>(|p: &Position| (p.x - x).abs() < 0.6)?
            .ok_or_else(|| eyre::eyre!("missing villager at {x}"))?;
        eyre::ensure!(
            villager.component::<VillagerVillagerData>()?.0.profession == expected,
            "unexpected job at {x}"
        );
    }
    // A view distance of three leaves only the eastern villager ticking.
    visit(bot, 82, 10).await?;
    bot.wait_ticks(60).await;
    bot.write_command_packet("save-all flush");
    bot.wait_ticks(20).await;
    println!("[{}] one farmer claimed the composter", bot.username());
    Ok(())
}

async fn return_visit(bot: &Client, wire: &Wire) -> eyre::Result<()> {
    use azalea::registry::item::components::{MapDecorations, MapId};

    // The tracking range ends one chunk inside the view. Give the rival
    // five seconds with the owner paused before moving close enough to read
    // its metadata.
    eyre::ensure!(bot.position()?.x >= 80.0, "owner's chunk ticked on login");
    for expected in [VillagerProfession::None, VillagerProfession::Farmer] {
        if expected == VillagerProfession::Farmer {
            // Only the owner's death frees the job here. Replacing the
            // composter leaves it with the owner, as in vanilla.
            bot.write_command_packet("kill @e[type=villager,x=31,y=-60,z=10,dx=0,dy=1,dz=0]");
        }
        bot.wait_ticks(100).await;
        visit(bot, 57, 10).await?;
        bot.wait_ticks(40).await;
        let rival = bot
            .nearest_entity_by::<&Position, With<Villager>>(|p: &Position| p.x > 33.0)?
            .ok_or_else(|| eyre::eyre!("missing rival after restart"))?;
        eyre::ensure!(
            rival.component::<VillagerVillagerData>()?.0.profession == expected,
            "expected the rival's job to be {expected:?}"
        );
    }

    visit(bot, 8, 8).await?;
    bot.write_command_packet("give @s emerald 8");
    bot.write_command_packet("give @s compass 1");
    bot.wait_ticks(60).await;
    bot.write_command_packet(r#"summon villager ~ ~ ~2 {NoAI:1b,VillagerData:{type:"minecraft:desert",profession:"minecraft:cartographer",level:2}}"#);
    bot.wait_ticks(20).await;
    let trader = bot
        .nearest_entity_by::<&VillagerVillagerData, With<Villager>>(
            |data: &VillagerVillagerData| data.0.profession == VillagerProfession::Cartographer,
        )?
        .ok_or_else(|| eyre::eyre!("missing cartographer"))?;
    let offers = open(bot, wire, trader.minecraft_id()?.0).await?;
    let index = offers
        .offers
        .iter()
        .position(|o| o.result.kind() == ItemKind::PlainsVillageMap)
        .ok_or_else(|| eyre::eyre!("no village map in {offers:?}"))?;
    let map = &offers.offers[index].result;
    let id = map
        .get_component::<MapId>()
        .ok_or_else(|| eyre::eyre!("missing map id"))?
        .id;
    let marker = map
        .get_component::<MapDecorations>()
        .and_then(|d| d.decorations.compound("+"))
        .ok_or_else(|| eyre::eyre!("missing map decoration"))?;
    eyre::ensure!(
        marker.double("x") == Some(144.0)
            && marker.double("z") == Some(176.0)
            && marker
                .string("type")
                .is_some_and(|s| s.to_string() == "minecraft:village_plains"),
        "wrong village marker {marker:?}"
    );
    let menu = bot.get_inventory()?;
    bot.write_packet(ServerboundSelectTrade { item: index as u32 });
    bot.wait_ticks(5).await;
    menu.shift_click(2_usize);
    bot.wait_ticks(5).await;
    menu.close();
    bot.wait_ticks(5).await;
    super::buckets::select(bot, "minecraft:plains_village_map").await?;
    super::buckets::wait_for(bot, "missing map update", || {
        Ok(wire.lock().expect("map").map.is_some())
    })
    .await?;
    let packet = wire.lock().expect("map").map.take().unwrap();
    eyre::ensure!(
        packet.map_id == id as u32
            && packet.scale == 2
            && packet
                .decorations
                .iter()
                .flatten()
                .any(|m| m.decoration_type == DecorationType::VillagePlains
                    && (m.x, m.y, m.rot) == (-23, -7, 8)),
        "wrong map update for {} at scale {} with {:?}",
        packet.map_id,
        packet.scale,
        packet.decorations
    );
    println!(
        "[{}] paused claim survived and map points to the village",
        bot.username()
    );
    Ok(())
}

async fn village_mobs(bot: &Client, wire: &Wire) -> eyre::Result<()> {
    use super::buckets::{select, wait_for};
    use azalea::entity::metadata::{
        Converting, IronGolem, Item, ItemItem, SnowGolem, TraderLlama, WanderingTrader, Zombie,
        ZombieVillager,
    };
    for command in [
        "gamerule spawn_mobs false",
        "difficulty hard",
        "time set midnight",
        "tp @s 8.5 -60 8.5",
        "setblock 11 -60 8 iron_block",
        "setblock 11 -59 8 iron_block",
        "setblock 10 -59 8 iron_block",
        "setblock 12 -59 8 iron_block",
        "setblock 11 -58 8 carved_pumpkin",
        "setblock 5 -60 8 snow_block",
        "setblock 5 -59 8 snow_block",
        "setblock 5 -58 8 carved_pumpkin",
    ] {
        bot.write_command_packet(command);
    }
    wait_for(bot, "missing built defenders", || {
        Ok(bot
            .nearest_entity_by::<(), With<IronGolem>>(|_| true)?
            .is_some()
            && bot
                .nearest_entity_by::<(), With<SnowGolem>>(|_| true)?
                .is_some())
    })
    .await?;
    bot.write_command_packet("kill @e[type=iron_golem]");
    bot.write_command_packet("kill @e[type=snow_golem]");
    for kind in [ItemKind::IronIngot, ItemKind::Snowball] {
        wait_for(bot, "missing golem loot", || {
            Ok(count(bot, kind)? > 0
                || bot
                    .nearest_entity_by::<&ItemItem, With<Item>>(|i: &ItemItem| i.0.kind() == kind)?
                    .is_some())
        })
        .await?;
    }
    println!("Both defenders formed and dropped their loot");
    for cmd in [
        "give @s golden_apple",
        "gamemode creative",
        "summon villager 8.5 -60 10.5 {NoAI:1b,Health:1f,VillagerData:{profession:\"minecraft:farmer\",level:2,type:\"minecraft:plains\"}}",
    ] {
        bot.write_command_packet(cmd);
    }
    super::spider::summon_attacker::<Zombie>(
        bot,
        r#"summon zombie 11.5 -60 10.5 {attributes:[{id:"minecraft:movement_speed",base:0.0d}]}"#,
    )
    .await?;
    bot.write_command_packet("tp @e[type=zombie,limit=1] 9.5 -60 10.5");
    wait_for(bot, "no infection", || {
        Ok(bot
            .nearest_entity_by::<(), With<ZombieVillager>>(|_| true)?
            .is_some())
    })
    .await?;
    bot.write_command_packet("kill @e[type=zombie]");
    bot.write_command_packet("gamemode survival");
    bot.write_command_packet("effect give @e[type=zombie_villager] weakness 60");
    bot.wait_ticks(6).await;
    select(bot, "minecraft:golden_apple").await?;
    let zombie = bot
        .nearest_entity_by::<(), With<ZombieVillager>>(|_| true)?
        .unwrap();
    interact(bot, zombie.minecraft_id()?.0);
    wait_for(bot, "apple did not start conversion", || {
        Ok(zombie.component::<Converting>()?.0)
    })
    .await?;
    // Resume from a saved last second so CI needn't idle for three to five minutes.
    bot.write_command_packet("kill @e[type=zombie_villager]");
    bot.write_command_packet(r#"summon zombie_villager 8.5 -60 10.5 {NoAI:1b,ConversionTime:12,ConversionPlayer:[I;1089854291,-1535495186,-1309222130,551476948],VillagerData:{profession:"minecraft:farmer",type:"minecraft:plains",level:1}}"#);
    bot.wait_ticks(22).await;
    let farmer = bot
        .nearest_entity_by::<(), With<Villager>>(|_| true)?
        .ok_or_else(|| eyre::eyre!("missing cured farmer"))?;
    let offers = open(bot, wire, farmer.minecraft_id()?.0).await?;
    eyre::ensure!(
        offers.villager_level == 1
            && offers.offers.len() == 2
            && offers.offers.iter().all(|o| o.special_price_diff == -6),
        "wrong cure discount {offers:?}"
    );
    bot.get_inventory()?.close();
    println!("The cured farmer discounted both trades by six");
    for cmd in [
        "time set noon",
        "summon wandering_trader 9.5 -60 8.5 {NoAI:1b,UUID:[I;0,0,0,42],DespawnDelay:60}",
        "summon trader_llama 10.5 -60 9.5 {leash:{UUID:[I;0,0,0,42]}}",
        "summon trader_llama 10.5 -60 7.5 {leash:{UUID:[I;0,0,0,42]}}",
    ] {
        bot.write_command_packet(cmd);
    }
    wait_for(bot, "missing caravan", || {
        Ok(bot
            .nearest_entity_by::<(), With<TraderLlama>>(|_| true)?
            .is_some()
            && bot
                .nearest_entity_by::<(), With<WanderingTrader>>(|_| true)?
                .is_some())
    })
    .await?;
    let merchant = bot
        .nearest_entity_by::<(), With<WanderingTrader>>(|_| true)?
        .unwrap();
    let offers = open(bot, wire, merchant.minecraft_id()?.0).await?;
    eyre::ensure!(
        offers.offers.len() == 9 && !offers.show_progress && !offers.can_restock,
        "wrong trader offers"
    );
    bot.get_inventory()?.close();
    bot.wait_ticks(65).await;
    wait_for(bot, "caravan remained", || {
        Ok(bot
            .nearest_entity_by::<(), With<TraderLlama>>(|_| true)?
            .is_none()
            && bot
                .nearest_entity_by::<(), With<WanderingTrader>>(|_| true)?
                .is_none())
    })
    .await?;
    println!("The trader offered nine trades and the caravan despawned");
    Ok(())
}
