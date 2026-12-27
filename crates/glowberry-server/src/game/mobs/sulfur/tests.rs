use super::*;
use crate::{
    entity::{
        mob::{BABY_AGE, vanilla::aquatic},
        saved::StoredEntity,
    },
    game::entity_chunks::tests::{TestWorld, join_probe, load, open_game},
    inventory::HOTBAR,
    loot::farm_stack,
    world::chunk::ChunkPos,
};
use glowberry_nbt::Compound;
use glowberry_protocol::packets::{block::BlockPos, play};

const PLACE: [f64; 3] = [8.5, -60., 8.5];

fn setup() -> (TestWorld, Game) {
    let name = format!("glowberry-sulphur-{}", uuid::Uuid::new_v4());
    let dir = TestWorld(std::env::temp_dir().join(name));
    let mut game = open_game(&dir.0);
    load(&mut game, ChunkPos { x: 0, z: 0 });
    (dir, game)
}

fn cube(game: &mut Game, nbt: Compound) -> Slot {
    game.summon("minecraft:sulfur_cube", PLACE, nbt).unwrap()
}

fn holding(size: i32, block: &str) -> Compound {
    let block = Compound::new().with("id", block).with("count", 1);
    let worn = Compound::new().with("body", block);
    Compound::new().with("Size", size).with("equipment", worn)
}

fn reload(game: &Game, mob: &Mob) -> Mob {
    let tag = StoredEntity::Mob(mob.clone()).into_nbt().unwrap();
    let mobs = game.world.mob_registry();
    match StoredEntity::read_counting(tag, mobs, &mut Default::default()) {
        Ok(StoredEntity::Mob(mob)) => mob,
        _ => panic!("the cube went dormant"),
    }
}

#[test]
fn a_block_goes_in_by_hand_and_survives_a_bucket() {
    let (_dir, mut game) = setup();
    let _packets = join_probe(&mut game, [8.5, -60., 6.5]);
    let slot = cube(&mut game, Compound::new().with("Size", 1));
    assert!(
        game.entities.mob(slot).data.is_none(),
        "an empty one is free"
    );
    let hold = |game: &mut Game, item: &str, count| {
        let stack = farm_stack(item, count);
        game.players[0].inventory.set_slot(HOTBAR.start, stack);
    };
    hold(&mut game, "stick", 1);
    assert!(!use_item(&mut game, 0, slot, Hand::Main));
    hold(&mut game, "blue_ice", 3);
    assert!(use_item(&mut game, 0, slot, Hand::Main));
    assert!(
        !use_item(&mut game, 0, slot, Hand::Main),
        "it has one already"
    );
    assert_eq!(game.players[0].inventory.main_hand().count(), 2);

    let pail = aquatic::catch(game.entities.mob(slot)).unwrap();
    assert_eq!(pail.item().name(), "minecraft:sulfur_cube_bucket");
    let at = BlockPos::new(8, -60, 8);
    let mobs = game.world.mob_registry();
    let freed = aquatic::release(&pail, at, mobs, &mut game.rng).unwrap();
    let mut freed = reload(&game, &freed);
    settle(&mut freed);
    assert_eq!(body(&freed).item().name(), "minecraft:blue_ice");
    assert!(cargo(&freed).archetype.is_some() && cargo(&freed).from_bucket);

    hold(&mut game, "shears", 1);
    assert!(use_item(&mut game, 0, slot, Hand::Main));
    let mob = game.entities.mob(slot);
    assert!(!laden(mob) && cargo(mob).sated == SATED);
    for _ in 0..SATED {
        goal(&mut game, slot, None);
    }
    assert!(game.entities.mob(slot).data.is_none());
}

#[test]
fn one_killed_leaves_two_babies_that_grow_up() {
    let (_dir, mut game) = setup();
    let slot = cube(&mut game, Compound::new().with("Size", 1));
    game.damage_mob(slot, 100., "minecraft:magic", None, 0, false);
    for _ in 0..21 {
        for slot in game.entities.mob_slots().collect::<Vec<_>>() {
            game.tick_mob(slot, 0);
        }
        game.sweep_entities();
    }
    let young: Vec<_> = game.entities.mob_slots().collect();
    assert_eq!(young.len(), 2);
    for &slot in &young {
        let mob = game.entities.mob(slot);
        assert!((BABY_AGE..BABY_AGE + 3).contains(&mob.age), "{}", mob.age);
        assert_eq!((cube::size(mob), mob.health), (1, 4.));
    }
    let mob = game.entities.mob_mut(young[0]);
    mob.age = -1;
    game.tick_mob(young[0], 0);
    let mob = game.entities.mob(young[0]);
    assert_eq!((mob.age, cube::size(mob), mob.health), (0, 2, 8.));
}

