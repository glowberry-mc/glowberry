use super::{Growth, NEIGHBOURS, java_shuffle, vine};
use crate::{
    block::{Blocks, Direction, is_water, supports_on},
    decoration::FeatureWorld,
    feature::{Placed, Registries},
    provider::StateProvider,
    random::FeatureRandom,
    value::IntProvider,
};
use glowberry_data::{
    BlockState,
    block::{
        COCOA, CREAKING_HEART, PALE_HANGING_MOSS, PALE_MOSS_CARPET, PALE_OAK_LOG, SHELF_MUSHROOM,
    },
};
use serde_json::Value;

#[derive(Debug)]
pub(super) enum ExtraDecorator {
    LeafVine(f32),
    Cocoa(f32),
    CreakingHeart(f32),
    PaleMoss {
        ground_chance: f32,
        ground: Box<PaleGround>,
        leaves: f32,
        trunk: f32,
    },
    ShelfMushroom(f32),
    Podzol(StateProvider),
    AttachedToLeaves {
        probability: f32,
        directions: Box<[Direction]>,
        provider: StateProvider,
        exclusion_xz: i32,
        exclusion_y: i32,
        empty: i32,
    },
}

impl ExtraDecorator {
    pub(super) fn uses_canopy(&self) -> bool {
        matches!(
            self,
            Self::LeafVine(_) | Self::AttachedToLeaves { .. } | Self::PaleMoss { .. }
        )
    }

    pub(super) fn parse(kind: &str, json: &Value, registries: &Registries<'_>) -> Option<Self> {
        let chance = |key: &str| json[key].as_f64().expect("decorator probability") as f32;
        let int = |key: &str| json[key].as_i64().expect("decorator distance") as i32;
        Some(match kind {
            "minecraft:leave_vine" => Self::LeafVine(chance("probability")),
            "minecraft:cocoa" => Self::Cocoa(chance("probability")),
            "minecraft:creaking_heart" => Self::CreakingHeart(chance("probability")),
            "minecraft:pale_moss" => Self::PaleMoss {
                ground_chance: chance("ground_probability"),
                ground: Box::new(PaleGround::parse(registries)),
                leaves: chance("leaves_probability"),
                trunk: chance("trunk_probability"),
            },
            "minecraft:shelf_mushroom" => Self::ShelfMushroom(chance("probability")),
            "minecraft:alter_ground" => Self::Podzol(registries.provider(&json["provider"])),
            "minecraft:attached_to_leaves" => Self::AttachedToLeaves {
                probability: chance("probability"),
                directions: json["directions"]
                    .as_array()
                    .expect("directions")
                    .iter()
                    .map(|d| Direction::parse(d.as_str().expect("direction")))
                    .collect(),
                provider: registries.provider(&json["block_provider"]),
                exclusion_xz: int("exclusion_radius_xz"),
                exclusion_y: int("exclusion_radius_y"),
                empty: int("required_empty_blocks"),
            },
            _ => return None,
        })
    }

