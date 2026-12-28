//! Assembles structures from the weighted pools and connectors in their templates.
//! The order and bounds are checked against `tools/structure-probe draws` and
//! saved starts on flat, stepped and natural ground.

use std::{
    cmp::Reverse,
    collections::BinaryHeap,
    sync::{
        OnceLock,
        atomic::{AtomicI32, Ordering},
    },
};

use glowberry_data::{BlockState, TagKey, block};
use glowberry_features::{
    block::Direction,
    decoration::{Heightmap, Stir},
    feature::Placed,
    random::{CarverRandom, FeatureRandom},
};
use glowberry_nbt::{Compound, Tag};
use glowberry_terrain::{
    Adjustment, StructureDensity,
    random::{Legacy, Rng, hash},
};

use super::Begun;
use crate::{
    World,
    bake::{self, EMPTY, FEATURE, LEGACY, LIST, MATCH_TERRAIN, MISSING_STAIR, RIGID, SINGLE},
    placement::Terrain,
    start::{Bounds, Piece, PieceKind},
    template::{self, Laying, Template, TemplateId},
    transform::{Mirror, Rotation},
};

#[derive(Clone, Copy, Debug)]
pub struct Settings {
    pub pool: &'static str,
    pub depth: u8,
    pub distance: i32,
    pub heights: [i32; 2],
    pub reserve: bool,
    pub project: bool,
    pub anchor: Option<&'static str>,
    pub padding: i32,
    pub keep_water: bool,
    pub(crate) aliases: bake::Aliases,
    /// How the terrain is shaped round its pieces, if it is.
    pub adjustment: Option<Adjustment>,
}

/// Each group chooses one set of pool substitutions. This uses the world
/// seed and the sampled start position without advancing the layout random.
fn select_aliases(
    aliases: bake::Aliases,
    seed: i64,
    [x, y, z]: [i32; 3],
) -> Vec<(&'static str, &'static str)> {
    let groups = aliases.groups();
    if groups.len() == 0 {
        return Vec::new();
    }
    let mut random = Legacy::new(seed).draw_position_seeder().at(x, y, z);
    groups
        .flat_map(|group| {
            let mut roll =
                random.next_int_below(group.choices().map(|choice| choice.weight()).sum());
            group
                .choices()
                .find(|choice| {
                    roll -= choice.weight();
                    roll < 0
                })
                .expect("a weighted pool alias")
                .maps()
        })
        .collect()
}

/// One socket in a template, stored in its file's order before shuffling.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Connector {
    pub position: [i32; 3],
    pub front: Direction,
    pub up: Direction,
    pub name: &'static str,
    pub target: &'static str,
    pub pool: &'static str,
    pub rollable: bool,
    pub selection: i32,
    pub placement: i32,
}

const FEATURE_CONNECTOR: Connector = Connector {
    position: [0; 3],
    front: Direction::Down,
    up: Direction::South,
    // Feature sockets have no name, so they can attach to any target.
    name: "",
    target: "minecraft:empty",
    pool: "minecraft:empty",
    rollable: true,
    selection: 0,
    placement: 0,
};

pub(crate) struct Pool {
    pub(crate) fallback: &'static str,
    pub(crate) entries: &'static [[u16; 2]],
}

impl Pool {
    fn find(name: &str) -> Option<Self> {
        bake::pool(name)
    }

    fn append_shuffled(&self, output: &mut Vec<u16>, random: &mut CarverRandom) {
        let from = output.len();
        output.extend(
            self.entries
                .iter()
                .flat_map(|&[index, weight]| std::iter::repeat_n(index, usize::from(weight))),
        );
        shuffle(&mut output[from..], random);
    }

    fn greatest_height(&self) -> i32 {
        self.entries
            .iter()
            .map(|&[index, _]| bake::element(index))
            .filter(|element| !matches!(element.kind, EMPTY | FEATURE))
            .map(|element| element.bounds([0; 3], Rotation::None).size()[1])
            .max()
            .unwrap_or_default()
    }

    fn first(&self, random: &mut CarverRandom) -> Option<u16> {
        let total: i32 = self
            .entries
            .iter()
            .map(|&[_, weight]| i32::from(weight))
            .sum();
        let mut roll = random.below(total);
        self.entries.iter().find_map(|&[index, weight]| {
            roll -= i32::from(weight);
            (roll < 0).then_some(index)
        })
    }
}

