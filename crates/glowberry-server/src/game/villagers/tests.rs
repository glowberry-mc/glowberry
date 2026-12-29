use crate::net::{OutboundReceiver, play_channel};
use crate::world::wait::Wait;
use glowberry_data::{
    ItemId, block,
    packets::play::clientbound,
    property::{Direction, FACING, OCCUPIED, PART, Part},
    villagers::Activity,
};
use glowberry_nbt::Compound;
use glowberry_protocol::{Reader, item::ItemStack, packets::block::BlockPos};
use uuid::Uuid;

use crate::{
    effects::{Effect, EffectId},
    entity::{
        ITEMS, Slot,
        mob::villager::{Offer, Place},
    },
    game::{
        Game,
        effects::Living,
        entity_chunks::tests::{TestWorld, join_probe, load, open_game, open_game_on_threads},
    },
    rng::Rng,
    world::chunk::ChunkPos,
};

const CHUNK: ChunkPos = ChunkPos { x: 0, z: 0 };
const FIRST: [f64; 3] = [6.5, -60.0, 6.5];
const SECOND: [f64; 3] = [8.0, -60.0, 6.5];
const SPARE: BlockPos = BlockPos::new(9, -60, 9);
const JOB_SITE: BlockPos = BlockPos::new(7, -60, 6);

fn village() -> (TestWorld, Game) {
    village_in(open_game)
}

fn village_in(open: fn(&std::path::Path) -> Game) -> (TestWorld, Game) {
    let dir = TestWorld(std::env::temp_dir().join(format!("glowberry-village-{}", Uuid::new_v4())));
    let mut game = open(&dir.0);
    load(&mut game, CHUNK);
    game.world.set_day_time(1000);
    game.rng = Rng::seeded(42);
    (dir, game)
}

fn bread(count: i32) -> ItemStack {
    ItemStack::new(ItemId::from_name("minecraft:bread").unwrap(), count, None)
}

fn summon(game: &mut Game, pos: [f64; 3], food: i32) -> Slot {
    let id = game.next_entity_id;
    game.summon("minecraft:villager", pos, Compound::new())
        .unwrap();
    let slot = game.entities.by_id(id).unwrap();
    let mob = game.entities.mob_mut(slot);
    mob.on_ground = true;
    let villager = mob.villager_mut().unwrap();
    villager.brain.next_search = i64::MAX;
    if food > 0 {
        assert!(villager.inventory.add(bread(food)).is_empty());
    }
    slot
}

fn place(pos: BlockPos) -> Place {
    Place { dimension: 0, pos }
}

fn bed(game: &mut Game, head: BlockPos, occupied: bool) {
    let state = block::RED_BED.with(FACING, Direction::South).unwrap();
    game.world.set_block(
        head,
        state
            .with(PART, Part::Head)
            .unwrap()
            .with(OCCUPIED, occupied)
            .unwrap(),
    );
    game.world.set_block(
        BlockPos::new(head.x, head.y, head.z - 1),
        state.with(PART, Part::Foot).unwrap(),
    );
}

#[test]
fn a_displaced_sleeper_walks_home_asleep_only_if_the_bed_was_occupied() {
    for occupied in [true, false] {
        let (_dir, mut game) = village();
        game.world.set_day_time(18000);
        bed(&mut game, SPARE, occupied);
        let nbt = Compound::new().with("sleeping_pos", vec![SPARE.x, SPARE.y, SPARE.z]);
        let slot = game
            .summon("minecraft:villager", [9.5, -59.4375, 9.5], nbt)
            .unwrap();
        game.entities
            .mob_mut(slot)
            .villager_mut()
            .unwrap()
            .memories
            .home = Some(place(SPARE));
        game.tick_entities();
        move_to(&mut game, slot, [13.5, -60., 9.5]);
        for _ in 0..10 {
            game.tick_entities();
        }
        let mob = game.entities.mob(slot);
        assert_eq!(mob.villager().unwrap().sleeping, occupied.then_some(SPARE));
        assert_eq!(game.world.block(SPARE).get(OCCUPIED), Some(occupied));
        if occupied {
            assert!((11.5..13.5).contains(&mob.pos[0]), "{:?}", mob.pos);
        }
    }
}

fn move_to(game: &mut Game, slot: Slot, pos: [f64; 3]) {
    let mob = game.entities.mob_mut(slot);
    let before = mob.pos;
    mob.pos = pos;
    game.entities.refile(slot, before);
}

fn farmer_with_sold_out_offer(game: &mut Game) -> Slot {
    let slot = summon(game, FIRST, 0);
    game.world.set_block(JOB_SITE, block::COMPOSTER);
    let villager = game.entities.mob_mut(slot).villager_mut().unwrap();
    villager.set_profession("minecraft:farmer");
    villager.memories.job_site = Some(place(JOB_SITE));
    villager.level = 2;
    villager.xp = 10;
    villager.offers = Some(vec![Offer {
        buy: ItemStack::new(ItemId::from_name("minecraft:wheat").unwrap(), 20, None),
        buy_b: ItemStack::EMPTY,
        sell: ItemStack::new(ItemId::from_name("minecraft:emerald").unwrap(), 1, None),
        uses: 4,
        max_uses: 4,
        reward_exp: true,
        special_price: -3,
        demand: 10,
        price_multiplier: 0.05,
        xp: 1,
    }]);
    slot
}

#[test]
fn restock_requires_work_at_the_claimed_job_site() {
    // `early_work`, `work`, `night`, `unclaimed` and `distant` in the probe.
    let (_dir, mut game) = village();
    let slot = farmer_with_sold_out_offer(&mut game);
    let far = BlockPos::new(11, -60, 6);
    game.world.set_block(far, block::COMPOSTER);

    for (tick, day_time, site, filled) in [
        (299, 27_000, Some(JOB_SITE), false),
        (300, 39_000, Some(JOB_SITE), false),
        (300, 27_000, None, false),
        (300, 27_000, Some(far), false),
        (300, 27_000, Some(JOB_SITE), true),
    ] {
        game.world.tick_at(tick);
        game.world.set_day_time(day_time);
        game.entities
            .mob_mut(slot)
            .villager_mut()
            .unwrap()
            .memories
            .job_site = site.map(place);
        // Working has a random start, so allow several tries at the same time of day.
        for _ in 0..40 {
            game.villager_goal(slot);
        }
        let villager = game.entities.mob(slot).villager().unwrap();
        let offer = &villager.offers.as_ref().unwrap()[0];
        assert_eq!(villager.restocks_today, i32::from(filled));
        assert_eq!(offer.uses, if filled { 0 } else { 4 });
        assert_eq!(offer.special_price, -3);
    }
}

