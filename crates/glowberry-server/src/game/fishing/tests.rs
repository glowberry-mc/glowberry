//! Replay controlled casts separately from loot, which has its own random source.

use super::*;
use crate::{
    entity::BOBBERS,
    game::entity_chunks::tests::{TestWorld, join_probe, load, open_game},
    inventory::HOTBAR,
    rng::Rng,
    world::Dimension,
};
use glowberry_data::{ItemId, SyncedRegistry, block};
use glowberry_nbt::Compound;
use glowberry_protocol::item::{Enchantment, ItemStack};

const START: [f64; 3] = [8.5, 100.0, 4.5];

fn fixture() -> (TestWorld, Game) {
    let dir = TestWorld(std::env::temp_dir().join(format!("glowberry-fish-{}", Uuid::new_v4())));
    let mut game = open_game(&dir.0);
    crate::game::commands::console(&mut game, "gamerule spawn_mobs false");
    load(&mut game, ChunkPos { x: 0, z: 0 });
    join_probe(&mut game, START);
    let player = &mut game.players[0];
    player.awaiting_teleport = None;
    player.spawn_protection = 0;
    player.game_mode = GameMode::Survival;
    player.inventory.set_slot(HOTBAR.start, rod());
    game.rng = Rng::seeded(42);
    (dir, game)
}

fn rod() -> ItemStack {
    ItemStack::new(ItemId::from_name(ROD).unwrap(), 1, None)
}

fn enchanted() -> ItemStack {
    let values = ["minecraft:lure", "minecraft:luck_of_the_sea"].map(|name| Enchantment {
        id: SyncedRegistry::get("minecraft:enchantment")
            .unwrap()
            .id_of(name)
            .unwrap() as i32,
        level: 3,
    });
    enchantments::with_list(&rod(), false, &values)
}

fn click(game: &mut Game) {
    game.use_equipped_item(
        0,
        UseItem {
            hand: Hand::Main,
            yaw: 0.0,
            pitch: 22.0,
            sequence: 1,
        },
    );
}

fn cast(game: &mut Game) -> Slot {
    click(game);
    let id = game.players[0].bobber.unwrap().get();
    let slot = game.entities.by_id(id).unwrap();
    assert_eq!(slot.pool(), BOBBERS);
    assert_eq!(game.entities.bobber(slot).owner, game.players[0].entity_id);
    assert!(game.entities.snapshot(slot).is_none());
    slot
}

fn damage(stack: &ItemStack) -> i32 {
    stack
        .integer_component("minecraft:damage", Some(0))
        .unwrap()
}

#[test]
fn a_line_belongs_to_one_live_player_in_the_same_dimension() {
    let (_dir, mut game) = fixture();
    game.players[0]
        .inventory
        .set_slot(HOTBAR.start, enchanted());
    let first = cast(&mut game);
    assert_eq!(game.entities.bobber(first).lure, 300);
    assert_eq!(game.entities.bobber(first).luck, 3.0);
    click(&mut game);
    assert!(game.entities.removed(first));
    assert!(game.players[0].bobber.is_none());
    assert_eq!(damage(game.players[0].inventory.main_hand()), 0);
    let second = cast(&mut game);
    game.sweep_entities();
    assert_eq!(game.entities.len(), 1);
    game.players[0].inventory.select(1);
    game.tick_entities();
    assert!(game.entities.removed(second));
    assert!(game.players[0].bobber.is_none());
    game.players[0].inventory.select(0);
    let third = cast(&mut game);
    game.change_dimension(0, Dimension::Nether, START, [0.; 2], false);
    assert!(game.players[0].bobber.is_none());
    game.enter(Dimension::Overworld);
    assert!(game.entities.removed(third));
}

#[test]
fn logout_and_death_cut_the_line() {
    for logout in [true, false] {
        let (_dir, mut game) = fixture();
        let hook = cast(&mut game);
        if logout {
            game.leave(1, None);
        } else {
            game.kill(0);
            assert!(game.players[0].bobber.is_none());
        }
        assert!(game.entities.removed(hook));
    }
}