pub(crate) enum ElementAsset {
    Template(TemplateId),
    Named(&'static str),
}

pub(crate) struct Element {
    pub(crate) asset: ElementAsset,
    pub(crate) processors: Option<u16>,
    pub(crate) projection: &'static str,
    pub(crate) kind: &'static str,
    pub(crate) children: &'static [u16],
}

impl Element {
    fn template(&self) -> Option<TemplateId> {
        // The vanilla pool names a fifth stair template that the pack lacks.
        // It still takes its turn as a choice, with no connectors to attach.
        match self.asset {
            ElementAsset::Template(id) => Some(id),
            ElementAsset::Named(name)
                if matches!(self.kind, EMPTY | FEATURE | LIST) || name == MISSING_STAIR =>
            {
                None
            }
            ElementAsset::Named(name) => Some(template::known(name)),
        }
    }

    fn places_feature(&self) -> bool {
        let mut children = self.children.iter();
        self.kind == FEATURE || children.any(|&child| bake::element(child).places_feature())
    }

    fn asset_name(&self) -> &'static str {
        match self.asset {
            ElementAsset::Template(id) => id.name(),
            ElementAsset::Named(name) => name,
        }
    }

    fn bounds(&self, pos: [i32; 3], turn: Rotation) -> Bounds {
        if self.kind == LIST {
            return self
                .children
                .iter()
                .map(|&child| bake::element(child).bounds(pos, turn))
                .reduce(Bounds::joined)
                .expect("a list has children");
        }
        self.template().map_or_else(
            || Bounds::spanning(pos, pos),
            |template| template.get().bounds(pos, turn, [0; 2]),
        )
    }

    fn append_connectors(&self, output: &mut Vec<Connector>) {
        match self.kind {
            FEATURE => output.push(FEATURE_CONNECTOR),
            LIST => bake::element(self.children[0]).append_connectors(output),
            _ => {
                if let Some(template) = self.template() {
                    output.extend_from_slice(template.connectors());
                }
            }
        }
    }

    fn shuffled<'a>(
        &self,
        output: &'a mut Vec<Connector>,
        turn: Rotation,
        random: &mut CarverRandom,
    ) -> &'a [Connector] {
        output.clear();
        self.append_connectors(output);
        shuffle(output, random);
        if output.len() > 1
            && output
                .windows(2)
                .any(|pair| pair[0].selection < pair[1].selection)
        {
            output.sort_by_key(|connector| Reverse(connector.selection));
        }
        for connector in output.iter_mut() {
            connector.position = turned(connector.position, turn);
            connector.front = turned_direction(connector.front, turn);
            connector.up = turned_direction(connector.up, turn);
        }
        output
    }

    fn reserved_height(&self, bounds: &Bounds, connectors: &[Connector]) -> i32 {
        if bounds.max[1] - bounds.min[1] >= 16 {
            return 0;
        }
        connectors
            .iter()
            .filter(|connector| bounds.contains(plus(connector.position, connector.front.offset())))
            .filter_map(|connector| Pool::find(connector.pool))
            .map(|pool| {
                let fallback = Pool::find(pool.fallback).expect("baked fallback pool");
                pool.greatest_height().max(fallback.greatest_height())
            })
            .max()
            .unwrap_or_default()
    }
}

/// Cached `reserved_height` per jigsaw element index. Horizontal rotation
/// preserves both element height and whether an inward-facing connector stays
/// inside the element's bounds, so the reserved height depends only on the
/// element itself. Computed lazily per element so unused templates stay cold.
fn reserved_height_of(element: u16) -> i32 {
    static CACHE: OnceLock<Box<[AtomicI32]>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| {
        (0..bake::elements().len())
            .map(|_| AtomicI32::new(-1))
            .collect()
    });
    let slot = &cache[usize::from(element)];
    let cached = slot.load(Ordering::Relaxed);
    if cached >= 0 {
        return cached;
    }
    let candidate = bake::element(element);
    let bounds = candidate.bounds([0; 3], Rotation::None);
    let mut connectors = Vec::new();
    let extra = if bounds.max[1] - bounds.min[1] >= 16 {
        0
    } else {
        candidate.append_connectors(&mut connectors);
        candidate.reserved_height(&bounds, &connectors)
    };
    slot.store(extra, Ordering::Relaxed);
    extra
}

impl Element {
    fn nbt(&self) -> Compound {
        let base = Compound::new()
            .with("element_type", self.kind)
            .with("projection", self.projection);
        match self.kind {
            FEATURE => base.with("feature", self.asset_name()),
            LIST => base.with(
                "elements",
                Tag::list(
                    self.children
                        .iter()
                        .map(|&child| Tag::compound(bake::element(child).nbt()))
                        .collect::<Vec<_>>(),
                ),
            ),
            _ => {
                let name = bake::processor_name(self.processors);
                let processors = if name.is_empty() {
                    Tag::compound(Compound::new().with("processors", Tag::list(Vec::new())))
                } else {
                    Tag::from(name)
                };
                base.with("location", self.asset_name())
                    .with("processors", processors)
            }
        }
    }

