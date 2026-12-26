//! Structure templates: fixed arrangements of blocks with the save data
//! and entities they carry.
//!
//! The structure image keeps the template index separate from the blocks,
//! save data and entities loaded for placement.
//!
//! How vanilla lays one down was read off `tools/structure-probe place`
//! traces:
//!
//! - A template with several palettes picks one with a random seeded from
//!   the block its first block lands on.
//! - Blocks are set in the file's order, each turned with the template,
//!   and only inside the box being placed: the chunk being decorated.
//! - A block with save data gets it once set. A container draws a long
//!   from the decoration's random, which seeds its loot table if the
//!   template names one and is thrown away if not.
//! - A block that can hold water, set where a water source was, holds
//!   that water and asks for a fluid tick.
//! - Water then spreads into the blocks just set that can hold it and
//!   don't: each takes it from a source above or beside it, a block
//!   holding water included, round after round until none does.
//! - Every face between a block just set and one that wasn't is then
//!   gone over, faces across z first, then y, then x: the block inside
//!   is told about the one outside, then the one outside about it.
//! - Every block just set is then told about its six neighbours, in the
//!   file's order.
//! - Entities come next, turned about the middle of the pivot block. On
//!   peaceful a hostile one is left out.
//! - Structure blocks in data mode are never set. Each is handed to the
//!   piece afterwards as a marker, by its `metadata`.
//! - A jigsaw block is set with the rest and, once the template has
//!   settled, replaced by the `final_state` its save data names.
//! - A piece's processors see each block as the file holds it and where it
//!   lands; the flip and the turn come after them.
//!
//! An ocean ruin's template is worn down first ([`Decay`]). The probe
//! printed the piece's processors as their own JSON and recorded what they
//! drew; the rest was fitted to which blocks its traces set:
//!
//! - Each block survives if a random seeded from where it lands draws a
//!   float no higher than the piece's integrity. Air and structure blocks
//!   are dropped whatever they draw, though a marker is still handed on.
//! - The survivors of the whole template, in the file's order, are
//!   shuffled with a random the world seed makes at the template's
//!   origin. The first few that are the ruin's loose block (gravel, or
//!   sand in warm seas) become its suspicious kind, with a loot table and
//!   a seed that is the first long of the random seeded from the block.

use glowberry_data::{BlockId, BlockState, block};
use glowberry_features::{block::Direction, random::FeatureRandom};
use glowberry_nbt::{Compound, Limits, Tag, read_disk_compound_slice};
use glowberry_terrain::random::{Legacy, Rng, hash};

use crate::{
    World,
    bake::{self, Payload, TemplateBlock},
    shape::{AROUND, dry_wall},
    spawn,
    start::Bounds,
    transform::{Mirror, Rotation, hanging},
};

/// A template's dimensions and the id of its placement records.
#[derive(Clone, Copy, Debug)]
pub struct Template {
    pub size: [u8; 3],
    id: TemplateId,
}

/// An index into the content image's template directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TemplateId(pub(crate) u16);

/// The template with this namespaced id.
pub fn find(id: &str) -> Option<TemplateId> {
    bake::find(id).map(|index| TemplateId(u16::try_from(index).expect("a template index")))
}

/// As [`find`], for ids this crate names itself.
pub fn known(id: &str) -> TemplateId {
    find(id).unwrap_or_else(|| panic!("no template {id}"))
}

impl TemplateId {
    pub fn all() -> impl Iterator<Item = Self> {
        (0..bake::templates_len() as u16).map(Self)
    }

    /// The template's namespaced id.
    pub fn name(self) -> &'static str {
        bake::name(usize::from(self.0))
    }

    pub fn get(self) -> Template {
        Template {
            size: bake::size(usize::from(self.0)),
            id: self,
        }
    }

    pub(crate) fn connectors(self) -> &'static [crate::pieces::jigsaw::Connector] {
        bake::connectors(usize::from(self.0))
    }
}

impl Template {
    /// The box the template fills once turned about `pivot` and moved so
    /// that its first block is at `origin`.
    pub fn bounds(&self, origin: [i32; 3], rotation: Rotation, pivot: [i32; 2]) -> Bounds {
        self.bounds_flipped(origin, Mirror::None, rotation, pivot)
    }

