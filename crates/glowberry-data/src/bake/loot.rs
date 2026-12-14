//! Loot records and the baker that writes their spans.

use std::collections::{BTreeSet, HashMap};

use glowberry_bake::{Error, Image, Pod, Source, Span, Str, Writer, Zeroable, resource_path};
use serde_json::Value;

use crate::{BlockId, ItemId, StaticRegistry, TagKey, loot::*};

use super::book::ns;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct LootRoot {
    /// One-based index into blocks, zero for no table.
    pub by_block: Span<u16>,
    pub blocks: Span<TableRecord>,
    pub named: Span<NamedTable>,
    pub piglin: TableRecord,
    destinations: Span<Span<Str>>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct NamedTable {
    pub name: Str,
    pub table: TableRecord,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct TableRecord {
    pools: Span<PoolRecord>,
    modifiers: Span<FunctionRecord>,
}

impl LootRecord for TableRecord {
    type Value = LootTable;

    fn decode(&self, image: &'static Image) -> LootTable {
        LootTable {
            pools: LootList::new(image, self.pools),
            modifiers: LootList::new(image, self.modifiers),
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct PoolRecord {
    rolls: NumberRecord,
    bonus: NumberRecord,
    conditions: Span<ConditionRecord>,
    entries: Span<EntryRecord>,
    modifiers: Span<FunctionRecord>,
}

impl LootRecord for PoolRecord {
    type Value = LootPool;

    fn decode(&self, image: &'static Image) -> LootPool {
        LootPool {
            rolls: self.rolls.decode(),
            bonus: self.bonus.decode(),
            conditions: LootList::new(image, self.conditions),
            entries: LootList::new(image, self.entries),
            modifiers: LootList::new(image, self.modifiers),
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct NumberRecord {
    trials: i64,
    first: f32,
    second: f32,
    kind: u8,
    _padding: [u8; 7],
}

impl NumberRecord {
    const CONSTANT: u8 = 0;
    const UNIFORM: u8 = 1;
    const BINOMIAL: u8 = 2;

    fn decode(self) -> LootNumber {
        match self.kind {
            Self::CONSTANT => LootNumber::Constant(self.first),
            Self::UNIFORM => LootNumber::Uniform(self.first, self.second),
            Self::BINOMIAL => LootNumber::Binomial(self.trials, self.first),
            _ => panic!("unknown loot number kind {}", self.kind),
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct EntryRecord {
    pub weight: u32,
    pub quality: i32,
    conditions: Span<ConditionRecord>,
    modifiers: Span<FunctionRecord>,
    children: Span<EntryRecord>,
    table: Str,
    item: ItemId,
    kind: u8,
    _padding: u8,
}

impl EntryRecord {
    const UNSUPPORTED: u8 = 0;
    const ITEM: u8 = 1;
    const TABLE: u8 = 2;
    const ALTERNATIVES: u8 = 3;
    const DYNAMIC: u8 = 4;
}

impl LootRecord for EntryRecord {
    type Value = LootEntry;

    fn decode(&self, image: &'static Image) -> LootEntry {
        let conditions = || LootList::new(image, self.conditions);
        match self.kind {
            Self::ITEM => LootEntry::Item {
                item: self.item,
                weight: self.weight,
                quality: self.quality,
                conditions: conditions(),
                modifiers: LootList::new(image, self.modifiers),
            },
            Self::TABLE => {
                let table = image.str(self.table);
                LootEntry::Table {
                    table: (!table.is_empty()).then_some(table),
                    weight: self.weight,
                    quality: self.quality,
                    conditions: conditions(),
                    modifiers: LootList::new(image, self.modifiers),
                }
            }
            Self::ALTERNATIVES => LootEntry::Alternatives {
                children: LootList::new(image, self.children),
                conditions: conditions(),
            },
            Self::DYNAMIC => LootEntry::Dynamic {
                conditions: conditions(),
            },
            _ => LootEntry::Unsupported,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct ConditionRecord {
    offset: Span<[i64; 3]>,
    terms: Span<ConditionRecord>,
    chances: Span<f32>,
    name: Str,
    state: Span<PropertyRecord>,
    enchantments: Span<LevelRecord>,
    items: ItemSetRecord,
    chance: f32,
    block: BlockId,
    kind: u8,
    expected: u8,
}

impl ConditionRecord {
    const UNSUPPORTED: u8 = 0;
    const SURVIVES_EXPLOSION: u8 = 1;
    const ANY_OF: u8 = 2;
    const ALL_OF: u8 = 3;
    const INVERTED: u8 = 4;
    const RANDOM_CHANCE: u8 = 5;
    const TABLE_BONUS: u8 = 6;
    const MATCH_BLOCK: u8 = 7;
    const LOCATION_CHECK: u8 = 8;
    const ENTITY_PRESENT: u8 = 9;
    const MATCH_TOOL: u8 = 10;
    const OPEN_WATER: u8 = 11;
    const BIOME: u8 = 12;
    const PLAYER: u8 = 13;
    const VEHICLE: u8 = 14;
    const FIRE: u8 = 15;
    const LOOTING: u8 = 16;
}

impl LootRecord for ConditionRecord {
    type Value = LootCondition;

    fn decode(&self, image: &'static Image) -> LootCondition {
        let terms = || LootList::new(image, self.terms);
        let block = || BlockMatch {
            block: self.block,
            state: LootList::new(image, self.state),
        };
        match self.kind {
            Self::SURVIVES_EXPLOSION => LootCondition::SurvivesExplosion,
            Self::ANY_OF => LootCondition::AnyOf(terms()),
            Self::ALL_OF => LootCondition::AllOf(terms()),
            Self::INVERTED => LootCondition::Inverted(InvertedCondition(terms())),
            Self::RANDOM_CHANCE => LootCondition::RandomChance(self.chance),
            Self::TABLE_BONUS => LootCondition::TableBonus {
                enchantment: image.str(self.name),
                chances: image.slice(self.chances),
            },
            Self::MATCH_BLOCK => LootCondition::MatchBlock(block()),
            Self::LOCATION_CHECK => LootCondition::LocationCheck {
                offset: image.slice(self.offset)[0],
                block: block(),
            },
            Self::OPEN_WATER => LootCondition::OpenWater(self.expected != 0),
            Self::PLAYER => LootCondition::KilledByPlayer,
            Self::VEHICLE => LootCondition::Vehicle(image.str(self.name)),
            Self::FIRE => LootCondition::OnFire,
            Self::LOOTING => {
                let chances = image.slice(self.chances);
                LootCondition::LootingChance {
                    unenchanted: self.chance,
                    base: chances[0],
                    step: chances[1],
                }
            }
            Self::BIOME => LootCondition::Biome(image.str(self.name)),
            Self::ENTITY_PRESENT => LootCondition::EntityPresent,
            Self::MATCH_TOOL => LootCondition::MatchTool(ToolMatch {
                items: self.items.decode(image),
                enchantments: LootList::new(image, self.enchantments),
            }),
            _ => LootCondition::Unsupported,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct PropertyRecord {
    name: Str,
    value: Str,
}

impl LootRecord for PropertyRecord {
    type Value = (&'static str, &'static str);

    fn decode(&self, image: &'static Image) -> Self::Value {
        (image.str(self.name), image.str(self.value))
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct LevelRecord {
    name: Str,
    level: u8,
    _padding: [u8; 3],
}

impl LootRecord for LevelRecord {
    type Value = (&'static str, u8);

    fn decode(&self, image: &'static Image) -> Self::Value {
        (image.str(self.name), self.level)
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ItemSetRecord {
    items: Span<ItemId>,
    index: u16,
    registry: u8,
    kind: u8,
}

impl ItemSetRecord {
    const ANY: u8 = 0;
    const ITEMS: u8 = 1;
    const TAG: u8 = 2;

    fn decode(self, image: &'static Image) -> ItemSet {
        match self.kind {
            Self::ANY => ItemSet::Any,
            Self::ITEMS => ItemSet::Items(image.slice(self.items)),
            Self::TAG => ItemSet::Tag(TagKey::new(self.registry, self.index)),
            _ => panic!("unknown loot item set kind {}", self.kind),
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct FunctionRecord {
    low: i64,
    high: i64,
    count: NumberRecord,
    conditions: Span<ConditionRecord>,
    options: Span<EnchantmentRecord>,
    name: Str,
    properties: Span<Str>,
    probability: f32,
    block: BlockId,
    flags: u8,
    kind: u8,
}

impl FunctionRecord {
    const UNSUPPORTED: u8 = 0;
    const ENCHANT_RANDOMLY: u8 = 1;
    const SET_POTION: u8 = 2;
    const SET_COUNT: u8 = 3;
    const EXPLOSION_DECAY: u8 = 4;
    const LIMIT_COUNT: u8 = 5;
    const ORE_BONUS: u8 = 6;
    const UNIFORM_BONUS: u8 = 7;
    const BINOMIAL_BONUS: u8 = 8;
    const COPY_STATE: u8 = 9;
    const COPY_COMPONENTS: u8 = 10;
    const SET_DAMAGE: u8 = 11;
    const ENCHANT_WITH_LEVELS: u8 = 12;
    const EXPLORATION_MAP: u8 = 13;
    const MAP_NAME: u8 = 14;
    const DISCARD_UNLOCATED: u8 = 15;
    const LOOTING: u8 = 16;
    const SMELT: u8 = 17;
}

impl LootRecord for FunctionRecord {
    type Value = LootFunction;

    fn decode(&self, image: &'static Image) -> LootFunction {
        let bonus = |formula| LootFunctionKind::ApplyBonus {
            enchantment: image.str(self.name),
            formula,
        };
        let kind = match self.kind {
            Self::LOOTING => LootFunctionKind::LootingIncrease(self.count.decode()),
            Self::SMELT => LootFunctionKind::Smelt,
            Self::EXPLORATION_MAP => {
                // Expand the small set of structure tags once, only when a
                // chest actually selects a map. Searches outlive the roll.
                static TARGETS: std::sync::OnceLock<Vec<Box<[&'static str]>>> =
                    std::sync::OnceLock::new();
                let targets = TARGETS.get_or_init(|| {
                    let loot = crate::loot::loot();
                    loot.slice(loot.destinations)
                        .iter()
                        .map(|&span| {
                            loot.slice(span)
                                .iter()
                                .map(|&name| loot.str(name))
                                .collect()
                        })
                        .collect()
                });
                LootFunctionKind::ExplorationMap(crate::villagers::MapTarget {
                    structures: &targets[self.low as usize],
                    decoration: image.str(self.name),
                    radius: self.high as i32,
                    zoom: self.flags & 7,
                    skip_known: self.flags & 8 != 0,
                })
            }
            Self::MAP_NAME => LootFunctionKind::MapName(image.str(self.name)),
            Self::DISCARD_UNLOCATED => LootFunctionKind::DiscardUnlocated,
            Self::SET_DAMAGE => LootFunctionKind::SetDamage {
                fraction: self.count.decode(),
                add: self.flags != 0,
            },
            Self::ENCHANT_WITH_LEVELS => LootFunctionKind::EnchantWithLevels {
                levels: self.count.decode(),
                options: TagKey::lookup("minecraft:enchantment", image.str(self.name))
                    .expect("validated enchantment tag"),
            },
            Self::ENCHANT_RANDOMLY => LootFunctionKind::EnchantRandomly {
                options: LootList::new(image, self.options),
                only_compatible: self.flags != 0,
            },
            Self::SET_POTION => LootFunctionKind::SetPotion(image.str(self.name)),
            Self::SET_COUNT => LootFunctionKind::SetCount {
                count: self.count.decode(),
                add: self.flags != 0,
            },
            Self::EXPLOSION_DECAY => LootFunctionKind::ExplosionDecay,
            Self::LIMIT_COUNT => LootFunctionKind::LimitCount {
                min: (self.flags & 1 != 0).then_some(self.low),
                max: (self.flags & 2 != 0).then_some(self.high),
            },
            Self::ORE_BONUS => bonus(BonusFormula::OreDrops),
            Self::UNIFORM_BONUS => bonus(BonusFormula::UniformBonusCount {
                multiplier: self.low,
            }),
            Self::BINOMIAL_BONUS => bonus(BonusFormula::BinomialWithBonusCount {
                extra: self.low,
                probability: self.probability,
            }),
            Self::COPY_STATE => LootFunctionKind::CopyState {
                block: self.block,
                properties: LootList::new(image, self.properties),
            },
            Self::COPY_COMPONENTS => LootFunctionKind::CopyBlockEntityComponents,
            _ => LootFunctionKind::Unsupported,
        };
        LootFunction {
            conditions: LootList::new(image, self.conditions),
            kind,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct EnchantmentRecord {
    name: Str,
    supported: ItemSetRecord,
    max_level: u8,
    _padding: [u8; 3],
}

impl LootRecord for EnchantmentRecord {
    type Value = LootEnchantment;

    fn decode(&self, image: &'static Image) -> LootEnchantment {
        LootEnchantment {
            name: image.str(self.name),
            max_level: self.max_level,
            supported: self.supported.decode(image),
        }
    }
}

impl LootRecord for Str {
    type Value = &'static str;

    fn decode(&self, image: &'static Image) -> &'static str {
        image.str(*self)
    }
}

#[cold]
pub(super) fn bake(source: &dyn Source, out: &mut Writer) -> Result<LootRoot, Error> {
    let tables: HashMap<_, _> = source
        .resources("loot_table/blocks")?
        .into_iter()
        .map(|file| (file.id, file.path))
        .collect();
    let predicates: HashMap<_, _> = source
        .resources("predicate")?
        .into_iter()
        .map(|file| Ok((file.id, source.json(&file.path)?)))
        .collect::<Result<_, Error>>()?;
    let mut baker = Baker {
        source,
        out,
        predicates,
        tags: Default::default(),
        destinations: Vec::new(),
        strings: HashMap::new(),
        enchantment_options: HashMap::new(),
        unsupported: BTreeSet::new(),
    };
    let mut by_block = Vec::new();
    let mut blocks = Vec::new();
    let mut indices = HashMap::new();
    let block_names = StaticRegistry::get("minecraft:block").unwrap().entries;
    for &name in block_names {
        // Wall forms share the standing block's table.
        let file = tables.get(name).or_else(|| {
            let (namespace, path) = name.split_once(':')?;
            let standing = path.replacen("wall_", "", 1);
            tables.get(&format!("{namespace}:{standing}"))
        });
        let index = match file {
            Some(file) => {
                if let Some(&index) = indices.get(file) {
                    index
                } else {
                    blocks.push(baker.table(&source.json(file)?)?);
                    let index = u16::try_from(blocks.len()).expect("block loot indices fit in u16");
                    indices.insert(file, index);
                    index
                }
            }
            None => 0,
        };
        by_block.push(index);
    }
    let mut tables = Vec::new();
    for dir in ["chests", "gameplay", "carve", "harvest", "till"] {
        for file in source.resources(&format!("loot_table/{dir}"))? {
            let (namespace, path) = file.id.split_once(':').unwrap();
            if dir != "gameplay" || path == "fishing" || path.starts_with("fishing/") {
                tables.push((format!("{namespace}:{dir}/{path}"), file.path));
            }
        }
    }
    for file in source.resources("loot_table/entities")? {
        let (namespace, path) = file.id.split_once(':').unwrap();
        if matches!(path, "camel_husk" | "zombie_nautilus" | "husk") {
            tables.push((format!("{namespace}:entities/{path}"), file.path));
        }
    }
    tables.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    let mut named = Vec::with_capacity(tables.len());
    for (name, path) in tables {
        named.push(NamedTable {
            name: baker.text(&name),
            table: baker.table(&source.json(&path)?)?,
        });
    }
    let piglin = baker.table(&source.json(&resource_path(
        "loot_table",
        "minecraft:gameplay/piglin_bartering",
    ))?)?;
    for kind in baker.unsupported {
        tracing::debug!("loot tables: {kind} is not supported yet");
    }
    Ok(LootRoot {
        by_block: baker.out.slice(&by_block),
        blocks: baker.out.slice(&blocks),
        named: baker.out.slice(&named),
        piglin,
        destinations: baker.out.slice(&baker.destinations),
    })
}

/// A JSON field that may hold one value or a list of them.
fn many(value: Option<&Value>) -> &[Value] {
    match value {
        None => &[],
        Some(Value::Array(values)) => values,
        Some(value) => std::slice::from_ref(value),
    }
}

struct Baker<'a> {
    tags: super::gameplay::OrderedTags,
    destinations: Vec<Span<Str>>,
    source: &'a dyn Source,
    out: &'a mut Writer,
    predicates: HashMap<String, Value>,
    strings: HashMap<String, Str>,
    enchantment_options: HashMap<Value, Span<EnchantmentRecord>>,
    unsupported: BTreeSet<String>,
}

impl Baker<'_> {
    fn text(&mut self, text: &str) -> Str {
        if let Some(&span) = self.strings.get(text) {
            return span;
        }
        let span = self.out.str(text);
        self.strings.insert(text.to_owned(), span);
        span
    }

    fn table(&mut self, table: &Value) -> Result<TableRecord, Error> {
        Ok(TableRecord {
            pools: self.list(table.get("pools"), Self::pool)?,
            modifiers: self.list(table.get("modifier"), Self::modifier)?,
        })
    }

    fn pool(&mut self, pool: &Value) -> Result<PoolRecord, Error> {
        Ok(PoolRecord {
            rolls: self.number(&pool["rolls"]),
            bonus: pool
                .get("bonus_rolls")
                .map_or_else(NumberRecord::zeroed, |v| self.number(v)),
            conditions: self.list(pool.get("condition"), Self::condition)?,
            entries: self.list(pool.get("entries"), Self::entry)?,
            modifiers: self.list(pool.get("modifier"), Self::modifier)?,
        })
    }

    fn list<T: Pod>(
        &mut self,
        field: Option<&Value>,
        parse: fn(&mut Self, &Value) -> Result<T, Error>,
    ) -> Result<Span<T>, Error> {
        let records = many(field)
            .iter()
            .map(|value| parse(self, value))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(self.out.slice_shared(&records))
    }

    #[cold]
    fn entry(&mut self, entry: &Value) -> Result<EntryRecord, Error> {
        let conditions = self.list(entry.get("condition"), Self::condition)?;
        let mut raw = EntryRecord {
            conditions,
            weight: 1,
            ..EntryRecord::zeroed()
        };
        raw.kind = match entry["type"].as_str().unwrap() {
            kind @ ("minecraft:item" | "minecraft:empty" | "minecraft:loot_table") => {
                raw.weight = u32::try_from(entry["weight"].as_u64().unwrap_or(1)).unwrap();
                raw.quality = i32::try_from(entry["quality"].as_i64().unwrap_or(0)).unwrap();
                raw.modifiers = self.list(entry.get("modifier"), Self::modifier)?;
                if kind == "minecraft:item" {
                    raw.item = ItemId::from_name(entry["name"].as_str().unwrap()).unwrap();
                    EntryRecord::ITEM
                } else {
                    if let Some(name) = entry["value"].as_str() {
                        raw.table = self.text(name);
                    }
                    EntryRecord::TABLE
                }
            }
            "minecraft:alternatives" => {
                raw.children = self.list(entry.get("children"), Self::entry)?;
                EntryRecord::ALTERNATIVES
            }
            "minecraft:dynamic" => EntryRecord::DYNAMIC,
            other => {
                self.unsupported.insert(format!("entry {other}"));
                EntryRecord::UNSUPPORTED
            }
        };
        Ok(raw)
    }

    #[cold]
    fn condition(&mut self, condition: &Value) -> Result<ConditionRecord, Error> {
        if let Some(name) = condition.as_str() {
            if let Some(predicate) = self.predicates.get(name).cloned() {
                return self.condition(&predicate);
            }
            self.unsupported.insert(format!("predicate {name}"));
            return Ok(ConditionRecord::zeroed());
        }
        let mut raw = ConditionRecord::zeroed();
        raw.kind = match condition["type"].as_str().unwrap() {
            "minecraft:survives_explosion" => ConditionRecord::SURVIVES_EXPLOSION,
            kind @ ("minecraft:any_of" | "minecraft:all_of") => {
                raw.terms = self.list(condition.get("terms"), Self::condition)?;
                if kind == "minecraft:any_of" {
                    ConditionRecord::ANY_OF
                } else {
                    ConditionRecord::ALL_OF
                }
            }
            "minecraft:inverted" => {
                let term = self.condition(&condition["term"])?;
                raw.terms = self.out.slice_shared(&[term]);
                ConditionRecord::INVERTED
            }
            "minecraft:killed_by_player" => ConditionRecord::PLAYER,
            "minecraft:random_chance_with_enchanted_bonus"
                if condition["enchantment"] == "minecraft:looting"
                    && condition["enchanted_chance"]["type"] == "minecraft:linear" =>
            {
                let chance = &condition["enchanted_chance"];
                raw.chance = condition["unenchanted_chance"].as_f64().unwrap() as f32;
                raw.chances = self.out.slice(
                    &["base", "per_level_above_first"]
                        .map(|key| chance[key].as_f64().unwrap() as f32),
                );
                ConditionRecord::LOOTING
            }
            "minecraft:random_chance" => {
                raw.chance = condition["chance"].as_f64().unwrap() as f32;
                ConditionRecord::RANDOM_CHANCE
            }
            "minecraft:table_bonus" => {
                raw.name = self.text(condition["enchantment"].as_str().unwrap());
                let chances: Vec<_> = condition["chances"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|c| c.as_f64().unwrap() as f32)
                    .collect();
                raw.chances = self.out.slice_shared(&chances);
                ConditionRecord::TABLE_BONUS
            }
            "minecraft:match_block" => {
                raw.block = BlockId::from_name(condition["blocks"].as_str().unwrap()).unwrap();
                raw.state = self.state(condition.get("state"));
                ConditionRecord::MATCH_BLOCK
            }
            "minecraft:location_check" => {
                let predicate = &condition["predicate"];
                if predicate.as_object().is_some_and(|p| p.len() == 1)
                    && let Some(biomes) = predicate.get("biomes")
                {
                    let terms: Vec<_> = many(Some(biomes))
                        .iter()
                        .filter_map(Value::as_str)
                        .map(|name| ConditionRecord {
                            kind: ConditionRecord::BIOME,
                            name: self.text(name),
                            ..ConditionRecord::zeroed()
                        })
                        .collect();
                    raw.kind = ConditionRecord::ANY_OF;
                    raw.terms = self.out.slice_shared(&terms);
                    return Ok(raw);
                }
                let block = &predicate["block"];
                let only_block = predicate.as_object().is_some_and(|p| p.len() == 1)
                    && block["blocks"].is_string()
                    && block
                        .as_object()
                        .is_some_and(|b| b.keys().all(|k| k == "blocks" || k == "state"));
                if !only_block {
                    self.unsupported
                        .insert("location_check beyond a block".to_owned());
                    return Ok(raw);
                }
                let offset = ["offsetX", "offsetY", "offsetZ"]
                    .map(|key| condition[key].as_i64().unwrap_or(0));
                raw.offset = self.out.slice_shared(&[offset]);
                raw.block = BlockId::from_name(block["blocks"].as_str().unwrap()).unwrap();
                raw.state = self.state(block.get("state"));
                ConditionRecord::LOCATION_CHECK
            }
            "minecraft:entity_properties" => {
                let predicate = &condition["predicate"];
                let hook = &predicate["minecraft:type_specific/fishing_hook"];
                if condition["entity"] == "this"
                    && let Some(vehicle) =
                        predicate["minecraft:vehicle"]["minecraft:entity_type"].as_str()
                {
                    raw.name = self.text(vehicle);
                    ConditionRecord::VEHICLE
                } else if condition["entity"] == "this"
                    && predicate["minecraft:flags"]["is_on_fire"] == true
                {
                    ConditionRecord::FIRE
                } else if condition["entity"] == "this"
                    && predicate.as_object().is_some_and(|p| p.len() == 1)
                    && hook.as_object().is_some_and(|p| p.len() == 1)
                    && let Some(open) = hook["in_open_water"].as_bool()
                {
                    raw.expected = u8::from(open);
                    ConditionRecord::OPEN_WATER
                } else if condition["entity"] == "this"
                    && predicate.as_object().is_some_and(|p| p.is_empty())
                {
                    ConditionRecord::ENTITY_PRESENT
                } else {
                    self.unsupported
                        .insert("entity_properties with a predicate".to_owned());
                    ConditionRecord::UNSUPPORTED
                }
            }
            "minecraft:match_tool" => return Ok(self.match_tool(&condition["predicate"])),
            other => {
                self.unsupported.insert(format!("condition {other}"));
                ConditionRecord::UNSUPPORTED
            }
        };
        Ok(raw)
    }

    fn item_set(&mut self, value: &Value) -> ItemSetRecord {
        if let Some(name) = value.as_str().and_then(|name| name.strip_prefix('#')) {
            let tag = TagKey::lookup("minecraft:item", &ns(name))
                .unwrap_or_else(|| panic!("unknown loot item tag {name}"));
            return ItemSetRecord {
                index: tag.index,
                registry: tag.registry,
                kind: ItemSetRecord::TAG,
                ..ItemSetRecord::zeroed()
            };
        }
        let items: Vec<_> = many(Some(value))
            .iter()
            .map(|name| ItemId::from_name(name.as_str().unwrap()).unwrap())
            .collect();
        ItemSetRecord {
            items: self.out.slice_shared(&items),
            kind: ItemSetRecord::ITEMS,
            ..ItemSetRecord::zeroed()
        }
    }

    fn match_tool(&mut self, predicate: &Value) -> ConditionRecord {
        let items = predicate
            .get("items")
            .map_or_else(ItemSetRecord::zeroed, |items| self.item_set(items));
        let mut enchantments = Vec::new();
        if let Some(predicates) = predicate.get("predicates") {
            for (key, value) in predicates.as_object().unwrap() {
                if key != "minecraft:enchantments" {
                    self.unsupported
                        .insert(format!("match_tool predicate {key}"));
                    return ConditionRecord::zeroed();
                }
                for wanted in value.as_array().unwrap() {
                    enchantments.push(LevelRecord {
                        name: self.text(wanted["enchantments"].as_str().unwrap()),
                        level: u8::try_from(wanted["levels"]["min"].as_u64().unwrap_or(1)).unwrap(),
                        _padding: [0; 3],
                    });
                }
            }
        }
        if predicate
            .as_object()
            .is_some_and(|p| p.keys().any(|k| k != "items" && k != "predicates"))
        {
            self.unsupported
                .insert("match_tool beyond items and enchantments".to_owned());
            return ConditionRecord::zeroed();
        }
        ConditionRecord {
            items,
            enchantments: self.out.slice_shared(&enchantments),
            kind: ConditionRecord::MATCH_TOOL,
            ..ConditionRecord::zeroed()
        }
    }

    fn state(&mut self, state: Option<&Value>) -> Span<PropertyRecord> {
        let mut pairs = Vec::new();
        if let Some(state) = state.and_then(Value::as_object) {
            for (name, value) in state {
                let value = value.as_str().unwrap_or_else(|| {
                    self.unsupported.insert("state ranges".to_owned());
                    ""
                });
                pairs.push(PropertyRecord {
                    name: self.text(name),
                    value: self.text(value),
                });
            }
        }
        self.out.slice_shared(&pairs)
    }

    fn number(&mut self, value: &Value) -> NumberRecord {
        let mut raw = NumberRecord::zeroed();
        if let Some(n) = value.as_f64() {
            raw.first = n as f32;
            return raw;
        }
        match value["type"].as_str().unwrap_or("minecraft:constant") {
            "minecraft:constant" => raw.first = value["value"].as_f64().unwrap() as f32,
            "minecraft:uniform" => {
                raw.kind = NumberRecord::UNIFORM;
                raw.first = value["min"].as_f64().unwrap() as f32;
                raw.second = value["max"].as_f64().unwrap() as f32;
            }
            "minecraft:binomial" => {
                raw.kind = NumberRecord::BINOMIAL;
                raw.trials = value["n"].as_i64().unwrap();
                raw.first = value["p"].as_f64().unwrap() as f32;
            }
            other => {
                self.unsupported.insert(format!("number {other}"));
            }
        }
        raw
    }

    fn enchantment_names(&self, options: &Value, out: &mut Vec<String>) -> Result<(), Error> {
        if options.is_null() {
            out.extend(
                self.source
                    .resources("enchantment")?
                    .into_iter()
                    .map(|file| file.id),
            );
        }
        for entry in many(Some(options)).iter().filter_map(Value::as_str) {
            if let Some(tag) = entry.strip_prefix('#') {
                let tag = self.source.json(&resource_path("tags/enchantment", tag))?;
                self.enchantment_names(&tag["values"], out)?;
            } else if !out.iter().any(|name| name == entry) {
                out.push(entry.to_owned());
            }
        }
        Ok(())
    }

    fn enchantment_options(&mut self, options: &Value) -> Result<Span<EnchantmentRecord>, Error> {
        if let Some(&span) = self.enchantment_options.get(options) {
            return Ok(span);
        }
        let mut names = Vec::new();
        self.enchantment_names(options, &mut names)?;
        let mut records = Vec::with_capacity(names.len());
        for name in names {
            let definition = self.source.json(&resource_path("enchantment", &name))?;
            records.push(EnchantmentRecord {
                name: self.text(&name),
                supported: self.item_set(&definition["supported_items"]),
                max_level: u8::try_from(definition["max_level"].as_u64().unwrap()).unwrap(),
                _padding: [0; 3],
            });
        }
        let span = self.out.slice_shared(&records);
        self.enchantment_options.insert(options.clone(), span);
        Ok(span)
    }

    #[cold]
    fn modifier(&mut self, modifier: &Value) -> Result<FunctionRecord, Error> {
        let mut raw = FunctionRecord {
            conditions: self.list(modifier.get("condition"), Self::condition)?,
            ..FunctionRecord::zeroed()
        };
        raw.kind = match modifier["type"].as_str().unwrap() {
            "minecraft:enchanted_count_increase"
                if modifier["enchantment"] == "minecraft:looting" =>
            {
                raw.count = self.number(&modifier["count"]);
                FunctionRecord::LOOTING
            }
            "minecraft:furnace_smelt" => FunctionRecord::SMELT,
            "minecraft:set_count" => {
                raw.count = self.number(&modifier["count"]);
                raw.flags = u8::from(modifier["add"].as_bool().unwrap_or(false));
                FunctionRecord::SET_COUNT
            }
            "minecraft:set_potion" => {
                raw.name = self.text(modifier["id"].as_str().unwrap());
                FunctionRecord::SET_POTION
            }
            "minecraft:set_damage" => {
                raw.count = self.number(&modifier["damage"]);
                raw.flags = u8::from(modifier["add"].as_bool().unwrap_or(false));
                FunctionRecord::SET_DAMAGE
            }
            "minecraft:enchant_with_levels" => {
                let Some(tag) = modifier["options"]
                    .as_str()
                    .and_then(|name| name.strip_prefix('#'))
                    .and_then(|name| TagKey::lookup("minecraft:enchantment", name))
                else {
                    self.unsupported
                        .insert("enchant_with_levels without a known tag".to_owned());
                    return Ok(raw);
                };
                raw.name = self.text(tag.name());
                raw.count = self.number(&modifier["levels"]);
                FunctionRecord::ENCHANT_WITH_LEVELS
            }
            "minecraft:enchant_randomly" => {
                raw.options = self.enchantment_options(&modifier["options"])?;
                raw.flags = u8::from(modifier["only_compatible"].as_bool().unwrap_or(true));
                FunctionRecord::ENCHANT_RANDOMLY
            }
            "minecraft:explosion_decay" => FunctionRecord::EXPLOSION_DECAY,
            "minecraft:limit_count" => {
                if let Some(min) = modifier["limit"]["min"].as_i64() {
                    raw.low = min;
                    raw.flags |= 1;
                }
                if let Some(max) = modifier["limit"]["max"].as_i64() {
                    raw.high = max;
                    raw.flags |= 2;
                }
                FunctionRecord::LIMIT_COUNT
            }
            "minecraft:apply_bonus" => {
                raw.name = self.text(modifier["enchantment"].as_str().unwrap());
                let parameters = &modifier["parameters"];
                match modifier["formula"].as_str().unwrap() {
                    "minecraft:ore_drops" => FunctionRecord::ORE_BONUS,
                    "minecraft:uniform_bonus_count" => {
                        raw.low = parameters["bonusMultiplier"].as_i64().unwrap();
                        FunctionRecord::UNIFORM_BONUS
                    }
                    "minecraft:binomial_with_bonus_count" => {
                        raw.low = parameters["extra"].as_i64().unwrap();
                        raw.probability = parameters["probability"].as_f64().unwrap() as f32;
                        FunctionRecord::BINOMIAL_BONUS
                    }
                    other => {
                        self.unsupported.insert(format!("bonus formula {other}"));
                        return Ok(FunctionRecord::zeroed());
                    }
                }
            }
            "minecraft:copy_state" => {
                raw.block = BlockId::from_name(modifier["block"].as_str().unwrap()).unwrap();
                let properties: Vec<_> = modifier["properties"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|p| self.text(p.as_str().unwrap()))
                    .collect();
                raw.properties = self.out.slice_shared(&properties);
                FunctionRecord::COPY_STATE
            }
            "minecraft:exploration_map" => {
                let destination = modifier["destination"]
                    .as_str()
                    .ok_or_else(|| Error::new("missing map destination"))?;
                let members = if let Some(tag) = destination.strip_prefix('#') {
                    self.tags
                        .entries(self.source, "worldgen/structure", tag)?
                        .to_vec()
                } else {
                    vec![destination.to_owned()]
                };
                let names: Vec<_> = members.iter().map(|name| self.text(name)).collect();
                raw.low = self.destinations.len() as i64;
                self.destinations.push(self.out.slice_shared(&names));
                raw.name = self.text(
                    modifier["decoration"]
                        .as_str()
                        .unwrap_or("minecraft:mansion"),
                );
                raw.high = modifier["search_radius"].as_i64().unwrap_or(50);
                let zoom = modifier["zoom"].as_i64().unwrap_or(2);
                if !(0..=4).contains(&zoom) || !(0..=100).contains(&raw.high) {
                    return Err(Error::new("invalid exploration map zoom or radius"));
                }
                raw.flags = zoom as u8
                    | (u8::from(modifier["skip_existing_chunks"].as_bool().unwrap_or(true)) << 3);
                FunctionRecord::EXPLORATION_MAP
            }
            "minecraft:set_name"
                if modifier["target"] == "item_name"
                    && modifier["name"]["translate"].is_string() =>
            {
                raw.name = self.text(modifier["name"]["translate"].as_str().unwrap());
                FunctionRecord::MAP_NAME
            }
            "minecraft:filtered"
                if modifier["on_fail"]["type"] == "minecraft:discard"
                    && modifier["item_filter"]["predicates"]["minecraft:map_id"].is_object() =>
            {
                FunctionRecord::DISCARD_UNLOCATED
            }
            "minecraft:copy_components" => FunctionRecord::COPY_COMPONENTS,
            other => {
                self.unsupported.insert(format!("function {other}"));
                FunctionRecord::UNSUPPORTED
            }
        };
        Ok(raw)
    }
}