#[test]
fn restock_updates_the_open_trade_screen_after_refills_and_missed_work() {
    for (tick, last, completed, demand, price) in [(1000, 1000, 1, 14, 28), (13_000, 0, 0, 2, 22)] {
        let (_dir, mut game) = village();
        let slot = farmer_with_sold_out_offer(&mut game);
        game.entities
            .mob_mut(slot)
            .villager_mut()
            .unwrap()
            .last_restock = last;
        game.world.tick_at(tick);
        game.world.set_day_time(27_000);
        join_probe(&mut game, SECOND);
        let (out, mut received) = play_channel();
        game.players[0].out = out;
        let hero = EffectId::named("minecraft:hero_of_the_village").unwrap();
        assert!(game.add_effect(Living::Player(0), Effect::new(hero, 200, 0, true)));
        assert!(game.use_villager(0, slot, true));
        let menu = game.players[0].open_container.as_ref().unwrap();
        let menu_id = menu.id();
        let offer = &menu.merchant().unwrap().offers[0];
        assert!(offer.out_of_stock());
        assert_eq!(offer.cost_a(), 24);
        if completed == 0 {
            assert!(game.clear_effects(Living::Player(0), Some(hero)));
        }
        while received.try_recv().is_ok() {}

        for _ in 0..40 {
            game.villager_goal(slot);
        }

        assert_eq!(
            game.entities.mob(slot).villager().unwrap().restocks_today,
            completed
        );
        let menu = game.players[0].open_container.as_ref().unwrap();
        assert_eq!(menu.id(), menu_id);
        let offer = &menu.merchant().unwrap().offers[0];
        assert_eq!(
            (offer.uses, offer.demand, offer.cost_a()),
            (0, demand, price)
        );
        let mut updates = Vec::new();
        while let Ok(body) = received.try_recv() {
            let mut packet = Reader::new(&body);
            if packet.varint().unwrap() == clientbound::MERCHANT_OFFERS {
                updates.push(packet.varint().unwrap());
            }
        }
        assert_eq!(updates, [menu_id]);
    }
}

#[test]
fn summoned_villagers_need_explicit_pickup_for_bread() {
    for (tag, expected) in [
        (None, false),
        (Some(Compound::new()), false),
        (Some(Compound::new().with("CanPickUpLoot", true)), true),
    ] {
        let (_dir, mut game) = village();
        let _rx = observe(&mut game);
        let slot = game
            .summon_command("minecraft:villager", FIRST, tag)
            .unwrap();
        game.spawn_item(FIRST, [0.; 3], bread(2), 0, None);
        entity_tick(&mut game);
        let mob = game.entities.mob(slot);
        assert_eq!(
            mob.villager().unwrap().inventory.food_points() > 0,
            expected
        );
    }
}

#[test]
fn fetches_only_food_strictly_within_four_blocks() {
    let (_dir, mut game) = village();
    let slot = summon(&mut game, FIRST, 0);
    let edge = [10.5, -60.0, 6.5];
    game.spawn_item(edge, [0.0; 3], bread(1), 0, None);
    assert!(game.villager_food_goal(slot, 0).is_none());

    let inside = [10.49, -60.0, 6.5];
    game.spawn_item(inside, [0.0; 3], bread(1), 0, None);
    assert_eq!(game.villager_food_goal(slot, 20).unwrap().feet, inside);

    move_to(&mut game, slot, [6.0, -60.0, 6.5]);
    assert!(game.villager_food_goal(slot, 21).is_none());
}

#[test]
fn food_does_not_interrupt_a_walk_to_a_remembered_place() {
    let (_dir, mut game) = village();
    let slot = summon(&mut game, FIRST, 0);
    let food = [4.0, -60.0, 6.5];
    game.spawn_item(food, [0.0; 3], bread(1), 0, None);
    assert_eq!(game.villager_goal(slot).unwrap().feet, food);

    let site = BlockPos::new(12, -60, 11);
    let bell = BlockPos::new(13, -60, 11);
    game.world.set_block(site, block::COMPOSTER);
    game.world.set_block(bell, block::BELL);
    bed(&mut game, SPARE, false);
    let villager = game.entities.mob_mut(slot).villager_mut().unwrap();
    villager.set_profession("minecraft:farmer");
    villager.memories.home = Some(place(SPARE));
    villager.memories.job_site = Some(place(site));
    villager.memories.meeting_point = Some(place(bell));

    for (time, destination) in [(3000, site), (9500, bell), (13_000, SPARE)] {
        game.world.set_day_time(time);
        let target = game.villager_goal(slot).unwrap();
        assert_eq!(
            target.feet,
            [
                f64::from(destination.x) + 0.5,
                f64::from(destination.y),
                f64::from(destination.z) + 0.5,
            ]
        );
    }
}

#[test]
fn approaches_the_nearest_visible_villager_even_if_they_are_fed() {
    let (_dir, mut game) = village();
    let donor = summon(&mut game, FIRST, 64);
    summon(&mut game, SECOND, 3);
    summon(&mut game, [9.5, -60.0, 6.5], 0);

    let target = game
        .villager_social_goal(donor, Activity::Meet, 100)
        .unwrap();
    assert_eq!(target.feet, SECOND);
    assert_eq!(game.entities.len(), 3);
}

#[test]
fn rechecks_sharing_each_tick_during_the_sixty_tick_meeting() {
    let (_dir, mut game) = village();
    let donor = summon(&mut game, FIRST, 64);
    summon(&mut game, SECOND, 0);

    for now in [100, 101, 102] {
        assert!(
            game.villager_social_goal(donor, Activity::Meet, now)
                .is_some()
        );
    }
    assert_eq!(game.entities.len(), 4);
    for (index, count) in [(2, 32), (3, 8)] {
        let item = game.entities.at(index);
        assert_eq!(item.pool(), ITEMS);
        assert_eq!(game.entities.item(item).stack.count(), count);
    }

    let inventory = &mut game
        .entities
        .mob_mut(donor)
        .villager_mut()
        .unwrap()
        .inventory;
    assert!(inventory.add(bread(40)).is_empty());
    game.villager_social_goal(donor, Activity::Meet, 159);
    assert_eq!(game.entities.len(), 5);
    assert_eq!(game.entities.item(game.entities.at(4)).stack.count(), 32);

    game.villager_social_goal(donor, Activity::Meet, 160);
    assert_eq!(game.entities.len(), 5);
}

