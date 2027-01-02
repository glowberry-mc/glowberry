//! Replays `tools/spawn-probe/ominous.txt` against a recording. The spread of
//! a shot is random, so each axis is compared as a distribution.

use std::collections::BTreeMap;

use glowberry_nbt::Compound;

use crate::{
    entity::{Slot, saved::StoredEntity},
    game::{
        Game,
        commands::probe_tag,
        mobs::breeze::tests::separation,
        trials::tests::{canonical, clear_plot, due, open_replay, plots},
    },
    rng::Rng,
};

/// Everything let go of on a tick: what is certain about it, how many there
/// are and how each one moves.
type Released = BTreeMap<(usize, String), Vec<[f64; 3]>>;

fn motion(nbt: &mut Compound) -> [f64; 3] {
    // These say which spawner it was, which way it went or how far a rocket
    // happens to fly.
    for key in ["UUID", "Owner", "Rotation", "LifeTime"] {
        nbt.remove(key);
    }
    let motion = nbt.remove("Motion").unwrap();
    let axes = motion.as_list().unwrap();
    std::array::from_fn(|axis| axes[axis].as_double().unwrap())
}

fn place(pos: [f64; 3]) -> String {
    let [x, y, z] = pos;
    format!("at {} {y} {}", x - x.floor(), z - z.floor())
}

fn recorded(body: &str) -> Released {
    let (mut released, mut tick) = (Released::new(), 0);
    for line in body.lines() {
        let f = line.split(' ').collect::<Vec<_>>();
        let n = |i: usize| f[i].parse::<f64>().unwrap();
        let (what, velocity) = match f[0] {
            "t" => {
                tick = f[1].parse().unwrap();
                continue;
            }
            "item" => (
                format!("{} {} {} {}", place([n(1), n(2), n(3)]), f[7], f[8], f[9]),
                [n(4), n(5), n(6)],
            ),
            "entity" if f[1] != "minecraft:ominous_item_spawner" => {
                let mut nbt = probe_tag(&line[line.find('{').unwrap()..]);
                let velocity = motion(&mut nbt);
                (describe(f[1], nbt), velocity)
            }
            _ => continue,
        };
        released.entry((tick, what)).or_default().push(velocity);
    }
    released
}

fn describe(name: &str, mut nbt: Compound) -> String {
    nbt.remove("id");
    let pos = nbt.remove("Pos").unwrap();
    let axes = pos.as_list().unwrap();
    let pos = std::array::from_fn(|axis| axes[axis].as_double().unwrap());
    let rest = glowberry_nbt::Tag::Compound(Box::new(nbt));
    format!("{} {name} {}", place(pos), canonical(&rest))
}

fn renew(game: &mut Game) {
    for slot in game.entities.all_slots().collect::<Vec<_>>() {
        let nbt = game.entities.snapshot(slot).unwrap().into_nbt().unwrap();
        game.entities.remove_where(|_, other| other == slot);
        let mobs = game.world.mob_registry();
        let entity = StoredEntity::read_counting(nbt, mobs, &mut Default::default());
        let id = game.next_entity_id;
        game.next_entity_id += 1;
        game.install_entity(entity.ok().unwrap(), id);
    }
}

fn release(game: &mut Game, slot: Slot) -> Option<(String, [f64; 3])> {
    if let Some(item) = (slot.pool() == crate::entity::ITEMS).then(|| game.entities.item(slot)) {
        return Some((
            format!(
                "{} {} {} {}",
                place(item.pos),
                item.stack.item().name(),
                item.stack.count(),
                item.pickup_delay
            ),
            item.vel,
        ));
    }
    let mut nbt = game.entities.snapshot(slot)?.into_nbt().unwrap();
    let name = nbt.str("id").unwrap().to_owned();
    if name == crate::entity::ominous::NAME {
        return None;
    }
    let velocity = motion(&mut nbt);
    Some((describe(&name, nbt), velocity))
}

#[test]
fn releases_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_OMINOUS_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let plots = plots(include_str!("../../../../../tools/spawn-probe/ominous.txt"));
    let (_dir, mut replay) = open_replay();
    replay.game.rng = Rng::seeded(7);
    let (mut cases, mut wrong) = (0, Vec::new());
    for case in trace.split("\ncase ").skip(1) {
        let (head, body) = case.split_once('\n').unwrap();
        let name = head.split(' ').next().unwrap();
        let plot = plots.iter().find(|plot| plot.name == name).unwrap();
        let want = recorded(body);
        // The probe leaves out the ticks on which nothing changed.
        let length = want.keys().map(|(tick, _)| tick + 1).max().unwrap_or(80);
        clear_plot(&mut replay, plot.site);
        let start = replay.game.world.game_time() + 100;
        let (mut got, mut seen) = (Released::new(), std::collections::HashSet::new());
        for tick in 0..length {
            for (when, verb, rest) in &plot.actions {
                if !due(when, tick as i64) {
                    continue;
                }
                match verb.as_str() {
                    "renew" => renew(&mut replay.game),
                    "drop" => {
                        let (count, item) = rest.split_once(' ').unwrap();
                        for i in 0..count.parse::<i32>().unwrap() {
                            let (x, z) = (f64::from(i % 16) + 0.5, f64::from(i / 16) + 8.5);
                            let summon = format!(
                                "summon ominous_item_spawner {x} 164.5 {z} {{spawn_item_after_ticks:20L,item:{item}}}"
                            );
                            replay.act(plot, "cmd", &summon);
                        }
                    }
                    _ => replay.act(plot, verb, rest),
                }
            }
            let game = &mut replay.game;
            game.world.tick_at(start + tick as i64);
            game.tick_entities();
            game.sweep_entities();
            for slot in game.entities.all_slots().collect::<Vec<_>>() {
                // What hatches from the eggs is chance.
                if slot.is_mob() {
                    continue;
                }
                if let Some((what, velocity)) = release(game, slot)
                    && seen.insert(slot)
                {
                    got.entry((tick, what)).or_default().push(velocity);
                }
            }
        }
        cases += 1;
        let counts = |released: &Released| {
            released
                .iter()
                .map(|((tick, what), all)| format!("  t {tick} {} of {what}\n", all.len()))
                .collect::<String>()
        };
        if counts(&got) != counts(&want) {
            wrong.push(format!(
                "{name}\n got\n{} want\n{}",
                counts(&got),
                counts(&want)
            ));
            continue;
        }
        for (got, want) in got
            .values()
            .zip(want.values())
            .filter(|(got, _)| got.len() > 8)
        {
            for axis in 0..3 {
                let [got, want] =
                    [got, want].map(|all| all.iter().map(|v| v[axis]).collect::<Vec<_>>());
                let gap = separation(&got, &want, 1);
                if gap > 1. {
                    wrong.push(format!("{name} axis {axis} is {gap:.2} times too far off"));
                }
            }
        }
    }
    replay.game.world.shutdown();
    assert!(cases > 0);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
