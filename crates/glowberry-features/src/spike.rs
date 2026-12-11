//! Spikes: a spire that tapers to a point, standing on a pillar sunk into
//! the ground under it. The ice spikes biome's are packed ice on snow.
//!
//! Worked out from `tools/feature-probe place` traces and checked on every
//! `places/spike.txt` experiment. No size a spike can draw puts a block close
//! enough to a layer's edge for the precision of the radius to matter.

use glowberry_data::BlockState;
use serde_json::Value;

use crate::{block, decoration::FeatureWorld, predicate::BlockPredicate, random::FeatureRandom};

/// One spike in this many, of those wide enough, is lifted into a tall one.
const TALL_ODDS: i32 = 60;
/// A rim block is left out when its draw comes out above this.
const RIM_KEPT: f32 = 0.75;
/// No pillar reaches this height or lower.
const PILLAR_FLOOR: i32 = 50;
/// How far a pillar's middle columns go down unbroken, at most.
const PILLAR_RUN: i32 = 50;

#[derive(Debug)]
pub struct Spike {
    state: BlockState,
    stands_on: BlockPredicate,
    replaces: BlockPredicate,
}

impl Spike {
    pub fn parse(json: &Value) -> Self {
        Self {
            state: block::state(&json["state"]),
            stands_on: BlockPredicate::parse(&json["can_place_on"]),
            replaces: BlockPredicate::parse(&json["can_replace"]),
        }
    }

    pub fn place(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        [x, mut y, z]: [i32; 3],
    ) -> bool {
        // Down through the air to the ground, which has to suit the spike.
        while level.block(x, y, z).data().is_air() && y > level.bounds().min_y + 2 {
            y -= 1;
        }
        if !self.stands_on.test(level, [x, y, z]) {
            return false;
        }
        y += random.below(4);
        let height = random.below(4) + 7;
        let girth = height / 4 + random.below(2);
        if girth > 1 && random.below(TALL_ODDS) == 0 {
            y += 10 + random.below(30);
        }

        for rise in 0..height {
            let radius = (1.0 - rise as f32 / height as f32) * girth as f32;
            let reach = radius.ceil() as i32;
            for dx in -reach..=reach {
                for dz in -reach..=reach {
                    let across = dx.abs() as f32 - 0.25;
                    let along = dz.abs() as f32 - 0.25;
                    let middle = dx == 0 && dz == 0;
                    if !middle && across * across + along * along > radius * radius {
                        continue;
                    }
                    let rim = dx.abs() == reach || dz.abs() == reach;
                    if rim && random.next_f32() > RIM_KEPT {
                        continue;
                    }
                    self.put(level, [x + dx, y + rise, z + dz], false);
                    // The wide layers are mirrored below the spike's foot.
                    if rise != 0 && reach > 1 {
                        self.put(level, [x + dx, y - rise, z + dz], false);
                    }
                }
            }
        }

        // The pillar: one column, or three by three with ragged corners.
        let spread = (girth - 1).clamp(0, 1);
        for dx in -spread..=spread {
            for dz in -spread..=spread {
                let corner = dx.abs() == 1 && dz.abs() == 1;
                let mut run = if corner { random.below(5) } else { PILLAR_RUN };
                let mut at = y - 1;
                while at > PILLAR_FLOOR {
                    if !self.put(level, [x + dx, at, z + dz], true) {
                        break;
                    }
                    at -= 1;
                    run -= 1;
                    if run <= 0 {
                        at -= random.below(5) + 1;
                        run = random.below(5);
                    }
                }
            }
        }
        true
    }

    /// Places the spike's block in air or in a block it may replace. The
    /// pillar goes on through the spike's own block too.
    fn put(&self, level: &mut impl FeatureWorld, [x, y, z]: [i32; 3], through_own: bool) -> bool {
        let old = level.block(x, y, z);
        let free = old.data().is_air()
            || self.replaces.test(level, [x, y, z])
            || through_own && old.block() == self.state.block();
        if free {
            level.set_block(x, y, z, self.state);
        }
        free
    }
}