fn observe(game: &mut Game) -> OutboundReceiver {
    join_probe(game, [2.5, -60.0, 2.5]);
    let (out, received) = play_channel();
    game.players[0].out = out;
    game.players[0].chunks.sent.insert(CHUNK);
    game.sync_entities();
    received
}

fn events(received: &mut OutboundReceiver) -> Vec<(i32, u8)> {
    let mut events = Vec::new();
    while let Ok(body) = received.try_recv() {
        let mut packet = Reader::new(&body);
        if packet.varint().unwrap() == clientbound::ENTITY_EVENT {
            let id = i32::from_be_bytes(packet.bytes(4).unwrap().try_into().unwrap());
            events.push((id, packet.u8().unwrap()));
        }
    }
    events
}

fn entity_tick(game: &mut Game) {
    game.world.tick();
    game.install_entities();
    game.ticks += 1;
    game.tick_entities();
    game.sync_entities();
}

#[test]
fn a_lone_villager_refreshes_golem_memory_until_the_golem_leaves() {
    let (_dir, mut game) = village();
    let _rx = observe(&mut game);
    let villager = summon(&mut game, FIRST, 0);
    let golem = game
        .summon(
            "minecraft:iron_golem",
            [12., -60., 6.5],
            Compound::new().with("NoAI", 1i8),
        )
        .unwrap();
    game.world.set_block(JOB_SITE, block::STONE);
    for _ in 0..400 {
        entity_tick(&mut game);
    }
    let remaining = game.entities.mob(villager).golem_memory();
    assert!((401..=600).contains(&remaining));
    for _ in 0..200 {
        entity_tick(&mut game);
    }
    assert_eq!(game.entities.mob(villager).golem_memory(), remaining);
    game.entities.discard(golem);
    for _ in 0..remaining {
        entity_tick(&mut game);
    }
    assert_eq!(game.entities.mob(villager).golem_memory(), 0);
}

fn parents(game: &mut Game) -> [Slot; 2] {
    let first = summon(game, FIRST, 3);
    let second = summon(game, SECOND, 3);
    for (slot, x) in [(first, 3), (second, 12)] {
        let home = BlockPos::new(x, -60, 9);
        bed(game, home, false);
        game.entities
            .mob_mut(slot)
            .villager_mut()
            .unwrap()
            .memories
            .home = Some(place(home));
    }
    [first, second]
}

fn courtship(game: &mut Game, [first, second]: [Slot; 2]) -> i64 {
    entity_tick(game);
    let first = game
        .entities
        .mob(first)
        .villager()
        .unwrap()
        .brain
        .courtship
        .unwrap();
    let second = game
        .entities
        .mob(second)
        .villager()
        .unwrap()
        .brain
        .courtship
        .unwrap();
    assert!(first.initiator);
    assert!(!second.initiator);
    assert_eq!(first.birth, second.birth);
    assert!((275..=324).contains(&(first.birth - game.world.game_time())));
    first.birth
}

fn before_birth(game: &mut Game, due: i64) {
    while game.world.game_time() < due - 1 {
        entity_tick(game);
        assert_eq!(
            game.entities.len(),
            2,
            "a child appeared before the birth tick"
        );
    }
}

#[test]
fn birth_on_the_due_tick_claims_the_spare_bed_and_starts_ages() {
    let (_dir, mut game) = village();
    let [first, second] = parents(&mut game);
    bed(&mut game, SPARE, false);
    let mut received = observe(&mut game);
    let due = courtship(&mut game, [first, second]);
    before_birth(&mut game, due);
    events(&mut received);
    assert_eq!(game.bed_for_child(first).unwrap().pos, SPARE);

    entity_tick(&mut game);
    assert_eq!(game.world.game_time(), due);
    assert_eq!(game.entities.len(), 3);
    let child = game.entities.mob(game.entities.at(2));
    assert_eq!(child.age, -24_000);
    assert_eq!(child.villager().unwrap().memories.home.unwrap().pos, SPARE);
    assert_eq!(events(&mut received), [(child.id, 12)]);
    assert!(game.bed_for_child(first).is_none());
    for parent in [first, second] {
        let mob = game.entities.mob(parent);
        // Each adult finishes its own age tick after birth. The newborn joins the next pass.
        assert_eq!(mob.age, 5999);
        assert_eq!(mob.villager().unwrap().inventory.food_points(), 0);
    }
    entity_tick(&mut game);
    assert_eq!(game.entities.mob(first).age, 5998);
    assert_eq!(game.entities.mob(second).age, 5998);
    assert_eq!(game.entities.mob(game.entities.at(2)).age, -23_999);
}

#[test]
fn no_spare_bed_still_costs_each_parent_a_meal() {
    let (_dir, mut game) = village();
    let parents = parents(&mut game);
    let mut received = observe(&mut game);
    let due = courtship(&mut game, parents);
    before_birth(&mut game, due);
    events(&mut received);

    entity_tick(&mut game);
    assert_eq!(game.entities.len(), 2);
    let mut angry = events(&mut received);
    angry.sort_unstable();
    assert_eq!(angry, parents.map(|slot| (game.entities.mob(slot).id, 13)));
    for slot in parents {
        let mob = game.entities.mob(slot);
        let villager = mob.villager().unwrap();
        assert_eq!(mob.age, 0);
        assert_eq!(villager.food + villager.inventory.food_points(), 0);
        assert!(villager.brain.courtship.is_none());
    }
}

#[test]
fn being_out_of_range_on_the_due_tick_prevents_birth_and_keeps_food() {
    let (_dir, mut game) = village();
    let [first, second] = parents(&mut game);
    bed(&mut game, SPARE, false);
    let due = courtship(&mut game, [first, second]);
    before_birth(&mut game, due);
    move_to(&mut game, second, [12.0, -60.0, 6.5]);
    entity_tick(&mut game);
    move_to(&mut game, second, SECOND);
    entity_tick(&mut game);

    assert_eq!(game.entities.len(), 2);
    for slot in [first, second] {
        let villager = game.entities.mob(slot).villager().unwrap();
        assert!(villager.brain.courtship.is_none_or(|pair| pair.birth > due));
        assert_eq!(villager.inventory.food_points(), 12);
    }
}

