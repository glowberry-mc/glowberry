//! Concentric start positions and the 112-block search for a preferred biome.
//! Checked against the ordered positions from `tools/structure-probe rings`.

use std::{f64::consts::TAU, sync::OnceLock};

use patinamc_features::random::CarverRandom;

use crate::{Terrain, definition::RingSpread};

const BIAS_QUARTS: i32 = 28;
const BIAS_CHUNKS: i32 = BIAS_QUARTS / 4;

struct Slot {
    centre: (i32, i32),
    seed: i64,
    result: OnceLock<(i32, i32)>,
}

impl Slot {
    fn locate(&self, mut biome_at: impl FnMut([i32; 3]) -> u16, preferred: &[u32]) -> (i32, i32) {
        *self.result.get_or_init(|| {
            let mut random = CarverRandom::new(self.seed);
            let (cx, cz) = (self.centre.0 * 4 + 2, self.centre.1 * 4 + 2);
            let mut found = 0;
            let mut selected = self.centre;
            for z in cz - BIAS_QUARTS..=cz + BIAS_QUARTS {
                for x in cx - BIAS_QUARTS..=cx + BIAS_QUARTS {
                    let biome = u32::from(biome_at([x, 0, z]));
                    if preferred.binary_search(&biome).is_ok() {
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
    preferred: &'static [u32],
}

impl Rings {
    pub fn new(seed: i64, spread: RingSpread) -> Self {
        let mut slots = slots(seed, spread);
        slots.sort_unstable_by_key(|slot| slot.centre.0);
        let preferred = patinamc_data::tag("minecraft:worldgen/biome", spread.preferred)
            .expect("the ring's preferred biome tag");
        Self {
            slots: slots.into_boxed_slice(),
            preferred,
        }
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
                    |position| terrain.biome_with_previous(position, &mut last),
                    self.preferred,
                )
            })
            .filter(move |&(cx, cz)| (cx - x).abs() <= reach && (cz - z).abs() <= reach)
    }
}

#[cfg(test)]
#[test]
fn rings_match_vanilla() {
    use crate::definition::SETS;
    use patinamc_terrain::Generator;

    let Some(directory) = std::env::var_os("PATINAMC_STRUCTURE_PROBE") else {
        return;
    };
    let path = std::path::Path::new(&directory).join("rings.txt");
    let Ok(dump) = std::fs::read_to_string(path) else {
        return;
    };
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
        let config = SETS
            .iter()
            .find(|set| set.id == name)
            .unwrap()
            .rings
            .unwrap();
        let preferred = patinamc_data::tag("minecraft:worldgen/biome", config.preferred).unwrap();
        let generator = Generator::new(seed);
        assert_eq!(expected.len(), config.count, "{name} seed {seed}");
        for (slot, wanted) in slots(seed, config).iter().zip(expected) {
            let mut last = None;
            let found = slot.locate(
                |position| generator.biome_at_quart_with_previous(position, &mut last),
                preferred,
            );
            if found != wanted {
                mismatches.push((seed, slot.centre, found, wanted));
            }
            count += 1;
        }
    }
    assert!(count > 0, "no ring positions");
    eprintln!("{count} ring positions checked");
    assert!(mismatches.is_empty(), "{mismatches:?}");
}
