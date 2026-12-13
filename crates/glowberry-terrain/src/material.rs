//! Material rules: what the stone of a filled chunk becomes. Bedrock,
//! deepslate, ore veins, and each biome's surface of grass, sand, snow and
//! so on all come from one data-driven rule tree.
//!
//! Worked out clean room from the Minecraft Wiki's description of material
//! (formerly surface) rules and from vanilla treated as a black box through
//! `tools/worldgen-harness`.

use serde_json::{Map, Value};

use crate::{
    density::{Builder, Graph, Lattices, Memo, Mode, Node, NodeId},
    noise::PairedGradientNoise,
    random::{PositionSeeder, Rng, XoroshiroSeeder},
};

/// A block state id.
pub type State = u16;

/// Set of biome registry ids present in a chunk's own quart cells.
/// Holds ids 0..256 inline with an overflow bitset for larger modded registries.
#[derive(Clone, Default)]
pub(crate) struct BiomeSet {
    low: [u64; 4],
    overflow: Vec<u64>,
}

impl BiomeSet {
    #[inline]
    pub fn insert(&mut self, id: u16) {
        let word = usize::from(id) >> 6;
        let bit = 1u64 << (id & 63);
        if word < 4 {
            self.low[word] |= bit;
        } else {
            let idx = word - 4;
            if self.overflow.len() <= idx {
                self.overflow.resize(idx + 1, 0);
            }
            self.overflow[idx] |= bit;
        }
    }

    #[inline]
    pub fn contains(&self, id: u16) -> bool {
        let word = usize::from(id) >> 6;
        let bit = 1u64 << (id & 63);
        if word < 4 {
            self.low[word] & bit != 0
        } else {
            self.overflow.get(word - 4).is_some_and(|&w| w & bit != 0)
        }
    }

    #[inline]
    pub fn contains_any(&self, ids: &[u16]) -> bool {
        ids.iter().any(|&id| self.contains(id))
    }

    /// If the set contains exactly one biome id, returns it.
    pub fn single(&self) -> Option<u16> {
        let mut found = None;
        for (w, &bits) in self.low.iter().enumerate() {
            if bits != 0 {
                if bits.count_ones() > 1 || found.is_some() {
                    return None;
                }
                found = Some((w * 64 + bits.trailing_zeros() as usize) as u16);
            }
        }
        for (w, &bits) in self.overflow.iter().enumerate() {
            if bits != 0 {
                if bits.count_ones() > 1 || found.is_some() {
                    return None;
                }
                found = Some(((w + 4) * 64 + bits.trailing_zeros() as usize) as u16);
            }
        }
        found
    }
}

/// A rule: given a block, maybe a new state for it.
#[derive(Clone, Debug)]
pub enum Rule {
    Block(State),
    /// The first rule that gives a state.
    Sequence(Box<[Rule]>),
    If(Box<Condition>, Box<Rule>),
    /// The badlands' bands of terracotta.
    Bandlands,
    OreVein(Box<OreVein>),
}

/// Chunk-level gate on an `Upscale` node: when every corner covering
/// `y_range` lies strictly inside `(inside_min, inside_max)`, the vein's
/// density is guaranteed `<= 0.0` across the whole chunk.
#[derive(Clone, Copy, Debug)]
struct VeinGate {
    upscale: NodeId,
    inside_min: f32,
    inside_max: f32,
}

#[derive(Clone, Debug)]
pub struct OreVein {
    density: NodeId,
    richness: NodeId,
    gap: NodeId,
    /// Conservative vertical range where `density` can be positive, derived
    /// from the density graph when `density` gates on a y gradient.
    y_range: Option<std::ops::Range<i32>>,
    gate: Option<VeinGate>,
    ore: State,
    raw_ore: State,
    filler: State,
    raw_ore_chance: f32,
}

/// Conservative column-level upper bound on `stone_above` across all floor
/// `Condition::StoneDepth` checks in a specialised rule. For any block with
/// `stone_above > bound.threshold(info)`, every floor `StoneDepth` check in the
/// rule is guaranteed false, so `Rule::specialise_deep` gives the exact result.
#[derive(Clone, Copy, Debug)]
pub(crate) struct FloorDepthBound {
    max_offset: i32,
    uses_surface_depth: bool,
    max_secondary_range: i32,
    has_any: bool,
}

impl FloorDepthBound {
    fn empty() -> Self {
        Self {
            max_offset: i32::MIN,
            uses_surface_depth: false,
            max_secondary_range: 0,
            has_any: false,
        }
    }

    #[inline]
    pub(crate) fn threshold(self, info: &Column) -> i32 {
        if !self.has_any {
            return 0;
        }
        let surface = if self.uses_surface_depth {
            info.surface_depth.max(0)
        } else {
            0
        };
        let secondary = if self.max_secondary_range == 0 {
            0
        } else {
            (((info.secondary + 1.0) / 2.0 * f64::from(self.max_secondary_range)) as i32).max(0)
        };
        1 + self.max_offset + surface + secondary
    }
}

/// One vertical band of a context-free underground rule, compiled once per chunk.
pub(crate) struct BandRule {
    pub range: std::ops::Range<i32>,
    pub kind: BandKind,
}

pub(crate) enum BandKind {
    /// Unconditional replacement of `default_block` with `State`.
    Block(State),
    /// Single vertical gradient choosing `state`, with an optional unconditional fallback.
    GradientBlock {
        random: PositionSeeder,
        true_at: i32,
        false_at: i32,
        state: State,
        fallback: Option<State>,
    },
    /// General rule fallback (e.g. active ore veins or cave-biome bands).
    General(Rule),
}

