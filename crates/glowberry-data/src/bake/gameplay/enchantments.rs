use std::{collections::HashMap, sync::OnceLock};

use glowberry_bake::{Error, Pod, RawSpan, SectionData, Source, Span, Str, View, Writer, Zeroable};
use serde_json::Value;

use super::{Decoded, File, OrderedTags, Tag};
use crate::{
    SyncedRegistry, TagKey,
    enchantments::{
        Action, Amount, Condition, Effect, Enchantment, MobEquipment, Operation, Set, Target,
        ValueKind,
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
    const NEVER: u8 = 1;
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
            Predicate::NEVER => Condition::Never,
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
            Predicate::ALL | Predicate::NOT => {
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
        let action = match raw.kind {
            EffectRecord::VALUE => Action::Value(
                VALUE_KINDS[usize::from(raw.arg)].1,
                OPERATIONS[usize::from(raw.op)].1,
                amounts[0],
            ),
            EffectRecord::ATTRIBUTE => Action::Attribute(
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
    let mut definitions = Vec::with_capacity(registry.entries.len());
    for name in registry.entries {
        let file = File::resource("enchantment", name);
        let json = file.read(source)?;
        definitions.push(
            Baker {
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
    out: &'a mut Writer,
    values: &'a mut Writer,
    file: &'a File,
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
        if let Some(components) = json["effects"].as_object() {
            for (component, value) in components {
                self.effects(&mut effects, component, value)?;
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

    fn predicate(&mut self, json: &Value) -> Result<Predicate, Error> {
        let file = self.file;
        let mut raw = Predicate::zeroed();
        raw.kind = match json["type"].as_str() {
            None => Predicate::ALWAYS,
            Some("minecraft:entity_properties") => {
                let target = TARGETS
                    .iter()
                    .position(|(name, _)| json["entity"].as_str() == Some(*name));
                let entity = &json["predicate"]["minecraft:entity_type"];
                if let Some(target) = target
                    && !entity.is_null()
                    && json["predicate"]
                        .as_object()
                        .is_some_and(|keys| keys.len() == 1)
                {
                    raw.arg = target as u8;
                    raw.set = self.set(entity, "minecraft:entity_type")?;
                    Predicate::ENTITY
                } else {
                    Predicate::NEVER
                }
            }
            Some("minecraft:damage_source_properties") => {
                let predicate = &json["predicate"];
                if let Some(tags) = predicate["tags"].as_array() {
                    let tags = tags
                        .iter()
                        .map(|tag| {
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
                    Predicate::NEVER
                }
            }
            Some("minecraft:match_tool") => {
                raw.set = self.set(&json["predicate"]["items"], ITEM)?;
                Predicate::TOOL
            }
            Some("minecraft:all_of") => {
                let terms = file
                    .array(&json["terms"], "terms")?
                    .iter()
                    .map(|term| self.predicate(term))
                    .collect::<Result<Vec<_>, _>>()?;
                raw.terms = self.out.slice_shared(&terms);
                Predicate::ALL
            }
            Some("minecraft:inverted") => {
                let term = self.predicate(&json["term"])?;
                raw.terms = self.out.slice_shared(&[term]);
                Predicate::NOT
            }
            Some("minecraft:random_chance") => {
                let chance = &json["chance"];
                raw.amount = self.amount(chance.get("amount").unwrap_or(chance))?;
                Predicate::CHANCE
            }
            Some(_) => Predicate::NEVER,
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
        raw.kind = match component {
            "minecraft:crossbow_charge_time" | "minecraft:trident_spin_attack_strength" => {
                if let Some(effect) = self.effect(component, value)? {
                    out.push(effect);
                }
                return Ok(());
            }
            "minecraft:prevent_armor_change" => EffectRecord::BINDING,
            "minecraft:prevent_equipment_drop" => EffectRecord::VANISHING,
            _ => {
                for entry in value.as_array().into_iter().flatten() {
                    if let Some(effect) = self.effect(component, entry)? {
                        out.push(effect);
                    }
                }
                return Ok(());
            }
        };
        out.push(raw);
        Ok(())
    }

    fn effect(&mut self, component: &str, entry: &Value) -> Result<Option<EffectRecord>, Error> {
        let effect = entry.get("effect").unwrap_or(entry);
        let kind = effect["type"].as_str().unwrap_or_default();
        let value_kind = VALUE_KINDS.iter().position(|(name, _)| *name == component);
        let mut raw = EffectRecord::zeroed();
        let amounts;
        if let Some(value_kind) = value_kind {
            let Some(op) = OPERATIONS.iter().position(|(name, _, _)| *name == kind) else {
                return Ok(None);
            };
            raw.arg = value_kind as u8;
            raw.op = op as u8;
            amounts = vec![&effect[OPERATIONS[op].2]];
        } else {
            let file = self.file;
            let hits_victim = entry["enchanted"] == "attacker" && entry["affected"] == "victim";
            let hits_attacker = entry["enchanted"] == "victim" && entry["affected"] == "attacker";
            (raw.kind, amounts) = match (component, kind) {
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
                    if requirement["type"] != "minecraft:entity_properties"
                        || requirement["entity"] != "direct_attacker"
                        || predicate["minecraft:flags"]["is_flying"] != false
                        || !min.is_number()
                    {
                        return Ok(None);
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
                        return Ok(None);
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
                        return Ok(None);
                    };
                    if damage["damage_type"] != "minecraft:thorns" {
                        return Ok(None);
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
                ("minecraft:damage_immunity", _) => (EffectRecord::DAMAGE_IMMUNITY, Vec::new()),
                ("minecraft:location_changed", "minecraft:replace_disk")
                    if effect["block_state"]["id"] == "minecraft:frosted_ice" =>
                {
                    (EffectRecord::FROST, vec![&effect["radius"]])
                }
                _ => return Ok(None),
            };
        }
        let amounts = amounts
            .iter()
            .map(|amount| self.amount(amount))
            .collect::<Result<Vec<_>, _>>()?;
        raw.amounts = self.out.slice_shared(&amounts);
        if !matches!(raw.kind, EffectRecord::FROST | EffectRecord::WIND_BURST) {
            raw.predicate = self.predicate(&entry["requirements"])?;
        }
        Ok(Some(raw))
    }
}
