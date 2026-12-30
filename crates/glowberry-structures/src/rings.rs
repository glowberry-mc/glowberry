//! Concentric start positions and the 112-block search for a preferred biome.
//! Checked against the ordered positions from `tools/structure-probe rings`.

use std::{f64::consts::TAU, sync::OnceLock};

use glowberry_data::TagKey;
use glowberry_features::random::CarverRandom;

use crate::{Terrain, definition::RingSpread};

const BIAS_QUARTS: i32 = 28;
const BIAS_CHUNKS: i32 = BIAS_QUARTS / 4;

struct Slot {
    centre: (i32, i32),
    seed: i64,
    result: OnceLock<(i32, i32)>,
}

impl Slot {
    /// `single` is the biome of a world with only one. Vanilla then doesn't
    /// look around: any column in reach will do.
    fn locate(
        &self,
        single: Option<u16>,
        mut biome_at: impl FnMut([i32; 3]) -> u16,
        preferred: TagKey,
    ) -> (i32, i32) {
        *self.result.get_or_init(|| {
            let mut random = CarverRandom::new(self.seed);
            if let Some(biome) = single {
                if !preferred.contains(biome) {
                    return self.centre;
                }
                let reach = BIAS_QUARTS * 4;
                let mut nudge =
                    |chunk: i32| (chunk * 16 + 8 - reach + random.below(2 * reach + 1)) >> 4;
                return (nudge(self.centre.0), nudge(self.centre.1));
            }
            let (cx, cz) = (self.centre.0 * 4 + 2, self.centre.1 * 4 + 2);
            let mut found = 0;
            let mut selected = self.centre;
            for z in cz - BIAS_QUARTS..=cz + BIAS_QUARTS {
                for x in cx - BIAS_QUARTS..=cx + BIAS_QUARTS {
                    if preferred.contains(biome_at([x, 0, z])) {
                        found += 1;
                        if found == 1 || random.below(found) == 0 {
                            selected = (x >> 2, z >> 2);
                        }
                    }
                }
            }
            selected
        })
    }
}

fn slots(seed: i64, spread: RingSpread) -> Vec<Slot> {
    let mut random = CarverRandom::new(seed);
    let mut angle = random.next_f64() * TAU;
    let mut ring = 0;
    let mut on_ring = 0;
    let mut room = spread.spread;
    let step = f64::from(spread.distance);
    (0..spread.count)
        .map(|index| {
            let radius =
                4.0 * step + 6.0 * step * f64::from(ring) + (random.next_f64() - 0.5) * step * 2.5;
            let round = |value: f64| (value + 0.5).floor() as i32;
            let centre = (round(angle.cos() * radius), round(angle.sin() * radius));
            let seed = random.next_i64();
            angle += TAU / room as f64;
            on_ring += 1;
            if on_ring == room {
                ring += 1;
                on_ring = 0;
                room = (room + 2 * room / (ring as usize + 1)).min(spread.count - index);
                angle += random.next_f64() * TAU;
            }
            Slot {
                centre,
                seed,
                result: OnceLock::new(),
            }
        })
        .collect()
}

/// The search results are only needed when generation reaches their
/// neighbourhood. The seed and raw centre keep everything else lazy.
pub(crate) struct Rings {
    slots: Box<[Slot]>,
    preferred: TagKey,
}

impl Rings {
    pub fn new(seed: i64, spread: RingSpread) -> Self {
        let mut slots = slots(seed, spread);
        slots.sort_unstable_by_key(|slot| slot.centre.0);
        Self {
            slots: slots.into_boxed_slice(),
            preferred: spread.preferred,
        }
    }

    pub fn nearest(
        &self,
        from: [i32; 2],
        single: Option<u16>,
        mut biome_at: impl FnMut([i32; 3], &mut Option<u16>) -> u16,
    ) -> Option<[i32; 2]> {
        let squared = |dx: i64, dz: i64| dx.unsigned_abs().pow(2) + dz.unsigned_abs().pow(2);
        let mut best = None;
        let mut distance = u64::MAX;
        let bound = |slot: &Slot| {
            let [x, z] = [slot.centre.0, slot.centre.1];
            let min = |block: i32, chunk: i32| {
                (i64::from(block) - (i64::from(chunk) * 16 + 8))
                    .abs()
                    .saturating_sub(i64::from(BIAS_CHUNKS) * 16)
                    .max(0)
            };
            squared(min(from[0], x), min(from[1], z))
        };
        // Try the nearest possible ring position first. It puts a bound on
        // searches for biased biomes, which are expensive the first time.
        let first = self.slots.iter().min_by_key(|slot| bound(slot))?;
        for slot in std::iter::once(first).chain(&self.slots) {
            if bound(slot) >= distance {
                continue;
            }
            let mut last = None;
            let (x, z) = slot.locate(
                single,
                |position| biome_at(position, &mut last),
                self.preferred,
            );
            let pos = [x * 16, z * 16];
            let actual = squared(
                i64::from(pos[0]) + 8 - i64::from(from[0]),
                i64::from(pos[1]) + 8 - i64::from(from[1]),
            );
            if actual < distance {
                best = Some(pos);
                distance = actual;
            }
        }
        best
    }