    /// As [`Self::bounds`], for a template flipped before it is turned.
    pub fn bounds_flipped(
        &self,
        origin: [i32; 3],
        mirror: Mirror,
        rotation: Rotation,
        pivot: [i32; 2],
    ) -> Bounds {
        let far = self.size.map(|side| i32::from(side) - 1);
        let [x1, z1] = rotation.turn(mirror.flip([0, 0]), pivot);
        let [x2, z2] = rotation.turn(mirror.flip([far[0], far[2]]), pivot);
        Bounds::spanning([x1, 0, z1], [x2, far[1], z2]).moved(origin)
    }
}

/// How a ruin's template is worn down on its way into the world.
#[derive(Clone, Copy, Debug)]
pub struct Decay {
    /// The share of blocks that survive.
    pub integrity: f32,
    /// The loose block a few of which hold something to brush out.
    pub loose: BlockState,
    /// What those few become.
    pub suspicious: BlockState,
    /// The loot table they are given.
    pub loot: &'static str,
    /// How many there are at most.
    pub limit: usize,
}

/// What becomes of one block of a decaying template.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Fate {
    Gone,
    #[default]
    Kept,
    Suspicious,
}

/// A block of a template as its file holds it.
pub(crate) struct Record<'a> {
    pub at: [i32; 3],
    pub state: BlockState,
    pub nbt: Option<&'a [u8]>,
    pub fate: Fate,
}

/// An entity of a template as its file holds it.
pub(crate) struct Resident<'a> {
    pub point: [f64; 3],
    pub block: [i32; 3],
    pub nbt: &'a [u8],
}

/// Where a template goes: its first block at `origin`, flipped, then
/// turned about `pivot`, and only what falls inside `clip`.
pub struct Laying<'a> {
    pub origin: [i32; 3],
    pub mirror: Mirror,
    pub rotation: Rotation,
    pub pivot: [i32; 2],
    pub clip: &'a Bounds,
    pub known_shape: bool,
    pub keep_water: bool,
    /// Whether the template goes down as its file has it, with the air and
    /// the jigsaw and structure blocks a structure does without.
    pub whole: bool,
    /// Whether jigsaw blocks stay as they are instead of turning into what
    /// they name, for a template that isn't whole.
    pub keep_jigsaws: bool,
    /// Which of its palettes to use, or `None` to go by where it is laid.
    pub palette: Option<usize>,
}

impl Laying<'_> {
    /// Where a block of the template lands in the world.
    pub fn block(&self, [x, y, z]: [i32; 3]) -> [i32; 3] {
        let [x, z] = self.rotation.turn(self.mirror.flip([x, z]), self.pivot);
        [self.origin[0] + x, self.origin[1] + y, self.origin[2] + z]
    }

    /// Where a point of the template lands: turned about the middle of the
    /// pivot block.
    pub(crate) fn point(&self, [x, y, z]: [f64; 3]) -> [f64; 3] {
        let [pivot_x, pivot_z] = self.pivot.map(f64::from);
        let [x, z] = match self.mirror {
            Mirror::None => [x, z],
            Mirror::LeftRight => [x, 1.0 - z],
            Mirror::FrontBack => [1.0 - x, z],
        };
        let [x, z] = match self.rotation {
            Rotation::None => [x, z],
            Rotation::Quarter => [pivot_x + pivot_z + 1.0 - z, pivot_z - pivot_x + x],
            Rotation::Half => [2.0 * pivot_x + 1.0 - x, 2.0 * pivot_z + 1.0 - z],
            Rotation::ThreeQuarters => [pivot_x - pivot_z + z, pivot_x + pivot_z + 1.0 - x],
        };
        [
            f64::from(self.origin[0]) + x,
            f64::from(self.origin[1]) + y,
            f64::from(self.origin[2]) + z,
        ]
    }
}

fn decode(nbt: &[u8]) -> Compound {
    read_disk_compound_slice(&mut &nbt[..], Limits::unlimited()).expect("baked from valid NBT")
}