#[derive(Clone, Debug)]
pub enum Condition {
    /// Biome registry ids, sorted.
    Biome(Box<[u16]>),
    Noise {
        noise: u32,
        min: f64,
        max: f64,
        three_d: bool,
    },
    Gradient {
        random: PositionSeeder,
        true_at: i32,
        false_at: i32,
    },
    YAbove {
        anchor: i32,
        depth_multiplier: i32,
        add_stone_depth: bool,
    },
    Water {
        offset: i32,
        depth_multiplier: i32,
        add_stone_depth: bool,
    },
    Temperature,
    Steep,
    Hole,
    AbovePreliminarySurface,
    StoneDepth {
        offset: i32,
        add_surface_depth: bool,
        secondary_range: i32,
        ceiling: bool,
    },
    Not(Box<Condition>),
}

/// Reads rules and conditions from the material rule and condition
/// registries, building any noises and functions they use into the graph.
pub struct RuleBuilder<'a, 'b> {
    pub rules: &'a Map<String, Value>,
    pub conditions: &'a Map<String, Value>,
    pub density: &'a mut Builder<'b>,
    /// The world's positional random, for named randoms.
    pub random: PositionSeeder,
    /// The lowest block the generator fills and how many it fills, which
    /// vertical anchors count from.
    pub min_y: i32,
    pub height: i32,
}

fn state(name: &str) -> Result<State, String> {
    glowberry_data::BlockId::from_name(name)
        .map(|b| b.default_state().id())
        .ok_or_else(|| format!("unknown block {name}"))
}

impl RuleBuilder<'_, '_> {
    /// A vertical anchor as an absolute y.
    fn anchor(&self, json: &Value) -> Result<i32, String> {
        let o = json.as_object().ok_or("anchor not an object")?;
        let (kind, v) = o.iter().next().ok_or("empty anchor")?;
        let v = v.as_i64().ok_or("anchor not a number")? as i32;
        match kind.as_str() {
            "absolute" => Ok(v),
            "above_bottom" => Ok(self.min_y + v),
            "below_top" => Ok(self.min_y + self.height - 1 - v),
            _ => Err(format!("unknown anchor {kind}")),
        }
    }

    pub fn rule(&mut self, json: &Value) -> Result<Rule, String> {
        if let Value::String(name) = json {
            let json = self
                .rules
                .get(name)
                .ok_or_else(|| format!("unknown material rule {name}"))?;
            return self.rule(json);
        }
        let o = json.as_object().ok_or("material rule not an object")?;
        let field = |name: &str| o.get(name).ok_or_else(|| format!("rule without {name}"));
        let block = |name: &str| state(field(name)?.as_str().ok_or("block not a string")?);
        let kind = o["type"].as_str().ok_or("rule without a type")?;
        Ok(match kind.strip_prefix("minecraft:").unwrap_or(kind) {
            "block" => Rule::Block(block("result_state")?),
            "sequence" => Rule::Sequence(
                field("sequence")?
                    .as_array()
                    .ok_or("sequence not a list")?
                    .iter()
                    .map(|r| self.rule(r))
                    .collect::<Result<_, _>>()?,
            ),
            "condition" => Rule::If(
                Box::new(self.condition(field("if_true")?)?),
                Box::new(self.rule(field("then_run")?)?),
            ),
            "bandlands" => Rule::Bandlands,
            "ore_vein" => {
                let density = self.density.build(field("density")?)?;
                let richness = self.density.build(field("richness")?)?;
                let gap = self.density.build(field("filler_gap")?)?;
                let y_range =
                    positive_y_range(self.density.graph(), density, self.min_y, self.height);
                let gate = detect_vein_gate(self.density.graph(), density);
                Rule::OreVein(Box::new(OreVein {
                    density,
                    richness,
                    gap,
                    y_range,
                    gate,
                    ore: block("ore_block")?,
                    raw_ore: block("raw_ore_block")?,
                    filler: block("filler_block")?,
                    raw_ore_chance: field("raw_ore_chance")?.as_f64().ok_or("chance")? as f32,
                }))
            }
            other => return Err(format!("unknown material rule type {other}")),
        })
    }