    pub(super) fn place(
        &self,
        growth: &mut Growth<'_, impl FeatureWorld>,
        random: &mut FeatureRandom,
        _origin: [i32; 3],
    ) {
        match self {
            Self::LeafVine(chance) => {
                let mut leaves: Vec<_> = growth.leaves.iter().collect();
                leaves.sort_by_key(|pos| pos[1]);
                for pos in leaves {
                    for side in [
                        Direction::West,
                        Direction::East,
                        Direction::North,
                        Direction::South,
                    ] {
                        if random.next_f32() >= *chance {
                            continue;
                        }
                        let [x, y, z] = offset(pos, side, 1);
                        for dy in 0..5 {
                            let pos = [x, y - dy, z];
                            if !growth.get(pos).data().is_air() {
                                break;
                            }
                            growth.set(pos, vine(side.opposite()));
                        }
                    }
                }
            }
            Self::Cocoa(chance) => {
                if random.next_f32() >= *chance {
                    return;
                }
                let mut logs: Vec<_> = growth.logs.iter().collect();
                logs.sort_by_key(|pos| pos[1]);
                let Some(low) = logs.first().map(|pos| pos[1]) else {
                    return;
                };
                for pos in logs.into_iter().take_while(|pos| pos[1] - low <= 2) {
                    for side in Direction::HORIZONTAL {
                        if random.next_f32() > 0.25 {
                            continue;
                        }
                        let at = offset(pos, side.opposite(), 1);
                        if growth.get(at).data().is_air() {
                            let age = ["0", "1", "2"][random.below(3) as usize];
                            growth.set(
                                at,
                                COCOA
                                    .with_str("age", age)
                                    .unwrap()
                                    .with_str("facing", side.name())
                                    .unwrap(),
                            );
                        }
                    }
                }
            }
            Self::CreakingHeart(chance) => {
                if random.next_f32() >= *chance {
                    return;
                }
                let mut source: Vec<_> = growth.logs.iter().collect();
                source.sort_by_key(|pos| pos[1]);
                java_shuffle(&mut source, random);
                for [x, y, z] in source {
                    if NEIGHBOURS.into_iter().all(|[dx, dy, dz]| {
                        growth.get([x + dx, y + dy, z + dz]).block() == PALE_OAK_LOG.block()
                    }) {
                        growth.set(
                            [x, y, z],
                            CREAKING_HEART
                                .with_str("natural", "true")
                                .unwrap()
                                .with_str("creaking_heart_state", "dormant")
                                .unwrap(),
                        );
                        break;
                    }
                }
            }
            Self::PaleMoss {
                ground_chance,
                ground,
                leaves,
                trunk,
            } => {
                let mut logs: Vec<_> = growth.logs.iter().collect();
                logs.sort_by_key(|pos| pos[1]);
                if let Some(lowest) = logs.first().map(|pos| pos[1]) {
                    let mut ground_order = logs.clone();
                    java_shuffle(&mut ground_order, random);
                    if random.next_f32() < *ground_chance
                        && let Some(pos) = ground_order.into_iter().find(|pos| pos[1] == lowest)
                    {
                        ground.place(growth.level, random, offset(pos, Direction::Up, 1));
                    }
                }
                for pos in logs {
                    if random.next_f32() < *trunk {
                        pale_moss(growth, random, offset(pos, Direction::Down, 1));
                    }
                }
                let mut canopy: Vec<_> = growth.leaves.iter().collect();
                canopy.sort_by_key(|pos| pos[1]);
                for pos in canopy {
                    if random.next_f32() < *leaves {
                        pale_moss(growth, random, offset(pos, Direction::Down, 1));
                    }
                }
            }
            Self::ShelfMushroom(chance) => {
                if random.next_f32() >= *chance {
                    return;
                }
                let mut logs: Vec<_> = growth.logs.iter().collect();
                logs.sort_by_key(|pos| pos[1]);
                if growth.fallen {
                    // A fallen tree's logs each try the two sides across
                    // their axis, wherever they lie relative to the stump.
                    for log in logs {
                        let sides = match growth.get(log).get_str("axis") {
                            Some("x") => [Direction::North, Direction::South],
                            _ => [Direction::East, Direction::West],
                        };
                        for side in sides {
                            if random.next_f32() >= 0.25 {
                                continue;
                            }
                            let at = offset(log, side, 1);
                            let crowded = [at, log].into_iter().any(|centre| {
                                Direction::HORIZONTAL
                                    .into_iter()
                                    .any(|face| is_shelf(growth, offset(centre, face, 1)))
                            });
                            if shelf_has_room(growth, at) && !crowded {
                                place_shelf(growth, random, at, side);
                            }
                        }
                    }
                    return;
                }
                let Some(lowest) = logs.first().map(|pos| pos[1]) else {
                    return;
                };
                let first = random.below(4) as usize;
                for log in logs
                    .into_iter()
                    .filter(|pos| (1..=4).contains(&(pos[1] - lowest)))
                {
                    for side in [
                        Direction::HORIZONTAL[first],
                        Direction::HORIZONTAL[(first + 1) % 4],
                    ] {
                        if random.next_f32() >= 0.25 {
                            continue;
                        }
                        let at = offset(log, side, 1);
                        if !shelf_has_room(growth, at)
                            || is_shelf(growth, offset(at, Direction::Down, 1))
                        {
                            continue;
                        }
                        place_shelf(growth, random, at, side);
                        break;
                    }
                }
            }
            Self::Podzol(provider) => {
                let mut logs: Vec<_> = growth.logs.iter().collect();
                logs.sort_by_key(|pos| pos[1]);
                let Some(lowest) = logs.first().map(|pos| pos[1]) else {
                    return;
                };
                for [x, y, z] in logs.into_iter().take_while(|pos| pos[1] == lowest) {
                    for [dx, dz] in [[-1, -1], [2, -1], [-1, 2], [2, 2]] {
                        podzol_circle(growth, random, provider, [x + dx, y, z + dz]);
                    }
                    for _ in 0..5 {
                        let roll = random.below(64);
                        let (dx, dz) = (roll % 8, roll / 8);
                        if dx == 0 || dx == 7 || dz == 0 || dz == 7 {
                            podzol_circle(growth, random, provider, [x - 3 + dx, y, z - 3 + dz]);
                        }
                    }
                }
            }
            Self::AttachedToLeaves {
                probability,
                directions,
                provider,
                exclusion_xz,
                exclusion_y,
                empty,
            } => {
                let mut leaves: Vec<_> = growth.leaves.iter().collect();
                leaves.sort_by_key(|pos| pos[1]);
                java_shuffle(&mut leaves, random);
                let mut placed = Vec::<[i32; 3]>::new();
                for leaf in leaves {
                    let direction = directions[random.below(directions.len() as i32) as usize];
                    let at = offset(leaf, direction, 1);
                    if placed.iter().any(|other| {
                        (at[0] - other[0]).abs() <= *exclusion_xz
                            && (at[1] - other[1]).abs() <= *exclusion_y
                            && (at[2] - other[2]).abs() <= *exclusion_xz
                    }) || random.next_f32() >= *probability
                        || !(1..=*empty).all(|distance| {
                            growth
                                .get(offset(leaf, direction, distance))
                                .data()
                                .is_air()
                        })
                    {
                        continue;
                    }
                    if let Some(state) = provider.pick(growth.level, random, at) {
                        growth.set(at, state);
                        placed.push(at);
                    }
                }
            }
        }
    }
}