#[test]
fn courtship_ends_when_the_partner_disappears() {
    let (_dir, mut game) = village();
    let [first, second] = parents(&mut game);
    courtship(&mut game, [first, second]);
    game.entities.remove_where(|_, current| current == second);
    entity_tick(&mut game);

    let villager = game.entities.mob(first).villager().unwrap();
    assert!(villager.brain.courtship.is_none());
    assert_eq!(villager.inventory.food_points(), 12);
}

#[test]
fn a_bed_occupied_by_a_sleeper_can_still_be_claimed_by_a_child() {
    let (_dir, mut game) = village();
    let slot = summon(&mut game, FIRST, 0);
    bed(&mut game, SPARE, true);

    assert_eq!(game.bed_for_child(slot).unwrap().pos, SPARE);
}

#[test]
fn offers_match_vanilla_sequences() {
    compare_offers("GLOWBERRY_TRADE_TRACE", 42, None, 65 * 8);
}

#[test]
fn trade_rebalance_matches_vanilla() {
    if std::env::var_os("GLOWBERRY_TRADE_REBALANCE").is_some() && crate::packs::tests::alone() {
        compare_offers("GLOWBERRY_TRADE_REBALANCE", 42, None, 1008);
    }
}

#[test]
fn maps_match_vanilla_sequences() {
    compare_offers("GLOWBERRY_TRADE_MAPS", 42, Some("minecraft:desert"), 10);
    compare_offers("GLOWBERRY_TRADE_FLAT", 42, Some("minecraft:desert"), 10);
    compare_offers(
        "GLOWBERRY_TRADE_REPEAT",
        3_667_843_499_152_960_800,
        Some("minecraft:savanna"),
        5,
    );
}

fn finish_draws(game: &mut Game) {
    let mut wait = Wait::new("a map search");
    while !game.trade_draws.is_empty() {
        wait.on_world(&game.world);
        game.world.tick();
        game.finish_map_trades();
    }
}

fn compare_offers(variable: &str, seed: i64, cartographer: Option<&str>, expected_draws: usize) {
    use glowberry_terrain::random::Rng as _;
    let Some(dir) = std::env::var_os(variable) else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    let world =
        TestWorld(std::env::temp_dir().join(format!("glowberry-trades-{}", Uuid::new_v4())));
    let mut config = crate::config::Config {
        world: world.0.clone(),
        seed: Some(seed),
        generate_structures: cartographer.is_some(),
        level_type: if matches!(variable, "GLOWBERRY_TRADE_MAPS" | "GLOWBERRY_TRADE_REPEAT") {
            crate::config::LevelType::Normal
        } else {
            crate::config::LevelType::Flat
        },
        ..Default::default()
    };
    if variable == "GLOWBERRY_TRADE_REBALANCE" {
        config
            .initial_enabled_packs
            .push(crate::packs::TRADES.into());
    }
    let mut game = crate::game::entity_chunks::tests::open_config(
        config,
        crate::entity::mob::MobRegistry::vanilla(),
    );
    load(&mut game, CHUNK);
    let slot = summon(&mut game, FIRST, 0);
    if let Some(kind) = cartographer {
        let v = game.entities.mob_mut(slot).villager_mut().unwrap();
        v.finalized = false;
        v.settle_kind(kind);
    }
    let mut draws = 0;
    let check_offers = |game: &mut Game, slot, name: String| {
        finish_draws(game);
        let expected = glowberry_nbt::read_disk_compound(
            std::fs::File::open(dir.join(format!("{name}.nbt"))).unwrap(),
            glowberry_nbt::Limits::network(),
        )
        .unwrap();
        let saved = game.entities.snapshot(slot).unwrap().into_nbt().unwrap();
        assert_eq!(saved.compound("Offers"), Some(&expected), "{name}");
        saved
    };
    let mut markers = Vec::new();
    let mut expected_markers = Vec::new();
    for row in std::fs::read_to_string(dir.join("mobs.txt"))
        .unwrap()
        .lines()
    {
        let mut fields = row.split_whitespace();
        match fields.next() {
            Some("offers") => {
                let job = fields.next().unwrap();
                let level = fields.next().unwrap().parse::<i32>().unwrap();
                let draw = fields.next().unwrap();
                let trader = game.entities.mob(slot).id;
                let v = game.entities.mob_mut(slot).villager_mut().unwrap();
                v.set_profession(&format!("minecraft:{job}"));
                v.level = level;
                v.offers = None;
                if let Some(kind) = fields.nth(1) {
                    let types =
                        glowberry_data::StaticRegistry::get("minecraft:villager_type").unwrap();
                    v.inherit_kind(types.id_of(kind).unwrap().try_into().unwrap());
                }
                let subject = game.entities.mob(slot).trade_subject(false);
                let v = game.entities.mob_mut(slot).villager_mut().unwrap();
                v.add_level_offers(
                    &mut game.world,
                    &mut game.trade_draws,
                    trader,
                    JOB_SITE,
                    level,
                    subject.as_deref(),
                );
                let saved = check_offers(&mut game, slot, format!("{job}-{level}-{draw}"));
                if cartographer.is_some() {
                    let types =
                        glowberry_data::StaticRegistry::get("minecraft:map_decoration_type")
                            .unwrap();
                    let recipes = saved.compound("Offers").unwrap().list("Recipes").unwrap();
                    for recipe in recipes {
                        let sell = recipe.as_compound().unwrap().compound("sell").unwrap();
                        let Some(components) = sell.compound("components") else {
                            continue;
                        };
                        let Some(id) = components.int("minecraft:map_id") else {
                            continue;
                        };
                        let decorations = components.compound("minecraft:map_decorations").unwrap();
                        let (scale, markers_on_map) =
                            game.world.maps().decorations(id, decorations).unwrap();
                        for marker in markers_on_map {
                            markers.push(format!(
                                "marker {} {} {} {} {} {}",
                                id,
                                scale,
                                types.entries[marker.kind as usize],
                                marker.x,
                                marker.z,
                                marker.rotation
                            ));
                        }
                    }
                }
                draws += 1;
            }
            Some("wanderer") => {
                let draw = fields.next().unwrap();
                let slot = game
                    .summon("minecraft:wandering_trader", FIRST, Compound::new())
                    .unwrap();
                let mut v = crate::entity::mob::villager::Villager::new();
                v.wandering_offers(
                    &mut game.world,
                    &mut game.trade_draws,
                    JOB_SITE,
                    game.entities.mob(slot),
                );
                game.entities.mob_mut(slot).data = Some(Box::new(v));
                check_offers(&mut game, slot, format!("wanderer-{draw}"));
                draws += 1;
            }
            Some("marker") if !row.contains("minecraft:player") => {
                expected_markers.push(row.to_owned());
            }
            Some("next") => {
                let id = fields.next().unwrap();
                assert_eq!(
                    game.world.sequence(id).next_long(),
                    fields.next().unwrap().parse::<i64>().unwrap(),
                    "{id}"
                );
            }
            _ => (),
        }
    }
    assert_eq!(draws, expected_draws);
    assert_eq!(markers, expected_markers);
}