    pub fn condition(&mut self, json: &Value) -> Result<Condition, String> {
        if let Value::String(name) = json {
            let json = self
                .conditions
                .get(name)
                .ok_or_else(|| format!("unknown material condition {name}"))?;
            return self.condition(json);
        }
        let o = json.as_object().ok_or("material condition not an object")?;
        let field = |name: &str| {
            o.get(name)
                .ok_or_else(|| format!("condition without {name}"))
        };
        let int = |name: &str| -> Result<i32, String> {
            Ok(field(name)?.as_i64().ok_or("not an integer")? as i32)
        };
        let float = |name: &str| -> Result<f64, String> {
            field(name)?.as_f64().ok_or_else(|| "not a number".into())
        };
        let flag = |name: &str| -> bool { o.get(name).and_then(Value::as_bool).unwrap_or(false) };
        let kind = o["type"].as_str().ok_or("condition without a type")?;
        Ok(match kind.strip_prefix("minecraft:").unwrap_or(kind) {
            "biome" => {
                let registry = glowberry_data::SyncedRegistry::get("minecraft:worldgen/biome")
                    .ok_or("no biome registry")?;
                let names = match field("biome_is")? {
                    Value::String(s) => vec![s.clone()],
                    Value::Array(a) => a
                        .iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect(),
                    _ => return Err("biome_is".into()),
                };
                let mut ids: Vec<u16> = names
                    .iter()
                    .map(|n| {
                        registry
                            .id_of(n)
                            .map(|i| i as u16)
                            .ok_or_else(|| format!("unknown biome {n}"))
                    })
                    .collect::<Result<_, _>>()?;
                ids.sort_unstable();
                Condition::Biome(ids.into())
            }
            "noise_threshold" => Condition::Noise {
                noise: self
                    .density
                    .noise(field("noise")?.as_str().ok_or("noise")?)?,
                min: float("min_threshold")?,
                max: float("max_threshold")?,
                three_d: flag("is_3d"),
            },
            "vertical_gradient" => Condition::Gradient {
                random: self
                    .random
                    .named_seeder(field("random_name")?.as_str().ok_or("random_name")?),
                true_at: self.anchor(field("true_at_and_below")?)?,
                false_at: self.anchor(field("false_at_and_above")?)?,
            },
            "y_above" => Condition::YAbove {
                anchor: self.anchor(field("anchor")?)?,
                depth_multiplier: int("surface_depth_multiplier")?,
                add_stone_depth: flag("add_stone_depth"),
            },
            "water" => Condition::Water {
                offset: int("offset")?,
                depth_multiplier: int("surface_depth_multiplier")?,
                add_stone_depth: flag("add_stone_depth"),
            },
            "temperature" => Condition::Temperature,
            "steep" => Condition::Steep,
            "hole" => Condition::Hole,
            "above_preliminary_surface" => Condition::AbovePreliminarySurface,
            "stone_depth" => Condition::StoneDepth {
                offset: int("offset")?,
                add_surface_depth: flag("add_surface_depth"),
                secondary_range: int("secondary_depth_range")?,
                ceiling: field("surface_type")?.as_str() == Some("ceiling"),
            },
            "not" => Condition::Not(Box::new(self.condition(field("invert")?)?)),
            other => return Err(format!("unknown material condition type {other}")),
        })
    }
}

/// The badlands' 192 bands of terracotta, the same for every badlands in a
/// world: lone orange bands every few blocks, runs of yellow, brown and red
/// laid over them, then a dozen or so white bands with light grey edges.
pub fn clay_bands(random: &mut impl Rng) -> [State; 192] {
    let block = |name: &str| state(name).expect("terracotta");
    let mut bands = [block("minecraft:terracotta"); 192];
    let mut i = 0;
    while i < 192 {
        i += random.next_int_below(5) as usize + 1;
        if i < 192 {
            bands[i] = block("minecraft:orange_terracotta");
        }
        i += 1;
    }
    for (name, min_width) in [
        ("minecraft:yellow_terracotta", 1),
        ("minecraft:brown_terracotta", 2),
        ("minecraft:red_terracotta", 1),
    ] {
        let colour = block(name);
        let runs = random.next_int_below(10) + 6;
        for _ in 0..runs {
            let width = min_width + random.next_int_below(3) as usize;
            let start = random.next_int_below(192) as usize;
            for band in bands.iter_mut().skip(start).take(width) {
                *band = colour;
            }
        }
    }
    let (white, grey) = (
        block("minecraft:white_terracotta"),
        block("minecraft:light_gray_terracotta"),
    );
    let whites = random.next_int_below(7) + 9;
    let mut i = 0;
    for _ in 0..whites {
        if i >= 192 {
            break;
        }
        bands[i] = white;
        if i > 1 && random.next_bool() {
            bands[i - 1] = grey;
        }
        if i + 1 < 192 && random.next_bool() {
            bands[i + 1] = grey;
        }
        i += random.next_int_below(16) as usize + 4;
    }
    bands
}

/// What a column knows while its blocks are worked out.
pub struct Column {
    pub x: i32,
    pub z: i32,
    pub surface_depth: i32,
    pub secondary: f64,
    pub min_surface: i32,
    pub steep: bool,
}

/// What a block knows: its height, and the stone above and below it.
pub struct Here {
    pub y: i32,
    pub stone_above: i32,
    pub stone_below: i32,
    /// The height of the water surface above, if the block is under water.
    pub water: Option<i32>,
}

/// What rules ask of the rest of the generator.
pub trait World {
    fn graph(&self) -> &Graph;
    fn noise(&self, id: u32) -> &PairedGradientNoise {
        &self.graph().noises[id as usize]
    }
    fn mode(&self) -> Mode<'_>;
    /// Column values for [`Self::mode`].
    fn memo(&self) -> &Memo;
    /// A noise at `(x, 0, z)`.
    fn noise_2d(&mut self, id: u32, x: i32, z: i32) -> f32;
    /// A density function at height `y` in the column the rules are working
    /// down, as [`Self::mode`] gives it.
    fn column_value(&mut self, id: NodeId, y: i32) -> f32;
    /// As [`Self::column_value`], when the caller only ever reads heights
    /// within `range` and treats any non-positive value the same as `0.0`.
    fn column_value_in(&mut self, id: NodeId, y: i32, _range: Option<std::ops::Range<i32>>) -> f32 {
        self.column_value(id, y)
    }
    /// Whether any biome in `ids` can occur in the column at `x`, `z`.
    /// Returning `false` must only happen when no height in that column can
    /// zoom to any biome in `ids`.
    fn may_have_any_biome(&self, _ids: &[u16], _x: i32, _z: i32) -> bool {
        true
    }
    /// The biome registry id at a block.
    fn biome(&mut self, x: i32, y: i32, z: i32) -> u16;
    /// Whether a biome is cold enough to snow at a block.
    fn cold(&mut self, x: i32, y: i32, z: i32) -> bool;
    /// The badlands band at a block.
    fn band(&mut self, x: i32, y: i32, z: i32) -> State;
    /// The random ore veins draw from.
    fn ore_random(&self) -> XoroshiroSeeder;
}

