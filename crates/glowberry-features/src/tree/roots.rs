use super::{Growth, decorators::offset, replaceable};
use crate::{
    block::{Blocks, Direction, is_water},
    decoration::FeatureWorld,
    feature::Registries,
    provider::StateProvider,
    random::FeatureRandom,
    value::IntProvider,
};
use glowberry_data::BlockState;
use serde_json::Value;

#[derive(Debug)]
pub(super) struct MangroveRoots {
    pub offset: IntProvider,
    roots: StateProvider,
    muddy: StateProvider,
    muddy_below: Blocks,
    through: Blocks,
    above: Option<(f32, StateProvider)>,
    width: i32,
    length: i32,
    skew: f32,
}

impl MangroveRoots {
    pub(super) fn parse(json: &Value, registries: &Registries<'_>) -> Self {
        let placement = &json["mangrove_root_placement"];
        Self {
            offset: IntProvider::parse(&json["trunk_offset_y"]),
            roots: registries.provider(&json["root_provider"]),
            muddy: registries.provider(&placement["muddy_roots_provider"]),
            muddy_below: Blocks::parse(&placement["muddy_roots_in"]),
            through: Blocks::parse(&placement["can_grow_through"]),
            above: json.get("above_root_placement").map(|above| {
                (
                    above["above_root_placement_chance"]
                        .as_f64()
                        .expect("chance") as f32,
                    registries.provider(&above["above_root_provider"]),
                )
            }),
            width: placement["max_root_width"].as_i64().expect("width") as i32,
            length: placement["max_root_length"].as_i64().expect("length") as i32,
            skew: placement["random_skew_chance"]
                .as_f64()
                .expect("skew chance") as f32,
        }
    }

    fn growable(&self, state: BlockState) -> bool {
        self.through.contains(state) || replaceable(state)
    }

    pub(super) fn place(
        &self,
        growth: &mut Growth<'_, impl FeatureWorld>,
        random: &mut FeatureRandom,
        [x, y, z]: [i32; 3],
        base: [i32; 3],
    ) -> bool {
        if !(y..base[1]).all(|dy| self.growable(growth.get([x, dy, z]))) {
            return false;
        }
        let below = offset(base, Direction::Down, 1);
        let mut positions = vec![below];
        // Discover the whole root system before writing. If any limb exceeds its
        // budget the tree does not grow, and even the successful limbs stay absent.
        for towards in Direction::HORIZONTAL {
            let start = offset(base, towards, 1);
            let from = positions.len();
            if !self.trace(
                growth,
                random,
                base,
                start,
                towards,
                from,
                0,
                &mut positions,
            ) {
                return false;
            }
            positions.push(start);
        }
        for pos in positions {
            let old = growth.get(pos);
            let muddy = self.muddy_below.contains(old);
            let provider = if muddy { &self.muddy } else { &self.roots };
            if (muddy || self.growable(old))
                && let Some(mut state) = provider.pick(growth.level, random, pos)
            {
                if is_water(old) {
                    state = state.with_str("waterlogged", "true").unwrap_or(state);
                }
                growth.set(pos, state);
                if !muddy
                    && let Some((chance, above)) = &self.above
                    && random.next_f32() < *chance
                {
                    let top = offset(pos, Direction::Up, 1);
                    if growth.get(top).data().is_air()
                        && let Some(state) = above.pick(growth.level, random, top)
                    {
                        growth.set(top, state);
                    }
                }
            }
        }
        true
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "a limb has a fixed direction and budget"
    )]
    fn trace(
        &self,
        growth: &Growth<'_, impl FeatureWorld>,
        random: &mut FeatureRandom,
        base: [i32; 3],
        pos: [i32; 3],
        towards: Direction,
        first: usize,
        depth: i32,
        positions: &mut Vec<[i32; 3]>,
    ) -> bool {
        if depth >= self.length || positions.len() - first > self.length as usize {
            return false;
        }
        let distance = (0..3).map(|i| (pos[i] - base[i]).abs()).sum::<i32>();
        let down = offset(pos, Direction::Down, 1);
        let further = offset(pos, towards, 1);
        let mut candidates = [down, further];
        let count = if distance > self.width - 3 && distance <= self.width {
            if random.next_f32() < self.skew {
                candidates = [down, offset(down, towards, 1)];
                2
            } else {
                1
            }
        } else if distance > self.width || random.next_f32() < self.skew {
            1
        } else if random.next_bool() {
            candidates[0] = further;
            1
        } else {
            1
        };
        for next in candidates.into_iter().take(count) {
            if self.growable(growth.get(next)) {
                positions.push(next);
                if !self.trace(
                    growth,
                    random,
                    base,
                    next,
                    towards,
                    first,
                    depth + 1,
                    positions,
                ) {
                    return false;
                }
            }
        }
        true
    }
}