#[test]
fn restock_generates_missing_offers_before_applying_demand() {
    let (_dir, mut game) = village();
    let slot = summon(&mut game, FIRST, 0);
    for (last, missed) in [(13_000, 0), (0, 2)] {
        let trader = game.entities.mob(slot).id;
        let farmer = game.entities.mob_mut(slot).villager_mut().unwrap();
        farmer.set_profession("minecraft:farmer");
        farmer.level = 2;
        farmer.last_restock = last;
        farmer.offers = None;
        assert_eq!(
            farmer.restock_at_work(13_000, 1, |v| v.add_level_offers(
                &mut game.world,
                &mut game.trade_draws,
                trader,
                JOB_SITE,
                v.level,
                None
            )),
            missed > 0
        );
        let offers = farmer.offers.as_ref().unwrap();
        assert_eq!(
            (farmer.restocks_today, farmer.last_restock, offers.len()),
            (0, 13_000, 2)
        );
        for offer in offers {
            assert_eq!(
                (offer.uses, offer.demand, offer.special_price),
                (0, -missed * offer.max_uses, 0)
            );
        }
    }
}

#[test]
fn a_villager_passenger_returns_with_the_vehicle_chunk() {
    let (dir, mut game) = village();
    let east = ChunkPos { x: 1, z: 0 };
    load(&mut game, east);
    let site = BlockPos::new(17, -60, 8);
    game.world.set_block(site, block::COMPOSTER);
    let rider = summon(&mut game, FIRST, 0);
    let v = game.entities.mob_mut(rider).villager_mut().unwrap();
    v.set_profession("minecraft:farmer");
    v.memories.job_site = Some(place(site));
    let mount = game
        .summon("minecraft:pig", FIRST, Compound::new())
        .unwrap();
    game.entities.mount(mount, rider);
    game.save_and_flush();
    game.shutdown_entities();
    game.world.shutdown();

    let mut game = open_game(&dir.0);
    load(&mut game, east);
    assert_eq!(game.world.claims.count(site), 1);
    game.world.set_block(site, block::AIR);
    game.world.set_block(site, block::COMPOSTER);
    let rival = summon(&mut game, [18.5, -60.0, 8.5], 0);
    game.entities
        .mob_mut(rival)
        .villager_mut()
        .unwrap()
        .memories
        .job_site = Some(place(site));
    load(&mut game, CHUNK);
    let rider = game
        .entities
        .mob_slots()
        .find(|&s| game.entities.parent(s).is_some())
        .unwrap();
    assert_eq!(
        game.entities
            .mob(rider)
            .villager()
            .unwrap()
            .memories
            .job_site,
        None
    );
    assert_eq!(
        game.entities
            .mob(rival)
            .villager()
            .unwrap()
            .memories
            .job_site,
        Some(place(site))
    );
}

#[test]
fn a_cartographer_opens_one_complete_menu_when_the_search_finishes() {
    let (_dir, mut game) = village();
    let slot = summon(&mut game, FIRST, 0);
    let _packets = join_probe(&mut game, SECOND);
    let v = game.entities.mob_mut(slot).villager_mut().unwrap();
    v.finalized = false;
    v.settle_kind("minecraft:desert");
    v.set_profession("minecraft:cartographer");
    v.level = 2;
    for _ in 0..2 {
        assert!(game.use_villager(0, slot, true));
        assert!(game.players[0].open_container.is_none());
        assert_eq!(game.trade_draws.len(), 1);
    }
    finish_draws(&mut game);
    let menu = game.players[0].open_container.as_ref().unwrap();
    let offers = &menu.merchant().unwrap().offers;
    assert_eq!(offers.len(), 2);
    assert!(
        offers
            .iter()
            .any(|offer| offer.sell.item().name() == "minecraft:plains_village_map")
    );
}

#[test]
fn a_loading_destination_does_not_block_another_trade_sequence() {
    let (_dir, mut game) = village_in(open_game_on_threads);
    let destination = ChunkPos { x: 9, z: 11 };
    assert!(game.world.chunk(destination).is_none());
    let first = summon(&mut game, FIRST, 0);
    let second = summon(&mut game, SECOND, 0);
    for (slot, level) in [(first, 2), (second, 5)] {
        let mob = game.entities.mob_mut(slot);
        let trader = mob.id;
        let v = mob.villager_mut().unwrap();
        v.set_profession("minecraft:cartographer");
        v.finalized = false;
        v.settle_kind("minecraft:desert");
        v.level = level;
        v.add_level_offers(
            &mut game.world,
            &mut game.trade_draws,
            trader,
            JOB_SITE,
            level,
            None,
        );
    }
    // Hold back chunk installation. The mansion search can still finish on
    // the worldgen threads.
    let wait = Wait::new("the mansion search");
    while game
        .entities
        .mob(second)
        .villager()
        .unwrap()
        .offers
        .is_none()
        || !game
            .trade_draws
            .iter()
            .any(|draw| draw.load_view().is_some())
    {
        wait.on_thread();
        game.finish_map_trades();
    }
    assert!(
        game.entities
            .mob(first)
            .villager()
            .unwrap()
            .offers
            .is_none()
    );
    assert!(
        game.trade_draws[0]
            .load_view()
            .unwrap()
            .contains(destination)
    );
    finish_draws(&mut game);
    assert_eq!(
        game.entities
            .mob(first)
            .villager()
            .unwrap()
            .offers
            .as_ref()
            .unwrap()
            .len(),
        2
    );
}

const MAP_TRADES: &str = "minecraft:trade_set/cartographer/level_2";

