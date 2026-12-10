use bytes::Bytes;
use glowberry_data::{
    ItemId, block,
    packets::play::clientbound,
    property::{Direction, FACING, OCCUPIED, PART, Part},
    villagers::Activity,
};
use glowberry_nbt::Compound;
use glowberry_protocol::{Reader, item::ItemStack, packets::block::BlockPos};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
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
        entity_chunks::tests::{TestWorld, join_probe, load, open_game},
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
    let dir = TestWorld(std::env::temp_dir().join(format!("glowberry-village-{}", Uuid::new_v4())));
    let mut game = open_game(&dir.0);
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
        let (out, mut received) = unbounded_channel();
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

fn observe(game: &mut Game) -> UnboundedReceiver<Bytes> {
    join_probe(game, [2.5, -60.0, 2.5]);
    let (out, received) = unbounded_channel();
    game.players[0].out = out;
    game.players[0].chunks.sent.insert(CHUNK);
    game.sync_entities();
    received
}

fn events(received: &mut UnboundedReceiver<Bytes>) -> Vec<(i32, u8)> {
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