/// Whether a shelf mushroom may go here: it can replace ground cover, but
/// refuses water in its own block or beside it.
fn shelf_has_room(growth: &Growth<'_, impl FeatureWorld>, at: [i32; 3]) -> bool {
    let state = growth.get(at);
    state.data().is_replaceable()
        && !is_water(state)
        && !Direction::HORIZONTAL
            .into_iter()
            .any(|face| is_water(growth.get(offset(at, face, 1))))
}

fn is_shelf(growth: &Growth<'_, impl FeatureWorld>, at: [i32; 3]) -> bool {
    growth.get(at).block() == SHELF_MUSHROOM.block()
}

/// Puts a shelf mushroom of either age on the `side` of its log.
fn place_shelf(
    growth: &mut Growth<'_, impl FeatureWorld>,
    random: &mut FeatureRandom,
    at: [i32; 3],
    side: Direction,
) {
    let age = if random.below(2) == 0 { "0" } else { "1" };
    growth.set(
        at,
        SHELF_MUSHROOM
            .with_str("age", age)
            .unwrap()
            .with_str("facing", side.name())
            .unwrap(),
    );
}

fn podzol_circle(
    growth: &mut Growth<'_, impl FeatureWorld>,
    random: &mut FeatureRandom,
    provider: &StateProvider,
    [x, y, z]: [i32; 3],
) {
    use std::sync::OnceLock;
    static DIRT: OnceLock<Blocks> = OnceLock::new();
    let dirt = DIRT.get_or_init(|| Blocks::tag("minecraft:beneath_tree_podzol_replaceable"));
    for dx in -2i32..=2 {
        for dz in -2i32..=2 {
            if dx.abs() == 2 && dz.abs() == 2 {
                continue;
            }
            for dy in (-3..=2).rev() {
                let at = [x + dx, y + dy, z + dz];
                let old = growth.get(at);
                if dirt.contains(old) {
                    if let Some(state) = provider.pick(growth.level, random, at) {
                        growth.set(at, state);
                    }
                    break;
                }
                if dy < 0 && !old.data().is_air() {
                    break;
                }
            }
        }
    }
}

pub(super) fn offset(pos: [i32; 3], direction: Direction, distance: i32) -> [i32; 3] {
    let [dx, dy, dz] = direction.offset();
    [
        pos[0] + dx * distance,
        pos[1] + dy * distance,
        pos[2] + dz * distance,
    ]
}

