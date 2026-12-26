//! Loot records and the baker that writes their spans.

use std::collections::{BTreeSet, HashMap};

use glowberry_bake::{Error, Image, Pod, Source, Span, Str, Writer, Zeroable};
use serde_json::Value;

use crate::{BlockId, ItemId, StaticRegistry, SyncedRegistry, TagKey, loot::*};

use super::book::ns;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct LootRoot {
    /// Standing block and one-based table index, zero for no table.
    pub by_block: Span<[u16; 2]>,
    pub blocks: Span<TableRecord>,
    pub unnamed: Span<Str>,
    pub named: Span<NamedTable>,
    inline: Span<TableRecord>,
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
    first: f32,
    second: f32,
    trials: u16,
    kind: u8,
    _padding: u8,
}

impl NumberRecord {
    const CONSTANT: u8 = 0;
    const UNIFORM: u8 = 1;
    const BINOMIAL: u8 = 2;

    fn decode(self) -> LootNumber {
        match self.kind {
            Self::CONSTANT => LootNumber::Constant(self.first),
            Self::UNIFORM => LootNumber::Uniform(self.first, self.second),
            Self::BINOMIAL => LootNumber::Binomial(self.trials.into(), self.first),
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
    inline: u8,
}

impl EntryRecord {
    const UNSUPPORTED: u8 = 0;
    const ITEM: u8 = 1;
    const TABLE: u8 = 2;
    const ALTERNATIVES: u8 = 3;
    const DYNAMIC: u8 = 4;
    const TAG: u8 = 5;
}

impl LootRecord for EntryRecord {
    type Value = LootEntry;

    fn decode(&self, image: &'static Image) -> LootEntry {
        let conditions = || LootList::new(image, self.conditions);
        match self.kind {
            Self::TAG => LootEntry::Tag {
                tag: TagKey::baked("minecraft:item", image.str(self.table))
                    .expect("validated item tag"),
                conditions: conditions(),
                modifiers: LootList::new(image, self.modifiers),
            },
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
                    inline: self.inline.checked_sub(1).map(|index| {
                        let loot = crate::loot::loot();
                        loot.slice(loot.inline)[usize::from(index)].decode(image)
                    }),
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
            _ => panic!("invalid baked LootEntry {}", self.kind),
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
    const SUBJECT: u8 = 17;
    const SHEEP: u8 = 18;
    const CHICKEN: u8 = 19;
    const MOOSHROOM: u8 = 20;
    const CUBE: u8 = 21;
    const CAPTAIN: u8 = 22;
    const SKELETON: u8 = 23;
    const SMELTS: u8 = 24;
    const FROG: u8 = 25;
    const LIGHTNING: u8 = 26;
    const FIREBALL: u8 = 27;
    const NAMED: u8 = 28;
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
            Self::NAMED => LootCondition::Named(NamedCondition {
                name: self.name,
                stock: terms(),
            }),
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
            Self::VEHICLE => LootCondition::Vehicle(image.str(self.name), self.expected != 0),
            Self::SUBJECT => LootCondition::Subject(image.str(self.name)),
            Self::SHEEP => LootCondition::Sheep(image.str(self.name)),
            Self::CHICKEN => LootCondition::Chicken(image.str(self.name)),
            Self::MOOSHROOM => LootCondition::Mooshroom(image.str(self.name)),
            Self::CUBE => LootCondition::SmallCube(self.expected != 0),
            Self::CAPTAIN => LootCondition::Captain,
            Self::SKELETON => LootCondition::SkeletonKiller,
            Self::SMELTS => LootCondition::Smelts,
            Self::FROG => LootCondition::Frog(image.str(self.name)),
            Self::LIGHTNING => LootCondition::Lightning,
            Self::FIREBALL => LootCondition::Fireball,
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
            _ => panic!("invalid baked LootCondition {}", self.kind),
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
    options: Span<u16>,
    name: Str,
    properties: Span<Str>,
    values: Span<NamedNumber>,
    probability: f32,
    _padding: u32,
    block: BlockId,
    flags: u8,
    kind: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct NamedNumber {
    name: Str,
    number: NumberRecord,
}
impl LootRecord for NamedNumber {
    type Value = (&'static str, LootNumber);
    fn decode(&self, image: &'static Image) -> Self::Value {
        (image.str(self.name), self.number.decode())
    }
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
    const TRIM: u8 = 18;
    const INSTRUMENT: u8 = 19;
    const AMPLIFIER: u8 = 20;
    const ENCHANTMENTS: u8 = 21;
    const STEW: u8 = 22;
}

impl LootRecord for FunctionRecord {
    type Value = LootFunction;

    fn decode(&self, image: &'static Image) -> LootFunction {
        let bonus = |formula| LootFunctionKind::ApplyBonus {
            enchantment: image.str(self.name),
            formula,
        };
        let kind = match self.kind {
            Self::LOOTING => LootFunctionKind::LootingIncrease(self.count.decode(), self.high),
            Self::TRIM => LootFunctionKind::Trim(image.str(self.name)),
            Self::INSTRUMENT => LootFunctionKind::Instrument(
                TagKey::baked("minecraft:instrument", image.str(self.name))
                    .expect("validated instrument tag"),
            ),
            Self::AMPLIFIER => LootFunctionKind::Amplifier(self.count.decode()),
            Self::ENCHANTMENTS => LootFunctionKind::Enchantments(LootList::new(image, self.values)),
            Self::STEW => LootFunctionKind::Stew(LootList::new(image, self.values)),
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
                options: TagKey::baked("minecraft:enchantment", image.str(self.name))
                    .expect("validated enchantment tag"),
            },
            Self::ENCHANT_RANDOMLY => LootFunctionKind::EnchantRandomly {
                options: match image.str(self.name) {
                    "" => LootEnchantments::Listed(image.slice(self.options)),
                    tag => LootEnchantments::Tag(
                        TagKey::baked("minecraft:enchantment", tag)
                            .expect("validated enchantment tag"),
                    ),
                },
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
            Self::COPY_COMPONENTS => {
                LootFunctionKind::CopyBlockEntityComponents(LootList::new(image, self.properties))
            }
            _ => panic!("invalid baked LootFunctionKind {}", self.kind),
        };
        LootFunction {
            conditions: LootList::new(image, self.conditions),
            kind,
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
    let mut tables = source.resources("loot_table")?;
    tables.sort_unstable_by(|a, b| a.id.cmp(&b.id));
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
        unsupported: BTreeSet::new(),
        inline: Vec::new(),
    };
    let mut named = Vec::new();
    let mut blocks = Vec::new();
    let mut unnamed = Vec::new();
    let mut indices = HashMap::new();
    for file in tables {
        let table = source.json(&file.path)?;
        // Only exceptions need storage. Every stock table uses its own id.
        match table.get("random_sequence") {
            None => unnamed.push(baker.text(&file.id)),
            Some(id) if id == &file.id => {}
            _ => {
                return Err(Error::new(format!(
                    "unexpected random sequence in {}",
                    file.id
                )));
            }
        }
        let table = baker.table(&table)?;
        if let Some((namespace, path)) = file.id.split_once(":blocks/")
            && let Some(block) = BlockId::from_name(&format!("{namespace}:{path}"))
        {
            blocks.push(table);
            indices.insert(
                block.name(),
                [block.0, u16::try_from(blocks.len()).unwrap()],
            );
        } else {
            named.push(NamedTable {
                name: baker.text(&file.id),
                table,
            });
        }
    }
    if !baker.unsupported.is_empty() {
        return Err(Error::new(format!(
            "unsupported loot definitions: {:?}",
            baker.unsupported
        )));
    }
    let by_block: Vec<_> = StaticRegistry::get("minecraft:block")
        .unwrap()
        .entries
        .iter()
        .map(|&id| {
            indices
                .get(id)
                .or_else(|| indices.get(id.replacen("wall_", "", 1).as_str()))
                .copied()
                .unwrap_or_default()
        })
        .collect();
    Ok(LootRoot {
        inline: baker.out.slice(&baker.inline),
        blocks: baker.out.slice(&blocks),
        unnamed: baker.out.slice(&unnamed),
        by_block: baker.out.slice(&by_block),
        named: baker.out.slice(&named),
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
    unsupported: BTreeSet<String>,
    inline: Vec<TableRecord>,
}

fn validate_entity_predicate(predicate: &Value) -> Result<(), Error> {
    fn single(value: &Value) -> bool {
        match value {
            Value::Object(fields) => fields.len() == 1 && fields.values().all(single),
            Value::Array(items) => items.len() == 1 && single(&items[0]),
            _ => true,
        }
    }
    if let Some(fields) = predicate.as_object()
        && fields.values().all(single)
        && (fields.len() <= 1
            || (fields.len() == 2
                && ((predicate["minecraft:components"]["minecraft:sheep/color"].is_string()
                    && predicate["minecraft:type_specific/sheep"]["sheared"] == false)
                    || (predicate["minecraft:vehicle"]["minecraft:entity_type"].is_string()
                        && predicate["minecraft:flags"]["is_baby"] == true))))
    {
        return Ok(());
    }
    Err(Error::new(format!(
        "unsupported entity predicate {predicate}"
    )))
}

fn loot_tag(registry: &str, value: &Value) -> Result<TagKey, Error> {
    value
        .as_str()
        .and_then(|s| s.strip_prefix('#'))
        .and_then(|name| TagKey::lookup(registry, &ns(name)))
        .ok_or_else(|| Error::new(format!("unknown {registry} tag {value}")))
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
                    } else if kind == "minecraft:loot_table" {
                        let table = self.table(&entry["value"])?;
                        self.inline.push(table);
                        raw.inline = self
                            .inline
                            .len()
                            .try_into()
                            .map_err(|_| Error::new("too many inline loot tables"))?;
                    }
                    EntryRecord::TABLE
                }
            }
            "minecraft:tag" if entry["expand"] == true => {
                let tag = loot_tag("minecraft:item", &entry["items"])?;
                raw.table = self.text(tag.name());
                raw.weight = u32::try_from(entry["weight"].as_u64().unwrap_or(1)).unwrap();
                raw.quality = i32::try_from(entry["quality"].as_i64().unwrap_or(0)).unwrap();
                raw.modifiers = self.list(entry.get("modifier"), Self::modifier)?;
                EntryRecord::TAG
            }
            "minecraft:alternatives" => {
                raw.children = self.list(entry.get("children"), Self::entry)?;
                EntryRecord::ALTERNATIVES
            }
            "minecraft:dynamic" if entry["name"] == "minecraft:sherds" => EntryRecord::DYNAMIC,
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
                // A data pack can put another predicate under the name.
                let term = self.condition(&predicate)?;
                return Ok(ConditionRecord {
                    kind: ConditionRecord::NAMED,
                    name: self.text(name),
                    terms: self.out.slice_shared(&[term]),
                    ..ConditionRecord::zeroed()
                });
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
            "minecraft:damage_source_properties" => {
                let p = &condition["predicate"];
                if p["source_entity"]["minecraft:entity_type"] == "minecraft:frog" {
                    raw.name = self.text(
                        p["source_entity"]["minecraft:components"]["minecraft:frog/variant"]
                            .as_str()
                            .unwrap_or(""),
                    );
                    ConditionRecord::FROG
                } else if p["tags"][0]["id"] == "#minecraft:is_lightning" {
                    ConditionRecord::LIGHTNING
                } else if p["tags"][0]["id"] == "#minecraft:is_projectile"
                    && p["direct_entity"]["minecraft:entity_type"] == "minecraft:fireball"
                {
                    ConditionRecord::FIREBALL
                } else {
                    return Err(Error::new(format!("unknown damage predicate {p}")));
                }
            }
            "minecraft:entity_properties" => {
                let predicate = &condition["predicate"];
                validate_entity_predicate(predicate)?;
                let hook = &predicate["minecraft:type_specific/fishing_hook"];
                let components = &predicate["minecraft:components"];
                let cube = &predicate["minecraft:type_specific/cube_mob"]["size"];
                if condition["entity"] == "attacker"
                    && predicate["minecraft:entity_type"] == "#minecraft:skeletons"
                {
                    ConditionRecord::SKELETON
                } else if condition["entity"] == "direct_attacker"
                    && predicate["minecraft:equipment"]["mainhand"]["predicates"]["minecraft:enchantments"]
                        [0]["enchantments"]
                        == "#minecraft:smelts_loot"
                {
                    ConditionRecord::SMELTS
                } else if condition["entity"] != "this" {
                    return Err(Error::new(format!("unknown loot subject {condition}")));
                } else if let Some(id) = predicate["minecraft:entity_type"].as_str() {
                    raw.name = self.text(id);
                    ConditionRecord::SUBJECT
                } else if let Some(id) = components["minecraft:sheep/color"].as_str()
                    && predicate["minecraft:type_specific/sheep"]["sheared"] == false
                {
                    raw.name = self.text(id);
                    ConditionRecord::SHEEP
                } else if let Some(id) = components["minecraft:chicken/variant"].as_str() {
                    raw.name = self.text(id);
                    ConditionRecord::CHICKEN
                } else if let Some(id) = components["minecraft:mooshroom/variant"].as_str() {
                    raw.name = self.text(id);
                    ConditionRecord::MOOSHROOM
                } else if cube == 1 || cube == &serde_json::json!({"min": 2}) {
                    raw.expected = u8::from(cube == 1);
                    ConditionRecord::CUBE
                } else if predicate["minecraft:type_specific/raider"]["is_captain"] == true {
                    ConditionRecord::CAPTAIN
                } else if let Some(vehicle) =
                    predicate["minecraft:vehicle"]["minecraft:entity_type"].as_str()
                {
                    raw.name = self.text(vehicle);
                    raw.expected = u8::from(predicate["minecraft:flags"]["is_baby"] == true);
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
                raw.trials = value["n"].as_u64().unwrap().try_into().unwrap();
                raw.first = value["p"].as_f64().unwrap() as f32;
            }
            other => {
                self.unsupported.insert(format!("number {other}"));
            }
        }
        raw
    }

    /// A tag by name, or the ids of a list. No options means every one.
    fn enchantment_options(&mut self, options: &Value) -> Result<(Str, Span<u16>), Error> {
        if options.as_str().is_some_and(|name| name.starts_with('#')) {
            let tag = loot_tag("minecraft:enchantment", options)?;
            return Ok((self.text(tag.name()), self.out.slice_shared(&[])));
        }
        let registry = SyncedRegistry::get("minecraft:enchantment").expect("enchantments");
        let names = match options {
            Value::Null => registry.entries.to_vec(),
            _ => many(Some(options))
                .iter()
                .filter_map(Value::as_str)
                .collect(),
        };
        let ids = names
            .into_iter()
            .map(|name| {
                registry
                    .id_of(&ns(name))
                    .map(|id| id as u16)
                    .ok_or_else(|| Error::new(format!("unknown enchantment {name} in loot")))
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok((self.text(""), self.out.slice_shared(&ids)))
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
                raw.high = modifier["limit"].as_i64().unwrap_or(i64::MAX);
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
                    .and_then(|name| TagKey::lookup("minecraft:enchantment", &ns(name)))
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
                (raw.name, raw.options) = self.enchantment_options(&modifier["options"])?;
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
            "minecraft:copy_components" if modifier["source"] == "block_entity" => {
                let fields: Vec<_> = many(modifier.get("include"))
                    .iter()
                    .map(|v| self.text(v.as_str().unwrap()))
                    .collect();
                raw.properties = self.out.slice_shared(&fields);
                FunctionRecord::COPY_COMPONENTS
            }
            "minecraft:set_components"
                if modifier["components"]["minecraft:trim"]["material"] == "minecraft:copper" =>
            {
                raw.name = self.text(
                    modifier["components"]["minecraft:trim"]["pattern"]
                        .as_str()
                        .unwrap(),
                );
                FunctionRecord::TRIM
            }
            "minecraft:set_ominous_bottle_amplifier" => {
                raw.count = self.number(&modifier["amplifier"]);
                FunctionRecord::AMPLIFIER
            }
            "minecraft:set_instrument" => {
                let tag = loot_tag("minecraft:instrument", &modifier["options"])?;
                raw.name = self.text(tag.name());
                FunctionRecord::INSTRUMENT
            }
            "minecraft:set_enchantments" => {
                let values: Vec<_> = modifier["enchantments"]
                    .as_object()
                    .unwrap()
                    .iter()
                    .map(|(k, v)| NamedNumber {
                        name: self.text(k),
                        number: self.number(v),
                    })
                    .collect();
                raw.values = self.out.slice_shared(&values);
                FunctionRecord::ENCHANTMENTS
            }
            "minecraft:set_stew_effect" => {
                let values: Vec<_> = many(modifier.get("effects"))
                    .iter()
                    .map(|v| NamedNumber {
                        name: self.text(v["type"].as_str().unwrap()),
                        number: self.number(&v["duration"]),
                    })
                    .collect();
                raw.values = self.out.slice_shared(&values);
                FunctionRecord::STEW
            }
            other => {
                self.unsupported.insert(format!("function {other}"));
                FunctionRecord::UNSUPPORTED
            }
        };
        Ok(raw)
    }
}

#[test]
fn mod_tables_can_omit_sequences_but_not_hide_unsupported_conditions() {
    let bake_table = |json: &str| {
        let source = glowberry_bake::MemorySource::new([
            (
                "data/minecraft/loot_table/base.json".into(),
                br#"{"random_sequence":"minecraft:base"}"#.to_vec(),
            ),
            ("data/minecraft/predicate/base.json".into(), b"{}".to_vec()),
            (
                "data/example/loot_table/reward.json".into(),
                json.as_bytes().to_vec(),
            ),
        ]);
        bake(&source, &mut Writer::new())
    };
    let root = bake_table(r#"{"pools":[]}"#).unwrap();
    assert_eq!(root.unnamed.len(), 1);
    let invalid = r#"{"pools":[{"rolls":1,"entries":[],"condition":{
        "type":"minecraft:entity_properties","entity":"this","predicate":{
            "minecraft:entity_type":"minecraft:pig","minecraft:flags":{"is_on_fire":true}
        }
    }}]}"#;
    assert!(
        bake_table(invalid).is_err_and(|e| e.to_string().contains("unsupported entity predicate"))
    );
}

#[test]
fn mod_enchantment_options_default_to_minecraft() {
    let table = br##"{"pools":[],"modifier":{"type":"minecraft:enchant_with_levels",
        "options":"#on_random_loot","levels":10}}"##;
    let source = glowberry_bake::MemorySource::new([
        ("data/minecraft/loot_table/base.json".into(), b"{}".to_vec()),
        ("data/example/loot_table/reward.json".into(), table.to_vec()),
        ("data/minecraft/predicate/base.json".into(), b"{}".to_vec()),
    ]);
    bake(&source, &mut Writer::new()).unwrap();
}