    pub fn near(
        &self,
        terrain: &impl Terrain,
        (x, z): (i32, i32),
        reach: i32,
    ) -> impl Iterator<Item = (i32, i32)> {
        let search = reach + BIAS_CHUNKS;
        let first = self
            .slots
            .partition_point(|slot| slot.centre.0 < x - search);
        self.slots[first..]
            .iter()
            .take_while(move |slot| slot.centre.0 <= x + search)
            .filter(move |slot| (slot.centre.1 - z).abs() <= search)
            .map(move |slot| {
                let mut last = None;
                slot.locate(
                    terrain.single_biome(),
                    |position| terrain.biome_with_previous(position, &mut last),
                    self.preferred,
                )
            })
            .filter(move |&(cx, cz)| (cx - x).abs() <= reach && (cz - z).abs() <= reach)
    }
}

#[cfg(test)]
#[test]
fn nearest_ranks_chunk_centres_but_returns_the_corner() {
    let rings = Rings {
        slots: [(0, 0), (2, 0)]
            .map(|centre| Slot {
                centre,
                seed: 0,
                result: OnceLock::from(centre),
            })
            .into(),
        preferred: glowberry_data::tags::worldgen_biome::STRONGHOLD_BIASED_TO,
    };
    assert_eq!(
        rings.nearest([18, 8], None, |_, _| unreachable!()),
        Some([0, 0])
    );
    assert_eq!(
        rings.nearest([25, 8], None, |_, _| unreachable!()),
        Some([32, 0])
    );
}

#[cfg(test)]
#[test]
fn rings_match_vanilla() {
    use crate::bake;
    use glowberry_terrain::Generator;

    let Some(directory) = std::env::var_os("GLOWBERRY_STRUCTURE_PROBE") else {
        return;
    };
    let path = std::path::Path::new(&directory).join("rings.txt");
    let dump = std::fs::read_to_string(&path).unwrap_or_else(|err| {
        eprintln!("GLOWBERRY_INCOMPLETE_RECORDING");
        panic!("missing {}: {err}", path.display());
    });
    let mut groups = std::collections::BTreeMap::new();
    for line in dump.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        if let ["ring", seed, name, x, z] = fields.as_slice() {
            let seed: i64 = seed.parse().unwrap();
            let positions: &mut Vec<_> = groups.entry((seed, *name)).or_default();
            positions.push((x.parse::<i32>().unwrap(), z.parse::<i32>().unwrap()));
        }
    }
    let mut count = 0;
    let mut mismatches = Vec::new();
    for ((seed, name), expected) in groups {
        let config = bake::sets()
            .find(|set| set.id == name)
            .unwrap()
            .rings
            .unwrap();
        let generator = Generator::new(seed);
        assert_eq!(expected.len(), config.count, "{name} seed {seed}");
        for (slot, wanted) in slots(seed, config).iter().zip(expected) {
            let mut last = None;
            let found = slot.locate(
                None,
                |position| generator.biome_at_quart_with_previous(position, &mut last),
                config.preferred,
            );
            if found != wanted {
                mismatches.push((seed, slot.centre, found, wanted));
            }
            count += 1;
        }
    }
    if count == 0 {
        eprintln!("GLOWBERRY_INCOMPLETE_RECORDING");
        panic!("no ring positions");
    }
    eprintln!("{count} ring positions checked");
    assert!(mismatches.is_empty(), "{mismatches:?}");
}

/// Replays the strongholds `tools/preset-probe settings` recorded for flat
/// worlds and worlds of a single biome.
#[cfg(test)]
#[test]
fn single_biome_rings_match_vanilla() {
    use crate::bake;

    let Some(directory) = std::env::var_os("GLOWBERRY_PRESET_PROBE") else {
        return;
    };
    let strongholds = bake::sets()
        .find(|set| set.id == "minecraft:strongholds")
        .unwrap();
    let mut worlds = 0;
    for case in std::fs::read_dir(directory).unwrap() {
        let case = case.unwrap().path();
        let Ok(dump) = std::fs::read_to_string(case.join("generators.txt")) else {
            continue;
        };
        let expected: Vec<(i32, i32)> = dump
            .lines()
            .take_while(|line| !line.starts_with("dimension minecraft:the_nether"))
            .filter_map(|line| line.strip_prefix("ring ")?.split_once(' '))
            .map(|(x, z)| (x.parse().unwrap(), z.parse().unwrap()))
            .collect();
        if expected.is_empty() {
            continue;
        }
        // A single biome world only has its rings written down, and its
        // biome is always plains.
        let biome = dump
            .lines()
            .find_map(|line| line.strip_prefix("biome "))
            .unwrap_or("minecraft:plains");
        let biome = glowberry_data::SyncedRegistry::get("minecraft:worldgen/biome")
            .unwrap()
            .id_of(biome)
            .unwrap() as u16;
        let properties = std::fs::read_to_string(case.join("server.properties")).unwrap();
        let property = |key: &str| {
            let line = properties.lines().find_map(|line| line.strip_prefix(key));
            line.unwrap().to_owned()
        };
        // Flat worlds place their strongholds as seed 0 does.
        let seed = if property("level-type=").to_lowercase().contains("flat") {
            0
        } else {
            property("level-seed=").parse().unwrap()
        };
        let slots = slots(seed, strongholds.rings.unwrap());
        let preferred = strongholds.rings.unwrap().preferred;
        let found: Vec<_> = slots
            .iter()
            .map(|slot| slot.locate(Some(biome), |_| unreachable!(), preferred))
            .collect();
        assert_eq!(found, expected, "{}", case.display());
        worlds += 1;
    }
    assert!(worlds > 0, "no worlds with strongholds");
    eprintln!("{worlds} worlds checked");
}