fn trace() -> Option<String> {
    std::env::var_os("GLOWBERRY_FISH_TRACE").map(|path| std::fs::read_to_string(path).unwrap())
}

fn compare(actual: [f64; 3], fields: &[&str], row: &str) {
    for (value, field) in actual.into_iter().zip(fields) {
        let expected = field.parse::<f64>().unwrap();
        assert!((value - expected).abs() < 1e-6, "{row}: got {actual:?}");
    }
}

#[test]
fn fishing_loot_matches_vanilla() {
    let Some(trace) = trace() else { return };
    let biomes = SyncedRegistry::get("minecraft:worldgen/biome").unwrap();
    let registry = SyncedRegistry::get("minecraft:enchantment").unwrap();
    let mut rolls = 0;
    for row in trace.lines().filter(|row| row.starts_with("loot ")) {
        let f: Vec<_> = row.split_whitespace().collect();
        let stacks = loot::fishing(
            &rod(),
            f[2].parse().unwrap(),
            f[1].parse().unwrap(),
            biomes.id_of(f[7]).unwrap() as u16,
            f[3].parse().unwrap(),
        );
        assert_eq!(stacks.len(), 1, "{row}");
        let stack = &stacks[0];
        assert_eq!(stack.item().name(), f[4], "{row}");
        assert_eq!(stack.count().to_string(), f[5], "{row}");
        assert_eq!(damage(stack).to_string(), f[6], "{row}");
        if f[8] != "-" {
            let nbt = stack.to_nbt(|_| panic!("lost potion")).unwrap();
            let contents = nbt
                .compound("components")
                .unwrap()
                .compound("minecraft:potion_contents")
                .unwrap();
            assert_eq!(contents.str("potion"), Some(f[8]), "{row}");
        }
        let mut values: Vec<_> = enchantments::list(stack, f[4] == "minecraft:enchanted_book")
            .iter()
            .map(|e| format!("{}={}", registry.entries[e.id as usize], e.level))
            .collect();
        values.sort_unstable();
        assert_eq!(
            values.join(","),
            f.get(9).copied().unwrap_or_default(),
            "{row}"
        );
        rolls += 1;
    }
    assert_eq!(rolls, 2 * 2 * 3 * 2048);
}

fn pond(game: &mut Game, shape: &str) {
    game.world.set_weather(0, 1200, shape == "rain", false);
    for _ in 0..100 {
        game.world.step_time_and_weather();
    }
    for x in 0..16 {
        for z in 0..16 {
            for y in 98..=101 {
                let state = match (shape, x, y, z) {
                    ("shallow" | "grounded", 8, 98, 9) | ("wall", 10, 101, 10) => block::STONE,
                    ("lily", 9, 100, 10) => block::LILY_PAD,
                    ("flow", 10.., 99, _) => block::WATER.with_str("level", "2").unwrap(),
                    ("weeds", 6, 99, 11) => block::SEAGRASS,
                    (_, _, 98..=99, _) => block::WATER,
                    _ => block::AIR,
                };
                game.world.set_block(BlockPos::new(x, y, z), state);
            }
        }
    }
    assert_eq!(
        game.world.rains_at(BlockPos::new(8, 100, 9)),
        shape == "rain"
    );
}

fn towards_wall(game: &mut Game, gap: f64) -> Slot {
    game.world.set_block(BlockPos::new(8, 99, 7), block::STONE);
    for y in 100..=102 {
        game.world.set_block(BlockPos::new(8, y, 8), block::STONE);
    }
    let slot = cast(game);
    let hook = game.entities.bobber_mut(slot);
    hook.pos = [8.5, 102., 8. - gap];
    hook.velocity = [0.2, -0.15, 1.];
    slot
}