#[test]
fn a_blast_shortens_the_fuse_and_a_save_keeps_it() {
    let (_dir, mut game) = setup();
    let full = holding(1, "minecraft:tnt");
    let mut fuses = Vec::new();
    for _ in 0..64 {
        let slot = cube(&mut game, full.clone());
        goal(&mut game, slot, None);
        game.damage_mob(slot, 5., "minecraft:explosion", None, 0, false);
        let mob = game.entities.mob(slot);
        assert_eq!(mob.health, 8.);
        assert_eq!(cargo(&reload(&game, mob)).fuse, cargo(mob).fuse);
        fuses.push(cargo(mob).fuse);
        game.entities.remove_where(|_, _| true);
    }
    // TNT's own fuse is 120.
    assert!(
        fuses.iter().all(|fuse| (15..45).contains(fuse)),
        "{fuses:?}"
    );
    assert!(fuses.iter().any(|fuse| *fuse != fuses[0]));
}

#[test]
fn an_empty_cube_ignores_a_stale_pickup_flag() {
    let (_dir, mut game) = setup();
    let _packets = join_probe(&mut game, [8.5, -60., 6.5]);
    let slot = cube(
        &mut game,
        Compound::new().with("Size", 1).with("CanPickUpLoot", false),
    );
    game.spawn_item(PLACE, [0.; 3], farm_stack("blue_ice", 1), 0, None);
    game.tick_entities();
    let mob = game.entities.mob(slot);
    assert!(laden(mob) && !mob.picks_up_loot());
}

#[test]
fn a_block_counts_before_the_first_tick() {
    let (_dir, mut game) = setup();
    let _packets = join_probe(&mut game, [8.5, -60., 6.5]);
    let slot = cube(&mut game, holding(1, "minecraft:blue_ice"));
    let mob = game.entities.mob(slot);
    assert!(mob.excluded_from_spawn_caps() && !mob.picks_up_loot());
    let entity_id = mob.id;
    let bucket = farm_stack("bucket", 1);
    game.players[0].awaiting_teleport = None;
    game.players[0].tracking.insert(entity_id);
    game.players[0].inventory.set_slot(HOTBAR.start, bucket);
    let tap = play::Serverbound::Interact {
        entity_id,
        hand: Hand::Main,
        location: [0., 0.5, 0.],
        secondary: false,
    };
    game.handle_packet(0, tap);
    assert!(game.entities.by_id(entity_id).is_none());
    let pail = game.players[0].inventory.main_hand().clone();
    let at = BlockPos::new(8, -60, 8);
    let mobs = game.world.mob_registry();
    let freed = aquatic::release(&pail, at, mobs, &mut game.rng).unwrap();
    assert_eq!(body(&freed).item().name(), "minecraft:blue_ice");
}

#[test]
fn a_fuse_at_its_end_survives_a_reload() {
    let (_dir, mut game) = setup();
    for (block, blast) in [("minecraft:tnt", true), ("minecraft:dirt", false)] {
        let floor = BlockPos::new(8, -61, 8);
        let before = game.world.block(floor);
        let first = cube(&mut game, holding(1, block).with("fuse", 3));
        game.tick_mob(first, 0);
        game.tick_mob(first, 0);
        let saved = reload(&game, game.entities.mob(first));
        assert_eq!(cargo(&saved).fuse, 1);
        game.entities.remove_where(|_, _| true);
        let mobs = game.world.mob_registry();
        let slot = game.entities.add_mob(saved, mobs);
        // The first turn only tells it what it holds.
        game.tick_mob(slot, 0);
        assert_eq!(game.entities.mob(slot).death_ticks, 0);
        game.tick_mob(slot, 0);
        assert_eq!(game.entities.mob(slot).death_ticks == 20, blast, "{block}");
        assert_eq!(game.world.block(floor) != before, blast, "{block}");
        game.world.set_block(floor, before);
        game.entities.remove_where(|_, _| true);
    }
}

#[test]
fn an_edit_reaches_the_block_and_its_effect_waits_a_turn() {
    let (_dir, mut game) = setup();
    let slot = cube(&mut game, holding(1, "minecraft:tnt"));
    goal(&mut game, slot, None);
    let tnt = cargo(game.entities.mob(slot)).archetype.unwrap();
    // With and without a change to the cube's own fields.
    for (block, fuse) in [("minecraft:blue_ice", -1), ("minecraft:tnt", 40)] {
        let before = cargo(game.entities.mob(slot)).archetype.unwrap();
        let mut data = game.entities.snapshot_data(slot).unwrap();
        data.insert(
            "equipment",
            holding(1, block).get("equipment").unwrap().clone(),
        );
        data.insert("fuse", fuse);
        assert!(game.edit_entity(slot, data));
        let mob = game.entities.mob_mut(slot);
        assert_eq!(body(mob).item().name(), block);
        assert!(std::ptr::eq(cargo(mob).archetype.unwrap(), before));
        settle(mob);
        assert!(!std::ptr::eq(cargo(mob).archetype.unwrap(), before));
        assert_eq!(cargo(mob).fuse, fuse);
    }
    let now = cargo(game.entities.mob(slot)).archetype.unwrap();
    assert!(std::ptr::eq(now, tnt));
}