    fn from_nbt(data: &Compound) -> Option<u16> {
        let kind = data.str("element_type")?;
        let projection = data.str("projection")?;
        let index = if kind == LIST {
            let children = data
                .compound_list("elements")?
                .map(Self::from_nbt)
                .collect::<Option<Vec<_>>>()?;
            bake::elements().position(|element| {
                element.kind == LIST
                    && element.projection == projection
                    && element.children == children
            })?
        } else {
            let asset = data.str(if kind == FEATURE {
                "feature"
            } else {
                "location"
            })?;
            let key = (
                asset,
                data.str("processors").unwrap_or_default(),
                projection,
                kind,
            );
            bake::find_element(key)?
        };
        u16::try_from(index).ok()
    }

    pub(crate) fn key(&self) -> (&str, &str, &str, &str) {
        (
            self.asset_name(),
            bake::processor_name(self.processors),
            self.projection,
            self.kind,
        )
    }
}

pub(crate) enum Pattern {
    Any,
    Block(BlockState),
    State(BlockState),
    Tag(TagKey),
    Chance(BlockState, f32),
}

impl Pattern {
    fn matches(&self, state: BlockState, random: &mut Legacy) -> bool {
        match *self {
            Self::Any => true,
            Self::Block(wanted) => state.block() == wanted.block(),
            Self::State(wanted) => state == wanted,
            Self::Tag(tag) => in_tag(state, tag),
            Self::Chance(wanted, chance) => {
                state.block() == wanted.block() && random.next_float() < chance
            }
        }
    }
}

fn in_tag(state: BlockState, tag: TagKey) -> bool {
    tag.contains(state.block().0)
}

/// A chance that grows with a block's height above the bottom of the
/// structure's first piece, from none there to `most` at `far` blocks
/// and beyond. A treasure bastion's top walls placed by the probe lose
/// just the blocks this picks.
pub(crate) struct Fade {
    pub(crate) far: i32,
    pub(crate) most: f32,
}

pub(crate) struct Rule {
    pub(crate) input: Pattern,
    pub(crate) location: Pattern,
    pub(crate) fade: Option<Fade>,
    pub(crate) output: BlockState,
}

impl Rule {
    /// `rise` is how far the block is above or below the structure's base.
    fn matches(
        &self,
        state: BlockState,
        before: BlockState,
        rise: i32,
        random: &mut Legacy,
    ) -> bool {
        self.input.matches(state, random)
            && self.location.matches(before, random)
            && self.fade.as_ref().is_none_or(|fade| {
                let along = (rise.abs() as f32 / fade.far as f32).min(1.0);
                random.next_float() <= along * fade.most
            })
    }
}

pub(crate) enum Processor {
    Rules(Vec<Rule>),
    Loss {
        integrity: f32,
        filter: Option<TagKey>,
    },
    Protected(TagKey),
    Capped {
        rule: Rule,
        limit: usize,
        loot: &'static str,
    },
}

/// What a jigsaw block leaves behind once its piece is down.
fn final_state(state: BlockState, nbt: Option<&[u8]>) -> BlockState {
    if state.block() != block::JIGSAW.block() {
        return state;
    }
    nbt.and_then(template::connector_state)
        .unwrap_or(block::AIR)
}

fn processed_state(
    world: &impl World,
    [x, y, z]: [i32; 3],
    base: i32,
    mut state: BlockState,
    processors: &[Processor],
    legacy: bool,
) -> Option<BlockState> {
    if state.block() == block::STRUCTURE_VOID.block() {
        return None;
    }
    for processor in processors {
        match processor {
            Processor::Rules(rules) => {
                let before = world.block(x, y, z);
                let mut random = Legacy::new(hash::block_seed(x, y, z));
                if let Some(rule) = rules
                    .iter()
                    .find(|rule| rule.matches(state, before, y - base, &mut random))
                {
                    state = rule.output;
                }
            }
            Processor::Loss { integrity, filter } => {
                if filter.is_none_or(|tag| in_tag(state, tag))
                    && Legacy::new(hash::block_seed(x, y, z)).next_float() > *integrity
                {
                    return None;
                }
            }
            Processor::Protected(tag) => {
                if in_tag(world.block(x, y, z), *tag) {
                    return None;
                }
            }
            Processor::Capped { .. } => {}
        }
    }
    (!legacy || state != block::AIR).then_some(state)
}

struct CappedBlock {
    position: [i32; 3],
    state: BlockState,
    loot: &'static str,
}