#[test]
fn a_hook_starting_on_the_face_only_creeps_forward() {
    let (_dir, mut game) = fixture();
    let slot = towards_wall(&mut game, 0.);
    game.entities.bobber_mut(slot).pos[1] = 102.5;
    game.tick_bobber(slot);
    let hook = game.entities.bobber(slot);
    assert!((hook.pos[2] - 8.000001030776406).abs() < 1e-12);
    assert!((hook.velocity[2] - 9.483142938922397e-7).abs() < 1e-12);

    // At a block boundary the floor stops the tiny slide as well.
    let hook = game.entities.bobber_mut(slot);
    hook.pos = [8.5, 102., 8.];
    hook.velocity = [0.2, -0.15, 1.];
    game.tick_bobber(slot);
    let hook = game.entities.bobber(slot);
    assert_eq!(hook.pos, [8.5, 102., 8.]);
    assert_eq!(hook.velocity, [0.; 3]);
    assert!(hook.grounded());
}

#[test]
fn a_glancing_hook_slows_before_it_touches_the_wall() {
    let (_dir, mut game) = fixture();
    let slot = towards_wall(&mut game, 0.25);
    game.tick_bobber(slot);
    let hook = game.entities.bobber(slot);
    assert!((hook.velocity[2] - 0.059269643368253556).abs() < 1e-10);
    for tick in 2..=16 {
        game.tick_bobber(slot);
        assert_eq!(game.entities.bobber(slot).grounded(), tick == 16);
    }
}

#[test]
fn fishing_casts_match_vanilla() {
    let Some(trace) = trace() else { return };
    let (_dir, mut game) = fixture();
    let mut line = None;
    let mut catches = 0;
    for row in trace.lines() {
        let f: Vec<_> = row.split_whitespace().collect();
        match f[0] {
            "impact" => {
                if f[2] == "1" {
                    line = Some(towards_wall(&mut game, f[1].parse().unwrap()));
                }
                let slot = line.unwrap();
                game.tick_bobber(slot);
                let hook = game.entities.bobber(slot);
                compare(hook.pos, &f[3..], row);
                compare(hook.velocity, &f[6..], row);
                assert_eq!(hook.grounded(), f[9] == "true", "{row}");
                if f[2] == "16" {
                    click(&mut game);
                    game.sweep_entities();
                }
            }
            "aim" => {
                let mut mean = [0.; 3];
                for _ in 0..512 {
                    let launch =
                        Bobber::cast(1, 2, START, 0., f[1].parse().unwrap(), &mut game.rng);
                    for (v, sample) in mean.iter_mut().zip(launch.velocity) {
                        *v += sample / 512.0;
                    }
                }
                for (v, expected) in mean[1..].iter().zip(&f[2..]) {
                    assert!(
                        (v - expected.parse::<f64>().unwrap()).abs() < 0.012,
                        "{row}: {mean:?}"
                    );
                }
            }
            "cast" => {
                pond(&mut game, f[1]);
                game.players[0].inventory.set_slot(
                    HOTBAR.start,
                    if f[1] == "lure" { enchanted() } else { rod() },
                );
                let slot = cast(&mut game);
                line = Some(slot);
                let hook = game.entities.bobber_mut(slot);
                compare(hook.pos, &f[2..], row);
                hook.velocity = [0., -0.4, 1.];
                hook.random.reseed(42);
                hook.uuid = (game.world.game_time() ^ 42) as u128;
            }
            "tick" => {
                let slot = line.unwrap();
                game.tick_bobber(slot);
                let hook = game.entities.bobber(slot);
                compare(hook.pos, &f[3..], row);
                compare(hook.velocity, &f[6..], row);
                assert_eq!(hook.open, f[9] == "true", "{row}");
                assert_eq!(hook.biting(), f[10] == "true", "{row}");
                assert_eq!(hook.grounded(), f[11] == "true", "{row}");
            }
            "reel" => {
                click(&mut game);
                assert_eq!(
                    damage(game.players[0].inventory.main_hand()).to_string(),
                    f[1],
                    "{row}"
                );
                assert_eq!(game.entities.slots().count(), 1, "catch for {row}");
                assert_eq!(game.entities.orb_slots().count(), 1, "experience for {row}");
                let item = game.entities.item(game.entities.slots().next().unwrap());
                compare(item.vel, &f[2..], row);
                let orb = game.entities.orb(game.entities.orb_slots().next().unwrap());
                assert_eq!(orb.points.to_string(), f[5], "{row}");
                compare(orb.pos, &f[6..], row);
                game.entities.remove_where(|_, _| true);
                catches += 1;
            }
            _ => {}
        }
    }
    assert_eq!(catches, 9);
}

