//! How sculk charge walks, feeds veins, converts blocks and grows sensors.
//!
//! World generation runs a patch to the end while it decorates. A catalyst
//! runs the same walk a step per tick with [`LIVE`] rules. Checked against
//! `tools/feature-probe` for patches and `tools/spawn-probe` for catalysts.

use glowberry_data::{
    BlockState, Property, TagKey,
    block::{AIR, SCULK, SCULK_CATALYST, SCULK_SENSOR, SCULK_SHRIEKER, SCULK_VEIN, WATER},
    property::{
        CAN_SUMMON, DOWN, FENCE_EAST, FENCE_NORTH, FENCE_SOUTH, FENCE_WEST, UP, WATERLOGGED,
    },
    tags,
};
use serde_json::Value;

use crate::{
    block::{self, Direction},
    decoration::FeatureWorld,
    random::{Bits, FeatureRandom, Random},
};

/// The blocks charge walks over.
pub trait Ground {
    fn at(&self, pos: [i32; 3]) -> BlockState;
    fn put(&mut self, pos: [i32; 3], state: BlockState);
    /// Refresh the block's shape once decoration has finished.
    fn refresh(&mut self, _pos: [i32; 3]) {}
    /// Veins crept out from a block, or it turned into sculk.
    fn rustle(&mut self, _pos: [i32; 3]) {}
    /// A sensor or shrieker grew on this block of sculk.
    fn sprout(&mut self, _pos: [i32; 3], _state: BlockState) {}
    /// The last of a charge went here.
    fn fade(&mut self, _pos: [i32; 3]) {}
    /// Whether the chunks a charge here could touch are loaded. It waits if not.
    fn reaches(&self, _pos: [i32; 3]) -> bool {
        true
    }
}

impl<W: FeatureWorld> Ground for W {
    #[inline]
    fn at(&self, [x, y, z]: [i32; 3]) -> BlockState {
        self.block(x, y, z)
    }

    #[inline]
    fn put(&mut self, [x, y, z]: [i32; 3], state: BlockState) {
        self.set_block(x, y, z, state);
    }

    fn refresh(&mut self, [x, y, z]: [i32; 3]) {
        self.mark_post_processing(x, y, z);
    }
}

/// What differs between a generated patch and a catalyst.
pub struct Rules {
    replaceable: TagKey,
    /// What an attempt to grow a sensor or shrieker costs. Less charge than this
    /// grows one that often out of this many.
    growth: i32,
    /// Nothing grows closer than this to where the walk began, and charge fades
    /// at its slowest.
    calm: i32,
    /// One turn in this many with nothing to convert, charge on a vein halves and
    /// charge on sculk tries to grow something.
    idle: i32,
    /// One turn in this many with nowhere to grow, charge on sculk fades.
    fade: i32,
    /// Grown shriekers can call a warden.
    summons: bool,
    /// How far a walk strays from where it began.
    leash: Option<i32>,
    /// Charge with nowhere to go waits where it is, and charges that meet
    /// become one.
    lingers: bool,
}

pub(crate) const GENERATED: Rules = Rules {
    replaceable: tags::block::SCULK_REPLACEABLE_WORLD_GEN,
    growth: 50,
    calm: 1,
    idle: 5,
    fade: 10,
    summons: true,
    leash: Some(12),
    lingers: false,
};

pub const LIVE: Rules = Rules {
    replaceable: tags::block::SCULK_REPLACEABLE,
    growth: 10,
    calm: 4,
    idle: 10,
    fade: 5,
    summons: false,
    leash: None,
    lingers: true,
};

/// The most one charge can hold.
pub const MOST: i32 = 1000;

/// Charge fades at its fastest this far from where it began.
const FAR: i32 = 24;

fn has(state: BlockState, tag: TagKey) -> bool {
    tag.contains(state.block().0)
}