impl Rule {
    /// The final unconditional block in the dimension's material rules.
    pub fn fallback(&self) -> State {
        match self {
            Rule::Block(state) => *state,
            Rule::Sequence(rules) => rules
                .last()
                .expect("material sequence has a fallback")
                .fallback(),
            _ => panic!("material rule has no fallback block"),
        }
    }

    /// Calls `f` with every density function the rule samples.
    pub fn for_each_function(&self, f: &mut impl FnMut(NodeId)) {
        match self {
            Rule::Sequence(rules) => rules.iter().for_each(|r| r.for_each_function(f)),
            Rule::If(_, rule) => rule.for_each_function(f),
            Rule::OreVein(vein) => [vein.density, vein.richness, vein.gap]
                .into_iter()
                .for_each(f),
            Rule::Block(_) | Rule::Bandlands => {}
        }
    }

    /// Returns an equivalent rule specialised to chunks whose block biomes are
    /// a subset of `biomes`, and optionally with `AbovePreliminarySurface`
    /// fixed to `above_preliminary`. Drops unreachable branches and flattens
    /// sequences so each block visits only rules that can match this chunk.
    pub(crate) fn specialise(
        &self,
        biomes: &BiomeSet,
        above_preliminary: Option<bool>,
    ) -> Option<Rule> {
        let single = biomes.single();
        self.specialise_inner(biomes, single, above_preliminary)
    }

    fn specialise_inner(
        &self,
        biomes: &BiomeSet,
        single: Option<u16>,
        above_preliminary: Option<bool>,
    ) -> Option<Rule> {
        match self {
            Rule::Block(s) => Some(Rule::Block(*s)),
            Rule::Bandlands => Some(Rule::Bandlands),
            Rule::OreVein(v) => Some(Rule::OreVein(v.clone())),
            Rule::Sequence(rules) => {
                let mut out = Vec::new();
                for r in rules {
                    let Some(spec) = r.specialise_inner(biomes, single, above_preliminary) else {
                        continue;
                    };
                    let unconditional = matches!(spec, Rule::Block(_) | Rule::Bandlands);
                    match spec {
                        Rule::Sequence(nested) => out.extend(nested),
                        other => out.push(other),
                    }
                    if unconditional {
                        break;
                    }
                }
                match out.len() {
                    0 => None,
                    1 => out.pop(),
                    _ => Some(Rule::Sequence(out.into_boxed_slice())),
                }
            }
            Rule::If(cond, rule) => match cond.specialise(biomes, single, above_preliminary) {
                SpecCond::Never => None,
                SpecCond::Always => rule.specialise_inner(biomes, single, above_preliminary),
                SpecCond::Test(c) => {
                    let inner = rule.specialise_inner(biomes, single, above_preliminary)?;
                    Some(Rule::If(Box::new(c), Box::new(inner)))
                }
            },
        }
    }

    /// Drops a trailing unconditional `Rule::Block(default_block)` from a
    /// top-level rule, since `run_rules` only runs on `default_block`.
    pub(crate) fn strip_default_fallback(self, default_block: State) -> Option<Rule> {
        match self {
            Rule::Block(s) if s == default_block => None,
            Rule::Sequence(rules) => {
                let mut v = rules.into_vec();
                if matches!(v.last(), Some(Rule::Block(s)) if *s == default_block) {
                    v.pop();
                }
                match v.len() {
                    0 => None,
                    1 => v.pop(),
                    _ => Some(Rule::Sequence(v.into_boxed_slice())),
                }
            }
            other => Some(other),
        }
    }

    /// Drops any `OreVein` whose lattice gate proves `density <= 0.0` across
    /// the entire chunk, simplifying sequences afterwards.
    pub(crate) fn prune_ore_veins(&self, graph: &Graph, lattices: &Lattices) -> Option<Rule> {
        match self {
            Rule::Block(s) => Some(Rule::Block(*s)),
            Rule::Bandlands => Some(Rule::Bandlands),
            Rule::OreVein(vein) => {
                if let (Some(range), Some(gate)) = (&vein.y_range, vein.gate)
                    && lattices.all_corners_strictly_inside(
                        graph,
                        gate.upscale,
                        range,
                        gate.inside_min,
                        gate.inside_max,
                    )
                {
                    return None;
                }
                Some(Rule::OreVein(vein.clone()))
            }
            Rule::If(cond, inner) => {
                let inner = inner.prune_ore_veins(graph, lattices)?;
                Some(Rule::If(cond.clone(), Box::new(inner)))
            }
            Rule::Sequence(rules) => {
                let mut out = Vec::with_capacity(rules.len());
                for r in rules {
                    let Some(kept) = r.prune_ore_veins(graph, lattices) else {
                        continue;
                    };
                    let unconditional = matches!(kept, Rule::Block(_) | Rule::Bandlands);
                    match kept {
                        Rule::Sequence(nested) => out.extend(nested),
                        other => out.push(other),
                    }
                    if unconditional {
                        break;
                    }
                }
                match out.len() {
                    0 => None,
                    1 => out.pop(),
                    _ => Some(Rule::Sequence(out.into_boxed_slice())),
                }
            }
        }
    }