/// A cap chooses from the already processed blocks of the whole template.
/// Each cap tries the same order, seeded at the piece's origin. Changes
/// from a preceding cap are visible to the next one.
fn capped_blocks(
    template: &Template,
    laying: &Laying<'_>,
    world: &impl World,
    processors: &[Processor],
    base: i32,
) -> Vec<CappedBlock> {
    if !processors
        .iter()
        .any(|processor| matches!(processor, Processor::Capped { .. }))
    {
        return Vec::new();
    }
    let [x, y, z] = laying.origin;
    let payload = template.payload();
    let palette = template::palette(payload, laying.origin);
    let mut data = payload.slice(payload.data).iter().peekable();
    let mut order: Vec<_> = payload
        .slice(payload.blocks)
        .iter()
        .enumerate()
        .filter_map(|(index, block)| {
            let nbt = data
                .next_if(|entry| entry.index as usize == index)
                .map(|entry| payload.slice(entry.nbt));
            let state = palette[usize::from(block.state)];
            if state.block() == block::STRUCTURE_BLOCK.block() {
                return None;
            }
            let pos = laying.block(block.position.map(i32::from));
            let state = final_state(state, nbt);
            processed_state(world, pos, base, state, processors, false).map(|state| (pos, state))
        })
        .collect();
    let mut random = Legacy::new(world.seed()).draw_position_seeder().at(x, y, z);
    for last in (1..order.len()).rev() {
        order.swap(last, random.next_int_below(last as i32 + 1) as usize);
    }
    let mut changed = Vec::new();
    for processor in processors {
        let Processor::Capped { rule, limit, loot } = processor else {
            continue;
        };
        let mut count = 0;
        for &mut (position @ [x, y, z], ref mut state) in &mut order {
            if count == *limit {
                break;
            }
            let mut random = Legacy::new(hash::block_seed(x, y, z));
            if rule.matches(
                *state,
                world.block(x, y, z),
                y - laying.origin[1],
                &mut random,
            ) {
                *state = rule.output;
                if laying.clip.contains(position) {
                    changed.push(CappedBlock {
                        position,
                        state: *state,
                        loot,
                    });
                }
                count += 1;
            }
        }
    }
    changed
}

/// Places the part of a piece inside `clip`. `base` is the bottom of the
/// structure's first piece. `keep` leaves its jigsaw blocks standing.
pub(crate) fn place(
    piece: &JigsawPiece,
    world: &mut impl World,
    random: &mut FeatureRandom,
    clip: &Bounds,
    base: i32,
    keep: bool,
) {
    let element = &bake::element(piece.element);
    place_element(element, piece, world, random, clip, base, keep);
}

fn place_element(
    element: &Element,
    piece: &JigsawPiece,
    world: &mut impl World,
    random: &mut FeatureRandom,
    clip: &Bounds,
    base: i32,
    keep: bool,
) {
    if element.kind == LIST {
        for &child in element.children {
            let child = &bake::element(child);
            place_element(child, piece, world, random, clip, base, keep);
        }
        return;
    }
    if element.kind == FEATURE {
        static FEATURES: OnceLock<Vec<(&str, Placed)>> = OnceLock::new();
        let features = FEATURES.get_or_init(|| {
            Placed::for_structures(
                bake::elements()
                    .filter(|element| element.kind == FEATURE)
                    .map(|element| element.asset_name()),
            )
        });
        if let Some((_, feature)) = features.iter().find(|(id, _)| *id == element.asset_name()) {
            feature.place(world, random, piece.origin, &|_, _| true);
        }
        return;
    }
    let template = element
        .template()
        .expect("a single piece has a template")
        .get();
    let terrain_matching = element.projection == MATCH_TERRAIN;
    let laying = Laying {
        origin: piece.origin,
        rotation: piece.rotation,
        mirror: Mirror::None,
        pivot: [0; 2],
        clip,
        known_shape: true,
        whole: false,
        keep_jigsaws: keep,
        palette: None,
        keep_water: piece.keep_water,
    };
    // Whatever a feature between the pieces left it at.
    world.stir(Stir::Pieces);
    let processors = bake::processors(element.processors);
    let capped = capped_blocks(&template, &laying, world, &processors, base);
    template.place_processed(
        world,
        random,
        &laying,
        None,
        |world, mut pos, state, nbt| {
            let state = match capped.iter().find(|block| block.position == pos) {
                Some(block) => block.state,
                None => {
                    let legacy = element.kind == LEGACY;
                    let state = if keep { state } else { final_state(state, nbt) };
                    processed_state(world, pos, base, state, &processors, legacy)?
                }
            };
            let [x, y, z] = pos;
            if terrain_matching {
                pos[1] = world.height(Heightmap::WorldSurfaceWg, x, z) + y - piece.origin[1] - 1;
            }
            Some((pos, state))
        },
        |_, _, _, _| {},
    );
    for block in capped {
        let [x, y, z] = block.position;
        let seed = Legacy::new(hash::block_seed(x, y, z)).next_long();
        let data = Compound::new()
            .with("LootTable", block.loot)
            .with("LootTableSeed", seed);
        world.set_block_entity(block.position, "minecraft:brushable_block", data);
    }
}

