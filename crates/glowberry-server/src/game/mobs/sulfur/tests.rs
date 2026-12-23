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
use glowberry_protocol::packets::block::BlockPos;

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
    let block = Compound::new().with("id", "minecraft:tnt").with("count", 1);
    let worn = Compound::new().with("body", block);
    let full = Compound::new().with("Size", 1).with("equipment", worn);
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