/// A block state as text names it: an id, then any properties in square
/// brackets.
fn parse_state(text: &str) -> Option<BlockState> {
    let (name, properties) = match text.split_once('[') {
        Some((name, rest)) => (name, rest.strip_suffix(']')?),
        None => (text, ""),
    };
    let mut state = BlockId::from_name(name)?.default_state();
    for property in properties
        .split(',')
        .filter(|property| !property.is_empty())
    {
        let (key, value) = property.split_once('=')?;
        state = state.with_str(key, value)?;
    }
    Some(state)
}

pub(crate) fn connector_state(nbt: &[u8]) -> Option<BlockState> {
    parse_state(decode(nbt).str("final_state")?)
}

/// Whether a block's save data can name a loot table: vanilla draws a seed
/// for each of these as a template sets it.
fn holds_loot(state: BlockState) -> bool {
    let name = state.block().name();
    matches!(
        name,
        "minecraft:chest"
            | "minecraft:trapped_chest"
            | "minecraft:barrel"
            | "minecraft:decorated_pot"
            | "minecraft:dispenser"
            | "minecraft:dropper"
            | "minecraft:hopper"
    ) || name.ends_with("copper_chest")
        || name.ends_with("shulker_box")
}

/// A state holding water, if it can. A double slab has the property and
/// no room for water.
fn flooded(state: BlockState) -> Option<BlockState> {
    let wet = state.with_str("waterlogged", "true")?;
    (state.get_str("type") != Some("double")).then(|| wet.with_str("lit", "false").unwrap_or(wet))
}

/// Spreads water into the blocks a template has just set that can hold
/// it, from sources above and beside them that weren't in the template. Its
/// own water has to be sorted.
fn soak(world: &mut impl World, placed: &[[i32; 3]], authored_water: &[[i32; 3]]) {
    let water = block::WATER.data().fluid;
    let sides = [
        Direction::Up,
        Direction::North,
        Direction::East,
        Direction::South,
        Direction::West,
    ];
    let mut dry: Vec<([i32; 3], BlockState)> = placed
        .iter()
        .filter_map(|&[x, y, z]| {
            let state = world.block(x, y, z);
            let wet = flooded(state)?;
            (state.data().fluid != water).then_some(([x, y, z], wet))
        })
        .collect();
    loop {
        let before = dry.len();
        dry.retain(|&([x, y, z], wet)| {
            let reached = sides.iter().any(|side| {
                let [dx, dy, dz] = side.offset();
                let source = [x + dx, y + dy, z + dz];
                world.block(source[0], source[1], source[2]).data().fluid == water
                    && authored_water.binary_search(&source).is_err()
            });
            if reached {
                world.set_block(x, y, z, wet);
                world.schedule_fluid_tick(x, y, z, water.kind());
            }
            !reached
        });
        if dry.len() == before {
            break;
        }
    }
}

/// Tells the block on the inside of a face about the one outside it, then
/// the one outside about what that made of the first.
fn meet(world: &mut impl World, inside: [i32; 3], side: Direction) {
    let outside: [i32; 3] = std::array::from_fn(|axis| inside[axis] + side.offset()[axis]);
    let [was_in, was_out] = [inside, outside].map(|[x, y, z]| world.block(x, y, z));
    let now_in = world.reshape(inside, was_in, side, was_out);
    if now_in != was_in {
        world.set_block(inside[0], inside[1], inside[2], now_in);
    }
    let now_out = world.reshape(outside, was_out, side.opposite(), now_in);
    if now_out != was_out {
        world.set_block(outside[0], outside[1], outside[2], now_out);
    }
}

/// Each way to look for the edges of a template: the axis to look along, the
/// two to step through, and the faces at the near and far end of a run of
/// blocks.
const PASSES: [(usize, usize, usize, Direction, Direction); 3] = [
    (2, 0, 1, Direction::North, Direction::South),
    (1, 2, 0, Direction::Down, Direction::Up),
    (0, 1, 2, Direction::West, Direction::East),
];

/// Room there can be in a template's box for each block in it before looking
/// all through the box costs more than sorting the blocks.
const SPARSE: usize = 8;

