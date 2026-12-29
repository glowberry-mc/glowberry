//! Replays what each mob drops of what it wears against `gear.txt`.

use std::collections::{BTreeMap, HashMap};

use glowberry_data::EntityTypeId;

use crate::{
    entity::mob::MobRegistry,
    game::trials::tests::{Plot, Replay, clear_plot, due, open_replay, plots},
};

/// What each slot holds, in the order of the counts.
const WORN: [&str; 8] = [
    "clock",
    "compass",
    "heart_of_the_sea",
    "disc_fragment_5",
    "echo_shard",
    "nether_star",
    "recovery_compass",
    "trial_key",
];

/// How many mobs of a group dropped each slot, and any loot of their own.
#[derive(Default, Debug)]
struct Drops {
    worn: [u32; 8],
    loot: u32,
}

impl Drops {
    fn add(&mut self, item: &str, count: u32) {
        let name = item.trim_start_matches("minecraft:");
        match WORN.iter().position(|worn| *worn == name) {
            Some(slot) => self.worn[slot] += count,
            None => self.loot += count,
        }
    }
}

/// The recorded drops of each group, by the tick it died on.
fn recorded(rows: &str) -> BTreeMap<i64, Drops> {
    let mut drops = BTreeMap::<i64, Drops>::new();
    let mut met = std::collections::HashSet::new();
    let mut tick = 0;
    for row in rows.lines() {
        if let Some(rest) = row.strip_prefix("t ") {
            tick = rest.split(' ').next().unwrap().parse().unwrap();
        } else if let Some(rest) = row.strip_prefix("stack ") {
            let (who, stack) = rest.split_once(' ').unwrap();
            if !met.insert(who) {
                continue;
            }
            let field = |key: &str| {
                let value = stack.split_once(key)?.1;
                value.split(['"', ',', '}']).next()
            };
            let count = field("count:").map_or(1, |count| count.parse().unwrap());
            if let Some(item) = field("id:\"") {
                drops.entry(tick).or_default().add(item, count);
            }
        }
    }
    drops
}

/// Kills the plot's groups and returns the size and drops of each.
fn played(replay: &mut Replay, plot: &Plot) -> BTreeMap<i64, (u32, Drops)> {
    clear_plot(replay, plot.site);
    replay.act(plot, "cmd", "gamerule mob_drops true");
    let mut drops = BTreeMap::new();
    let mut groups = HashMap::<String, Vec<i32>>::new();
    for tick in 0..20 {
        for (_, verb, rest) in plot.actions.iter().filter(|(when, ..)| due(when, tick)) {
            let game = &mut replay.game;
            if let Some(rest) = rest.strip_prefix("execute as @e[tag=") {
                let (tag, blow) = rest.split_once("] run damage @s ").unwrap();
                let blow = blow.split(' ').collect::<Vec<_>>();
                let attacker = blow.contains(&"P0").then(|| {
                    let player = &game.players[0];
                    (player.entity_id, player.position)
                });
                let looting = crate::loot::enchantment_level(
                    game.players[0].inventory.main_hand(),
                    "minecraft:looting",
                );
                let source = crate::vitals::DamageKind::named(&format!("minecraft:{}", blow[1]));
                for id in &groups[tag] {
                    let slot = game.entities.by_id(*id).unwrap();
                    let amount = blow[0].parse().unwrap();
                    let source = source.unwrap().registry_name();
                    game.damage_mob(slot, amount, source, attacker, looting, false);
                }
                let mut fallen = Drops::default();
                let items = game.entities.slots().collect::<Vec<_>>();
                for &slot in &items {
                    let stack = &game.entities.item(slot).stack;
                    fallen.add(stack.item().name(), stack.count() as u32);
                }
                game.entities.remove_where(|_, slot| items.contains(&slot));
                drops.insert(tick, (groups[tag].len() as u32, fallen));
            } else if !matches!(verb.as_str(), "fresh" | "lean" | "seed") {
                replay.act(plot, verb, rest);
                if let Some((_, tag)) = rest.split_once("Tags:[\"") {
                    let entities = &replay.game.entities;
                    let ids = entities.mob_slots().map(|slot| entities.mob(slot).id);
                    let group = groups.entry(tag[..1].into()).or_default();
                    group.push(ids.max().unwrap());
                }
            }
        }
        replay.game.ticks += 1;
        replay.game.tick_dimension();
    }
    drops
}

