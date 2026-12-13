//! Huge mushrooms: a stem and a cap, red ones a hollow dome and brown ones
//! a flat plate.
//!
//! From `tools/feature-probe place` traces: the height is four to six, and
//! one time in twelve twice that. The mushroom needs ground from its tag
//! and a free column; a brown one also needs room for its cap from four
//! blocks up. A cap block shows its cap face on each side where the block
//! next to it is outside the cap's outline, and on top where nothing of
//! the cap is above it.

use std::sync::OnceLock;

use glowberry_data::BlockState;
use serde_json::Value;

use crate::{
    block::Blocks, decoration::FeatureWorld, feature::Registries, predicate::BlockPredicate,
    provider::StateProvider, random::FeatureRandom, tree::air_or_leaves as free,
};

fn cap_replaceable(state: BlockState) -> bool {
    static TAG: OnceLock<Blocks> = OnceLock::new();
    state.data().is_air()
        || TAG
            .get_or_init(|| Blocks::tag("minecraft:replaceable_by_mushrooms"))
            .contains(state)
}

#[derive(Debug)]
pub struct HugeMushroom {
    red: bool,
    ground: BlockPredicate,
    cap: StateProvider,
    stem: StateProvider,
    radius: i32,
}

impl HugeMushroom {
    pub fn parse(json: &Value, registries: &Registries<'_>, red: bool) -> Self {
        Self {
            red,
            ground: BlockPredicate::parse(&json["can_place_on"]),
            cap: registries.provider(&json["cap_provider"]),
            stem: registries.provider(&json["stem_provider"]),
            radius: json
                .get("foliage_radius")
                .and_then(Value::as_i64)
                .unwrap_or(2) as i32,
        }
    }

    pub fn place(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        [x, y, z]: [i32; 3],
    ) -> bool {
        let mut height = random.below(3) + 4;
        if random.below(12) == 0 {
            height *= 2;
        }
        if y <= level.bounds().min_y
            || y + height > level.bounds().max_y
            || !self.ground.test(level, [x, y - 1, z])
        {
            return false;
        }
        for i in 0..=height {
            let r = if !self.red && i >= 4 { self.radius } else { 0 };
            for dx in -r..=r {
                for dz in -r..=r {
                    if !free(level.block(x + dx, y + i, z + dz)) {
                        return false;
                    }
                }
            }
        }
        let layers: Vec<(i32, Outline)> = if self.red {
            ((height - 3).max(0)..height)
                .map(|i| {
                    (
                        i,
                        Outline {
                            radius: self.radius,
                            corners: false,
                            hollow: true,
                        },
                    )
                })
                .chain([(
                    height,
                    Outline {
                        radius: self.radius - 1,
                        corners: true,
                        hollow: false,
                    },
                )])
                .collect()
        } else {
            vec![(
                height,
                Outline {
                    radius: self.radius,
                    corners: false,
                    hollow: false,
                },
            )]
        };
        for (index, (i, outline)) in layers.iter().enumerate() {
            let above = layers.get(index + 1).map(|(_, o)| o);
            let r = outline.radius;
            for dx in -r..=r {
                for dz in -r..=r {
                    if !outline.places(dx, dz) {
                        continue;
                    }
                    let pos = [x + dx, y + i, z + dz];
                    if !cap_replaceable(level.block(pos[0], pos[1], pos[2])) {
                        continue;
                    }
                    let Some(state) = self.cap.pick(level, random, pos) else {
                        continue;
                    };
                    let faces = [
                        ("west", !outline.covers(dx - 1, dz)),
                        ("east", !outline.covers(dx + 1, dz)),
                        ("north", !outline.covers(dx, dz - 1)),
                        ("south", !outline.covers(dx, dz + 1)),
                        ("up", !above.is_some_and(|a| a.covers(dx, dz))),
                        ("down", false),
                    ];
                    let state = faces.iter().fold(state, |state, (face, cap)| {
                        state
                            .with_str(face, if *cap { "true" } else { "false" })
                            .unwrap_or(state)
                    });
                    level.set_block(pos[0], pos[1], pos[2], state);
                }
            }
        }
        for i in 0..height {
            let pos = [x, y + i, z];
            if free(level.block(pos[0], pos[1], pos[2]))
                && let Some(state) = self.stem.pick(level, random, pos)
            {
                level.set_block(pos[0], pos[1], pos[2], state);
            }
        }
        true
    }
}

/// One layer of a cap, centred on the stem.
struct Outline {
    radius: i32,
    /// Whether the square keeps its corners.
    corners: bool,
    /// Whether only the rim is placed.
    hollow: bool,
}

impl Outline {
    /// Whether the filled outline covers an offset.
    fn covers(&self, dx: i32, dz: i32) -> bool {
        let r = self.radius;
        dx.abs() <= r && dz.abs() <= r && (self.corners || dx.abs() < r || dz.abs() < r)
    }

    fn places(&self, dx: i32, dz: i32) -> bool {
        self.covers(dx, dz) && (!self.hollow || dx.abs() == self.radius || dz.abs() == self.radius)
    }
}