    /// Whether evaluating this rule reads `stone_above`, `stone_below`, or `water`.
    pub(crate) fn uses_column_context(&self) -> bool {
        match self {
            Rule::Block(_) | Rule::Bandlands | Rule::OreVein(_) => false,
            Rule::Sequence(rules) => rules.iter().any(Rule::uses_column_context),
            Rule::If(cond, inner) => cond.uses_column_context() || inner.uses_column_context(),
        }
    }

    /// Whether evaluating this rule reads `Column::secondary`.
    pub(crate) fn uses_secondary(&self) -> bool {
        match self {
            Rule::Block(_) | Rule::Bandlands | Rule::OreVein(_) => false,
            Rule::Sequence(rules) => rules.iter().any(Rule::uses_secondary),
            Rule::If(cond, inner) => cond.uses_secondary() || inner.uses_secondary(),
        }
    }

    /// Maximum `stone_below` depth this rule can distinguish: `Some(0)` if
    /// `stone_below` is never read, `Some(1)` if only `stone_below <= 1`
    /// (`on_ceiling`) is tested, or `None` if arbitrary depth is needed.
    pub(crate) fn max_stone_below(&self) -> Option<i32> {
        match self {
            Rule::Block(_) | Rule::Bandlands | Rule::OreVein(_) => Some(0),
            Rule::Sequence(rules) => {
                let mut max = 0;
                for r in rules {
                    max = max.max(r.max_stone_below()?);
                }
                Some(max)
            }
            Rule::If(cond, inner) => Some(cond.max_stone_below()?.max(inner.max_stone_below()?)),
        }
    }

    /// Computes a conservative upper bound on `stone_above` for all floor
    /// `StoneDepth` conditions in this rule, or `None` if a negative
    /// `secondary_range` is present.
    pub(crate) fn floor_depth_bound(&self) -> Option<FloorDepthBound> {
        let mut bound = FloorDepthBound::empty();
        self.collect_floor_depth_bound(&mut bound)?;
        Some(bound)
    }

    fn collect_floor_depth_bound(&self, bound: &mut FloorDepthBound) -> Option<()> {
        match self {
            Rule::Block(_) | Rule::Bandlands | Rule::OreVein(_) => Some(()),
            Rule::Sequence(rules) => {
                for r in rules {
                    r.collect_floor_depth_bound(bound)?;
                }
                Some(())
            }
            Rule::If(cond, inner) => {
                cond.collect_floor_depth_bound(bound)?;
                inner.collect_floor_depth_bound(bound)
            }
        }
    }

    /// Specialises this rule assuming every floor `Condition::StoneDepth`
    /// (`ceiling: false`) evaluates to `false`. Valid whenever
    /// `stone_above > self.floor_depth_bound()?.threshold(info)`.
    pub(crate) fn specialise_deep(&self) -> Option<Rule> {
        match self {
            Rule::Block(s) => Some(Rule::Block(*s)),
            Rule::Bandlands => Some(Rule::Bandlands),
            Rule::OreVein(v) => Some(Rule::OreVein(v.clone())),
            Rule::Sequence(rules) => {
                let mut out = Vec::new();
                for r in rules {
                    let Some(spec) = r.specialise_deep() else {
                        continue;
                    };
                    let unconditional = matches!(spec, Rule::Block(_) | Rule::Bandlands);
                    match spec {
                        Rule::Sequence(nested) => out.extend(nested),
                        other => out.push(other),
                    }
                    if unconditional {
                        break;
                    }
                }
                match out.len() {
                    0 => None,
                    1 => out.pop(),
                    _ => Some(Rule::Sequence(out.into_boxed_slice())),
                }
            }
            Rule::If(cond, rule) => match cond.specialise_deep() {
                SpecCond::Never => None,
                SpecCond::Always => rule.specialise_deep(),
                SpecCond::Test(c) => {
                    let inner = rule.specialise_deep()?;
                    Some(Rule::If(Box::new(c), Box::new(inner)))
                }
            },
        }
    }

    /// Compiles a context-free rule into non-overlapping vertical bands so
    /// uniform bands (such as deepslate) and single-gradient bands run without
    /// recursive rule dispatch, and empty bands are skipped entirely.
    pub(crate) fn compile_y_bands(
        &self,
        min_y: i32,
        max_y: i32,
        default_block: State,
    ) -> Vec<BandRule> {
        let mut cuts = Vec::with_capacity(12);
        cuts.push(min_y);
        cuts.push(max_y);
        self.collect_y_cuts(min_y, max_y, &mut cuts);
        cuts.sort_unstable();
        cuts.dedup();
        let mut bands = Vec::with_capacity(cuts.len());
        for pair in cuts.windows(2) {
            let range = pair[0]..pair[1];
            if range.start >= range.end {
                continue;
            }
            let Some(rule) = self
                .specialise_y_range(&range)
                .and_then(|r| r.strip_default_fallback(default_block))
            else {
                continue;
            };
            let kind = classify_band(rule);
            bands.push(BandRule { range, kind });
        }
        bands
    }