/// Where one piece meets another. Saved junctions also describe the ground
/// blend joining the two sides of a street or the entrance to a building.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Junction {
    position: [i32; 3],
    step: i32,
    rigid: bool,
}

impl Junction {
    fn nbt(&self) -> Compound {
        Compound::new()
            .with("source_x", self.position[0])
            .with("source_ground_y", self.position[1])
            .with("source_z", self.position[2])
            .with("delta_y", self.step)
            .with("dest_proj", if self.rigid { RIGID } else { MATCH_TERRAIN })
    }

    fn read(tag: &Compound) -> Option<Self> {
        Some(Self {
            position: [
                tag.int("source_x")?,
                tag.int("source_ground_y")?,
                tag.int("source_z")?,
            ],
            step: tag.int("delta_y")?,
            rigid: tag.str("dest_proj")? == RIGID,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JigsawPiece {
    element: u16,
    origin: [i32; 3],
    rotation: Rotation,
    ground: i32,
    keep_water: bool,
    junctions: Vec<Junction>,
}

impl JigsawPiece {
    /// Where a feature can write: to its own chunk and the ones around it, as
    /// in decoration.
    pub(crate) fn overhang(&self) -> Option<Bounds> {
        let grows = bake::element(self.element).places_feature();
        grows.then(|| Bounds::spanning(self.origin, self.origin).expanded(16))
    }

    pub(crate) fn add_density(
        &self,
        bounds: Bounds,
        chunk: Bounds,
        adjustment: Adjustment,
        density: &mut StructureDensity,
    ) {
        if !bounds.expanded(12).touches(&chunk) {
            return;
        }
        if bake::element(self.element).projection == RIGID {
            density.add_piece(
                bounds.min,
                bounds.max,
                bounds.min[1] + self.ground,
                adjustment,
            );
        }
        for link in &self.junctions {
            let [x, _, z] = link.position;
            if x > chunk.min[0] - 12
                && x < chunk.max[0] + 12
                && z > chunk.min[2] - 12
                && z < chunk.max[2] + 12
            {
                density.add_junction(link.position);
            }
        }
    }
    pub(crate) fn nbt(&self, tag: Compound) -> Compound {
        let tag = tag
            .with("id", "minecraft:jigsaw")
            .with("O", -1i32)
            .with("PosX", self.origin[0])
            .with("PosY", self.origin[1])
            .with("PosZ", self.origin[2])
            .with("rotation", self.rotation.name())
            .with("ground_level_delta", self.ground)
            .with("pool_element", bake::element(self.element).nbt())
            .with(
                "junctions",
                Tag::list(
                    self.junctions
                        .iter()
                        .map(|link| Tag::compound(link.nbt()))
                        .collect::<Vec<_>>(),
                ),
            );
        if self.keep_water {
            tag
        } else {
            tag.with("liquid_settings", "ignore_waterlogging")
        }
    }

    pub(crate) fn read(tag: &Compound) -> Option<Self> {
        let element = Element::from_nbt(tag.compound("pool_element")?)?;
        let junctions = tag
            .compound_list("junctions")?
            .map(Junction::read)
            .collect::<Option<_>>()?;
        Some(Self {
            element,
            origin: [tag.int("PosX")?, tag.int("PosY")?, tag.int("PosZ")?],
            rotation: Rotation::from_name(tag.str("rotation")?)?,
            ground: tag.int("ground_level_delta")?,
            keep_water: tag.str("liquid_settings") != Some("ignore_waterlogging"),
            junctions,
        })
    }
}

/// Recomputes a saved `minecraft:jigsaw` piece's bounding box from its origin,
/// rotation and `pool_element`, matching vanilla 26.4 when it loads and resaves
/// a piece (dropping extra height reserved during generation). Returns `None`
/// for non-jigsaw pieces or unknown templates so their saved `BB` stays intact.
pub fn piece_bounds(piece: &Compound) -> Option<Bounds> {
    if piece.str("id") != Some("minecraft:jigsaw") {
        return None;
    }
    let origin = [piece.int("PosX")?, piece.int("PosY")?, piece.int("PosZ")?];
    let rotation = Rotation::from_name(piece.str("rotation")?)?;
    element_bounds(piece.compound("pool_element")?, origin, rotation)
}

fn element_bounds(element: &Compound, origin: [i32; 3], rotation: Rotation) -> Option<Bounds> {
    match element.str("element_type")? {
        SINGLE | LEGACY => {
            let location = element.str("location")?;
            Some(
                template::find(location)?
                    .get()
                    .bounds(origin, rotation, [0; 2]),
            )
        }
        FEATURE | EMPTY => Some(Bounds::spanning(origin, origin)),
        LIST => element
            .compound_list("elements")?
            .map(|child| element_bounds(child, origin, rotation))
            .try_fold(None, |acc: Option<Bounds>, bounds| {
                let bounds = bounds?;
                Some(Some(acc.map_or(bounds, |a| a.joined(bounds))))
            })?,
        _ => None,
    }
}

fn shuffle<T>(items: &mut [T], random: &mut CarverRandom) {
    for last in (1..items.len()).rev() {
        items.swap(last, random.below(last as i32 + 1) as usize);
    }
}

fn plus(left: [i32; 3], right: [i32; 3]) -> [i32; 3] {
    std::array::from_fn(|axis| left[axis] + right[axis])
}

fn minus(left: [i32; 3], right: [i32; 3]) -> [i32; 3] {
    std::array::from_fn(|axis| left[axis] - right[axis])
}

fn turned([x, y, z]: [i32; 3], rotation: Rotation) -> [i32; 3] {
    let [x, z] = rotation.turn([x, z], [0; 2]);
    [x, y, z]
}

fn turned_direction(side: Direction, rotation: Rotation) -> Direction {
    match turned(side.offset(), rotation) {
        [0, 0, -1] => Direction::North,
        [1, 0, 0] => Direction::East,
        [0, 0, 1] => Direction::South,
        [-1, 0, 0] => Direction::West,
        _ => side,
    }
}

/// An open area that children share. The root's surroundings are separate
/// from the space set aside for connectors facing into an existing piece.
struct Space {
    limit: Bounds,
    used: Vec<Bounds>,
}

impl Space {
    fn fits(&self, bounds: &Bounds) -> bool {
        self.limit.contains(bounds.min)
            && self.limit.contains(bounds.max)
            && !self.used.iter().any(|other| other.touches(bounds))
    }
}

struct Part {
    layout: JigsawPiece,
    bounds: Bounds,
    depth: u8,
    space: usize,
}

impl Part {
    fn element(&self) -> Element {
        bake::element(self.layout.element)
    }
}

struct Layout {
    settings: Settings,
    aliases: Vec<(&'static str, &'static str)>,
    parts: Vec<Part>,
    spaces: Vec<Space>,
    /// Higher connector priorities go first. Equal ones retain insertion order.
    pending: BinaryHeap<(i32, Reverse<usize>)>,
    parents: Vec<Connector>,
    children: Vec<Connector>,
    choices: Vec<u16>,
}

impl Layout {
    fn spread(&mut self, terrain: &impl Terrain, random: &mut CarverRandom, index: usize) {
        let part = &self.parts[index];
        let parent_origin = part.layout.origin;
        let parent_bounds = part.bounds;
        let parent_space = part.space;
        let depth = part.depth;
        let mut parents = std::mem::take(&mut self.parents);
        let mut choices = std::mem::take(&mut self.choices);
        part.element()
            .shuffled(&mut parents, part.layout.rotation, random);
        let mut inside = None;
        for socket in parents.iter().copied() {
            let name = self
                .aliases
                .iter()
                .find_map(|&(alias, target)| (socket.pool == alias).then_some(target))
                .unwrap_or(socket.pool);
            let Some(pool) = Pool::find(name) else {
                continue;
            };
            choices.clear();
            if depth < self.settings.depth {
                pool.append_shuffled(&mut choices, random);
            }
            Pool::find(pool.fallback)
                .expect("baked fallback pool")
                .append_shuffled(&mut choices, random);
            let neighbour = plus(plus(parent_origin, socket.position), socket.front.offset());
            let space = if parent_bounds.contains(neighbour) {
                *inside.get_or_insert_with(|| {
                    let next = self.spaces.len();
                    self.spaces.push(Space {
                        limit: parent_bounds,
                        used: Vec::new(),
                    });
                    next
                })
            } else {
                parent_space
            };
            let mut join = Join::new(terrain, &self.parts[index], socket, neighbour);
            let placed = self.attach(random, &choices, &mut join, space);
            if let Some((child, links)) = placed {
                self.spaces[space].used.push(child.bounds);
                self.parts[index].layout.junctions.push(links);
                if child.depth <= self.settings.depth {
                    self.pending
                        .push((socket.placement, Reverse(self.parts.len())));
                }
                self.parts.push(child);
            }
        }
        self.parents = parents;
        self.choices = choices;
    }

    fn attach(
        &mut self,
        random: &mut CarverRandom,
        choices: &[u16],
        join: &mut Join<'_, impl Terrain>,
        space: usize,
    ) -> Option<(Part, Junction)> {
        for &element in choices {
            let candidate = &bake::element(element);
            if candidate.kind == EMPTY {
                break;
            }
            let extra = if self.settings.reserve {
                reserved_height_of(element)
            } else {
                0
            };
            let mut rotations = Rotation::ALL;
            shuffle(&mut rotations, random);
            for rotation in rotations {
                let links = candidate.shuffled(&mut self.children, rotation, random);
                let mut local = None;
                for &link in links {
                    if !join.accepts(link) {
                        continue;
                    }
                    let local = *local.get_or_insert_with(|| candidate.bounds([0; 3], rotation));
                    let (origin, ground, into_child, into_parent) = join.position(candidate, link);
                    let mut bounds = local.moved(origin);
                    if extra > 0 {
                        bounds.max[1] = bounds.max[1].max(bounds.min[1] + extra + 1);
                    }
                    if self.spaces[space].fits(&bounds) {
                        let layout = JigsawPiece {
                            element,
                            origin,
                            rotation,
                            ground,
                            keep_water: self.settings.keep_water,
                            junctions: vec![into_parent],
                        };
                        return Some((
                            Part {
                                layout,
                                bounds,
                                depth: join.depth + 1,
                                space,
                            },
                            into_child,
                        ));
                    }
                }
            }
        }
        None
    }
}

struct Join<'a, T> {
    terrain: &'a T,
    socket: Connector,
    source: [i32; 3],
    neighbour: [i32; 3],
    parent_ground: i32,
    parent_rigid: bool,
    depth: u8,
    surface: Option<i32>,
}

impl<'a, T: Terrain> Join<'a, T> {
    fn new(terrain: &'a T, parent: &Part, socket: Connector, neighbour: [i32; 3]) -> Self {
        Self {
            terrain,
            socket,
            source: plus(parent.layout.origin, socket.position),
            neighbour,
            parent_ground: parent.layout.ground,
            parent_rigid: parent.element().projection == RIGID,
            depth: parent.depth,
            surface: None,
        }
    }

    fn accepts(&self, link: Connector) -> bool {
        self.socket.front == link.front.opposite()
            && (link.name.is_empty() || self.socket.target == link.name)
            && (self.socket.rollable || self.socket.up == link.up)
    }

    fn position(&mut self, next: &Element, link: Connector) -> ([i32; 3], i32, Junction, Junction) {
        let rigid = next.projection == RIGID;
        let mut origin = minus(self.neighbour, link.position);
        let depth_change =
            self.socket.position[1] + self.socket.front.offset()[1] - link.position[1];
        let surface = || {
            self.terrain
                .height(Heightmap::WorldSurfaceWg, self.source[0], self.source[2])
        };
        if !self.parent_rigid || !rigid {
            origin[1] = *self.surface.get_or_insert_with(surface) - link.position[1];
        }
        let ground = if rigid {
            self.parent_ground - depth_change
        } else {
            1
        };
        let contact_y = if self.parent_rigid {
            self.source[1]
        } else if rigid {
            origin[1] + link.position[1]
        } else {
            *self.surface.get_or_insert_with(surface) + depth_change / 2
        };
        let into_child = Junction {
            position: [
                self.neighbour[0],
                contact_y - self.socket.position[1] + self.parent_ground,
                self.neighbour[2],
            ],
            step: depth_change,
            rigid,
        };
        let into_parent = Junction {
            position: [
                self.source[0],
                contact_y - link.position[1] + ground,
                self.source[2],
            ],
            step: -depth_change,
            rigid: self.parent_rigid,
        };
        (origin, ground, into_child, into_parent)
    }
}

pub(super) fn begin(
    terrain: &impl Terrain,
    random: &mut CarverRandom,
    corner: [i32; 3],
    seed: i64,
    settings: Settings,
    biomes: Option<TagKey>,
    allows: impl FnOnce([i32; 3]) -> bool,
) -> Option<Begun> {
    let (reference, mut layout) = root(terrain, random, corner, seed, settings, biomes, allows)?;
    while let Some((_, Reverse(i))) = layout.pending.pop() {
        layout.spread(terrain, random, i);
    }
    let pieces = layout
        .parts
        .into_iter()
        .map(|part| Piece {
            bounds: part.bounds,
            kind: PieceKind::Jigsaw(part.layout),
        })
        .collect();
    Some(Begun { reference, pieces })
}

/// Lays out what `/place jigsaw` asks for: a pool's pieces from the start
/// whose connector named `target` goes at `pos`. `None` if the piece drawn
/// has no such connector.
pub(crate) fn from_pool(
    terrain: &impl Terrain,
    random: &mut CarverRandom,
    pos: [i32; 3],
    seed: i64,
    pool: &'static str,
    target: &str,
    depth: u8,
) -> Option<Begun> {
    // The name has to be one a template already holds.
    let target = Pool::find(pool)?.entries.iter().find_map(|&[index, _]| {
        let mut connectors = Vec::new();
        bake::element(index).append_connectors(&mut connectors);
        let mut names = connectors.iter().map(|connector| connector.name);
        names.find(|&name| name == target)
    })?;
    let settings = Settings {
        pool,
        depth,
        distance: 128,
        heights: [pos[1]; 2],
        reserve: false,
        project: false,
        anchor: Some(target),
        padding: 0,
        keep_water: true,
        aliases: bake::Aliases::none(),
        adjustment: None,
    };
    begin(terrain, random, pos, seed, settings, None, |_| true)
}

/// Map searches only need to know if the first piece fits its biome.
/// Stop before following the connectors into houses and streets.
pub(crate) fn fits(
    terrain: &impl Terrain,
    chunk: (i32, i32),
    seed: i64,
    settings: Settings,
    biomes: TagKey,
) -> bool {
    let mut random = CarverRandom::default();
    random.chunk_seed(seed, chunk.0, chunk.1);
    root(
        terrain,
        &mut random,
        [chunk.0 * 16, 0, chunk.1 * 16],
        seed,
        settings,
        Some(biomes),
        |reference| biomes.contains(terrain.biome(reference.map(|block| block >> 2))),
    )
    .is_some()
}

fn root(
    terrain: &impl Terrain,
    random: &mut CarverRandom,
    [x, _, z]: [i32; 3],
    seed: i64,
    settings: Settings,
    biomes: Option<TagKey>,
    allows: impl FnOnce([i32; 3]) -> bool,
) -> Option<([i32; 3], Layout)> {
    let [lowest, highest] = settings.heights;
    let height = if lowest == highest {
        lowest
    } else {
        random.between(lowest, highest)
    };
    let aliases = select_aliases(settings.aliases, seed, [x, height, z]);
    let rotation = Rotation::ALL[random.below(4) as usize];
    let element = Pool::find(settings.pool)?.first(random)?;
    let first = &bake::element(element);
    let mut parents = Vec::new();
    let offset = if let Some(name) = settings.anchor {
        first
            .shuffled(&mut parents, rotation, random)
            .iter()
            .find(|connector| connector.name == name)?
            .position
    } else {
        [0; 3]
    };
    let mut origin = minus([x, height, z], offset);
    let unadjusted = first.bounds(origin, rotation);
    let [middle_x, _, middle_z] =
        std::array::from_fn(|axis| (unadjusted.min[axis] + unadjusted.max[axis]) / 2);
    if let Some(tag) = biomes
        && !terrain.column_may_have_biome(middle_x >> 2, middle_z >> 2, tag)
    {
        return None;
    }
    let surface = if settings.project {
        terrain.height(Heightmap::WorldSurfaceWg, middle_x, middle_z)
    } else {
        0
    };
    let reference = [middle_x, height + surface, middle_z];
    if !allows(reference) {
        return None;
    }
    origin[1] += surface - 1;
    let bounds = unadjusted.raised(surface - 1);
    let reach = [settings.distance; 3];
    let mut limit = Bounds::spanning(minus(reference, reach), plus(reference, reach));
    if settings.padding != 0 {
        // Padding includes the layers below a flat generator's y 0 origin.
        let bottom = terrain.column_bottom() + settings.padding;
        let top = terrain.top_y() - settings.padding;
        if unadjusted.min[1] < bottom || unadjusted.max[1] > top {
            return None;
        }
        limit.min[1] = limit.min[1].max(bottom);
        limit.max[1] = limit.max[1].min(top);
    }
    let root = Part {
        layout: JigsawPiece {
            element,
            origin,
            rotation,
            ground: 1,
            keep_water: settings.keep_water,
            junctions: Vec::new(),
        },
        bounds,
        depth: 0,
        space: 0,
    };
    let layout = Layout {
        settings,
        aliases,
        parts: vec![root],
        spaces: vec![Space {
            limit,
            used: vec![bounds],
        }],
        pending: BinaryHeap::from([(0, Reverse(0))]),
        parents,
        children: Vec::new(),
        choices: Vec::new(),
    };
    Some((reference, layout))
}