#[test]
fn fishing_pulls_and_line_breaks_match_vanilla() {
    let Some(trace) = trace() else { return };
    let (_dir, mut game) = fixture();
    load(&mut game, ChunkPos { x: 2, z: 0 });
    let mut pair = None;
    for row in trace.lines() {
        let f: Vec<_> = row.split_whitespace().collect();
        match f[0] {
            "pull" => {
                let (slot, target) = *pair.get_or_insert_with(|| {
                    game.players[0].inventory.set_slot(HOTBAR.start, rod());
                    if f[1] == "item" {
                        game.spawn_item(
                            [8.66, 101., 7.5],
                            [0.; 3],
                            loot::farm_stack("stick", 1),
                            0,
                            None,
                        );
                    } else {
                        game.summon(
                            "minecraft:pig",
                            [8.5, 101., 7.5],
                            Compound::new().with("NoAI", 1_i8),
                        )
                        .unwrap();
                    }
                    let target = game.entities.at(0);
                    let slot = cast(&mut game);
                    game.entities.bobber_mut(slot).velocity = [0., -0.1, 1.];
                    (slot, target)
                });
                game.tick_bobber(slot);
                let hook = game.entities.bobber(slot);
                compare(hook.pos, &f[3..], row);
                assert_eq!(
                    hook.target(),
                    (f[6] == "true").then(|| game.entities.identity(target).0),
                    "{row}"
                );
            }
            "target" => {
                let (_, target) = pair.take().unwrap();
                click(&mut game);
                let velocity = if target.is_mob() {
                    game.entities.mob(target).vel
                } else {
                    game.entities.item(target).vel
                };
                compare(velocity, &f[3..], row);
                assert_eq!(
                    damage(game.players[0].inventory.main_hand()).to_string(),
                    f[2]
                );
                game.entities.remove_where(|_, _| true);
            }
            "distance" => {
                let slot = cast(&mut game);
                let before = game.entities.bobber(slot).pos;
                game.entities.bobber_mut(slot).pos =
                    [START[0] + f[1].parse::<f64>().unwrap(), START[1], START[2]];
                game.entities.refile(slot, before);
                game.tick_bobber(slot);
                assert_eq!(game.entities.removed(slot), f[2] == "true", "{row}");
                game.cut_line(0);
                game.sweep_entities();
            }
            "dry" => {
                game.players[0].inventory.set_slot(HOTBAR.start, rod());
                game.world.set_block(BlockPos::new(8, 99, 4), block::STONE);
                let slot = cast(&mut game);
                game.entities.bobber_mut(slot).velocity = [0., -0.4, 0.];
                for _ in 0..f[1].parse::<usize>().unwrap() {
                    game.tick_bobber(slot);
                }
                click(&mut game);
                assert_eq!(
                    damage(game.players[0].inventory.main_hand()).to_string(),
                    f[2],
                    "{row}"
                );
                game.sweep_entities();
            }
            "expire" => {
                game.world.set_block(BlockPos::new(11, 99, 6), block::STONE);
                let slot = cast(&mut game);
                game.entities.bobber_mut(slot).pos = [11.5, 100., 6.5];
                let age = f[1].parse::<usize>().unwrap();
                for tick in 1..=age {
                    game.entities.bobber_mut(slot).velocity = [0., -0.1, 0.];
                    game.tick_bobber(slot);
                    assert_eq!(
                        game.entities.removed(slot),
                        tick == age,
                        "{row}, tick {tick}"
                    );
                }
                assert!(game.players[0].bobber.is_none());
            }
            _ => {}
        }
    }
}