fn pale_moss(
    growth: &mut Growth<'_, impl FeatureWorld>,
    random: &mut FeatureRandom,
    mut pos: [i32; 3],
) {
    if !growth.get(pos).data().is_air() {
        return;
    }
    loop {
        let below = offset(pos, Direction::Down, 1);
        let continues = growth.get(below).data().is_air() && random.next_f32() > 0.5;
        growth.set(
            pos,
            PALE_HANGING_MOSS
                .with_str("tip", if continues { "false" } else { "true" })
                .unwrap(),
        );
        if !continues {
            break;
        }
        pos = below;
    }
}

/// The configured pale moss patch used from a pale oak's base. It replaces a
/// single layer of ground and plants vegetation in hash bucket order.
#[derive(Debug)]
pub(super) struct PaleGround {
    radius: IntProvider,
    range: i32,
    edge_chance: f32,
    plant_chance: f32,
    replaceable: Blocks,
    ground: BlockState,
    plant: Placed,
}

impl PaleGround {
    fn parse(registries: &Registries<'_>) -> Self {
        let json = &registries.features["minecraft:pale_moss_patch"];
        Self {
            radius: IntProvider::parse(&json["xz_radius"]),
            range: json["vertical_range"]
                .as_i64()
                .expect("patch vertical range") as i32,
            edge_chance: json["extra_edge_column_chance"]
                .as_f64()
                .expect("patch edge chance") as f32,
            plant_chance: json["vegetation_chance"]
                .as_f64()
                .expect("patch vegetation chance") as f32,
            replaceable: Blocks::parse(&json["replaceable"]),
            ground: crate::block::state(&json["ground_state"]),
            plant: Placed::parse(&json["vegetation_feature"], registries),
        }
    }

    fn place(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        [x, y, z]: [i32; 3],
    ) {
        let rx = self.radius.sample(random) + 1;
        let rz = self.radius.sample(random) + 1;
        let mut columns = super::JavaSet::default();
        for dx in -rx..=rx {
            for dz in -rz..=rz {
                let (edge_x, edge_z) = (dx.abs() == rx, dz.abs() == rz);
                if edge_x && edge_z || (edge_x || edge_z) && random.next_f32() >= self.edge_chance {
                    continue;
                }
                let (x, z) = (x + dx, z + dz);
                let mut surface = y;
                for _ in 0..self.range {
                    if !level.block(x, surface, z).data().is_air() {
                        break;
                    }
                    surface -= 1;
                }
                for _ in 0..self.range {
                    if level.block(x, surface, z).data().is_air() {
                        break;
                    }
                    surface += 1;
                }
                let ground = level.block(x, surface - 1, z);
                if !level.block(x, surface, z).data().is_air()
                    || !supports_on(ground, Direction::Up)
                    || (ground.block() != self.ground.block() && !self.replaceable.contains(ground))
                {
                    continue;
                }
                if ground.block() != self.ground.block() {
                    level.set_block(x, surface - 1, z, self.ground);
                }
                columns.insert([x, surface - 1, z]);
            }
        }
        for [x, y, z] in columns.iter() {
            if random.next_f32() < self.plant_chance {
                let at = [x, y + 1, z];
                if self.plant.place(level, random, at, &|_, _| true)
                    && level.block(x, y + 1, z).block() == PALE_MOSS_CARPET.block()
                {
                    shape_pale_carpet(level, at);
                }
            }
        }
    }
}

fn shape_pale_carpet(level: &mut impl FeatureWorld, at: [i32; 3]) {
    let [x, y, z] = at;
    let mut base = PALE_MOSS_CARPET;
    let mut top = PALE_MOSS_CARPET.with_str("bottom", "false").unwrap();
    let room_above = level.block(x, y + 1, z).data().is_air();
    let mut tall = false;
    for side in Direction::HORIZONTAL {
        let [sx, sy, sz] = offset(at, side, 1);
        let faces = side.opposite();
        if !supports_on(level.block(sx, sy, sz), faces) {
            continue;
        }
        let reaches_up = room_above && supports_on(level.block(sx, sy + 1, sz), faces);
        if reaches_up {
            top = top.with_str(side.name(), "low").unwrap();
            tall = true;
        }
        base = base
            .with_str(side.name(), if reaches_up { "tall" } else { "low" })
            .unwrap();
    }
    level.set_block(x, y, z, base);
    if tall {
        level.set_block(x, y + 1, z, top);
    }
}