fn add(a: [i32; 3], b: [i32; 3]) -> [i32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn shuffle<T, B: Bits>(items: &mut [T], random: &mut Random<B>) {
    for i in (1..items.len()).rev() {
        let j = random.below(i as i32 + 1) as usize;
        items.swap(i, j);
    }
}

pub(crate) fn is_air_or_source_water(state: BlockState) -> bool {
    state.data().is_air() || state == WATER
}

#[inline]
const fn face_prop(face: Direction) -> Property<bool> {
    match face {
        Direction::Down => DOWN,
        Direction::Up => UP,
        Direction::North => FENCE_NORTH,
        Direction::South => FENCE_SOUTH,
        Direction::West => FENCE_WEST,
        Direction::East => FENCE_EAST,
    }
}

pub(crate) fn sculk_vein_with_face(existing: BlockState, face: Direction) -> Option<BlockState> {
    let prop = face_prop(face);
    if existing.block() == SCULK_VEIN.block() {
        if existing.get(prop) == Some(true) {
            return None;
        }
        existing.with(prop, true)
    } else if existing.data().is_replaceable()
        && (existing.data().fluid.is_empty() || existing.data().fluid == WATER.data().fluid)
    {
        SCULK_VEIN
            .with(prop, true)?
            .with(WATERLOGGED, existing.data().fluid == WATER.data().fluid)
    } else {
        None
    }
}

/// A worldgen sculk patch grown by running sculk spreader tendrils.
#[derive(Debug)]
pub struct SculkPatch {
    charge_count: i32,
    amount_per_charge: i32,
    spread_attempts: i32,
    growth_rounds: i32,
    spread_rounds: i32,
}

impl SculkPatch {
    pub fn parse(json: &Value) -> Self {
        Self {
            charge_count: json["charge_count"].as_i64().expect("charge_count") as i32,
            amount_per_charge: json["amount_per_charge"]
                .as_i64()
                .expect("amount_per_charge") as i32,
            spread_attempts: json["spread_attempts"].as_i64().expect("spread_attempts") as i32,
            growth_rounds: json["growth_rounds"].as_i64().expect("growth_rounds") as i32,
            spread_rounds: json["spread_rounds"].as_i64().expect("spread_rounds") as i32,
        }
    }

    pub fn place(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        origin: [i32; 3],
    ) -> bool {
        if !patch_can_start(level, origin) {
            return false;
        }
        let count = if self.amount_per_charge > 0 {
            self.charge_count.max(0) as usize
        } else {
            0
        };
        for round in 0..self.spread_rounds + self.growth_rounds {
            let mut charges = vec![Charge::new(origin, self.amount_per_charge); count];
            for _ in 0..self.spread_attempts {
                if charges.is_empty() {
                    break;
                }
                let convert = round < self.spread_rounds;
                advance(level, random, origin, &mut charges, &GENERATED, convert);
            }
        }
        true
    }
}

fn patch_can_start(level: &impl FeatureWorld, origin: [i32; 3]) -> bool {
    let here = level.block(origin[0], origin[1], origin[2]);
    if here.block() == SCULK.block() || here.block() == SCULK_VEIN.block() {
        return true;
    }
    if !is_air_or_source_water(here) {
        return false;
    }
    Direction::ALL.into_iter().any(|dir| {
        let [x, y, z] = add(origin, dir.offset());
        matches!(level.block(x, y, z).data().collision.boxes(), [bounds]
            if bounds.min == [0.0; 3] && bounds.max == [1.0; 3])
    })
}

/// The 18 face- and edge-adjacent offsets in `(z, y, x)` order, excluding the
/// origin and the 8 cube corners.
const STEP_OFFSETS: [[i32; 3]; 18] = [
    [0, -1, -1],
    [-1, 0, -1],
    [0, 0, -1],
    [1, 0, -1],
    [0, 1, -1],
    [-1, -1, 0],
    [0, -1, 0],
    [1, -1, 0],
    [-1, 0, 0],
    [1, 0, 0],
    [-1, 1, 0],
    [0, 1, 0],
    [1, 1, 0],
    [0, -1, 1],
    [-1, 0, 1],
    [0, 0, 1],
    [1, 0, 1],
    [0, 1, 1],
];

fn face_bit(dir: Direction) -> u8 {
    match dir {
        Direction::Down => 1 << 0,
        Direction::Up => 1 << 1,
        Direction::North => 1 << 2,
        Direction::South => 1 << 3,
        Direction::West => 1 << 4,
        Direction::East => 1 << 5,
    }
}

fn vein_mask(state: BlockState) -> u8 {
    if state.block() != SCULK_VEIN.block() {
        return 0;
    }
    let mut mask = 0;
    for dir in Direction::ALL {
        if state.get(face_prop(dir)) == Some(true) {
            mask |= face_bit(dir);
        }
    }
    mask
}

fn axis_direction(axis: usize, sign: i32) -> Direction {
    match (axis, sign > 0) {
        (0, false) => Direction::West,
        (0, true) => Direction::East,
        (1, false) => Direction::Down,
        (1, true) => Direction::Up,
        (_, false) => Direction::North,
        (_, true) => Direction::South,
    }
}

/// Whether a tendril can step from `from` to `to` without squeezing through two
/// closed faces. Orthogonal steps are always clear; diagonal steps are blocked
/// when both intervening cells have a sturdy face facing `from`.
pub(crate) fn step_is_clear(level: &impl Ground, from: [i32; 3], to: [i32; 3]) -> bool {
    let delta = [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
    let mut dirs = [Direction::Down; 2];
    let mut count = 0;
    for (axis, &step) in delta.iter().enumerate() {
        if step != 0 {
            if count == 2 {
                return false;
            }
            dirs[count] = axis_direction(axis, step);
            count += 1;
        }
    }
    if count < 2 {
        return true;
    }
    let blocked = |dir: Direction| {
        let mid = add(from, dir.offset());
        block::supports_on(level.at(mid), dir.opposite())
    };
    !(blocked(dirs[0]) && blocked(dirs[1]))
}

fn can_occupy_for_vein(state: BlockState) -> bool {
    state.block() == SCULK_VEIN.block()
        || (state.data().is_replaceable()
            && !tags::block::FIRE.contains(state.block().0)
            && (state.data().fluid.is_empty() || state.data().fluid == WATER.data().fluid))
}

fn attach_non_sculk_vein(level: &mut impl Ground, pos: [i32; 3], face: Direction) -> bool {
    let cur = level.at(pos);
    if !can_occupy_for_vein(cur) {
        return false;
    }
    let support_pos = add(pos, face.offset());
    let support = level.at(support_pos);
    if support.block() == SCULK.block() || support.block() == SCULK_CATALYST.block() {
        return false;
    }
    let support_face = face.opposite();
    if !block::supports_on(support, support_face)
        && !block::covers_face(support.data().collision.boxes(), support_face)
    {
        return false;
    }
    let Some(next) = sculk_vein_with_face(cur, face) else {
        return false;
    };
    level.put(pos, next);
    level.refresh(pos);
    true
}

/// Spreads one attached vein face outward in each perpendicular direction,
/// trying at most one placement per direction: same cell, same plane, or
/// wrapped around an open corner.
fn expand_vein_face(
    level: &mut impl Ground,
    pos: [i32; 3],
    face: Direction,
    source_faces: u8,
) -> bool {
    let mut grew = false;
    for dir in Direction::ALL {
        if dir == face || dir == face.opposite() || source_faces & face_bit(dir) != 0 {
            continue;
        }
        let along = add(pos, dir.offset());
        grew |= attach_non_sculk_vein(level, pos, dir)
            || attach_non_sculk_vein(level, along, face)
            // Wrap around the adjacent cell whenever its face towards `pos` is not
            // sturdy, so non-solid blocks such as dripleaf or water do not block
            // corner attachment.
            || (!block::supports_on(level.at(along), dir.opposite())
                && attach_non_sculk_vein(level, add(along, face.offset()), dir.opposite()));
    }
    grew
}

fn expand_around_sculk(level: &mut impl Ground, pos: [i32; 3]) -> bool {
    let mut grew = false;
    for face in Direction::ALL {
        grew |= expand_vein_face(level, pos, face, 0);
    }
    grew
}

fn expand_vein_all(level: &mut impl Ground, pos: [i32; 3], state: BlockState) -> bool {
    let source_faces = vein_mask(state);
    let mut grew = false;
    for face in Direction::ALL {
        if source_faces & face_bit(face) != 0 {
            grew |= expand_vein_face(level, pos, face, source_faces);
        }
    }
    grew
}

fn seed_initial_vein(level: &mut impl Ground, pos: [i32; 3]) -> bool {
    const SEED_ORDER: [Direction; 6] = [
        Direction::North,
        Direction::South,
        Direction::West,
        Direction::East,
        Direction::Down,
        Direction::Up,
    ];
    let mut grew = false;
    for face in SEED_ORDER {
        grew |= attach_non_sculk_vein(level, pos, face);
    }
    grew
}

fn restore_vein_faces(level: &mut impl Ground, pos: [i32; 3], mask: u8) -> bool {
    let mut state = level.at(pos);
    if !can_occupy_for_vein(state) {
        return false;
    }
    let mut changed = false;
    for dir in Direction::ALL {
        if (mask & face_bit(dir)) == 0 {
            continue;
        }
        let nb = add(pos, dir.offset());
        if !block::supports_on(level.at(nb), dir.opposite()) {
            continue;
        }
        if let Some(next) = sculk_vein_with_face(state, dir) {
            state = next;
            changed = true;
        }
    }
    if changed {
        level.put(pos, state);
    }
    changed
}

fn scrub_vein_on_sculk(level: &mut impl Ground, pos: [i32; 3], cur: BlockState) {
    if cur.block() != SCULK_VEIN.block() {
        return;
    }
    let mut updated = cur;
    let mut any_left = false;
    for dir in Direction::ALL {
        let prop = face_prop(dir);
        if cur.get(prop) != Some(true) {
            continue;
        }
        let nb = add(pos, dir.offset());
        if level.at(nb).block() == SCULK.block() {
            updated = updated
                .with(prop, false)
                .expect("sculk_vein has direction property");
        } else {
            any_left = true;
        }
    }
    if any_left {
        level.put(pos, updated);
    } else {
        let replacement = if cur.get(WATERLOGGED) == Some(true) {
            WATER
        } else {
            AIR
        };
        level.put(pos, replacement);
    }
}

fn vein_touches_replaceable(level: &impl Ground, pos: [i32; 3], state: BlockState) -> bool {
    for dir in Direction::ALL {
        if state.get(face_prop(dir)) != Some(true) {
            continue;
        }
        let nb = add(pos, dir.offset());
        if has(level.at(nb), tags::block::SCULK_REPLACEABLE) {
            return true;
        }
    }
    false
}

fn pick_next_step(
    level: &impl Ground,
    pos: [i32; 3],
    origin: [i32; 3],
    random: &mut Random<impl Bits>,
    rules: &Rules,
) -> Option<[i32; 3]> {
    let mut offsets = STEP_OFFSETS;
    shuffle(&mut offsets, random);
    let mut fallback = None;

    for off in offsets {
        let cand = add(pos, off);
        let (dx, dz) = (cand[0] - origin[0], cand[2] - origin[2]);
        let strayed = rules
            .leash
            .is_some_and(|leash| dx * dx + dz * dz > leash * leash);
        if strayed || !step_is_clear(level, pos, cand) {
            continue;
        }
        let state = level.at(cand);
        if state.block() == SCULK_VEIN.block() {
            if vein_touches_replaceable(level, cand, state) {
                return Some(cand);
            }
            fallback = Some(cand);
        } else if state.block() == SCULK.block() {
            fallback = Some(cand);
        }
    }
    fallback
}

/// Charge on sculk tries to grow a sensor or shrieker on top. With no room it
/// fades instead, faster the further it is from where it began. Returns the
/// charge left.
pub(crate) fn feed_sculk(
    level: &mut impl Ground,
    random: &mut Random<impl Bits>,
    pos: [i32; 3],
    origin: [i32; 3],
    charge: i32,
    rules: &Rules,
) -> i32 {
    if random.below(rules.idle) != 0 {
        return charge;
    }
    let above = add(pos, [0, 1, 0]);
    let far = (0..3)
        .map(|axis| (f64::from(pos[axis]) - f64::from(origin[axis])).powi(2))
        .sum::<f64>()
        .sqrt();
    if far >= rules.calm.into() && has_room(level, pos) {
        if random.below(rules.growth) < charge {
            let grown = if random.below(11) == 0 {
                SCULK_SHRIEKER.with(CAN_SUMMON, rules.summons)
            } else {
                Some(SCULK_SENSOR)
            };
            let grown = grown
                .and_then(|state| state.with(WATERLOGGED, level.at(above) == WATER))
                .expect("both blocks hold water");
            level.put(above, grown);
            level.sprout(pos, grown);
        }
        return (charge - rules.growth).max(0);
    }
    if random.below(rules.fade) != 0 {
        return charge;
    }
    let share = (far - f64::from(rules.calm)) / f64::from(FAR - rules.calm);
    let share = share.clamp(0.0, 1.0);
    let lost = (f64::from(charge) * 0.5 * share * share) as i32;
    charge - lost.max(1)
}

/// Whether the cell above a block of sculk is free with at most two sensors or
/// shriekers around it.
fn has_room(level: &impl Ground, [x, y, z]: [i32; 3]) -> bool {
    if !is_air_or_source_water(level.at([x, y + 1, z])) {
        return false;
    }
    let mut found = 0;
    for dz in -4..=4 {
        for dy in 0..=2 {
            for dx in -4..=4 {
                let near = level.at([x + dx, y + dy, z + dz]);
                found += i32::from(has(near, tags::block::SCULK_GROWTH_INHIBITORS));
                if found > 2 {
                    return false;
                }
            }
        }
    }
    true
}

/// Charge on a vein turns one block behind it into sculk, or dwindles.
fn feed_vein(
    level: &mut impl Ground,
    random: &mut Random<impl Bits>,
    pos: [i32; 3],
    vein: BlockState,
    charge: i32,
    rules: &Rules,
    convert: bool,
) -> i32 {
    if convert {
        let mut dirs = Direction::ALL;
        shuffle(&mut dirs, random);
        for dir in dirs {
            let target = add(pos, dir.offset());
            if vein.get(face_prop(dir)) != Some(true) || !has(level.at(target), rules.replaceable) {
                continue;
            }
            level.put(target, SCULK);
            expand_around_sculk(level, target);
            level.rustle(target);
            for side in Direction::ALL {
                let beside = add(target, side.offset());
                if beside != pos {
                    let state = level.at(beside);
                    scrub_vein_on_sculk(level, beside, state);
                }
            }
            return charge - 1;
        }
    }
    if random.below(rules.idle) == 0 {
        charge / 2
    } else {
        charge
    }
}

/// One lot of charge on its walk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Charge {
    pub pos: [i32; 3],
    pub amount: i32,
    /// Turns until it acts again.
    pub wait: i32,
    /// Turns it has left away from sculk and veins.
    pub grace: i32,
    /// The vein faces it found when it stepped here, one bit each in the order
    /// of [`Direction::ALL`]. Another walk may have scrubbed them off since.
    pub faces: Option<u8>,
}

impl Charge {
    pub fn new(pos: [i32; 3], amount: i32) -> Self {
        Self {
            pos,
            amount,
            wait: 0,
            grace: 1,
            faces: None,
        }
    }
}

/// Gives each charge its turn. Those that are spent drop out.
pub fn advance(
    level: &mut impl Ground,
    random: &mut Random<impl Bits>,
    origin: [i32; 3],
    charges: &mut Vec<Charge>,
    rules: &Rules,
    convert: bool,
) {
    let mut kept = 0;
    for turn in 0..charges.len() {
        let mut charge = charges[turn];
        if level.reaches(charge.pos) {
            if charge.wait > 0 {
                charge.wait -= 1;
            } else if !take_turn(level, random, origin, &mut charge, rules, convert) {
                level.fade(charge.pos);
                continue;
            }
        }
        let met = charges[..kept].iter_mut().find(|other| {
            rules.lingers && other.pos == charge.pos && other.amount + charge.amount <= MOST
        });
        if let Some(other) = met {
            other.amount += charge.amount;
            other.wait = other.wait.min(charge.wait);
        } else {
            charges[kept] = charge;
            kept += 1;
        }
    }
    charges.truncate(kept);
}

/// Returns whether any charge is left.
fn take_turn(
    level: &mut impl Ground,
    random: &mut Random<impl Bits>,
    origin: [i32; 3],
    charge: &mut Charge,
    rules: &Rules,
    convert: bool,
) -> bool {
    let pos = charge.pos;
    let state = level.at(pos);
    let grew = match charge.faces {
        // Another walk scrubbed the vein from under this one.
        Some(faces) if faces != 0 && !is_sculk(state) => restore_vein_faces(level, pos, faces),
        _ if !convert => false,
        None if !is_sculk(state) => seed_initial_vein(level, pos),
        _ if state.block() == SCULK_VEIN.block() => expand_vein_all(level, pos, state),
        _ => expand_around_sculk(level, pos),
    };
    if grew && convert {
        level.rustle(pos);
    }

    let state = level.at(pos);
    charge.amount = if state.block() == SCULK.block() {
        feed_sculk(level, random, pos, origin, charge.amount, rules)
    } else if state.block() == SCULK_VEIN.block() {
        feed_vein(level, random, pos, state, charge.amount, rules, convert)
    } else if charge.grace > 0 {
        charge.amount
    } else {
        0
    };
    let next = (charge.amount > 0)
        .then(|| pick_next_step(level, pos, origin, random, rules))
        .flatten();
    // The vein as it was before it fed, so that a face the new sculk grew back
    // onto it goes too.
    if state.block() == SCULK_VEIN.block() {
        scrub_vein_on_sculk(level, pos, state);
    }
    if charge.amount <= 0 || next.is_none() && !rules.lingers {
        return false;
    }
    charge.pos = next.unwrap_or(pos);
    let here = if next.is_some() {
        level.at(charge.pos)
    } else {
        state
    };
    if is_sculk(here) {
        charge.faces = Some(vein_mask(here));
    }
    charge.grace = if is_sculk(state) {
        1
    } else {
        (charge.grace - 1).max(0)
    };
    charge.wait = 1;
    true
}

fn is_sculk(state: BlockState) -> bool {
    state.block() == SCULK.block() || state.block() == SCULK_VEIN.block()
}
