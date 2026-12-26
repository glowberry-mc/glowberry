//! End city layouts fitted to the structure probe's draws and saved boxes.
//! A branch can cross its own tower but not an earlier bridge from it.

use glowberry_data::block;
use glowberry_features::random::{CarverRandom, FeatureRandom};
use glowberry_nbt::{Compound, Tag};
use glowberry_terrain::random::Rng;

use crate::{
    World,
    start::{Bounds, Piece, PieceKind, Placed},
    template::{self, Laying},
    transform::{Mirror, Rotation},
};

pub(crate) const LIMIT: usize = 2048;

#[derive(Clone, Copy)]
struct Anchor {
    origin: [i32; 3],
    rotation: Rotation,
}

impl Anchor {
    fn offset(self, x: i32, y: i32, z: i32) -> Self {
        let [dx, dz] = self.rotation.turn([x, z], [0; 2]);
        let [x0, y0, z0] = self.origin;
        Self {
            origin: [x0 + dx, y0 + y, z0 + dz],
            ..self
        }
    }

    fn turn(self, quarters: usize) -> Self {
        Self {
            rotation: Rotation::ALL[(self.rotation as usize + quarters) % 4],
            ..self
        }
    }
}

pub(super) fn build(
    origin: [i32; 3],
    rotation: Rotation,
    random: &mut CarverRandom,
) -> Option<Vec<Piece>> {
    let mut city = City {
        random,
        pieces: Vec::new(),
        ship: false,
        key: String::with_capacity(48),
    };
    let base = Anchor { origin, rotation };
    city.add(base, "base_floor")?;
    city.add(base.offset(-1, 0, -1), "second_floor_1")?;
    city.add(base.offset(-2, 4, -2), "third_floor_1")?;
    let roof = city.add(base.offset(-3, 12, -3), "third_roof")?;
    city.branch(0, 1, roof, Branch::Tower)?;
    city.pieces.shrink_to_fit();
    Some(city.pieces)
}

struct City<'a> {
    random: &'a mut CarverRandom,
    pieces: Vec<Piece>,
    ship: bool,
    key: String,
}

enum Branch {
    Tower,
    Wide,
    Bridge,
    House,
}

impl City<'_> {
    fn add(&mut self, at: Anchor, name: &str) -> Option<Anchor> {
        if self.pieces.len() >= LIMIT {
            return None;
        }
        self.key.clear();
        self.key.push_str("minecraft:end_city/");
        self.key.push_str(name);
        let template = template::find(&self.key)?;
        let placed = Placed {
            template,
            origin: at.origin,
            rotation: at.rotation,
        };
        let overwrite = !matches!(
            name,
            "second_floor_1" | "second_floor_2" | "third_floor_1" | "third_floor_2" | "second_roof"
        );
        self.pieces.push(Piece {
            bounds: template.get().bounds(at.origin, at.rotation, [0; 2]),
            kind: PieceKind::EndCity {
                placed,
                overwrite,
                group: 0,
            },
        });
        Some(at)
    }

    /// Build in the tail of one buffer. A rejected branch still consumed its
    /// random draws and its chance at the city's only ship.
    fn branch(&mut self, parent: usize, depth: i32, at: Anchor, kind: Branch) -> Option<bool> {
        if depth > 8 {
            return Some(false);
        }
        let start = self.pieces.len();
        let complete = match kind {
            Branch::Tower => self.tower(start, depth, at)?,
            Branch::Bridge => self.bridge(start, depth, at)?,
            Branch::Wide => {
                self.wide(start, depth, at)?;
                true
            }
            Branch::House => {
                self.house(start, depth, at)?;
                true
            }
        };
        if !complete {
            self.pieces.truncate(start);
            return Some(false);
        }
        let label = self.random.next_i32();
        let (previous, added) = self.pieces.split_at_mut(start);
        // The first overlapping piece in the parent decides. Its unlabelled
        // pieces belong to the joint, a labelled one to a sibling branch.
        for piece in added {
            if let PieceKind::EndCity { group, .. } = &mut piece.kind {
                *group = label;
            }
            let hit = previous[parent..]
                .iter()
                .find(|p| p.bounds.touches(&piece.bounds));
            if hit.is_some_and(|p| !matches!(p.kind, PieceKind::EndCity { group: 0, .. })) {
                self.pieces.truncate(start);
                return Some(false);
            }
        }
        Some(true)
    }

    fn tower(&mut self, start: usize, depth: i32, roof: Anchor) -> Option<bool> {
        let base = roof.offset(3 + self.random.below(2), -3, 3 + self.random.below(2));
        self.add(base, "tower_base")?;
        let mut floor = self.add(base.offset(0, 7, 0), "tower_piece")?;
        let mut junction = (self.random.below(3) == 0).then_some(floor);
        let extra = self.random.below(3);
        for i in 0..=extra {
            floor = self.add(floor.offset(0, 4, 0), "tower_piece")?;
            if i < extra && self.random.next_bool() {
                junction = Some(floor);
            }
        }
        if let Some(junction) = junction {
            self.exits(start, depth, junction, 1, 6)?;
        } else if depth != 7 {
            // Only the seventh level can cap a tower without exits.
            // At eight, asking for another level rejects this tower.
            return self.branch(start, depth + 1, floor, Branch::Wide);
        }
        self.add(floor.offset(-1, 4, -1), "tower_top")?;
        Some(true)
    }

    fn wide(&mut self, start: usize, depth: i32, floor: Anchor) -> Option<()> {
        let base = self.add(floor.offset(-3, 4, -3), "fat_tower_base")?;
        let mut ring = self.add(base.offset(0, 4, 0), "fat_tower_middle")?;
        for _ in 0..2 {
            if self.random.below(3) == 0 {
                break;
            }
            ring = self.add(ring.offset(0, 8, 0), "fat_tower_middle")?;
            self.exits(start, depth, ring, 4, 12)?;
        }
        self.add(ring.offset(-2, 8, -2), "fat_tower_top")?;
        Some(())
    }

    fn exits(&mut self, start: usize, depth: i32, at: Anchor, inset: i32, edge: i32) -> Option<()> {
        for (x, z, turn) in [
            (inset, 0, 0),
            (edge, inset, 1),
            (0, edge - inset, 3),
            (edge - inset, edge, 2),
        ] {
            if self.random.next_bool() {
                let gate = self.add(at.offset(x, -1, z).turn(turn), "bridge_end")?;
                self.branch(start, depth + 1, gate, Branch::Bridge)?;
            }
        }
        Some(())
    }

    fn bridge(&mut self, start: usize, depth: i32, gate: Anchor) -> Option<bool> {
        let length = self.random.below(4) + 1;
        let mut next = self.add(gate.offset(0, 0, -4), "bridge_piece")?;
        for _ in 0..length {
            let (name, span, rise) = if self.random.next_bool() {
                ("bridge_piece", 4, 0)
            } else if self.random.next_bool() {
                ("bridge_steep_stairs", 4, 4)
            } else {
                ("bridge_gentle_stairs", 8, 4)
            };
            next = self.add(next.offset(0, 0, -span), name)?.offset(0, rise, 0);
        }
        if !self.ship && self.random.below(10 - depth) == 0 {
            let ship = next.offset(self.random.below(8) - 8, 0, self.random.below(10) - 70);
            self.add(ship, "ship")?;
            self.ship = true;
        } else if !self.branch(start, depth + 1, next.offset(-3, 1, -11), Branch::House)? {
            return Some(false);
        }
        self.add(next.offset(4, 0, 0).turn(2), "bridge_end")?;
        Some(true)
    }

    fn house(&mut self, start: usize, depth: i32, base: Anchor) -> Option<()> {
        self.add(base, "base_floor")?;
        let levels = self.random.below(3);
        if levels == 0 {
            self.add(base.offset(-1, 4, -1), "base_roof")?;
            return Some(());
        }
        self.add(base.offset(-1, 0, -1), "second_floor_2")?;
        let roof = if levels == 1 {
            self.add(base.offset(-2, 8, -2), "second_roof")?
        } else {
            self.add(base.offset(-2, 4, -2), "third_floor_2")?;
            self.add(base.offset(-3, 12, -3), "third_roof")?
        };
        self.branch(start, depth + 1, roof, Branch::Tower)?;
        Some(())
    }
}