    fn collect_y_cuts(&self, min_y: i32, max_y: i32, cuts: &mut Vec<i32>) {
        let mut push = |y: i32| {
            if y > min_y && y < max_y {
                cuts.push(y);
            }
        };
        match self {
            Rule::Block(_) | Rule::Bandlands => {}
            Rule::OreVein(vein) => {
                if let Some(r) = &vein.y_range {
                    push(r.start);
                    push(r.end);
                }
            }
            Rule::If(cond, inner) => {
                cond.collect_y_cuts(min_y, max_y, cuts);
                inner.collect_y_cuts(min_y, max_y, cuts);
            }
            Rule::Sequence(rules) => {
                for r in rules {
                    r.collect_y_cuts(min_y, max_y, cuts);
                }
            }
        }
    }

    fn specialise_y_range(&self, range: &std::ops::Range<i32>) -> Option<Rule> {
        match self {
            Rule::Block(s) => Some(Rule::Block(*s)),
            Rule::Bandlands => Some(Rule::Bandlands),
            Rule::OreVein(vein) => {
                if let Some(vr) = &vein.y_range
                    && (range.end <= vr.start || range.start >= vr.end)
                {
                    return None;
                }
                Some(Rule::OreVein(vein.clone()))
            }
            Rule::Sequence(rules) => {
                let mut out = Vec::new();
                for r in rules {
                    let Some(spec) = r.specialise_y_range(range) else {
                        continue;
                    };
                    let unconditional = matches!(spec, Rule::Block(_) | Rule::Bandlands);
                    match spec {
                        Rule::Sequence(nested) => out.extend(nested),
                        other => out.push(other),
                    }
                    if unconditional {
                        break;
                    }
                }
                match out.len() {
                    0 => None,
                    1 => out.pop(),
                    _ => Some(Rule::Sequence(out.into_boxed_slice())),
                }
            }
            Rule::If(cond, inner) => match cond.specialise_y_range(range) {
                SpecCond::Never => None,
                SpecCond::Always => inner.specialise_y_range(range),
                SpecCond::Test(c) => {
                    let inner = inner.specialise_y_range(range)?;
                    Some(Rule::If(Box::new(c), Box::new(inner)))
                }
            },
        }
    }

    /// Conservative exclusive upper y bound above which this rule always
    /// returns `None`, or `None` if it may match at any height.
    pub(crate) fn max_y_exclusive(&self) -> Option<i32> {
        match self {
            Rule::Block(_) | Rule::Bandlands => None,
            Rule::OreVein(vein) => vein.y_range.as_ref().map(|r| r.end),
            Rule::If(cond, inner) => {
                let cond_max = match cond.as_ref() {
                    Condition::Gradient { false_at, .. } => Some(*false_at),
                    _ => None,
                };
                match (cond_max, inner.max_y_exclusive()) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (Some(a), None) | (None, Some(a)) => Some(a),
                    (None, None) => None,
                }
            }
            Rule::Sequence(rules) => {
                let mut best = i32::MIN;
                for r in rules {
                    best = best.max(r.max_y_exclusive()?);
                }
                Some(best)
            }
        }
    }

    pub fn apply(&self, w: &mut impl World, c: &Column, h: &Here) -> Option<State> {
        match self {
            Rule::Block(s) => Some(*s),
            Rule::Sequence(rules) => rules.iter().find_map(|r| r.apply(w, c, h)),
            Rule::If(condition, rule) => {
                if condition.test(w, c, h) {
                    rule.apply(w, c, h)
                } else {
                    None
                }
            }
            Rule::Bandlands => Some(w.band(c.x, h.y, c.z)),
            Rule::OreVein(vein) => vein.apply(w, [c.x, h.y, c.z]),
        }
    }
}

impl OreVein {
    fn apply(&self, w: &mut impl World, p: [i32; 3]) -> Option<State> {
        if let Some(range) = &self.y_range
            && !range.contains(&p[1])
        {
            return None;
        }
        let density = w.column_value_in(self.density, p[1], self.y_range.clone());
        if density <= 0.0 {
            return None;
        }
        let mut random = w.ore_random().at(p[0], p[1], p[2]);
        if random.next_float() > density {
            return None;
        }
        let richness = w.column_value_in(self.richness, p[1], self.y_range.clone());
        if random.next_float() < richness
            && w.graph().sample_with(self.gap, p, w.mode(), w.memo()) <= 0.0
        {
            return Some(if random.next_float() < self.raw_ore_chance {
                self.raw_ore
            } else {
                self.ore
            });
        }
        Some(self.filler)
    }
}

/// If `id` is a `RangeChoice` over a y gradient whose out-of-range branch is
/// a non-positive constant, returns the tightest range of heights within
/// `min_y..min_y + height` that can enter the in-range branch.
fn positive_y_range(
    graph: &Graph,
    id: NodeId,
    min_y: i32,
    height: i32,
) -> Option<std::ops::Range<i32>> {
    let crate::density::Node::RangeChoice {
        input,
        min,
        max,
        outside,
        ..
    } = graph.nodes[id as usize]
    else {
        return None;
    };
    let crate::density::Node::Constant(outside_val) = graph.nodes[outside as usize] else {
        return None;
    };
    if outside_val > 0.0 {
        return None;
    }
    let crate::density::Node::Gradient(g) = graph.nodes[input as usize] else {
        return None;
    };
    if g.axis != crate::density::Axis::Y {
        return None;
    }
    let mut first = None;
    let mut last = None;
    for y in min_y..min_y + height {
        let v = g.at(y);
        if v >= min && v < max {
            first.get_or_insert(y);
            last = Some(y);
        }
    }
    Some(match (first, last) {
        (Some(start), Some(end)) => start..end + 1,
        _ => min_y..min_y,
    })
}

