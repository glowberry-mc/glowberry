use glowberry_data::{BlockState, block::WATER};
use serde_json::Value;

use crate::{
    block::{Blocks, Direction, supports_on},
    decoration::FeatureWorld,
    random::FeatureRandom,
};

use super::{add, get, set};

#[derive(Debug)]
pub struct Multiface {
    state: BlockState,
    supports: Blocks,
    allowed: [bool; 6],
    reach: i32,
    spread: f32,
}

impl Multiface {
    pub fn parse(json: &Value) -> Self {
        let flag = |key: &str| json[key].as_bool().unwrap_or(false);
        let wall = flag("can_place_on_wall");
        Self {
            state: crate::block::state(&json["block"]),
            supports: Blocks::parse(&json["can_be_placed_on"]),
            allowed: [
                flag("can_place_on_floor"),
                flag("can_place_on_ceiling"),
                wall,
                wall,
                wall,
                wall,
            ],
            reach: json["search_range"].as_i64().unwrap_or(10) as i32,
            spread: json["chance_of_spreading"].as_f64().unwrap_or(0.5) as f32,
        }
    }

    fn directions(
        &self,
        random: &mut FeatureRandom,
        exclude: Option<Direction>,
    ) -> ([Direction; 6], usize) {
        let mut directions = [Direction::Down; 6];
        let mut len = 0;
        // Attachment shuffles walls clockwise. Spreading uses the direction enum order.
        let attachment_order = [Direction::Down, Direction::Up]
            .into_iter()
            .chain(Direction::HORIZONTAL);
        for direction in attachment_order {
            let allowed = self.allowed[direction as usize];
            if allowed && Some(direction) != exclude {
                directions[len] = direction;
                len += 1;
            }
        }
        shuffle(random, &mut directions[..len]);
        (directions, len)
    }

    pub fn place(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        pos: [i32; 3],
    ) -> bool {
        if !open(get(level, pos)) {
            return false;
        }
        let (directions, len) = self.directions(random, None);
        let directions = &directions[..len];
        if self.attach(level, random, pos, directions) {
            return true;
        }
        for &direction in directions {
            let (faces, len) = self.directions(random, Some(direction.opposite()));
            let nearby = add(pos, direction.offset());
            let state = get(level, nearby);
            // The probe retries the adjacent position without stepping farther.
            // A failed attachment makes no draws and leaves the same blocks.
            if self.reach > 0
                && (open(state) || state.block() == self.state.block())
                && self.attach(level, random, nearby, &faces[..len])
            {
                return true;
            }
        }
        false
    }

    fn attach(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        pos: [i32; 3],
        faces: &[Direction],
    ) -> bool {
        for &face in faces {
            if !self.supports.contains(get(level, add(pos, face.offset()))) {
                continue;
            }
            if !self.put_face(level, pos, face) {
                return false;
            }
            if random.next_f32() < self.spread {
                self.spread_from(level, random, pos, face);
            }
            return true;
        }
        false
    }

    fn put_face(&self, level: &mut impl FeatureWorld, pos: [i32; 3], face: Direction) -> bool {
        let existing = get(level, pos);
        let state = if existing.block() == self.state.block() {
            existing
        } else if open(existing) {
            if existing == WATER {
                let Some(wet) = self.state.with_str("waterlogged", "true") else {
                    return false;
                };
                wet
            } else {
                self.state
            }
        } else {
            return false;
        };
        if state.get_str(face.name()) != Some("false")
            || !supports_on(get(level, add(pos, face.offset())), face.opposite())
        {
            return false;
        }
        let state = state.with_str(face.name(), "true").unwrap();
        set(level, pos, state);
        level.mark_post_processing(pos[0], pos[1], pos[2]);
        true
    }

    fn spread_from(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        pos: [i32; 3],
        face: Direction,
    ) {
        let mut directions = Direction::ALL;
        shuffle(random, &mut directions);
        let state = get(level, pos);
        for side in directions {
            if side == face || side == face.opposite() || state.get_str(side.name()) == Some("true")
            {
                continue;
            }
            let adjacent = add(pos, side.offset());
            if self.put_face(level, pos, side)
                || self.put_face(level, adjacent, face)
                || self.put_face(level, add(adjacent, face.offset()), side.opposite())
            {
                return;
            }
        }
    }
}

fn open(state: BlockState) -> bool {
    state.data().is_air() || state == WATER
}

fn shuffle(random: &mut FeatureRandom, directions: &mut [Direction]) {
    for i in (1..directions.len()).rev() {
        directions.swap(i, random.below(i as i32 + 1) as usize);
    }
}