/// A cartographer whose offers wait for a map search.
fn searching(game: &mut Game) -> Slot {
    let queued = game.trade_draws.len();
    let slot = summon(game, FIRST, 0);
    let mob = game.entities.mob_mut(slot);
    let trader = mob.id;
    let v = mob.villager_mut().unwrap();
    v.set_profession("minecraft:cartographer");
    v.finalized = false;
    v.settle_kind("minecraft:desert");
    v.level = 2;
    v.add_level_offers(
        &mut game.world,
        &mut game.trade_draws,
        trader,
        JOB_SITE,
        2,
        None,
    );
    assert_eq!(game.trade_draws.len(), queued + 1);
    slot
}

/// Every sequence there is and where it stands.
fn standing(game: &Game) -> Vec<(String, [i64; 2])> {
    let mut all: Vec<_> = game
        .world
        .sequences()
        .map(|id| (id.to_owned(), game.world.sequence(id).state()))
        .collect();
    all.sort();
    all
}

#[test]
fn closing_the_nether_releases_a_queued_trade_without_spending_its_roll() {
    use crate::world::Dimension;

    let (_dir, mut game) = village();
    let before = game.world.sequence(MAP_TRADES).state();
    let first = searching(&mut game);
    // Only the overworld searches, but the Nether shares its sequence.
    game.enter(Dimension::Nether);
    game.world.add_test_chunk(CHUNK, 0);
    game.world
        .set_block(BlockPos::new(6, 63, 6), block::BEDROCK);
    let waiting = searching(&mut game);
    move_to(&mut game, waiting, [6.5, 64., 6.5]);
    game.unload_chunks();
    game.world.tick();
    game.enter(Dimension::Overworld);
    let last = searching(&mut game);
    game.close_dimensions_empty_for(0);
    assert!(!game.is_open(Dimension::Nether));
    assert_eq!(game.world.sequence(MAP_TRADES).state(), before);
    finish_draws(&mut game);
    for slot in [first, last] {
        let v = game.entities.mob(slot).villager().unwrap();
        assert_eq!(v.offers.as_ref().unwrap().len(), 2);
    }

    // The same two trades without the interruption must leave the same roll.
    let (_dir, mut uninterrupted) = village();
    searching(&mut uninterrupted);
    searching(&mut uninterrupted);
    finish_draws(&mut uninterrupted);
    let after = uninterrupted.world.sequence(MAP_TRADES).state();
    assert_eq!(game.world.sequence(MAP_TRADES).state(), after);

    let _packets = join_probe(&mut game, SECOND);
    game.change_dimension(0, Dimension::Nether, [8., 64., 6.5], None, false);
    load(&mut game, CHUNK);
    let slot = game.entities.mob_slots().next().unwrap();
    assert!(game.entities.mob(slot).villager().unwrap().offers.is_none());
    assert!(game.use_villager(0, slot, true));
    assert!(game.players[0].open_container.is_some());
    let resumed = game.world.sequence(MAP_TRADES).state();
    assert_ne!(resumed, after);
    game.close_open_container(0, false);
    assert!(game.use_villager(0, slot, true));
    assert_eq!(game.world.sequence(MAP_TRADES).state(), resumed);
}

#[test]
fn a_finished_search_undoes_no_draw_or_reset() {
    let (_dir, mut game) = village();
    for (command, stands) in [
        (
            "random reset minecraft:trade_set/cartographer/level_2 12345",
            true,
        ),
        // Back to where it already was.
        (
            "random reset minecraft:trade_set/cartographer/level_2",
            true,
        ),
        (
            "random value 1..100 minecraft:trade_set/cartographer/level_2",
            true,
        ),
        ("random reset *", true),
        ("random value 1..100 other:one", false),
    ] {
        crate::game::commands::console(&mut game, "random reset * 0");
        let slot = searching(&mut game);
        crate::game::commands::console(&mut game, command);
        let before = standing(&game);
        finish_draws(&mut game);
        let villager = game.entities.mob(slot).villager().unwrap();
        assert_eq!(villager.offers.as_ref().unwrap().len(), 2, "{command}");
        let mut after = standing(&game);
        assert_eq!(after == before, stands, "{command}");
        after.retain(|(id, _)| id != MAP_TRADES);
        assert!(after.iter().all(|other| before.contains(other)));
        game.entities.remove_where(|_, current| current == slot);
    }
}

#[test]
fn a_reset_during_a_search_is_saved_and_the_trade_starts_over_from_it() {
    let (dir, mut game) = village();
    let slot = searching(&mut game);
    let command = format!("random reset {MAP_TRADES} 12345");
    crate::game::commands::console(&mut game, &command);
    let reset = game.world.sequence(MAP_TRADES).state();
    assert!(game.entities.mob(slot).villager().unwrap().offers.is_none());
    game.save_and_flush();
    game.shutdown_entities();
    game.world.shutdown();

    let mut game = open_game(&dir.0);
    load(&mut game, CHUNK);
    assert_eq!(game.world.sequence(MAP_TRADES).state(), reset);
    let _packets = join_probe(&mut game, SECOND);
    let slot = game.entities.mob_slots().next().unwrap();
    assert!(game.use_villager(0, slot, true));
    finish_draws(&mut game);
    let villager = game.entities.mob(slot).villager().unwrap();
    assert_eq!(villager.offers.as_ref().unwrap().len(), 2);
    assert_ne!(game.world.sequence(MAP_TRADES).state(), reset);
}

#[test]
fn only_a_trade_can_start_a_level_up_and_a_save_can_resume_it() {
    let (_dir, mut game) = village();
    let slot = summon(&mut game, FIRST, 0);
    let _packets = join_probe(&mut game, SECOND);
    let v = game.entities.mob_mut(slot).villager_mut().unwrap();
    v.finalized = false;
    v.settle_kind("minecraft:desert");
    v.set_profession("minecraft:cartographer");
    v.xp = 10;
    assert!(game.use_villager(0, slot, true));
    game.close_open_container(0, false);
    assert!(game.use_villager(0, slot, true));
    assert!(game.trade_draws.is_empty());

    let sequence = "minecraft:trade_set/cartographer/level_2";
    let before = game.world.sequence(sequence).state();
    game.settle_trade(0, slot, 0);
    assert_eq!(game.trade_draws.len(), 1);
    game.close_open_container(0, false);
    let saved = game.entities.snapshot(slot).unwrap().into_nbt().unwrap();
    game.entities.remove_where(|_, current| current == slot);
    game.finish_map_trades();
    assert!(game.trade_draws.is_empty());
    assert_eq!(game.world.sequence(sequence).state(), before);

    let slot = game.summon("minecraft:villager", FIRST, saved).unwrap();
    assert!(game.use_villager(0, slot, true));
    finish_draws(&mut game);
    let v = game.entities.mob(slot).villager().unwrap();
    assert_eq!(v.level, 2);
    assert!(!v.pending_level);
    assert_eq!(v.offers.as_ref().unwrap().len(), 4);
    assert_ne!(game.world.sequence(sequence).state(), before);
}