fn strip_cache(graph: &Graph, mut id: NodeId) -> NodeId {
    while let Node::Cache(inner) = graph.nodes[id as usize] {
        id = inner;
    }
    id
}

/// Detects the vanilla ore-vein gate pattern:
/// `RangeChoice(Y, _, RangeChoice(mask, m_min..m_max, _, <=0), <=0)`
/// where `mask = Cache(RangeChoice(Upscale(toggle), t_min..t_max, Constant(c), _))`
/// and `c` falls outside `[m_min, m_max)`.
fn detect_vein_gate(graph: &Graph, density: NodeId) -> Option<VeinGate> {
    let Node::RangeChoice {
        input: y_in,
        inside: mask_rc,
        outside: y_out,
        ..
    } = graph.nodes[strip_cache(graph, density) as usize]
    else {
        return None;
    };
    if !matches!(graph.nodes[y_out as usize], Node::Constant(c) if c <= 0.0) {
        return None;
    }
    if !matches!(graph.nodes[y_in as usize], Node::Gradient(g) if g.axis == crate::density::Axis::Y)
    {
        return None;
    }
    let Node::RangeChoice {
        input: mask_in,
        min: m_min,
        max: m_max,
        outside: m_out,
        ..
    } = graph.nodes[strip_cache(graph, mask_rc) as usize]
    else {
        return None;
    };
    if !matches!(graph.nodes[m_out as usize], Node::Constant(c) if c <= 0.0) {
        return None;
    }
    let Node::RangeChoice {
        input: toggle_in,
        min: t_min,
        max: t_max,
        inside: t_inside,
        ..
    } = graph.nodes[strip_cache(graph, mask_in) as usize]
    else {
        return None;
    };
    let Node::Constant(in_val) = graph.nodes[strip_cache(graph, t_inside) as usize] else {
        return None;
    };
    if in_val >= m_min && in_val < m_max {
        return None;
    }
    let upscale = strip_cache(graph, toggle_in);
    if !matches!(
        graph.nodes[upscale as usize],
        Node::Upscale {
            cells: [4, 8, 4],
            ..
        }
    ) {
        return None;
    }
    Some(VeinGate {
        upscale,
        inside_min: t_min,
        inside_max: t_max,
    })
}

fn classify_band(rule: Rule) -> BandKind {
    match rule {
        Rule::Block(s) => BandKind::Block(s),
        Rule::If(cond, inner) => {
            if let (
                Condition::Gradient {
                    random,
                    true_at,
                    false_at,
                },
                Rule::Block(state),
            ) = (cond.as_ref(), inner.as_ref())
            {
                BandKind::GradientBlock {
                    random: *random,
                    true_at: *true_at,
                    false_at: *false_at,
                    state: *state,
                    fallback: None,
                }
            } else {
                BandKind::General(Rule::If(cond, inner))
            }
        }
        Rule::Sequence(rules) => {
            if let [Rule::If(cond, inner), Rule::Block(fallback)] = rules.as_ref()
                && let (
                    Condition::Gradient {
                        random,
                        true_at,
                        false_at,
                    },
                    Rule::Block(state),
                ) = (cond.as_ref(), inner.as_ref())
            {
                BandKind::GradientBlock {
                    random: *random,
                    true_at: *true_at,
                    false_at: *false_at,
                    state: *state,
                    fallback: Some(*fallback),
                }
            } else {
                BandKind::General(Rule::Sequence(rules))
            }
        }
        other => BandKind::General(other),
    }
}

enum SpecCond {
    Always,
    Never,
    Test(Condition),
}

impl Condition {
    fn specialise(
        &self,
        biomes: &BiomeSet,
        single: Option<u16>,
        above_preliminary: Option<bool>,
    ) -> SpecCond {
        match self {
            Condition::AbovePreliminarySurface => match above_preliminary {
                Some(true) => SpecCond::Always,
                Some(false) => SpecCond::Never,
                None => SpecCond::Test(Condition::AbovePreliminarySurface),
            },
            Condition::Biome(ids) => {
                if !biomes.contains_any(ids) {
                    return SpecCond::Never;
                }
                if let Some(only) = single
                    && ids.binary_search(&only).is_ok()
                {
                    return SpecCond::Always;
                }
                let kept: Vec<u16> = ids
                    .iter()
                    .copied()
                    .filter(|&id| biomes.contains(id))
                    .collect();
                SpecCond::Test(Condition::Biome(kept.into_boxed_slice()))
            }
            Condition::Not(inner) => match inner.specialise(biomes, single, above_preliminary) {
                SpecCond::Always => SpecCond::Never,
                SpecCond::Never => SpecCond::Always,
                SpecCond::Test(c) => SpecCond::Test(Condition::Not(Box::new(c))),
            },
            other => SpecCond::Test(other.clone()),
        }
    }

    fn uses_column_context(&self) -> bool {
        match self {
            Condition::StoneDepth { .. } | Condition::Water { .. } => true,
            Condition::YAbove {
                add_stone_depth, ..
            } => *add_stone_depth,
            Condition::Not(inner) => inner.uses_column_context(),
            Condition::Biome(_)
            | Condition::Noise { .. }
            | Condition::Gradient { .. }
            | Condition::Temperature
            | Condition::Steep
            | Condition::Hole
            | Condition::AbovePreliminarySurface => false,
        }
    }