/// Visits every face between a block of `placed` and one that isn't, in the
/// order vanilla does.
fn each_edge(placed: &[[i32; 3]], visit: impl FnMut([i32; 3], Direction)) {
    let Some(&first) = placed.first() else {
        return;
    };
    let bounds = placed
        .iter()
        .fold(Bounds::spanning(first, first), |bounds, &pos| {
            bounds.joined(Bounds::spanning(pos, pos))
        });
    let room = bounds.size().map(|side| side as usize);
    if room.iter().product::<usize>() / SPARSE <= placed.len() {
        dense_edges(placed, &bounds, visit);
    } else {
        sparse_edges(placed, &bounds, visit);
    }
}

fn dense_edges(placed: &[[i32; 3]], bounds: &Bounds, mut visit: impl FnMut([i32; 3], Direction)) {
    let size = bounds.size().map(|side| side as usize);
    let index = |pos: [i32; 3]| {
        bounds.contains(pos).then(|| {
            let [x, y, z] = std::array::from_fn(|axis| (pos[axis] - bounds.min[axis]) as usize);
            (y * size[2] + z) * size[0] + x
        })
    };
    let mut filled = vec![false; size.iter().product()];
    for &pos in placed {
        filled[index(pos).expect("inside its own bounds")] = true;
    }
    for (along, outer, inner, near, far) in PASSES {
        for a in bounds.min[outer]..=bounds.max[outer] {
            for b in bounds.min[inner]..=bounds.max[inner] {
                let mut within = false;
                for c in bounds.min[along]..=bounds.max[along] + 1 {
                    let mut pos = [0; 3];
                    (pos[outer], pos[inner], pos[along]) = (a, b, c);
                    let here = index(pos).is_some_and(|index| filled[index]);
                    if here && !within {
                        visit(pos, near);
                    } else if within && !here {
                        pos[along] -= 1;
                        visit(pos, far);
                    }
                    within = here;
                }
            }
        }
    }
}

/// As [`dense_edges`], for a few blocks far apart: sorted, the runs come up
/// in the same order.
fn sparse_edges(placed: &[[i32; 3]], bounds: &Bounds, mut visit: impl FnMut([i32; 3], Direction)) {
    // Bits for each axis, more than any distance between two blocks needs.
    const BITS: u32 = 21;
    let mut order: Vec<u64> = Vec::with_capacity(placed.len());
    for (along, outer, inner, near, far) in PASSES {
        let axes = [outer, inner, along];
        order.clear();
        order.extend(placed.iter().map(|pos| {
            axes.iter().fold(0, |key, &axis| {
                key << BITS | (pos[axis] - bounds.min[axis]) as u64
            })
        }));
        order.sort_unstable();
        order.dedup();
        let pos = |mut key: u64| {
            let mut pos = [0; 3];
            for axis in axes.into_iter().rev() {
                pos[axis] = bounds.min[axis] + (key & ((1 << BITS) - 1)) as i32;
                key >>= BITS;
            }
            pos
        };
        // The next key is the next block along, as no row fills its bits.
        for run in order.chunk_by(|a, b| a + 1 == *b) {
            visit(pos(run[0]), near);
            visit(pos(run[run.len() - 1]), far);
        }
    }
}

/// Tells the blocks a template has just set, and the blocks around them,
/// about each other.
fn settle(world: &mut impl World, placed: &[[i32; 3]]) {
    each_edge(placed, |inside, side| meet(world, inside, side));
    for &pos in placed {
        let [x, y, z] = pos;
        let was = world.block(x, y, z);
        let mut now = was;
        for side in AROUND {
            let [dx, dy, dz] = side.offset();
            let neighbour = world.block(x + dx, y + dy, z + dz);
            now = world.reshape(pos, now, side, neighbour);
        }
        if now != was {
            world.set_block(x, y, z, now);
        }
        if dry_wall(now) {
            world.mark_post_processing(x, y, z);
        }
    }
}

/// The palette a template laid with its first block at `origin` uses.
pub(crate) fn palette(
    payload: glowberry_bake::View<Payload>,
    [x, y, z]: [i32; 3],
) -> &'static [BlockState] {
    let span = match payload.slice(payload.palettes) {
        [only] => *only,
        several => {
            let mut random = Legacy::new(hash::block_seed(x, y, z));
            several[random.next_int_below(several.len() as i32) as usize]
        }
    };
    payload.slice(span)
}