#[test]
fn village_day_across_save_and_return() {
    let (dir, mut game) = village();
    let east = ChunkPos { x: 1, z: 0 };
    load(&mut game, east);
    let site = BlockPos::new(17, -60, 8);
    let home = BlockPos::new(17, -60, 10);
    let bell = BlockPos::new(17, -60, 6);
    game.world.set_block(site, block::COMPOSTER);
    game.world.set_block(bell, block::BELL);
    bed(&mut game, home, false);

    let owner = summon(&mut game, [16.5, -60.0, 8.5], 0);
    let rival = summon(&mut game, [18.5, -60.0, 8.5], 0);
    let mut rows = Vec::new();
    let record = |game: &Game, slot, stage: &str| {
        let m = &game.entities.mob(slot).villager().unwrap().memories;
        format!(
            "claims {stage} {} {} {}",
            m.job_site == Some(place(site)),
            m.home == Some(place(home)),
            m.meeting_point == Some(place(bell))
        )
    };
    game.world.set_day_time(3000);
    for slot in [owner, rival] {
        game.entities
            .mob_mut(slot)
            .villager_mut()
            .unwrap()
            .brain
            .next_search = 0;
        game.villager_goal(slot);
    }
    for tick in 1000..1400 {
        game.world.tick_at(tick);
        game.villager_goal(owner);
        game.villager_goal(rival);
    }
    rows.push(record(&game, owner, "owner"));
    rows.push(record(&game, rival, "rival"));
    assert_eq!(rows[0], "claims owner true true true");
    assert_eq!(rows[1], "claims rival false false true");
    let farmer = game.entities.mob(owner).villager().unwrap();
    assert!(farmer.memories.last_worked_at_poi.is_some());
    assert_eq!(
        farmer.offers.as_ref().unwrap()[0].sell.item().name(),
        "minecraft:bread"
    );

    move_to(&mut game, owner, [15.5, -60.0, 8.5]);
    game.save_and_flush();
    game.shutdown_entities();
    game.world.shutdown();

    let mut game = open_game(&dir.0);
    load(&mut game, east);
    let rival = game.entities.mob_slots().next().unwrap();
    assert!(game.world.loaded(CHUNK).is_none());
    for pos in [site, home, bell] {
        assert_eq!(game.world.claims.count(pos), 1);
    }
    // Keep the owner absent for two whole days. No ticket times out.
    for elapsed in 1..=48_000 {
        game.world.tick_at(1400 + elapsed);
        game.world.set_day_time(3400 + elapsed);
        game.villager_goal(rival);
        if elapsed == 200 || elapsed % 12000 == 0 {
            rows.push(record(&game, rival, &format!("unloaded_{elapsed}")));
        }
    }
    assert_eq!(
        rows.last().unwrap(),
        "claims unloaded_48000 false false true"
    );
    game.world.set_block(site, block::AIR);
    game.world.set_block(site, block::COMPOSTER);
    for tick in 49_401..=49_800 {
        game.world.tick_at(tick);
        game.villager_goal(rival);
    }
    rows.push(record(&game, rival, "replaced"));
    assert_eq!(rows.last().unwrap(), "claims replaced true false true");
    let buyer = game.entities.mob(rival).villager().unwrap();
    assert_eq!(
        buyer.offers.as_ref().unwrap()[0].buy.item().name(),
        "minecraft:potato"
    );
    if let Some(dir) = std::env::var_os("GLOWBERRY_VILLAGE_TRACE") {
        let trace = std::fs::read_to_string(std::path::Path::new(&dir).join("mobs.txt")).unwrap();
        for row in rows {
            assert!(trace.lines().any(|line| line.starts_with(&row)), "{row}");
        }
    }
    load(&mut game, CHUNK);
    let owner = game
        .entities
        .mob_slots()
        .find(|&slot| slot != rival)
        .unwrap();
    assert_eq!(game.world.claims.count(home), 0);
    move_to(&mut game, owner, [16.5, -60.0, 10.5]);
    for tick in 49_801..=73_800 {
        game.world.tick_at(tick);
        game.world.set_day_time(tick - 49_801);
        game.villager_goal(owner);
        if tick == 64_000 {
            assert_eq!(
                game.entities.mob(owner).villager().unwrap().sleeping,
                Some(home)
            );
        }
    }
    game.world.set_day_time(25_000);
    game.villager_goal(owner);
    let v = game.entities.mob(owner).villager().unwrap();
    assert_eq!(v.memories.job_site, None);
    assert_eq!(v.memories.meeting_point, Some(place(bell)));
    assert!(v.memories.last_woken.is_some());
    assert_eq!(game.world.block(home).get(OCCUPIED), Some(false));
}

#[test]
fn farmer_bakes_composts_and_replants_after_the_harvest() {
    use glowberry_data::property::{AGE, LEVEL};
    let (_dir, mut game) = village();
    let slot = farmer_with_sold_out_offer(&mut game);
    let crop = BlockPos::new(6, -60, 7);
    game.world
        .set_block(BlockPos::new(6, -61, 7), block::FARMLAND);
    game.world
        .set_block(crop, block::WHEAT.with(AGE, 7).unwrap());
    let inventory = &mut game
        .entities
        .mob_mut(slot)
        .villager_mut()
        .unwrap()
        .inventory;
    for (item, count) in [("wheat_seeds", 11), ("wheat", 15)] {
        inventory.add(ItemStack::new(
            ItemId::from_name(item).unwrap(),
            count,
            None,
        ));
    }
    game.world.set_day_time(3000);
    game.world.tick_at(1000);
    game.villager_goal(slot);
    assert_eq!(game.world.block(crop), block::AIR);
    for tick in 1001..1050 {
        game.world.tick_at(tick);
        game.villager_goal(slot);
    }
    assert_eq!(game.world.block(crop), block::WHEAT);
    let inventory = &mut game
        .entities
        .mob_mut(slot)
        .villager_mut()
        .unwrap()
        .inventory;
    assert_eq!(inventory.food_points(), 12);
    assert_eq!(inventory.slots_mut()[1].count(), 6);
    // Ten seeds after planting, so the farmer leaves all ten alone.
    assert_eq!(inventory.slots_mut()[0].count(), 10);
    assert_eq!(game.world.block(JOB_SITE).get(LEVEL), Some(0));
    inventory.add(ItemStack::new(
        ItemId::from_name("wheat_seeds").unwrap(),
        1,
        None,
    ));
    game.work_composter(slot, JOB_SITE);
    assert_eq!(game.world.block(JOB_SITE).get(LEVEL), Some(1));
    let inventory = &mut game
        .entities
        .mob_mut(slot)
        .villager_mut()
        .unwrap()
        .inventory;
    assert_eq!(inventory.slots_mut()[0].count(), 10);
    assert_eq!(inventory.food_points(), 20);
}