    fn uses_secondary(&self) -> bool {
        match self {
            Condition::StoneDepth {
                secondary_range, ..
            } => *secondary_range != 0,
            Condition::Not(inner) => inner.uses_secondary(),
            _ => false,
        }
    }

    fn max_stone_below(&self) -> Option<i32> {
        match self {
            Condition::StoneDepth {
                offset,
                add_surface_depth,
                secondary_range,
                ceiling: true,
            } => (*offset == 0 && !add_surface_depth && *secondary_range == 0).then_some(1),
            Condition::Not(inner) => inner.max_stone_below(),
            _ => Some(0),
        }
    }

    fn collect_floor_depth_bound(&self, bound: &mut FloorDepthBound) -> Option<()> {
        match self {
            Condition::StoneDepth {
                offset,
                add_surface_depth,
                secondary_range,
                ceiling: false,
            } => {
                if *secondary_range < 0 {
                    return None;
                }
                bound.has_any = true;
                bound.max_offset = bound.max_offset.max(*offset);
                bound.uses_surface_depth |= *add_surface_depth;
                bound.max_secondary_range = bound.max_secondary_range.max(*secondary_range);
                Some(())
            }
            Condition::Not(inner) => inner.collect_floor_depth_bound(bound),
            _ => Some(()),
        }
    }

    fn specialise_deep(&self) -> SpecCond {
        match self {
            Condition::StoneDepth { ceiling: false, .. } => SpecCond::Never,
            Condition::Not(inner) => match inner.specialise_deep() {
                SpecCond::Always => SpecCond::Never,
                SpecCond::Never => SpecCond::Always,
                SpecCond::Test(c) => SpecCond::Test(Condition::Not(Box::new(c))),
            },
            other => SpecCond::Test(other.clone()),
        }
    }

    fn collect_y_cuts(&self, min_y: i32, max_y: i32, cuts: &mut Vec<i32>) {
        match self {
            Condition::Gradient {
                true_at, false_at, ..
            } => {
                let a = true_at.saturating_add(1);
                if a > min_y && a < max_y {
                    cuts.push(a);
                }
                if *false_at > min_y && *false_at < max_y {
                    cuts.push(*false_at);
                }
            }
            Condition::Not(inner) => inner.collect_y_cuts(min_y, max_y, cuts),
            _ => {}
        }
    }

    fn specialise_y_range(&self, range: &std::ops::Range<i32>) -> SpecCond {
        match self {
            Condition::Gradient {
                true_at, false_at, ..
            } => {
                if range.end - 1 <= *true_at {
                    SpecCond::Always
                } else if range.start > *true_at && range.start >= *false_at {
                    SpecCond::Never
                } else {
                    SpecCond::Test(self.clone())
                }
            }
            Condition::Not(inner) => match inner.specialise_y_range(range) {
                SpecCond::Always => SpecCond::Never,
                SpecCond::Never => SpecCond::Always,
                SpecCond::Test(c) => SpecCond::Test(Condition::Not(Box::new(c))),
            },
            other => SpecCond::Test(other.clone()),
        }
    }

    fn test(&self, w: &mut impl World, c: &Column, h: &Here) -> bool {
        let stone = |add: bool| if add { h.stone_above } else { 0 };
        match self {
            Condition::Biome(ids) => {
                if !w.may_have_any_biome(ids, c.x, c.z) {
                    return false;
                }
                let biome = w.biome(c.x, h.y, c.z);
                if ids.len() == 1 {
                    ids[0] == biome
                } else {
                    ids.binary_search(&biome).is_ok()
                }
            }
            Condition::Noise {
                noise,
                min,
                max,
                three_d,
            } => {
                let v = f64::from(if *three_d {
                    w.noise(*noise)
                        .sample(f64::from(c.x), f64::from(h.y), f64::from(c.z))
                } else {
                    w.noise_2d(*noise, c.x, c.z)
                });
                v >= *min && v <= *max
            }
            Condition::Gradient {
                random,
                true_at,
                false_at,
            } => {
                if h.y <= *true_at {
                    return true;
                }
                if h.y >= *false_at {
                    return false;
                }
                let chance = f64::from(false_at - h.y) / f64::from(false_at - true_at);
                f64::from(random.float_at(c.x, h.y, c.z)) < chance
            }
            Condition::YAbove {
                anchor,
                depth_multiplier,
                add_stone_depth,
            } => h.y + stone(*add_stone_depth) >= anchor + c.surface_depth * depth_multiplier,
            Condition::Water {
                offset,
                depth_multiplier,
                add_stone_depth,
            } => h.water.is_none_or(|water| {
                h.y + stone(*add_stone_depth) >= water + offset + c.surface_depth * depth_multiplier
            }),
            Condition::Temperature => w.cold(c.x, h.y, c.z),
            Condition::Steep => c.steep,
            Condition::Hole => c.surface_depth <= 0,
            Condition::AbovePreliminarySurface => h.y >= c.min_surface,
            Condition::StoneDepth {
                offset,
                add_surface_depth,
                secondary_range,
                ceiling,
            } => {
                let depth = if *ceiling {
                    h.stone_below
                } else {
                    h.stone_above
                };
                let surface = if *add_surface_depth {
                    c.surface_depth
                } else {
                    0
                };
                let secondary = if *secondary_range == 0 {
                    0
                } else {
                    ((c.secondary + 1.0) / 2.0 * f64::from(*secondary_range)) as i32
                };
                depth <= 1 + offset + surface + secondary
            }
            Condition::Not(inner) => !inner.test(w, c, h),
        }
    }
}