impl Template {
    pub(crate) fn payload(self) -> glowberry_bake::View<Payload> {
        bake::payload(usize::from(self.id.0))
    }

    /// How many palettes it has to choose from.
    pub fn palettes(self) -> usize {
        let payload = self.payload();
        payload.slice(payload.palettes).len()
    }

    /// What becomes of each block of the template as it decays, in the
    /// file's order. This looks at the whole template, whatever the clip:
    /// which blocks turn suspicious depends on all of them.
    fn fates(
        blocks: &[TemplateBlock],
        palette: &[BlockState],
        seed: i64,
        laying: &Laying<'_>,
        decay: &Decay,
    ) -> Vec<Fate> {
        let mut fates = vec![Fate::Gone; blocks.len()];
        let mut survivors = Vec::new();
        for (
            index,
            &TemplateBlock {
                position: pos,
                state,
                ..
            },
        ) in blocks.iter().enumerate()
        {
            let state = palette[usize::from(state)];
            let [x, y, z] = laying.block(pos.map(i32::from));
            let dropped = state.data().is_air() || state.block() == block::STRUCTURE_BLOCK.block();
            if !dropped && Legacy::new(hash::block_seed(x, y, z)).next_float() <= decay.integrity {
                fates[index] = Fate::Kept;
                survivors.push(index);
            }
        }
        let [x, y, z] = laying.origin;
        let mut random = Legacy::new(seed).draw_position_seeder().at(x, y, z);
        for last in (1..survivors.len()).rev() {
            survivors.swap(last, random.next_int_below(last as i32 + 1) as usize);
        }
        survivors
            .into_iter()
            .filter(|&index| palette[usize::from(blocks[index].state)] == decay.loose)
            .take(decay.limit)
            .for_each(|index| fates[index] = Fate::Suspicious);
        fates
    }

    /// Lays the template into `world`, worn down first if `decay` says
    /// how. `marker` is called for each data marker inside the clip with
    /// its name and position, after the blocks and entities.
    pub fn place<W: World>(
        &self,
        world: &mut W,
        random: &mut FeatureRandom,
        laying: &Laying<'_>,
        decay: Option<&Decay>,
        marker: impl FnMut(&mut W, &mut FeatureRandom, &str, [i32; 3]),
    ) {
        self.place_with(
            world,
            random,
            laying,
            decay,
            |_, _, state| Some(state),
            marker,
        );
    }

    /// As [`Self::place`], with each block passed through `process` first:
    /// it is given the world, where the block lands and the state the file
    /// holds, before any flip or turn, and returns what to set there, or
    /// `None` to leave the world as it is.
    pub fn place_with<W: World>(
        &self,
        world: &mut W,
        random: &mut FeatureRandom,
        laying: &Laying<'_>,
        decay: Option<&Decay>,
        mut process: impl FnMut(&W, [i32; 3], BlockState) -> Option<BlockState>,
        marker: impl FnMut(&mut W, &mut FeatureRandom, &str, [i32; 3]),
    ) {
        self.place_processed(
            world,
            random,
            laying,
            decay,
            |world, pos, state, _| process(world, pos, state).map(|state| (pos, state)),
            marker,
        );
    }

