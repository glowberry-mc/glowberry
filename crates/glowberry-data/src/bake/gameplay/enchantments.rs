use std::{collections::HashMap, sync::OnceLock};

use glowberry_bake::{Error, Pod, RawSpan, SectionData, Source, Span, Str, View, Writer, Zeroable};
use serde_json::Value;

use super::{Decoded, File, OrderedTags, Tag};
use crate::{
    SyncedRegistry, TagKey,
    enchantments::{
        Action, Amount, Condition, Effect, Enchantment, Flag, MobEquipment, Operation, Set, Sound,
        Target, ValueKind,
    },
};

const ITEM: &str = "minecraft:item";
const ENCHANTMENT: &str = "minecraft:enchantment";

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct Root {
    definitions: Span<Definition>,
    equipment_tag: Tag,
    min_cost: u16,
    max_cost_span: u16,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Definition {
    min_cost: [i32; 2],
    max_cost: [i32; 2],
    supported: SetRecord,
    primary: SetRecord,
    exclusive: SetRecord,
    effects: Span<EffectRecord>,
    weight: u16,
    slots: u8,
    max_level: u8,
    anvil_cost: u8,
    padding: [u8; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SetRecord {
    names: Span<Str>,
    tag: Tag,
    kind: u32,
}

impl SetRecord {
    const EMPTY: u32 = 0;
    const ONE: u32 = 1;
    const TAG: u32 = 2;
    const LIST: u32 = 3;
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct AmountRecord {
    children: Span<AmountRecord>,
    values: [f32; 2],
    kind: u32,
}

impl AmountRecord {
    const CONSTANT: u32 = 0;
    const LINEAR: u32 = 1;
    const SQUARED: u32 = 2;
    const FRACTION: u32 = 3;
    const CLAMPED: u32 = 4;
    const LOOKUP: u32 = 5;
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct DamageTag {
    tag: Tag,
    expected: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Predicate {
    terms: Span<Predicate>,
    damage: Span<DamageTag>,
    set: SetRecord,
    amount: AmountRecord,
    kind: u8,
    arg: u8,
    padding: [u8; 2],
}

impl Predicate {
    const ALWAYS: u8 = 0;
    const ANY: u8 = 1;
    const FLAG: u8 = 9;
    const SURFACE: u8 = 10;
    const SPEED: u8 = 11;
    const PERIOD: u8 = 12;
    const FOOD: u8 = 13;
    const ENTITY: u8 = 2;
    const DIRECT: u8 = 3;
    const DAMAGE_TAGS: u8 = 4;
    const TOOL: u8 = 5;
    const ALL: u8 = 6;
    const NOT: u8 = 7;
    const CHANCE: u8 = 8;
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct EffectRecord {
    predicate: Predicate,
    sounds: Span<Str>,
    amounts: Span<AmountRecord>,
    name: Str,
    id: Str,
    kind: u8,
    arg: u8,
    op: u8,
    padding: u8,
}

impl EffectRecord {
    const VALUE: u8 = 0;
    const ATTRIBUTE: u8 = 1;
    const IGNITE: u8 = 2;
    const PROJECTILE_IGNITE: u8 = 3;
    const INFLICT: u8 = 4;
    const RETALIATE: u8 = 5;
    const DAMAGE_IMMUNITY: u8 = 6;
    const FROST: u8 = 7;
    const BINDING: u8 = 8;
    const VANISHING: u8 = 9;
    const WIND_BURST: u8 = 10;
    const SOUNDS: u8 = 11;
    const LOCATION_ATTRIBUTE: u8 = 12;
    const WEAR: u8 = 13;
    const PARTICLE: u8 = 14;
    const SOUND: u8 = 15;
    const LIGHTNING: u8 = 16;
    const LUNGE: u8 = 17;
}

pub(crate) struct Definitions {
    pub entries: Box<[Enchantment]>,
    pub table_order: &'static [u32],
    pub mob_equipment: MobEquipment,
}

pub(crate) fn definitions() -> &'static Definitions {
    static DATA: OnceLock<Definitions> = OnceLock::new();
    DATA.get_or_init(|| {
        let data = crate::bake::section_data(|root| root.enchantments);
        let values = crate::bake::section(|root| root.enchanting_table);
        let registry = SyncedRegistry::get(ENCHANTMENT).expect("enchantment registry");
        let mut decoder = Decoder {
            data: &data,
            values,
            names: Decoded::default(),
            damage: Decoded::default(),
            amounts: HashMap::new(),
            terms: HashMap::new(),
        };
        let mut effects = Decoded::default();
        let entries = data
            .slice(data.root().definitions)
            .iter()
            .zip(registry.entries)
            .map(|(raw, &name)| Enchantment {
                name,
                slots: raw.slots,
                weight: raw.weight,
                max_level: raw.max_level,
                min_cost: raw.min_cost.into(),
                max_cost: raw.max_cost.into(),
                anvil_cost: raw.anvil_cost,
                supported: decoder.set(raw.supported),
                primary: decoder.set(raw.primary),
                exclusive: decoder.set(raw.exclusive),
                effects: effects.get(raw.effects, data.slice(raw.effects), |effect| {
                    decoder.effect(effect)
                }),
            })
            .collect();
        Definitions {
            entries,
            table_order: values.slice(*values),
            mob_equipment: MobEquipment {
                options: data.root().equipment_tag.key(),
                min_cost: data.root().min_cost,
                max_cost_span: data.root().max_cost_span,
            },
        }
    })
}

struct Decoder<'a> {
    data: &'a SectionData<Root>,
    values: View<Span<u32>>,
    names: Decoded<&'static str>,
    damage: Decoded<(TagKey, bool)>,
    amounts: HashMap<RawSpan, &'static [Amount]>,
    terms: HashMap<RawSpan, &'static [Condition]>,
}

impl Decoder<'_> {
    fn set(&mut self, raw: SetRecord) -> Set {
        match raw.kind {
            SetRecord::EMPTY => Set::Empty,
            SetRecord::ONE => Set::One(self.values.str(self.data.slice(raw.names)[0])),
            SetRecord::TAG => Set::Tag(raw.tag.key()),
            SetRecord::LIST => Set::List(self.names.get(
                raw.names,
                self.data.slice(raw.names),
                |name| self.values.str(*name),
            )),
            _ => unreachable!("invalid baked enchantment set"),
        }
    }

    fn amounts(&mut self, span: Span<AmountRecord>) -> &'static [Amount] {
        if span.is_empty() {
            return &[];
        }
        let key = span.raw();
        if let Some(&values) = self.amounts.get(&key) {
            return values;
        }
        let values = self
            .data
            .slice(span)
            .iter()
            .map(|r| self.amount(r))
            .collect::<Vec<_>>()
            .leak();
        self.amounts.insert(key, values);
        values
    }

    fn amount(&mut self, raw: &AmountRecord) -> Amount {
        let [a, b] = raw.values;
        match raw.kind {
            AmountRecord::CONSTANT => Amount::Constant(a),
            AmountRecord::LINEAR => Amount::Linear(a, b),
            AmountRecord::SQUARED => Amount::Squared(a),
            AmountRecord::LOOKUP => Amount::Lookup(self.amounts(raw.children)),
            AmountRecord::FRACTION => {
                let amounts = self.amounts(raw.children);
                Amount::Fraction(&amounts[0], &amounts[1])
            }
            AmountRecord::CLAMPED => Amount::Clamped(&self.amounts(raw.children)[0], a, b),
            _ => unreachable!("invalid baked enchantment amount"),
        }
    }

    fn predicate(&mut self, raw: &Predicate) -> Condition {
        match raw.kind {
            Predicate::ALWAYS => Condition::Always,
            Predicate::FLAG => {
                Condition::Flag(FLAGS[usize::from(raw.arg)].1, raw.amount.values[0] != 0.)
            }
            Predicate::SURFACE => Condition::Surface(self.set(raw.set)),
            Predicate::SPEED => Condition::MinSpeed(raw.amount.values[0]),
            Predicate::PERIOD => Condition::Period(raw.amount.values[0].to_bits()),
            Predicate::FOOD => Condition::Food(raw.amount.values[0].to_bits() as i32),
            Predicate::ENTITY => {
                Condition::Entity(TARGETS[usize::from(raw.arg)].1, self.set(raw.set))
            }
            Predicate::DIRECT => Condition::Direct(raw.arg != 0),
            Predicate::DAMAGE_TAGS => Condition::DamageTags(self.damage.get(
                raw.damage,
                self.data.slice(raw.damage),
                |tag| (tag.tag.key(), tag.expected != 0),
            )),
            Predicate::TOOL => Condition::Tool(self.set(raw.set)),
            Predicate::ALL | Predicate::ANY | Predicate::NOT => {
                let key = raw.terms.raw();
                let terms = if let Some(&terms) = self.terms.get(&key) {
                    terms
                } else {
                    let terms: &'static [Condition] = self
                        .data
                        .slice(raw.terms)
                        .iter()
                        .map(|r| self.predicate(r))
                        .collect::<Vec<_>>()
                        .leak();
                    self.terms.insert(key, terms);
                    terms
                };
                if raw.kind == Predicate::ALL {
                    Condition::All(terms)
                } else if raw.kind == Predicate::ANY {
                    Condition::Any(terms)
                } else {
                    Condition::Not(&terms[0])
                }
            }
            Predicate::CHANCE => Condition::Chance(self.amount(&raw.amount)),
            _ => unreachable!("invalid baked enchantment predicate"),
        }
    }

    fn effect(&mut self, raw: &EffectRecord) -> Effect {
        let amounts = self.amounts(raw.amounts);
        let sounds = self
            .names
            .get(raw.sounds, self.data.slice(raw.sounds), |name| {
                self.values.str(*name)
            });
        let action = match raw.kind {
            EffectRecord::SOUNDS => Action::Sounds(SOUNDS[usize::from(raw.arg)].1, sounds),
            EffectRecord::WEAR => Action::LocationWear(amounts[0]),
            EffectRecord::LOCATION_ATTRIBUTE => Action::LocationAttribute(
                raw.arg,
                self.values.str(raw.name),
                self.values.str(raw.id),
                raw.op,
                amounts[0],
            ),
            EffectRecord::PARTICLE => Action::TickParticle(
                self.values.str(raw.name),
                amounts.try_into().expect("four particle parameters"),
            ),
            EffectRecord::SOUND => Action::TickSound(
                self.values.str(raw.name),
                amounts[0].value(1),
                amounts[1].value(1),
                amounts[2].value(1),
            ),
            EffectRecord::LIGHTNING => Action::Lightning {
                block: raw.arg != 0,
                sound: self.values.str(raw.name),
                volume: amounts[0].value(1),
                pitch: amounts[1].value(1),
            },
            EffectRecord::LUNGE => Action::Lunge {
                amounts: amounts.try_into().expect("five jab parameters"),
                sounds,
            },
            EffectRecord::VALUE => Action::Value(
                VALUE_KINDS[usize::from(raw.arg)].1,
                OPERATIONS[usize::from(raw.op)].1,
                amounts[0],
            ),
            EffectRecord::ATTRIBUTE => Action::Attribute(
                raw.arg,
                self.values.str(raw.name),
                self.values.str(raw.id),
                raw.op,
                amounts[0],
            ),
            EffectRecord::IGNITE => Action::Ignite(amounts[0]),
            EffectRecord::PROJECTILE_IGNITE => Action::ProjectileIgnite(amounts[0]),
            EffectRecord::INFLICT => Action::Inflict(
                self.values.str(raw.name),
                amounts[0],
                amounts[1],
                amounts[2],
            ),
            EffectRecord::RETALIATE => Action::Retaliate(amounts[0], amounts[1], amounts[2]),
            EffectRecord::DAMAGE_IMMUNITY => Action::DamageImmunity,
            EffectRecord::FROST => Action::Frost(amounts[0]),
            EffectRecord::WIND_BURST => Action::WindBurst {
                min_fall: amounts[0].value(1),
                radius: amounts[1],
                knockback: amounts[2],
            },
            EffectRecord::BINDING => Action::Binding,
            EffectRecord::VANISHING => Action::Vanishing,
            _ => unreachable!("invalid baked enchantment effect"),
        };
        Effect {
            condition: self.predicate(&raw.predicate),
            action,
        }
    }
}

const FLAGS: [(&str, Flag); 10] = [
    ("active", Flag::Active),
    ("is_on_ground", Flag::Ground),
    ("is_flying", Flag::Flying),
    ("is_fall_flying", Flag::Gliding),
    ("is_in_water", Flag::Wet),
    ("vehicle", Flag::Riding),
    ("player", Flag::Player),
    ("creative", Flag::Creative),
    ("thundering", Flag::Storm),
    ("can_see_sky", Flag::Sky),
];
const SOUNDS: [(&str, Sound); 4] = [
    ("spin", Sound::Spin),
    ("start", Sound::ChargeStart),
    ("mid", Sound::ChargeMiddle),
    ("end", Sound::ChargeEnd),
];
const TARGETS: [(&str, Target); 3] = [
    ("this", Target::Victim),
    ("attacker", Target::Attacker),
    ("direct_attacker", Target::Direct),
];
const OPERATIONS: [(&str, Operation, &str); 4] = [
    ("minecraft:add", Operation::Add, "value"),
    ("minecraft:multiply", Operation::Multiply, "factor"),
    ("minecraft:set", Operation::Set, "value"),
    (
        "minecraft:remove_binomial",
        Operation::RemoveBinomial,
        "chance",
    ),
];
const VALUE_KINDS: [(&str, ValueKind); 18] = [
    ("minecraft:damage", ValueKind::Damage),
    (
        "minecraft:smash_damage_per_fallen_block",
        ValueKind::SmashDamage,
    ),
    ("minecraft:knockback", ValueKind::Knockback),
    ("minecraft:damage_protection", ValueKind::Protection),
    (
        "minecraft:armor_effectiveness",
        ValueKind::ArmourEffectiveness,
    ),
    ("minecraft:item_damage", ValueKind::ItemDamage),
    ("minecraft:repair_with_xp", ValueKind::RepairWithXp),
    ("minecraft:ammo_use", ValueKind::AmmoUse),
    ("minecraft:crossbow_charge_time", ValueKind::ChargeTime),
    ("minecraft:projectile_count", ValueKind::ProjectileCount),
    ("minecraft:projectile_spread", ValueKind::ProjectileSpread),
    ("minecraft:projectile_piercing", ValueKind::Piercing),
    ("minecraft:trident_return_acceleration", ValueKind::Loyalty),
    (
        "minecraft:trident_spin_attack_strength",
        ValueKind::SpinStrength,
    ),
    ("minecraft:block_experience", ValueKind::BlockExperience),
    ("minecraft:equipment_drops", ValueKind::EquipmentDrops),
    (
        "minecraft:fishing_time_reduction",
        ValueKind::FishingTimeReduction,
    ),
    ("minecraft:fishing_luck_bonus", ValueKind::FishingLuckBonus),
];

pub(in crate::bake) fn bake(
    source: &dyn Source,
    out: &mut Writer,
    values: &mut Writer,
) -> Result<(Root, Span<u32>), Error> {
    let registry = SyncedRegistry::get(ENCHANTMENT).expect("enchantment registry");
    let mut location_groups = 0;
    let mut definitions = Vec::with_capacity(registry.entries.len());
    for name in registry.entries {
        let file = File::resource("enchantment", name);
        let json = file.read(source)?;
        definitions.push(
            Baker {
                location_groups: &mut location_groups,
                out,
                values,
                file: &file,
            }
            .definition(&json)?,
        );
    }
    let tag = "minecraft:in_enchanting_table";
    let file = File::resource("tags/enchantment", tag);
    let mut tags = OrderedTags::default();
    let table_order = tags
        .entries(source, "enchantment", tag)?
        .iter()
        .map(|name| {
            registry
                .id_of(name)
                .ok_or_else(|| file.invalid(format!("unknown enchantment {name}")))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let file = File::resource("enchantment_provider", "minecraft:mob_spawn_equipment");
    let provider = file.read(source)?;
    if provider["type"] != "minecraft:by_cost_with_difficulty" {
        return Err(file.invalid("expected a difficulty-based enchantment provider"));
    }
    let options = file.text(&provider["enchantments"], "enchantments")?;
    Ok((
        Root {
            definitions: out.slice(&definitions),
            equipment_tag: Tag::resolve(&file, ENCHANTMENT, options)?,
            min_cost: file.integer(&provider["min_cost"], "min_cost")?,
            max_cost_span: file.integer(&provider["max_cost_span"], "max_cost_span")?,
        },
        values.slice(&table_order),
    ))
}

struct Baker<'a> {
    location_groups: &'a mut u32,
    out: &'a mut Writer,
    values: &'a mut Writer,
    file: &'a File,
}

/// Inputs supplied by each runtime query. Nested conditions inherit the
/// same inputs. Item-only and projectile-only queries have no wearer.
#[derive(Clone, Copy, Default)]
struct Inputs {
    living: bool,
    combat: bool,
    tool: bool,
    random: bool,
    block_hit: bool,
    active: bool,
}

impl Inputs {
    fn for_effect(effect: &EffectRecord) -> Self {
        let mut inputs = Self::default();
        match effect.kind {
            EffectRecord::VALUE => match VALUE_KINDS[usize::from(effect.arg)].1 {
                ValueKind::Damage
                | ValueKind::Knockback
                | ValueKind::Protection
                | ValueKind::ArmourEffectiveness
                | ValueKind::SmashDamage
                | ValueKind::EquipmentDrops => inputs.combat = true,
                ValueKind::BlockExperience | ValueKind::AmmoUse => {
                    inputs.living = true;
                    inputs.tool = true;
                    inputs.random =
                        VALUE_KINDS[usize::from(effect.arg)].1 == ValueKind::BlockExperience;
                }
                ValueKind::ItemDamage => {
                    inputs.tool = true;
                    inputs.random = true;
                }
                ValueKind::FishingTimeReduction | ValueKind::FishingLuckBonus => {
                    inputs.living = true;
                    inputs.random = true;
                }
                ValueKind::RepairWithXp
                | ValueKind::ProjectileCount
                | ValueKind::ProjectileSpread => inputs.living = true,
                ValueKind::SpinStrength
                | ValueKind::ChargeTime
                | ValueKind::Piercing
                | ValueKind::Loyalty => (),
            },
            EffectRecord::LIGHTNING if effect.arg != 0 => inputs.block_hit = true,

            EffectRecord::INFLICT => {
                inputs.combat = true;
                inputs.random = true;
            }
            EffectRecord::LIGHTNING | EffectRecord::DAMAGE_IMMUNITY | EffectRecord::IGNITE => {
                inputs.combat = true
            }
            EffectRecord::RETALIATE
            | EffectRecord::PARTICLE
            | EffectRecord::SOUND
            | EffectRecord::WEAR
            | EffectRecord::LUNGE
            | EffectRecord::FROST => {
                inputs.living = true;
                inputs.random = true;
            }
            _ => (),
        }
        inputs.living |= inputs.combat;
        inputs
    }
}

impl Baker<'_> {
    fn definition(&mut self, json: &Value) -> Result<Definition, Error> {
        let file = self.file;
        let cost = |value: &Value| {
            Ok([
                file.integer(&value["base"], "cost base")?,
                file.integer(&value["per_level_above_first"], "cost per level")?,
            ])
        };
        let mut slots = 0;
        for slot in file.array(&json["slots"], "slots")? {
            slots |= match file.text(slot, "slot")? {
                "mainhand" => 1,
                "offhand" => 2,
                "hand" => 3,
                "feet" => 4,
                "legs" => 8,
                "chest" => 16,
                "head" => 32,
                "body" => 64,
                "saddle" => 128,
                "armor" => 60,
                "any" => 255,
                other => return Err(file.invalid(format!("unknown enchantment slot {other}"))),
            };
        }
        let items = &json["supported_items"];
        if !items.is_string() && !items.is_array() {
            return Err(file.invalid("expected supported_items to name an item, a tag or a list"));
        }
        let supported = self.set(items, ITEM)?;
        let primary = match json.get("primary_items") {
            Some(items) => self.set(items, ITEM)?,
            None => supported,
        };
        let exclusive = self.set(&json["exclusive_set"], ENCHANTMENT)?;
        let mut effects = Vec::new();
        if let Some(value) = json.get("effects") {
            let components = value
                .as_object()
                .ok_or_else(|| file.invalid("expected an effects object"))?;
            for (component, value) in components {
                if matches!(
                    component.as_str(),
                    "minecraft:tick" | "minecraft:location_changed"
                ) && slots != 4
                {
                    return Err(file.invalid(format!("{component} requires the feet slot")));
                }
                let before = effects.len();
                if component == "minecraft:attributes" {
                    // Vanilla keys equipment modifiers by slot. Bake the full ids once.
                    for entry in file.array(value, component)? {
                        let mut effect = self.effect(component, entry)?;
                        let id = file.text(&entry["id"], "attribute modifier id")?;
                        for (i, slot) in [
                            "mainhand", "offhand", "feet", "legs", "chest", "head", "body",
                            "saddle",
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            if slots & (1 << i) != 0 {
                                effect.arg = 1 << i;
                                effect.id = self.values.str_shared(&format!("{id}/{slot}"));
                                effects.push(effect);
                            }
                        }
                    }
                } else {
                    self.effects(&mut effects, component, value)?;
                }
                if effects.len() == before {
                    return Err(file.invalid(format!("empty effect {component}")));
                }
            }
        }
        Ok(Definition {
            min_cost: cost(&json["min_cost"])?,
            max_cost: cost(&json["max_cost"])?,
            supported,
            primary,
            exclusive,
            effects: self.out.slice_shared(&effects),
            weight: file.integer(&json["weight"], "weight")?,
            slots,
            max_level: file.integer(&json["max_level"], "max_level")?,
            anvil_cost: file.integer(&json["anvil_cost"], "anvil_cost")?,
            padding: [0; 3],
        })
    }

    fn set(&mut self, json: &Value, registry: &str) -> Result<SetRecord, Error> {
        let mut raw = SetRecord::zeroed();
        if let Some(value) = json.as_str() {
            if let Some(tag) = value.strip_prefix('#') {
                raw.kind = SetRecord::TAG;
                raw.tag = Tag::resolve(self.file, registry, tag)?;
            } else {
                raw.kind = SetRecord::ONE;
                let name = self.values.str_shared(value);
                raw.names = self.out.slice_shared(&[name]);
            }
        } else if let Some(values) = json.as_array() {
            raw.kind = SetRecord::LIST;
            let names = values
                .iter()
                .map(|value| Ok(self.values.str_shared(self.file.text(value, "set member")?)))
                .collect::<Result<Vec<_>, _>>()?;
            raw.names = self.out.slice_shared(&names);
        }
        Ok(raw)
    }

    fn amount(&mut self, json: &Value) -> Result<AmountRecord, Error> {
        let file = self.file;
        let mut raw = AmountRecord::zeroed();
        let number = |key| file.float(&json[key], key);
        if json.is_number() {
            raw.values[0] = file.float(json, "constant amount")?;
            return Ok(raw);
        }
        match file.text(&json["type"], "amount type")? {
            "minecraft:linear" => {
                raw.kind = AmountRecord::LINEAR;
                raw.values = [number("base")?, number("per_level_above_first")?];
            }
            "minecraft:lookup" => {
                raw.kind = AmountRecord::LOOKUP;
                let values = file.array(&json["values"], "level values")?;
                let mut children = vec![self.amount(&json["fallback"])?];
                for value in values {
                    children.push(self.amount(value)?);
                }
                raw.children = self.out.slice_shared(&children);
            }
            "minecraft:levels_squared" => {
                raw.kind = AmountRecord::SQUARED;
                raw.values[0] = number("added")?;
            }
            "minecraft:fraction" => {
                raw.kind = AmountRecord::FRACTION;
                let children = [
                    self.amount(&json["numerator"])?,
                    self.amount(&json["denominator"])?,
                ];
                raw.children = self.out.slice_shared(&children);
            }
            "minecraft:clamped" => {
                raw.kind = AmountRecord::CLAMPED;
                raw.values = [number("min")?, number("max")?];
                if raw.values[0] > raw.values[1] {
                    return Err(file.invalid("inverted clamped amount"));
                }
                let child = self.amount(&json["value"])?;
                raw.children = self.out.slice_shared(&[child]);
            }
            other => return Err(file.invalid(format!("unknown level value {other}"))),
        }
        Ok(raw)
    }

    fn flag(&self, name: &str, value: &Value) -> Result<Predicate, Error> {
        let mut raw = Predicate::zeroed();
        raw.kind = Predicate::FLAG;
        raw.arg = FLAGS
            .iter()
            .position(|(key, _)| *key == name)
            .ok_or_else(|| self.file.invalid(format!("unknown flag {name}")))?
            as u8;
        raw.amount.values[0] = u8::from(
            value
                .as_bool()
                .ok_or_else(|| self.file.invalid(format!("expected boolean {name}")))?,
        ) as f32;
        Ok(raw)
    }

    fn location(&mut self, json: &Value, allow_block: bool) -> Result<Predicate, Error> {
        let mut terms = Vec::new();
        for (key, value) in json
            .as_object()
            .ok_or_else(|| self.file.invalid("missing location"))?
        {
            match key.as_str() {
                "can_see_sky" => terms.push(self.flag(key, value)?),
                "block"
                    if allow_block
                        && value == &serde_json::json!({"blocks":value["blocks"]})
                        && !value["blocks"].is_null() =>
                {
                    let mut raw = Predicate::zeroed();
                    raw.kind = Predicate::SURFACE;
                    raw.set = self.set(&value["blocks"], "minecraft:block")?;
                    terms.push(raw);
                }
                _ => return Err(self.file.invalid(format!("unsupported location {key}"))),
            }
        }
        Ok(Predicate {
            kind: Predicate::ALL,
            terms: self.out.slice_shared(&terms),
            ..Predicate::zeroed()
        })
    }

    fn predicate(&mut self, json: &Value, inputs: Inputs) -> Result<Predicate, Error> {
        let file = self.file;
        let mut raw = Predicate::zeroed();
        let Inputs {
            living,
            combat,
            block_hit,
            ..
        } = inputs;
        if let Some(object) = json.as_object() {
            let expected = if json["type"] == "minecraft:entity_properties" {
                3
            } else {
                2
            };
            if object.len() != expected {
                return Err(file.invalid("unsupported condition fields"));
            }
        }
        raw.kind = match json["type"].as_str() {
            None if json.is_null() => Predicate::ALWAYS,
            None => return Err(file.invalid("missing enchantment condition type")),
            Some("minecraft:enchantment_active_check") if inputs.active => {
                return self.flag("active", &json["active"]);
            }
            Some("minecraft:weather_check") if living || block_hit => {
                return self.flag("thundering", &json["thundering"]);
            }
            Some("minecraft:location_check") if living || block_hit => {
                return self.location(&json["predicate"], block_hit);
            }
            Some("minecraft:entity_properties") => {
                let target = TARGETS
                    .iter()
                    .position(|(name, _)| json["entity"].as_str() == Some(*name))
                    .ok_or_else(|| file.invalid("unsupported entity target"))?;
                let mut terms = Vec::new();
                for (key, value) in json["predicate"]
                    .as_object()
                    .ok_or_else(|| file.invalid("missing entity predicate"))?
                {
                    let mut term = Predicate::zeroed();
                    match key.as_str() {
                        "minecraft:entity_type"
                            if (living && target == 0) || combat || (block_hit && target == 0) =>
                        {
                            term.arg = target as u8;
                            term.kind = Predicate::ENTITY;
                            term.set = self.set(value, "minecraft:entity_type")?;
                        }
                        "minecraft:location" if target == 0 && living => {
                            term = self.location(value, false)?
                        }
                        _ if target != 0 || !living => {
                            return Err(file.invalid(format!("unsupported {key} target")));
                        }
                        "minecraft:flags" => {
                            for (flag, expected) in value
                                .as_object()
                                .ok_or_else(|| file.invalid("expected flags"))?
                            {
                                if !matches!(
                                    flag.as_str(),
                                    "is_flying" | "is_on_ground" | "is_fall_flying" | "is_in_water"
                                ) {
                                    return Err(
                                        file.invalid(format!("unsupported entity flag {flag}"))
                                    );
                                }
                                terms.push(self.flag(flag, expected)?);
                            }
                            continue;
                        }
                        "minecraft:vehicle" if value == &serde_json::json!({}) => {
                            term = self.flag("vehicle", &Value::Bool(true))?
                        }
                        "minecraft:movement_affected_by" => term = self.location(value, true)?,
                        "minecraft:movement" => {
                            if value
                                != &serde_json::json!({"horizontal_speed":{"min":value["horizontal_speed"]["min"]}})
                            {
                                return Err(file.invalid("unsupported movement predicate"));
                            }
                            term.kind = Predicate::SPEED;
                            term.amount.values[0] =
                                file.float(&value["horizontal_speed"]["min"], "minimum speed")?;
                        }
                        "minecraft:periodic_tick" => {
                            term.kind = Predicate::PERIOD;
                            let period: u32 = file.integer(value, "period")?;
                            if period == 0 {
                                return Err(file.invalid("zero period"));
                            }
                            term.amount.values[0] = f32::from_bits(period);
                        }
                        "minecraft:type_specific/player" => {
                            terms.push(self.flag("player", &Value::Bool(true))?);
                            if value == &serde_json::json!({}) {
                                continue;
                            }
                            if value == &serde_json::json!({"gamemode":["creative"]}) {
                                term = self.flag("creative", &Value::Bool(true))?;
                            } else {
                                let min = &value["food"]["level"]["min"];
                                if value != &serde_json::json!({"food":{"level":{"min":min}}}) {
                                    return Err(file.invalid("unsupported player predicate"));
                                }
                                term.kind = Predicate::FOOD;
                                let min: i32 = file.integer(min, "minimum food")?;
                                term.amount.values[0] = f32::from_bits(min as u32);
                            }
                        }
                        _ => {
                            return Err(file.invalid(format!("unsupported entity predicate {key}")));
                        }
                    }
                    terms.push(term);
                }
                raw.terms = self.out.slice_shared(&terms);
                Predicate::ALL
            }
            Some("minecraft:damage_source_properties") if combat => {
                let predicate = &json["predicate"];
                if !predicate.as_object().is_some_and(|obj| obj.len() == 1) {
                    return Err(file.invalid("unsupported compound damage predicate"));
                }
                if let Some(tags) = predicate["tags"].as_array() {
                    let tags = tags
                        .iter()
                        .map(|tag| {
                            if !tag.as_object().is_some_and(|obj| obj.len() == 2) {
                                return Err(file.invalid("unsupported damage tag fields"));
                            }
                            let id = file.text(&tag["id"], "damage tag id")?;
                            let expected = tag["expected"]
                                .as_bool()
                                .ok_or_else(|| file.invalid("expected damage tag boolean"))?;
                            Ok(DamageTag {
                                tag: Tag::resolve(file, "minecraft:damage_type", id)?,
                                expected: u32::from(expected),
                            })
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    raw.damage = self.out.slice_shared(&tags);
                    Predicate::DAMAGE_TAGS
                } else if let Some(direct) = predicate["is_direct"].as_bool() {
                    raw.arg = u8::from(direct);
                    Predicate::DIRECT
                } else {
                    return Err(file.invalid("unsupported damage predicate"));
                }
            }
            Some("minecraft:match_tool") if inputs.tool => {
                if !json["predicate"]
                    .as_object()
                    .is_some_and(|obj| obj.len() == 1)
                    || json["predicate"]["items"].is_null()
                {
                    return Err(file.invalid("unsupported tool predicate"));
                }
                raw.set = self.set(&json["predicate"]["items"], ITEM)?;
                Predicate::TOOL
            }
            Some("minecraft:all_of" | "minecraft:any_of") => {
                let terms = file
                    .array(&json["terms"], "terms")?
                    .iter()
                    .map(|term| self.predicate(term, inputs))
                    .collect::<Result<Vec<_>, _>>()?;
                raw.terms = self.out.slice_shared(&terms);
                if json["type"] == "minecraft:any_of" {
                    Predicate::ANY
                } else {
                    Predicate::ALL
                }
            }
            Some("minecraft:inverted") => {
                if json["term"].is_null() {
                    return Err(file.invalid("missing inverted term"));
                }
                let term = self.predicate(&json["term"], inputs)?;
                raw.terms = self.out.slice_shared(&[term]);
                Predicate::NOT
            }
            Some("minecraft:random_chance") if inputs.random => {
                let chance = &json["chance"];
                raw.amount = if chance["type"] == "minecraft:enchantment_level" {
                    self.amount(&chance["amount"])?
                } else {
                    self.amount(chance)?
                };
                Predicate::CHANCE
            }
            Some(other) => return Err(file.invalid(format!("unsupported condition {other}"))),
        };
        Ok(raw)
    }

    fn effects(
        &mut self,
        out: &mut Vec<EffectRecord>,
        component: &str,
        value: &Value,
    ) -> Result<(), Error> {
        let mut raw = EffectRecord::zeroed();
        match component {
            "minecraft:crossbow_charge_time" | "minecraft:trident_spin_attack_strength" => {
                out.push(self.effect(component, value)?)
            }
            "minecraft:prevent_armor_change" | "minecraft:prevent_equipment_drop" => {
                raw.kind = if component == "minecraft:prevent_armor_change" {
                    EffectRecord::BINDING
                } else {
                    EffectRecord::VANISHING
                };
                out.push(raw);
            }
            "minecraft:trident_sound" | "minecraft:crossbow_charging_sounds" => {
                let rows = self.file.array(value, "sound levels")?;
                for (index, &(key, _)) in SOUNDS.iter().enumerate() {
                    if (index == 0) != (component == "minecraft:trident_sound") {
                        continue;
                    }
                    let names = rows
                        .iter()
                        .map(|row| if index == 0 { row } else { &row[key] });
                    raw.kind = EffectRecord::SOUNDS;
                    raw.arg = index as u8;
                    raw.sounds = self.sounds(names)?;
                    out.push(raw);
                }
            }
            _ => {
                let entries = self.file.array(value, component)?;
                for entry in entries {
                    let action = &entry["effect"];
                    if component == "minecraft:location_changed"
                        && matches!(
                            action["type"].as_str(),
                            Some("minecraft:all_of" | "minecraft:attribute")
                        )
                    {
                        let predicate = self.predicate(
                            &entry["requirements"],
                            Inputs {
                                living: true,
                                active: true,
                                random: true,
                                ..Default::default()
                            },
                        )?;
                        let attributes = if action["type"] == "minecraft:attribute" {
                            std::slice::from_ref(action)
                        } else {
                            self.file.array(&action["effects"], "location effects")?
                        };
                        // Each independently gated group needs one bit on the wearer.
                        let bit = 1u8.checked_shl(*self.location_groups).ok_or_else(|| {
                            self.file
                                .invalid("more than eight location attribute groups")
                        })?;
                        *self.location_groups += 1;
                        for attribute in attributes {
                            if attribute["type"] != "minecraft:attribute"
                                || attribute["operation"] != "add_value"
                                || !matches!(
                                    attribute["attribute"].as_str(),
                                    Some(
                                        "minecraft:movement_speed"
                                            | "minecraft:movement_efficiency"
                                    )
                                )
                            {
                                return Err(self
                                    .file
                                    .invalid("unsupported location attribute or operation"));
                            }
                            let mut effect = self.effect("minecraft:attributes", attribute)?;
                            let id = self.file.text(&attribute["id"], "attribute modifier id")?;
                            effect.id = self.values.str_shared(&format!("{id}/feet"));
                            effect.arg = bit;
                            effect.kind = EffectRecord::LOCATION_ATTRIBUTE;
                            effect.predicate = predicate;
                            out.push(effect);
                        }
                    } else {
                        out.push(self.effect(component, entry)?);
                    }
                }
            }
        }
        Ok(())
    }

    fn sounds<'a>(&mut self, names: impl Iterator<Item = &'a Value>) -> Result<Span<Str>, Error> {
        let mut ids = Vec::new();
        for name in names {
            let sound = if name.is_null() {
                ""
            } else {
                self.file.text(name, "sound")?
            };
            ids.push(self.values.str_shared(sound));
        }
        if ids.is_empty() {
            return Err(self.file.invalid("missing sound levels"));
        }
        Ok(self.out.slice_shared(&ids))
    }

    fn effect(&mut self, component: &str, entry: &Value) -> Result<EffectRecord, Error> {
        let effect = entry.get("effect").unwrap_or(entry);
        let kind = effect["type"].as_str().unwrap_or_default();
        let unsupported = || {
            self.file
                .invalid(format!("unsupported enchantment action {component} {kind}"))
        };
        let value_kind = VALUE_KINDS.iter().position(|(name, _)| *name == component);
        let mut raw = EffectRecord::zeroed();
        let amounts;
        if let Some(value_kind) = value_kind {
            let Some(op) = OPERATIONS.iter().position(|(name, _, _)| *name == kind) else {
                return Err(unsupported());
            };
            raw.arg = value_kind as u8;
            raw.op = op as u8;
            amounts = vec![&effect[OPERATIONS[op].2]];
        } else {
            let file = self.file;
            let hits_victim = entry["enchanted"] == "attacker" && entry["affected"] == "victim";
            let hits_attacker = entry["enchanted"] == "victim" && entry["affected"] == "attacker";
            (raw.kind, amounts) = match (component, kind) {
                ("minecraft:location_changed", "minecraft:change_item_damage") => {
                    (EffectRecord::WEAR, vec![&effect["amount"]])
                }
                ("minecraft:tick", "minecraft:spawn_particles")
                    if effect["horizontal_position"]["type"] == "in_bounding_box"
                        && effect["vertical_position"]["type"] == "entity_position" =>
                {
                    raw.name = self
                        .values
                        .str_shared(file.text(&effect["particle"]["type"], "particle")?);
                    (
                        EffectRecord::PARTICLE,
                        vec![
                            &effect["vertical_position"]["offset"],
                            &effect["horizontal_velocity"]["movement_scale"],
                            &effect["vertical_velocity"]["base"],
                            &effect["speed"],
                        ],
                    )
                }
                ("minecraft:tick", "minecraft:play_sound")
                    if effect["pitch"]["type"] == "minecraft:uniform" =>
                {
                    raw.name = self
                        .values
                        .str_shared(file.text(&effect["sound"], "sound")?);
                    (
                        EffectRecord::SOUND,
                        vec![
                            &effect["volume"],
                            &effect["pitch"]["min_inclusive"],
                            &effect["pitch"]["max_exclusive"],
                        ],
                    )
                }
                ("minecraft:hit_block" | "minecraft:post_attack", "minecraft:all_of")
                    if hits_victim || component == "minecraft:hit_block" =>
                {
                    let [summon, sound] = file.array(&effect["effects"], "lightning actions")?
                    else {
                        return Err(unsupported());
                    };
                    if summon["type"] != "minecraft:summon_entity"
                        || summon["entity"] != "minecraft:lightning_bolt"
                        || sound["type"] != "minecraft:play_sound"
                    {
                        return Err(unsupported());
                    }
                    raw.arg = u8::from(component == "minecraft:hit_block");
                    raw.name = self.values.str_shared(file.text(&sound["sound"], "sound")?);
                    (
                        EffectRecord::LIGHTNING,
                        vec![&sound["volume"], &sound["pitch"]],
                    )
                }
                ("minecraft:post_piercing_attack", "minecraft:all_of") => {
                    let [wear, food, push, sound] =
                        file.array(&effect["effects"], "piercing actions")?
                    else {
                        return Err(unsupported());
                    };
                    if wear["type"] != "minecraft:change_item_damage"
                        || food["type"] != "minecraft:apply_exhaustion"
                        || push["type"] != "minecraft:apply_impulse"
                        || push["coordinate_scale"] != serde_json::json!([1.0, 0.0, 1.0])
                        || push["direction"] != serde_json::json!([0.0, 0.0, 1.0])
                        || sound["type"] != "minecraft:play_sound"
                    {
                        return Err(unsupported());
                    }
                    raw.sounds =
                        self.sounds(file.array(&sound["sound"], "lunge sounds")?.iter())?;
                    (
                        EffectRecord::LUNGE,
                        vec![
                            &wear["amount"],
                            &food["amount"],
                            &push["magnitude"],
                            &sound["volume"],
                            &sound["pitch"],
                        ],
                    )
                }
                ("minecraft:attributes", _) => {
                    raw.name = self
                        .values
                        .str_shared(file.text(&entry["attribute"], "attribute")?);
                    raw.id = self
                        .values
                        .str_shared(file.text(&entry["id"], "attribute modifier id")?);
                    raw.op = match file.text(&entry["operation"], "attribute operation")? {
                        "add_value" => 0,
                        "add_multiplied_base" => 1,
                        "add_multiplied_total" => 2,
                        other => {
                            return Err(
                                file.invalid(format!("unknown attribute operation {other}"))
                            );
                        }
                    };
                    (EffectRecord::ATTRIBUTE, vec![&entry["amount"]])
                }
                ("minecraft:post_attack", "minecraft:explode")
                    if entry["enchanted"] == "attacker"
                        && entry["affected"] == "attacker"
                        && effect["block_interaction"] == "trigger"
                        && effect["immune_blocks"]
                            == "#minecraft:blocks_wind_charge_explosions"
                        && effect["sound"] == "minecraft:entity.wind_charge.wind_burst" =>
                {
                    let requirement = &entry["requirements"];
                    let predicate = &requirement["predicate"];
                    let min = &predicate["minecraft:movement"]["fall_distance"]["min"];
                    if !requirement.as_object().is_some_and(|obj| obj.len() == 3)
                        || requirement["type"] != "minecraft:entity_properties"
                        || requirement["entity"] != "direct_attacker"
                        || !predicate.as_object().is_some_and(|obj| obj.len() == 2)
                        || predicate["minecraft:flags"] != serde_json::json!({"is_flying":false})
                        || predicate["minecraft:movement"]
                            != serde_json::json!({"fall_distance":{"min": min}})
                        || !min.is_number()
                    {
                        return Err(unsupported());
                    }
                    (
                        EffectRecord::WIND_BURST,
                        vec![min, &effect["radius"], &effect["knockback_multiplier"]],
                    )
                }
                ("minecraft:post_attack", "minecraft:ignite") if hits_victim => {
                    (EffectRecord::IGNITE, vec![&effect["duration"]])
                }
                ("minecraft:projectile_spawned", "minecraft:ignite") => {
                    (EffectRecord::PROJECTILE_IGNITE, vec![&effect["duration"]])
                }
                ("minecraft:post_attack", "minecraft:apply_mob_effect") if hits_victim => {
                    let Some(name) = effect["to_apply"].as_str() else {
                        return Err(unsupported());
                    };
                    raw.name = self.values.str_shared(name);
                    (
                        EffectRecord::INFLICT,
                        vec![
                            &effect["min_duration"],
                            &effect["max_duration"],
                            &effect["min_amplifier"],
                        ],
                    )
                }
                ("minecraft:post_attack", "minecraft:all_of") if hits_attacker => {
                    let effects = file.array(&effect["effects"], "effects")?;
                    let damage = effects
                        .iter()
                        .find(|e| e["type"] == "minecraft:damage_entity");
                    let wear = effects
                        .iter()
                        .find(|e| e["type"] == "minecraft:change_item_damage");
                    let (Some(damage), Some(wear)) = (damage, wear) else {
                        return Err(unsupported());
                    };
                    if effects.len() != 2 || damage["damage_type"] != "minecraft:thorns" {
                        return Err(unsupported());
                    }
                    (
                        EffectRecord::RETALIATE,
                        vec![
                            &damage["min_damage"],
                            &damage["max_damage"],
                            &wear["amount"],
                        ],
                    )
                }
                ("minecraft:damage_immunity", _) if effect == &serde_json::json!({}) => {
                    (EffectRecord::DAMAGE_IMMUNITY, Vec::new())
                }
                ("minecraft:location_changed", "minecraft:replace_disk")
                    if effect["block_state"]["id"] == "minecraft:frosted_ice" =>
                {
                    (EffectRecord::FROST, vec![&effect["radius"]])
                }
                _ => return Err(unsupported()),
            };
        }
        let amounts = amounts
            .iter()
            .map(|amount| self.amount(amount))
            .collect::<Result<Vec<_>, _>>()?;
        raw.amounts = self.out.slice_shared(&amounts);
        if raw.kind != EffectRecord::WIND_BURST {
            raw.predicate = self.predicate(&entry["requirements"], Inputs::for_effect(&raw))?;
        }
        Ok(raw)
    }
}

#[test]
fn unsupported_conditions_and_nested_actions_identify_the_resource() {
    let file = File::resource("enchantment", "test:invalid");
    let mut baker = Baker {
        location_groups: &mut 0,
        out: &mut Writer::new(),
        values: &mut Writer::new(),
        file: &file,
    };
    for (component, entries) in [
        (
            "minecraft:damage",
            serde_json::json!([{"effect":{"type":"minecraft:add","value":1},"requirements":{"type":"minecraft:inverted","term":{"type":"test:unknown"}}}]),
        ),
        (
            "minecraft:location_changed",
            serde_json::json!([{"effect":{"type":"minecraft:all_of","effects":[{"type":"test:unknown"}]}}]),
        ),
        ("test:unknown", serde_json::json!([{}])),
    ] {
        let error = baker
            .effects(&mut Vec::new(), component, &entries)
            .unwrap_err();
        assert!(
            error.to_string().contains("test/enchantment/invalid.json"),
            "{error}"
        );
    }
}

#[test]
fn condition_inputs_and_shapes_are_checked_before_publication() {
    use serde_json::json;
    let file = File::resource("enchantment", "test:invalid");
    let mut baker = Baker {
        out: &mut Writer::new(),
        values: &mut Writer::new(),
        file: &file,
        location_groups: &mut 0,
    };
    let living = Inputs {
        living: true,
        ..Default::default()
    };
    let entity = |predicate| json!({"type":"minecraft:entity_properties","entity":"this","predicate":predicate});
    for condition in [
        entity(json!({"minecraft:type_specific/player":{"food":{"level":{"min":7,"max":11}}}})),
        entity(
            json!({"minecraft:type_specific/player":{"gamemode":["survival"],"food":{"level":{"min":1}}}}),
        ),
        entity(json!({"minecraft:movement":{"horizontal_speed":{"min":1,"max":5}}})),
        entity(
            json!({"minecraft:movement_affected_by":{"block":{"blocks":"minecraft:stone","state":{}}}}),
        ),
        json!({"type":"minecraft:location_check","offsetX":1,"predicate":{"can_see_sky":true}}),
    ] {
        let error = baker
            .predicate(&condition, living)
            .err()
            .expect("unread field");
        assert!(error.to_string().contains("test/enchantment/invalid.json"));
    }
    let periodic = entity(json!({"minecraft:periodic_tick":16777217}));
    let nested = json!({"type":"minecraft:inverted","term":periodic});
    assert!(baker.predicate(&nested, Inputs::default()).is_err());
    assert!(baker.predicate(&nested, living).is_ok());
    let attribute = json!([{"effect":{"type":"minecraft:attribute","attribute":"minecraft:movement_speed","id":"test:speed","operation":"add_value","amount":0.1}}]);
    let mut effects = Vec::new();
    baker
        .effects(&mut effects, "minecraft:location_changed", &attribute)
        .unwrap();
    assert_eq!(effects[0].kind, EffectRecord::LOCATION_ATTRIBUTE);
}