pub(super) fn place(
    world: &mut impl World,
    random: &mut FeatureRandom,
    clip: &Bounds,
    placed: &Placed,
    overwrite: bool,
) {
    let laying = Laying {
        origin: placed.origin,
        mirror: Mirror::None,
        rotation: placed.rotation,
        pivot: [0; 2],
        clip,
        known_shape: false,
        whole: false,
        keep_jigsaws: false,
        palette: None,
        keep_water: true,
    };
    placed.template.get().place_with(
        world,
        random,
        &laying,
        None,
        |_, _, state| (overwrite || !state.data().is_air()).then_some(state),
        |world, random, name, pos @ [x, y, z]| {
            if !(world.bounds().min_y..=world.bounds().max_y).contains(&y) {
                return;
            }
            match name {
                "Chest" if world.block(x, y - 1, z).block() == block::CHEST.block() => {
                    let chest = Compound::new()
                        .with("LootTable", "minecraft:chests/end_city_treasure")
                        .with("LootTableSeed", random.next_i64());
                    world.set_block_entity([x, y - 1, z], "minecraft:chest", chest);
                }
                "Sentry" => {
                    let yaw = world.random().next_float() * 360.0;
                    let shulker = Compound::new()
                        .with("id", "minecraft:shulker")
                        .with("Motion", vec![Tag::Double(0.0); 3])
                        .with(
                            "Pos",
                            vec![
                                Tag::Double(x as f64 + 0.5),
                                Tag::Double(y as f64),
                                Tag::Double(z as f64 + 0.5),
                            ],
                        )
                        .with("Rotation", vec![Tag::Float(yaw), Tag::Float(0.0)])
                        .with("Health", 30.0f32)
                        .with("AttachFace", 0i8)
                        .with("Color", 16i8)
                        .with("Peek", 0i8);
                    world.add_entity(shulker);
                }
                "Elytra" => world.add_entity(frame(pos, placed.rotation)),
                _ => {}
            }
        },
    );
}

fn frame(pos @ [x, y, z]: [i32; 3], rotation: Rotation) -> Compound {
    let [dx, dz] = rotation.turn([0, 1], [0; 2]);
    let back =
        |n: i32, offset: i32| Tag::Double(f64::from(n) + 0.5 - f64::from(offset) * 15.0 / 32.0);
    Compound::new()
        .with("id", "minecraft:item_frame")
        .with("block_pos", Tag::int_array(pos))
        .with("Facing", [3i8, 4, 2, 5][rotation as usize])
        .with("Pos", vec![back(x, dx), back(y, 0), back(z, dz)])
        .with("Motion", vec![Tag::Double(0.0); 3])
        .with(
            "Rotation",
            vec![Tag::Float(rotation as u8 as f32 * 90.0), Tag::Float(0.0)],
        )
        .with(
            "Item",
            Compound::new()
                .with("id", "minecraft:elytra")
                .with("count", 1i32),
        )
        .with("ItemRotation", 0i8)
        .with("ItemDropChance", 1.0f32)
}