    /// Applies processors that can also change height or read template NBT.
    pub(crate) fn place_processed<W: World>(
        &self,
        world: &mut W,
        random: &mut FeatureRandom,
        laying: &Laying<'_>,
        decay: Option<&Decay>,
        process: impl FnMut(&W, [i32; 3], BlockState, Option<&[u8]>) -> Option<([i32; 3], BlockState)>,
        marker: impl FnMut(&mut W, &mut FeatureRandom, &str, [i32; 3]),
    ) {
        let payload = self.payload();
        let palette = match laying.palette {
            Some(index) => payload.slice(payload.slice(payload.palettes)[index]),
            None => palette(payload, laying.origin),
        };
        let blocks = payload.slice(payload.blocks);
        let fates = decay.map(|decay| Self::fates(blocks, palette, world.seed(), laying, decay));
        let mut data = payload.slice(payload.data).iter().peekable();
        let air = match laying.whole {
            true => bake::air(usize::from(self.id.0)),
            false => Vec::new(),
        };
        let mut air = air.iter().peekable();
        let mut kept = blocks.iter().enumerate();
        // Air goes back in where the file had it.
        let records = std::iter::from_fn(|| {
            let next = blocks.len() - kept.len();
            match air.next_if(|air| air.before as usize == next) {
                Some(air) => Some(Record {
                    at: air.position.map(i32::from),
                    state: block::AIR,
                    nbt: None,
                    fate: Fate::Kept,
                }),
                None => kept.next().map(|(index, block)| Record {
                    at: block.position.map(i32::from),
                    state: palette[usize::from(block.state)],
                    nbt: data
                        .next_if(|entry| entry.index as usize == index)
                        .map(|entry| payload.slice(entry.nbt)),
                    fate: fates.as_ref().map_or(Fate::Kept, |fates| fates[index]),
                }),
            }
        });
        let entities = payload.slice(payload.entities).iter();
        let entities = entities.map(|entity| Resident {
            point: entity.point,
            block: entity.block,
            nbt: payload.slice(entity.nbt),
        });
        lay(
            world, random, laying, decay, records, entities, process, marker,
        );
    }
}