fn script() -> HashMap<String, Plot> {
    let script = include_str!("../../../../../tools/mob-probe/gear.txt");
    let plots = plots(script).into_iter();
    plots.map(|plot| (plot.name.clone(), plot)).collect()
}

/// Who drops what is sure to drop: grown, too young and with `mob_drops` off.
#[test]
fn gear_sure_to_drop_depends_on_growing_up_and_the_game_rule() {
    let plots = script();
    let (_dir, mut replay) = open_replay();
    for (kind, want) in [
        ("pig", [true, false, false]),
        ("strider", [true, false, false]),
        ("parrot", [true, true, false]),
        ("copper_golem", [true, true, true]),
    ] {
        let drops = played(&mut replay, &plots[&format!("gear_{kind}")]);
        let got = [2, 6, 18].map(|tick| {
            let (size, drops) = &drops[&tick];
            assert!([[0; 8], [*size; 8]].contains(&drops.worn), "{kind} {tick}");
            drops.worn[0] > 0
        });
        assert_eq!(got, want, "{kind}");
    }
}

#[test]
fn gear_matches_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_GEAR_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let plots = script();
    let (_dir, mut replay) = open_replay();
    let mut wrong = Vec::new();
    // How many slots dropped by chance over the whole recording.
    let mut cases = 0;
    let mut chances = BTreeMap::<i64, [u32; 2]>::new();
    for case in trace.split("\ncase ").skip(1) {
        let (head, rows) = case.split_once('\n').unwrap();
        let name = head.split(' ').next().unwrap();
        let kind = name.split_once('_').unwrap().1;
        if !registered(kind) {
            continue;
        }
        cases += 1;
        let mut theirs = recorded(rows);
        for (tick, (size, mut got)) in played(&mut replay, &plots[name]) {
            let mut want = theirs.remove(&tick).unwrap_or_default();
            // The head marker is also the wither's own loot. Count only
            // worn stars before deciding whether the slot always drops.
            if name == "gear_wither" && tick != 18 {
                for drops in [&mut got, &mut want] {
                    let stars = &mut drops.worn[5];
                    assert!(
                        *stars >= size,
                        "{name} at {tick}: {stars} stars for {size} withers"
                    );
                    *stars -= size;
                    drops.loot += size;
                }
            }
            let sure = |i: usize| size <= 4 || want.worn[i] == size;
            let rest = |drops: &Drops| {
                (0..8)
                    .filter(|&i| !sure(i))
                    .map(|i| drops.worn[i])
                    .sum::<u32>()
            };
            let [ours, vanilla] = [&got, &want].map(rest);
            let trials = f64::from(size * 8);
            let share = f64::from(ours + vanilla) / (2. * trials);
            let spread = (2. * trials * share * (1. - share)).sqrt();
            let far = f64::from(ours.abs_diff(vanilla)) > 5. * spread;
            if name.starts_with("gear_") {
                let sums = chances.entry(tick).or_default();
                *sums = [sums[0] + ours, sums[1] + vanilla];
            }
            if (0..8).any(|i| sure(i) && got.worn[i] != want.worn[i])
                || (vanilla == 0 && ours > 0)
                || far
                // Whoever is too young for its gear is too young for loot.
                || (tick == 6 && want.worn == [0; 8] && want.loot == 0 && got.loot > 0)
            {
                wrong.push(format!("{name} at {tick}: got {got:?}, want {want:?}"));
            }
        }
    }
    println!("{cases} cases, {chances:?} slots dropped by chance, by tick");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(cases > 0);
}

fn registered(kind: &str) -> bool {
    let id = EntityTypeId::from_name(&format!("minecraft:{kind}")).unwrap();
    MobRegistry::vanilla().get(id).is_some()
}