#[test]
fn meeting_passes_on_gossip_and_visible_danger_interrupts_it() {
    use crate::entity::mob::villager::GossipKind;
    let (_dir, mut game) = village();
    let a = summon(&mut game, FIRST, 0);
    let b = summon(&mut game, SECOND, 0);
    let v = game.entities.mob_mut(a).villager_mut().unwrap();
    v.add_gossip(7, GossipKind::MinorNegative, 60);
    v.add_gossip(8, GossipKind::MajorPositive, 20);
    game.world.tick_at(3000);
    game.world.set_day_time(9500);
    game.villager_goal(a);
    let v = game.entities.mob(b).villager().unwrap();
    assert_eq!(v.reputation(7), -40);
    assert_eq!(v.reputation(8), 0);
    let zombie = game.next_entity_id;
    game.summon("minecraft:zombie", [14.5, -60.0, 6.5], Compound::new())
        .unwrap();
    let zombie = game.entities.by_id(zombie).unwrap();
    assert!(game.villager_goal(a).unwrap().feet[0] < FIRST[0]);
    game.world
        .set_block(BlockPos::new(10, -59, 6), block::STONE);
    assert_eq!(game.villager_goal(a).unwrap().feet, SECOND);
    game.world.set_block(BlockPos::new(10, -59, 6), block::AIR);
    move_to(&mut game, zombie, [15.5, -60.0, 6.5]);
    assert_eq!(game.villager_goal(a).unwrap().feet, SECOND);
}

#[test]
fn a_discounted_trade_levels_the_farmer_and_rewards_the_customer() {
    use crate::entity::mob::villager::GossipKind;
    let (_dir, mut game) = village();
    let slot = summon(&mut game, FIRST, 0);
    let _packets = join_probe(&mut game, SECOND);
    let hero = EffectId::named("minecraft:hero_of_the_village").unwrap();
    game.add_effect(Living::Player(0), Effect::new(hero, 200, 0, true));
    let v = game.entities.mob_mut(slot).villager_mut().unwrap();
    v.set_profession("minecraft:farmer");
    v.add_gossip(
        game.players[0].uuid.as_u128(),
        GossipKind::MinorNegative,
        60,
    );
    v.xp = 8;
    assert!(game.use_villager(0, slot, true));
    let v = game.entities.mob(slot).villager().unwrap();
    let offer = &v.offers.as_ref().unwrap()[1];
    assert_eq!((offer.buy.count(), offer.cost_a()), (15, 14));
    game.settle_trade(0, slot, 1);
    let v = game.entities.mob(slot).villager().unwrap();
    let offers = v.offers.as_ref().unwrap();
    assert_eq!((v.xp, v.level, offers.len(), offers[1].uses), (10, 2, 4, 1));
    let reward: i32 = game
        .entities
        .orb_slots()
        .map(|slot| {
            let orb = game.entities.orb(slot);
            orb.points * orb.count
        })
        .sum();
    assert!((8..=11).contains(&reward));
    if let Some(dir) = std::env::var_os("GLOWBERRY_TRADE_PROGRESS") {
        let dir = std::path::Path::new(&dir);
        let trace = std::fs::read_to_string(dir.join("mobs.txt")).unwrap();
        assert!(trace.contains("price 15 14\nprogress 0 10 2 4 1 14"));
        let expected = glowberry_nbt::read_disk_compound(
            std::fs::File::open(dir.join("progress.nbt")).unwrap(),
            glowberry_nbt::Limits::network(),
        )
        .unwrap();
        let saved = game.entities.snapshot(slot).unwrap().into_nbt().unwrap();
        assert_eq!(saved.compound("Offers"), Some(&expected));
    }
}

#[test]
fn compost_levels_follow_the_vanilla_distribution() {
    use glowberry_data::property::LEVEL;
    let Some(path) = std::env::var_os("GLOWBERRY_VILLAGE_WORK") else {
        return;
    };
    let mut vanilla = [0_i32; 8];
    for line in std::fs::read_to_string(path).unwrap().lines() {
        if let Some(data) = line.strip_prefix("compost ") {
            let (level, count) = data.split_once(' ').unwrap();
            vanilla[level.parse::<usize>().unwrap()] = count.parse().unwrap();
        }
    }
    assert_eq!(vanilla.iter().sum::<i32>(), 256);
    let (_dir, mut game) = village();
    let farmer = farmer_with_sold_out_offer(&mut game);
    game.world.rng = Rng::seeded(42);
    let seeds = ItemId::from_name("wheat_seeds").unwrap();
    let mut observed = [0_i32; 8];
    for _ in 0..1024 {
        game.world.set_block(JOB_SITE, block::COMPOSTER);
        let v = game.entities.mob_mut(farmer).villager_mut().unwrap();
        v.inventory = Default::default();
        v.inventory.add(ItemStack::new(seeds, 30, None));
        game.work_composter(farmer, JOB_SITE);
        observed[usize::from(game.world.block(JOB_SITE).get(LEVEL).unwrap())] += 1;
    }
    // Compare cumulative frequencies. The two samples use independent
    // random streams, so allow a 15 percentage point gap at each level.
    let mut difference = 0;
    for level in 0..8 {
        difference += observed[level] - 4 * vanilla[level];
        assert!(difference.abs() <= 154, "{observed:?} vs {vanilla:?}");
    }
}