/// Puts a template's records into the world, then settles them and adds its
/// entities.
#[expect(clippy::too_many_arguments, reason = "the two callers share nothing")]
pub(crate) fn lay<'a, W: World>(
    world: &mut W,
    random: &mut FeatureRandom,
    laying: &Laying<'_>,
    decay: Option<&Decay>,
    records: impl Iterator<Item = Record<'a>>,
    entities: impl Iterator<Item = Resident<'a>>,
    mut process: impl FnMut(&W, [i32; 3], BlockState, Option<&[u8]>) -> Option<([i32; 3], BlockState)>,
    mut marker: impl FnMut(&mut W, &mut FeatureRandom, &str, [i32; 3]),
) {
    let water = block::WATER.data().fluid;
    let mut markers = Vec::new();
    let mut placed = Vec::new();
    let mut joints = Vec::new();
    let mut authored_water = Vec::new();
    let heights = world.bounds();
    for Record {
        at,
        state,
        nbt,
        fate,
    } in records
    {
        let pos = laying.block(at);
        if !laying.clip.contains(pos) {
            continue;
        }
        if state.block() == block::STRUCTURE_BLOCK.block() && !laying.whole {
            if let Some(nbt) = nbt {
                let nbt = decode(nbt);
                if nbt.str("mode") == Some("DATA") {
                    markers.push((nbt.str("metadata").unwrap_or_default().to_owned(), pos));
                }
            }
            continue;
        }
        let state = match (fate, decay) {
            (Fate::Gone, _) => continue,
            (Fate::Suspicious, Some(decay)) => decay.suspicious,
            _ => state,
        };
        let Some((pos, processed)) = process(world, pos, state, nbt) else {
            continue;
        };
        if !(heights.min_y..=heights.max_y).contains(&pos[1]) {
            continue;
        }
        // Save data belongs to the block the file holds: it goes with
        // a block turned into another kind.
        let nbt = nbt.filter(|_| processed.block() == state.block());
        let state = laying.rotation.state(laying.mirror.state(processed));
        // A block that can hold water keeps the source it replaces.
        let [x, y, z] = pos;
        let wet = if !laying.keep_water {
            None
        } else if state.data().fluid == water {
            authored_water.push(pos);
            None
        } else {
            flooded(state).filter(|_| world.block(x, y, z).data().fluid == water)
        };
        if nbt.is_some() {
            world.set_aside(pos);
        }
        world.set_block(x, y, z, wet.unwrap_or(state));
        if state.block() == block::JIGSAW.block() && !laying.whole && !laying.keep_jigsaws {
            // A jigsaw block stands until the template has settled,
            // then turns into what its save data names.
            let last = nbt.and_then(connector_state);
            joints.push((pos, last.unwrap_or(block::AIR)));
        } else if let Some(nbt) = nbt {
            let mut nbt = decode(nbt);
            if holds_loot(state) {
                let seed = random.next_i64();
                if nbt.str("LootTable").is_some() {
                    nbt.insert("LootTableSeed", seed);
                }
            }
            nbt.remove("id");
            // The block decides what kind it is, whatever the file says.
            if let Some(kind) = state.block().data().block_entity_type() {
                world.set_block_entity(pos, kind.name(), nbt);
            }
        }
        if let (Fate::Suspicious, Some(decay)) = (fate, decay) {
            let seed = Legacy::new(hash::block_seed(x, y, z)).next_long();
            let loot = Compound::new()
                .with("LootTable", decay.loot)
                .with("LootTableSeed", seed);
            world.set_block_entity(pos, "minecraft:brushable_block", loot);
        }
        if wet.is_some() {
            world.schedule_fluid_tick(x, y, z, water.kind());
        }
        placed.push(pos);
    }
    if laying.keep_water {
        authored_water.sort_unstable();
        soak(world, &placed, &authored_water);
    }
    if !laying.known_shape {
        settle(world, &placed);
    }
    for ([x, y, z], last) in joints {
        world.set_block(x, y, z, last);
    }
    for entity in entities {
        if !laying.clip.contains(laying.block(entity.block)) {
            continue;
        }
        let mut nbt = decode(entity.nbt);
        // Vanilla leaves riders behind.
        nbt.remove("Passengers");
        if world.peaceful() && nbt.str("id").is_some_and(spawn::hostile) {
            continue;
        }
        let point = laying.point(entity.point);
        nbt.insert("Pos", Tag::list(point.map(Tag::from).to_vec()));
        // Whatever lies on a block or hangs from one says where that is.
        if nbt.contains("block_pos") {
            nbt.insert("block_pos", Tag::int_array(laying.block(entity.block)));
            // A painting's side starts from south. A frame's goes down, up,
            // north, south, west, east.
            let turned = |facing| hanging(facing, laying.mirror, laying.rotation);
            if let Some(facing) = nbt.byte("facing") {
                nbt.insert("facing", turned(facing.rem_euclid(4) as u8) as i8);
            }
            if let Some(facing @ 2..=5) = nbt.byte("Facing") {
                let facing = [2, 0, 1, 3][facing as usize - 2];
                let side = [3i8, 4, 2, 5][usize::from(turned(facing))];
                nbt.insert("Facing", side);
            }
        }
        let (yaw, pitch) = match nbt.list("Rotation") {
            Some([Tag::Float(yaw), Tag::Float(pitch)]) => (*yaw, *pitch),
            _ => (0.0, 0.0),
        };
        let mut facing = yaw % 360.0;
        if facing >= 180.0 {
            facing -= 360.0;
        } else if facing < -180.0 {
            facing += 360.0;
        }
        let flipped = match laying.mirror {
            Mirror::None => facing,
            Mirror::LeftRight => 180.0 - facing,
            Mirror::FrontBack => -facing,
        };
        let turned = facing + 90.0 * laying.rotation as u8 as f32 + (flipped - yaw);
        nbt.insert(
            "Rotation",
            Tag::list(vec![Tag::Float(turned), Tag::Float(pitch)]),
        );
        world.add_entity(nbt);
    }
    for (name, pos) in markers {
        marker(world, random, &name, pos);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// However few of its blocks a box holds, the edges come up in one order.
    #[test]
    fn blocks_far_apart_meet_their_neighbours_in_the_same_order() {
        let mut random = Legacy::new(42);
        for (side, blocks) in [(2, 6), (4, 40), (9, 60), (40, 30), (40, 5000)] {
            for _ in 0..20 {
                let mut placed: Vec<[i32; 3]> = (0..blocks)
                    .map(|_| [-7, -64, 90].map(|low| low + random.next_int_below(side)))
                    .collect();
                // A file can set a block twice.
                placed.push(placed[0]);
                let bounds = Bounds::spanning([-7, -64, 90], [40, 0, 140]);
                let (mut dense, mut sparse) = (Vec::new(), Vec::new());
                dense_edges(&placed, &bounds, |pos, side| dense.push((pos, side as u8)));
                sparse_edges(&placed, &bounds, |pos, side| sparse.push((pos, side as u8)));
                assert_eq!(dense, sparse);
            }
        }
    }
}
