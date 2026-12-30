use std::{collections::HashMap, sync::OnceLock};

use glowberry_bake::{Error, Pod, RawSpan, SectionData, Source, Span, Str, View, Writer, Zeroable};
use serde_json::{Value, json};

use super::{Decoded, File, Tag};
use crate::{
    SyncedRegistry, TagKey,
    bake::entries::{self, Reader},
    enchantments::{
        Action, Amount, Condition, Effect, Enchantment, Flag, MobEquipment, Operation, Set, Sound,
        Target, ValueKind,
    },
};

const ITEM: &str = "minecraft:item";
const ENCHANTMENT: &str = "minecraft:enchantment";
const DAMAGE_TYPE: &str = "minecraft:damage_type";
const SOUND: &str = "minecraft:sound_event";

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
    anvil_cost: u32,
    weight: u16,
    slots: u8,
    max_level: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SetRecord {
    /// The members, or the name of a tag that only a pack has.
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
    const POWER: u32 = 6;
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct DamageTag {
    /// A set of one tag or one kind.
    set: SetRecord,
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
    const TOOL_DAMAGE: u8 = 14;
    const TOOL_COUNT: u8 = 15;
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
    providers: Span<FloatProvider>,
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
    const VALUE_GROUP: u8 = 18;
}

/// A sound or particle parameter sampled each time the effect fires.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct FloatProvider {
    min: f32,
    max: f32,
    mean: f32,
    deviation: f32,
    kind: u32,
}

impl FloatProvider {
    const CONSTANT: u32 = 0;
    const UNIFORM: u32 = 1;
    const NORMAL: u32 = 2;
    const TRAPEZOID: u32 = 3;

    pub fn sample(self, mut draw: impl FnMut() -> f32) -> f32 {
        let span = self.max - self.min;
        let value = match self.kind {
            Self::CONSTANT => self.min,
            Self::UNIFORM => self.min + draw() * span,
            Self::NORMAL => {
                let radius = (-2. * (1. - draw()).ln()).sqrt();
                let z = radius * (std::f32::consts::TAU * draw()).cos();
                self.mean + self.deviation * z
            }
            Self::TRAPEZOID => {
                let slope = (span - self.deviation) * 0.5;
                self.min + draw() * (span - slope) + draw() * slope
            }
            _ => unreachable!("invalid baked float provider"),
        };
        // A pack's numbers can overflow above. `max` also turns NaN into the minimum.
        value.max(self.min).min(self.max)
    }
}

pub(crate) struct Definitions {
    pub entries: Box<[Enchantment]>,
    pub mob_equipment: MobEquipment,
}

pub(crate) fn definitions() -> &'static Definitions {
    static DATA: OnceLock<Definitions> = OnceLock::new();
    DATA.get_or_init(|| {
        let data = crate::bake::section_data(|root| root.enchantments);
        let values = crate::bake::section(|root| root.enchantment_values);
        let registry = SyncedRegistry::get(ENCHANTMENT).expect("enchantment registry");
        let mut decoder = Decoder {
            data: &data,
            values,
            names: Decoded::default(),
            damage: HashMap::new(),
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
    values: View<u8>,
    names: Decoded<&'static str>,
    damage: HashMap<RawSpan, &'static [(Set, bool)]>,
    amounts: HashMap<RawSpan, &'static [Amount]>,
    terms: HashMap<RawSpan, &'static [Condition]>,
}

impl Decoder<'_> {
    fn set(&mut self, raw: SetRecord) -> Set {
        match raw.kind {
            SetRecord::EMPTY => Set::Empty,
            SetRecord::ONE => Set::One(self.values.str(self.data.slice(raw.names)[0])),
            SetRecord::TAG => match self.data.slice(raw.names) {
                [] => Set::Tag(raw.tag.key()),
                // Tags are checked as the packs load, so it is there.
                [name, ..] => {
                    let registry = SETS[raw.tag.0 as usize];
                    TagKey::lookup(registry, self.values.str(*name)).map_or(Set::Empty, Set::Tag)
                }
            },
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
            AmountRecord::POWER => {
                let amounts = self.amounts(raw.children);
                Amount::Power(&amounts[0], &amounts[1])
            }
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
            Predicate::DAMAGE_TAGS => {
                let key = raw.damage.raw();
                let tags = if let Some(&tags) = self.damage.get(&key) {
                    tags
                } else {
                    let raws = self.data.slice(raw.damage).iter();
                    let tags = raws.map(|tag| (self.set(tag.set), tag.expected != 0));
                    let tags = &*tags.collect::<Vec<_>>().leak();
                    self.damage.insert(key, tags);
                    tags
                };
                Condition::Damage(tags)
            }
            Predicate::TOOL => Condition::Tool(self.set(raw.set)),
            Predicate::TOOL_DAMAGE => Condition::ToolDamage(raw.amount.values[0].to_bits() as i32),
            Predicate::TOOL_COUNT => {
                let [min, max] = raw.amount.values.map(|value| value.to_bits() as i32);
                Condition::ToolCount { min, max }
            }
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
        let providers = || {
            self.values
                .slice(raw.providers)
                .try_into()
                .expect("two float providers")
        };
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
                [amounts[0].value(1), amounts[1].value(1)],
                providers(),
            ),
            EffectRecord::SOUND => Action::TickSound(self.values.str(raw.name), providers()),
            EffectRecord::LIGHTNING => Action::Lightning {
                block: raw.arg != 0,
                sound: self.values.str(raw.name),
                playback: providers(),
            },
            EffectRecord::LUNGE => Action::Lunge {
                amounts: amounts.try_into().expect("three jab parameters"),
                sounds,
                playback: providers(),
            },
            EffectRecord::VALUE_GROUP => Action::ValueGroup(
                VALUE_KINDS[usize::from(raw.arg)].1,
                u16::from_le_bytes([raw.op, raw.padding]),
            ),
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

/// The registries a set can be of, for naming a tag that isn't baked.
const SETS: [&str; 5] = [
    ITEM,
    ENCHANTMENT,
    "minecraft:block",
    "minecraft:entity_type",
    DAMAGE_TYPE,
];

/// What all enchantments may ask for between them: each effect, condition and
/// amount is a step. Vanilla's come to a few hundred. Gear can carry every
/// enchantment there is, and all of their steps can count on one hit.
const MAX_STEPS: u32 = 16_384;
/// Of those, the effects that do something in the world, and the ones that
/// change blocks or everything around.
const MAX_ACTIONS: u32 = 256;
const MAX_BLASTS: u32 = 8;

/// Particles a client reads more than an id for.
const PARTICLES_WITH_OPTIONS: [&str; 23] = [
    "minecraft:block",
    "minecraft:block_crumble",
    "minecraft:block_marker",
    "minecraft:current_down",
    "minecraft:dragon_breath",
    "minecraft:dust",
    "minecraft:dust_color_transition",
    "minecraft:dust_pillar",
    "minecraft:effect",
    "minecraft:entity_effect",
    "minecraft:falling_dust",
    "minecraft:flash",
    "minecraft:geyser",
    "minecraft:geyser_base",
    "minecraft:geyser_plume",
    "minecraft:geyser_poof",
    "minecraft:instant_effect",
    "minecraft:item",
    "minecraft:sculk_charge",
    "minecraft:shriek",
    "minecraft:tinted_leaves",
    "minecraft:trail",
    "minecraft:vibration",
];

/// Components with a list of effects, besides those of [`VALUE_KINDS`].
const COMPONENTS: [&str; 7] = [
    "minecraft:damage_immunity",
    "minecraft:hit_block",
    "minecraft:location_changed",
    "minecraft:post_attack",
    "minecraft:post_piercing_attack",
    "minecraft:projectile_spawned",
    "minecraft:tick",
];

/// Fields of effects and conditions that hold an id.
const IDS: [&str; 7] = [
    "type",
    "id",
    "attribute",
    "damage_type",
    "sound",
    "to_apply",
    "sound_id",
];

/// Writes ids in full, as files may leave out `minecraft:`.
fn qualify(value: &mut Value) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(qualify),
        Value::Object(fields) => {
            entries::normalise_tool(fields);
            for (key, value) in fields {
                match value {
                    // The type of a position is a plain word.
                    Value::Object(position) if key.ends_with("_position") => {
                        position.values_mut().for_each(qualify);
                    }
                    Value::String(id) if IDS.contains(&&**key) && !id.contains(':') => {
                        let at = usize::from(id.starts_with('#'));
                        id.insert_str(at, "minecraft:");
                    }
                    Value::Object(_) | Value::Array(_) => qualify(value),
                    _ => (),
                }
            }
        }
        _ => (),
    }
}

/// Whether two files say the same, however they write their numbers.
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(key, a)| b.get(key).is_some_and(|b| same(a, b)))
        }
        _ => a == b,
    }
}

pub(in crate::bake) fn bake(
    source: &dyn Source,
    reader: &mut Reader,
    out: &mut Writer,
    values: &mut Writer,
) -> Result<(Root, u8), Error> {
    let registry = SyncedRegistry::get(ENCHANTMENT).expect("enchantment registry");
    let mut location_groups = 0;
    let mut spent = Spent::default();
    let mut definitions = Vec::with_capacity(registry.entries.len());
    for name in registry.entries {
        let file = File::resource("enchantment", name);
        let json = entries::read(reader, source, ENCHANTMENT, name)?;
        definitions.push(
            Baker {
                location_groups: &mut location_groups,
                spent: &mut spent,
                reader,
                out,
                values,
                file: &file,
            }
            .definition(&json)?,
        );
    }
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
        0,
    ))
}

/// Counted towards [`MAX_STEPS`], [`MAX_ACTIONS`] and [`MAX_BLASTS`].
#[derive(Default)]
struct Spent {
    steps: u32,
    actions: u32,
    blasts: u32,
}

struct Baker<'a> {
    location_groups: &'a mut u32,
    spent: &'a mut Spent,
    reader: &'a mut Reader,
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
            EffectRecord::VALUE | EffectRecord::VALUE_GROUP => {
                match VALUE_KINDS[usize::from(effect.arg)].1 {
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
                }
            }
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
    /// Counts one step.
    fn spend(&mut self) -> Result<(), Error> {
        self.spent.steps += 1;
        if self.spent.steps > MAX_STEPS {
            return Err(self.file.invalid(format!(
                "all enchantments together have more than {MAX_STEPS} effects, conditions and values"
            )));
        }
        Ok(())
    }

    /// Refuses a field that nothing would read.
    fn only(&self, what: &str, json: &Value, keys: &[&str]) -> Result<(), Error> {
        let fields = json
            .as_object()
            .ok_or_else(|| self.file.invalid(format!("expected an object for {what}")))?;
        match fields.keys().find(|key| !keys.contains(&&***key)) {
            Some(key) => Err(self
                .file
                .invalid(format!("{key} of {what} isn't supported"))),
            None => Ok(()),
        }
    }

    /// Reads the id of something that has to be there.
    fn entry(&mut self, registry: &str, json: &Value) -> Result<Str, Error> {
        let id = entries::entry(registry, json).map_err(|problem| self.file.invalid(problem))?;
        Ok(self.values.str_shared(&id))
    }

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
            let mut value = value.clone();
            qualify(&mut value);
            let components = value
                .as_object()
                .ok_or_else(|| file.invalid("expected an effects object"))?;
            for (component, value) in components {
                let component = &entries::full_id(&component.as_str().into())
                    .map_err(|problem| file.invalid(problem))?;
                if matches!(
                    component.as_str(),
                    "minecraft:tick" | "minecraft:location_changed"
                ) && slots != 4
                {
                    return Err(file.invalid(format!("{component} requires the feet slot")));
                }
                if component == "minecraft:attributes" {
                    // Vanilla keys equipment modifiers by slot. Bake the full ids once.
                    for entry in file.array(value, component)? {
                        self.only(
                            component,
                            entry,
                            &["id", "attribute", "operation", "amount"],
                        )?;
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
        })
    }

    fn set(&mut self, json: &Value, registry: &str) -> Result<SetRecord, Error> {
        let mut raw = SetRecord::zeroed();
        if json.is_null() {
            return Ok(raw);
        }
        let json = self
            .reader
            .entries(registry, json)
            .map_err(|problem| self.file.invalid(problem))?;
        let mut names = Vec::new();
        if let Some(value) = json.as_str() {
            if let Some(tag) = value.strip_prefix('#') {
                raw.kind = SetRecord::TAG;
                if crate::generation::BAKED.lookup(registry, tag).is_some() {
                    raw.tag = Tag::resolve(self.file, registry, tag)?;
                } else {
                    let registry = SETS.iter().position(|&name| name == registry);
                    raw.tag = Tag(registry.expect("a registry sets are read from") as u32);
                    names.push(self.values.str_shared(tag));
                }
            } else {
                raw.kind = SetRecord::ONE;
                names.push(self.values.str_shared(value));
            }
        } else if let Some(values) = json.as_array() {
            raw.kind = SetRecord::LIST;
            // Looking through sixteen names takes about as long as a step.
            for (index, value) in values.iter().enumerate() {
                if index % 16 == 0 {
                    self.spend()?;
                }
                let name = self.file.text(value, "set member")?;
                names.push(self.values.str_shared(name));
            }
        }
        raw.names = self.out.slice_shared(&names);
        Ok(raw)
    }

    fn amount(&mut self, json: &Value) -> Result<AmountRecord, Error> {
        self.spend()?;
        let file = self.file;
        let mut raw = AmountRecord::zeroed();
        let number = |key| file.float(&json[key], key);
        if json.is_number() {
            raw.values[0] = file.float(json, "constant amount")?;
            return Ok(raw);
        }
        let kind = file.text(&json["type"], "the type of a level value")?;
        let fields: &[&str] = match kind {
            "minecraft:linear" => &["type", "base", "per_level_above_first"],
            "minecraft:lookup" => &["type", "values", "fallback"],
            "minecraft:levels_squared" => &["type", "added"],
            "minecraft:fraction" => &["type", "numerator", "denominator"],
            "minecraft:clamped" => &["type", "value", "min", "max"],
            other => return Err(file.invalid(format!("the level value {other} isn't supported"))),
        };
        self.only(kind, json, fields)?;
        match kind {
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
            _ => unreachable!("listed above"),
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
        self.spend()?;
        let mut terms = Vec::new();
        for (key, value) in json
            .as_object()
            .ok_or_else(|| self.file.invalid("missing location"))?
        {
            match key.as_str() {
                "can_see_sky" => terms.push(self.flag(key, value)?),
                "block" if allow_block && !value["blocks"].is_null() => {
                    self.only("a block predicate", value, &["blocks"])?;
                    let mut raw = Predicate::zeroed();
                    raw.kind = Predicate::SURFACE;
                    raw.set = self.set(&value["blocks"], "minecraft:block")?;
                    terms.push(raw);
                }
                _ => {
                    return Err(self
                        .file
                        .invalid(format!("{key} of a location isn't supported here")));
                }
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
        if json.is_null() {
            raw.kind = Predicate::ALWAYS;
            return Ok(raw);
        }
        self.spend()?;
        let kind = json["type"].as_str().unwrap_or_default();
        let field = match kind {
            "" => return Err(file.invalid("a condition has to be written out with a type")),
            "minecraft:enchantment_active_check" => "active",
            "minecraft:weather_check" => "thundering",
            "minecraft:all_of" | "minecraft:any_of" => "terms",
            "minecraft:inverted" => "term",
            "minecraft:random_chance" => "chance",
            _ => "predicate",
        };
        let fields = ["type", field, "entity"];
        let known = 2 + usize::from(kind == "minecraft:entity_properties");
        self.only(kind, json, &fields[..known])?;
        raw.kind = match kind {
            "minecraft:enchantment_active_check" if inputs.active => {
                return self.flag("active", &json["active"]);
            }
            "minecraft:weather_check" if living || block_hit => {
                if let Some(storm) = json.get("thundering") {
                    return self.flag("thundering", storm);
                }
                Predicate::ALWAYS
            }
            "minecraft:location_check" if living || block_hit => {
                return self.location(&json["predicate"], block_hit);
            }
            "minecraft:entity_properties" => {
                let target = TARGETS
                    .iter()
                    .position(|(name, _)| json["entity"].as_str() == Some(*name))
                    .ok_or_else(|| file.invalid("unsupported entity target"))?;
                let mut terms = Vec::new();
                for (key, value) in json["predicate"]
                    .as_object()
                    .ok_or_else(|| file.invalid("missing entity predicate"))?
                {
                    self.spend()?;
                    let mut term = Predicate::zeroed();
                    let key = entries::full_id(&key.as_str().into())
                        .map_err(|problem| file.invalid(problem))?;
                    match &*key {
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
                            let who = &json["entity"];
                            return Err(
                                file.invalid(format!("{key} of {who} isn't supported here"))
                            );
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
                                    return Err(file.invalid(format!(
                                        "the entity flag {flag} isn't supported"
                                    )));
                                }
                                terms.push(self.flag(flag, expected)?);
                            }
                            continue;
                        }
                        "minecraft:vehicle" if same(value, &json!({})) => {
                            term = self.flag("vehicle", &Value::Bool(true))?
                        }
                        "minecraft:movement_affected_by" => term = self.location(value, true)?,
                        "minecraft:movement" => {
                            self.only(&key, value, &["horizontal_speed"])?;
                            let speed = &value["horizontal_speed"];
                            self.only("horizontal_speed", speed, &["min"])?;
                            term.kind = Predicate::SPEED;
                            term.amount.values[0] = file.float(&speed["min"], "minimum speed")?;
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
                            if value == &json!({}) {
                                continue;
                            }
                            if value == &json!({"gamemode":["creative"]}) {
                                term = self.flag("creative", &Value::Bool(true))?;
                            } else {
                                let min = &value["food"]["level"]["min"];
                                if value != &json!({"food":{"level":{"min":min}}}) {
                                    return Err(file.invalid(format!(
                                        "{key} only supports creative players and a minimum of food"
                                    )));
                                }
                                term.kind = Predicate::FOOD;
                                let min: i32 = file.integer(min, "minimum food")?;
                                term.amount.values[0] = f32::from_bits(min as u32);
                            }
                        }
                        _ => {
                            return Err(
                                file.invalid(format!("the entity predicate {key} isn't supported"))
                            );
                        }
                    }
                    terms.push(term);
                }
                raw.terms = self.out.slice_shared(&terms);
                Predicate::ALL
            }
            "minecraft:damage_source_properties" if combat => {
                let predicate = &json["predicate"];
                self.only(kind, predicate, &["tags", "is_direct"])?;
                let mut terms = Vec::new();
                if let Some(tags) = predicate.get("tags") {
                    let mut raws = Vec::new();
                    for tag in file.array(tags, "damage tags")? {
                        self.spend()?;
                        self.only("a damage tag", tag, &["id", "expected"])?;
                        let expected = tag["expected"]
                            .as_bool()
                            .ok_or_else(|| file.invalid("expected damage tag boolean"))?;
                        file.text(&tag["id"], "damage tag id")?;
                        raws.push(DamageTag {
                            set: self.set(&tag["id"], DAMAGE_TYPE)?,
                            expected: u32::from(expected),
                        });
                    }
                    terms.push(Predicate {
                        kind: Predicate::DAMAGE_TAGS,
                        damage: self.out.slice_shared(&raws),
                        ..raw
                    });
                }
                if let Some(direct) = predicate.get("is_direct") {
                    let direct = direct
                        .as_bool()
                        .ok_or_else(|| file.invalid("expected true or false for is_direct"))?;
                    terms.push(Predicate {
                        kind: Predicate::DIRECT,
                        arg: u8::from(direct),
                        ..raw
                    });
                }
                if let [term] = terms[..] {
                    return Ok(term);
                }
                raw.terms = self.out.slice_shared(&terms);
                Predicate::ALL
            }
            "minecraft:match_tool" if inputs.tool && json["predicate"].is_null() => {
                Predicate::ALWAYS
            }
            "minecraft:match_tool" if inputs.tool => {
                let predicate = &json["predicate"];
                self.only(
                    "a tool predicate",
                    predicate,
                    &["items", "components", "count"],
                )?;
                let mut terms = Vec::new();
                if let Some(items) = predicate.get("items") {
                    terms.push(Predicate {
                        kind: Predicate::TOOL,
                        set: self.set(items, ITEM)?,
                        ..raw
                    });
                }
                if let Some(count) = predicate.get("count") {
                    let bounds = if count.is_object() {
                        self.only("a tool count", count, &["min", "max"])?;
                        let bound = |key, default| {
                            count
                                .get(key)
                                .map_or(Ok(default), |n| file.integer(n, "tool count"))
                        };
                        [bound("min", i32::MIN)?, bound("max", i32::MAX)?]
                    } else {
                        [file.integer::<i32>(count, "tool count")?; 2]
                    };
                    if bounds[0] > bounds[1] {
                        return Err(file.invalid("tool count minimum exceeds maximum"));
                    }
                    let mut check = Predicate::zeroed();
                    check.kind = Predicate::TOOL_COUNT;
                    check.amount.values = bounds.map(|n| f32::from_bits(n as u32));
                    terms.push(check);
                }
                if let Some(components) = predicate.get("components") {
                    self.only("tool components", components, &["minecraft:damage"])?;
                    let damage: i32 =
                        file.integer(&components["minecraft:damage"], "tool damage")?;
                    if damage < 0 {
                        return Err(file.invalid("negative tool damage"));
                    }
                    let mut check = Predicate::zeroed();
                    check.kind = Predicate::TOOL_DAMAGE;
                    check.amount.values[0] = f32::from_bits(damage as u32);
                    terms.push(check);
                }
                match terms.as_slice() {
                    [] => Predicate::ALWAYS,
                    [term] => return Ok(*term),
                    _ => {
                        for _ in 1..terms.len() {
                            self.spend()?;
                        }
                        raw.terms = self.out.slice_shared(&terms);
                        Predicate::ALL
                    }
                }
            }
            "minecraft:all_of" | "minecraft:any_of" => {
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
            "minecraft:inverted" => {
                if json["term"].is_null() {
                    return Err(file.invalid("missing inverted term"));
                }
                let term = self.predicate(&json["term"], inputs)?;
                raw.terms = self.out.slice_shared(&[term]);
                Predicate::NOT
            }
            "minecraft:random_chance" if inputs.random => {
                let chance = &json["chance"];
                raw.amount = if chance["type"] == "minecraft:enchantment_level" {
                    self.only("a chance", chance, &["type", "amount"])?;
                    self.amount(&chance["amount"])?
                } else if chance["type"] == "minecraft:constant" {
                    self.only("a constant chance", chance, &["type", "value"])?;
                    self.scalar(&chance["value"], "value")?
                } else if chance.is_number() {
                    self.amount(chance)?
                } else {
                    return Err(file.invalid(format!("the chance {chance} isn't supported")));
                };
                Predicate::CHANCE
            }
            _ => return Err(file.invalid(format!("the condition {kind} isn't supported here"))),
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
                self.flatten_effects(out, component, value, 0)?
            }
            "minecraft:prevent_armor_change" | "minecraft:prevent_equipment_drop" => {
                self.spend()?;
                self.only(component, value, &[])?;
                raw.kind = if component == "minecraft:prevent_armor_change" {
                    EffectRecord::BINDING
                } else {
                    EffectRecord::VANISHING
                };
                out.push(raw);
            }
            "minecraft:trident_sound" | "minecraft:crossbow_charging_sounds" => {
                let rows = self.file.array(value, "sound levels")?;
                if component == "minecraft:crossbow_charging_sounds" {
                    for row in rows {
                        self.only(component, row, &["start", "mid", "end"])?;
                    }
                }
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
                let value_kind = VALUE_KINDS.iter().position(|(name, _)| *name == component);
                if value_kind.is_none() && !COMPONENTS.contains(&component) {
                    return Err(self.file.invalid(format!("{component} isn't supported")));
                }
                let entries = self.file.array(value, component)?;
                for entry in entries {
                    if component == "minecraft:equipment_drops" && entry["enchanted"] != "attacker"
                    {
                        return Err(self.file.invalid(format!(
                            "{component} is only supported on what the attacker holds"
                        )));
                    }
                    let action = &entry["effect"];
                    if let Some(index) = value_kind
                        && action["type"] == "minecraft:all_of"
                    {
                        let fields: &[&str] = if component == "minecraft:equipment_drops" {
                            &["effect", "requirements", "enchanted"]
                        } else {
                            &["effect", "requirements"]
                        };
                        self.only(component, entry, fields)?;
                        if entry["requirements"].is_null() {
                            self.flatten_effects(out, component, action, 0)?;
                        } else {
                            let start = out.len();
                            let mut gate = EffectRecord::zeroed();
                            gate.kind = EffectRecord::VALUE_GROUP;
                            gate.arg = index as u8;
                            gate.predicate =
                                self.predicate(&entry["requirements"], Inputs::for_effect(&gate))?;
                            out.push(gate);
                            self.flatten_effects(out, component, action, 0)?;
                            // MAX_STEPS bounds the leaf count. Reuse the two unused bytes.
                            let count = u16::try_from(out.len() - start - 1).unwrap();
                            [out[start].op, out[start].padding] = count.to_le_bytes();
                        }
                    } else if component == "minecraft:projectile_spawned"
                        && action["type"] == "minecraft:all_of"
                    {
                        self.only(component, entry, &["effect"])?;
                        self.flatten_effects(out, component, action, 0)?;
                    } else if component == "minecraft:location_changed"
                        && matches!(
                            action["type"].as_str(),
                            Some("minecraft:all_of" | "minecraft:attribute")
                        )
                    {
                        self.only(component, entry, &["effect", "requirements"])?;
                        if action["type"] == "minecraft:all_of" {
                            self.only(component, action, &["type", "effects"])?;
                        }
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
                                return Err(self.file.invalid(format!(
                                    "{component} only supports adding to minecraft:movement_speed \
                                     and minecraft:movement_efficiency"
                                )));
                            }
                            let fields = ["type", "id", "attribute", "operation", "amount"];
                            self.only(component, attribute, &fields)?;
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

    /// Only the outer entry has requirements. Its children run in file order.
    fn flatten_effects(
        &mut self,
        out: &mut Vec<EffectRecord>,
        component: &str,
        action: &Value,
        depth: u8,
    ) -> Result<(), Error> {
        if action["type"] == "minecraft:all_of" {
            if depth >= 32 {
                return Err(self.file.invalid("more than 32 nested effect groups"));
            }
            self.spend()?;
            self.only(component, action, &["type", "effects"])?;
            let children = self.file.array(&action["effects"], "group effects")?;
            if children.len() > (MAX_STEPS - self.spent.steps) as usize {
                return Err(self.file.invalid("too many nested effects"));
            }
            for child in children {
                self.flatten_effects(out, component, child, depth + 1)?;
            }
        } else if matches!(
            component,
            "minecraft:crossbow_charge_time" | "minecraft:trident_spin_attack_strength"
        ) {
            out.push(self.effect(component, action)?);
        } else {
            out.push(self.effect(component, &json!({"effect": action}))?);
        }
        Ok(())
    }

    fn sounds<'a>(&mut self, names: impl Iterator<Item = &'a Value>) -> Result<Span<Str>, Error> {
        let mut ids = Vec::new();
        for name in names {
            self.spend()?;
            ids.push(match name {
                Value::Null => self.values.str_shared(""),
                name => self.entry(SOUND, name)?,
            });
        }
        if ids.is_empty() {
            return Err(self.file.invalid("missing sound levels"));
        }
        Ok(self.out.slice_shared(&ids))
    }

    /// Refuses an effect that isn't vanilla's own but for the fields read.
    fn shape(&self, what: &str, effect: &Value, read: &[&str], rest: &Value) -> Result<(), Error> {
        let mut effect = effect.clone();
        if let Some(fields) = effect.as_object_mut() {
            fields.retain(|key, _| !read.contains(&&**key));
        }
        if same(&effect, rest) {
            Ok(())
        } else {
            Err(self.file.invalid(format!(
                "{what} is only supported as vanilla has it, with {rest}"
            )))
        }
    }

    fn effect(&mut self, component: &str, entry: &Value) -> Result<EffectRecord, Error> {
        self.spend()?;
        let file = self.file;
        let effect = entry.get("effect").unwrap_or(entry);
        let kind = effect["type"].as_str().unwrap_or_default();
        let unsupported = || match kind {
            "" => file.invalid(format!("{component} isn't supported")),
            kind => file.invalid(format!("the effect {kind} isn't supported in {component}")),
        };
        // Attributes have no conditions, and their fields have been checked.
        let fields: &[&str] = match component {
            "minecraft:attributes" => &["id", "type", "attribute", "operation", "amount"],
            "minecraft:crossbow_charge_time" | "minecraft:trident_spin_attack_strength" => {
                &["type", "value", "factor", "chance", "base", "exponent"]
            }
            "minecraft:post_attack" => &["effect", "requirements", "enchanted", "affected"],
            "minecraft:equipment_drops" => &["effect", "requirements", "enchanted"],
            _ => &["effect", "requirements"],
        };
        self.only(component, entry, fields)?;
        let value_kind = VALUE_KINDS.iter().position(|(name, _)| *name == component);
        let mut raw = EffectRecord::zeroed();
        let mut parameters = Vec::new();
        let amounts;
        if let Some(value_kind) = value_kind {
            raw.arg = value_kind as u8;
            let power = kind == "minecraft:exponential";
            let operation = if power { "minecraft:multiply" } else { kind };
            let Some(op) = OPERATIONS
                .iter()
                .position(|(name, _, _)| *name == operation)
            else {
                return Err(unsupported());
            };
            raw.op = op as u8;
            if power {
                self.only(kind, effect, &["type", "base", "exponent"])?;
                let base = self.amount(&effect["base"])?;
                let exponent = self.amount(&effect["exponent"])?;
                // Refuse domains that may produce NaN or divide by zero, even
                // at levels above max_level supplied by a saved stack.
                let [a, b] = base.values;
                let positive = match base.kind {
                    AmountRecord::CONSTANT | AmountRecord::CLAMPED => a > 0.,
                    AmountRecord::LINEAR => a > 0. && a + 254. * b > 0.,
                    AmountRecord::SQUARED => a > -1.,
                    _ => false,
                };
                let n = exponent.values[0];
                let whole = exponent.kind == AmountRecord::CONSTANT && n >= 0. && n.fract() == 0.;
                if !positive && !whole {
                    return Err(file.invalid("exponential needs a positive base or a constant non-negative integer exponent"));
                }
                parameters.push(AmountRecord {
                    kind: AmountRecord::POWER,
                    children: self.out.slice_shared(&[base, exponent]),
                    values: [0.; 2],
                });
                amounts = Vec::new();
            } else {
                self.only(kind, effect, &["type", OPERATIONS[op].2])?;
                amounts = vec![&effect[OPERATIONS[op].2]];
            }
        } else {
            let hits_victim = entry["enchanted"] == "attacker" && entry["affected"] == "victim";
            let hits_attacker = entry["enchanted"] == "victim" && entry["affected"] == "attacker";
            (raw.kind, amounts) = match (component, kind) {
                ("minecraft:location_changed", "minecraft:change_item_damage") => {
                    self.only(kind, effect, &["type", "amount"])?;
                    (EffectRecord::WEAR, vec![&effect["amount"]])
                }
                ("minecraft:tick", "minecraft:spawn_particles") => {
                    let particle = &effect["particle"];
                    let height = &effect["vertical_position"]["offset"];
                    let drift = &effect["horizontal_velocity"]["movement_scale"];
                    let rise = &effect["vertical_velocity"]["base"];
                    self.shape(
                        kind,
                        effect,
                        &["speed", "particle"],
                        &json!({
                            "type": kind,
                            "horizontal_position": {"type": "in_bounding_box"},
                            "vertical_position": {"type": "entity_position", "offset": height},
                            "horizontal_velocity": {"movement_scale": drift},
                            "vertical_velocity": {"base": rise},
                        }),
                    )?;
                    // A client can't read a particle that lacks its options.
                    self.only("particle", particle, &["type"])?;
                    let name = file.text(&particle["type"], "particle")?;
                    if PARTICLES_WITH_OPTIONS.contains(&name) {
                        return Err(file.invalid(format!(
                            "the particle {name} needs options, which aren't supported"
                        )));
                    }
                    raw.name = self.entry("minecraft:particle_type", &particle["type"])?;
                    parameters.push(self.scalar(height, "offset")?);
                    parameters.push(self.scalar(drift, "movement_scale")?);
                    let base = self.provider(rise, "base", None)?;
                    let speed = self.provider(&effect["speed"], "speed", None)?;
                    raw.providers = self.values.slice_shared(&[base, speed]);
                    (EffectRecord::PARTICLE, Vec::new())
                }
                ("minecraft:tick", "minecraft:play_sound") => {
                    raw.providers = self.played(effect)?;
                    raw.name = self.entry(SOUND, &effect["sound"])?;
                    (EffectRecord::SOUND, Vec::new())
                }
                ("minecraft:hit_block" | "minecraft:post_attack", "minecraft:all_of")
                    if hits_victim || component == "minecraft:hit_block" =>
                {
                    self.only(kind, effect, &["type", "effects"])?;
                    let [summon, sound] = file.array(&effect["effects"], "lightning actions")?
                    else {
                        return Err(unsupported());
                    };
                    let bolt = json!({
                        "type": "minecraft:summon_entity",
                        "entity": "minecraft:lightning_bolt",
                    });
                    self.shape("summoning", summon, &[], &bolt)?;
                    raw.providers = self.played(sound)?;
                    raw.arg = u8::from(component == "minecraft:hit_block");
                    raw.name = self.entry(SOUND, &sound["sound"])?;
                    (EffectRecord::LIGHTNING, Vec::new())
                }
                ("minecraft:post_piercing_attack", "minecraft:all_of") => {
                    self.only(kind, effect, &["type", "effects"])?;
                    let [wear, food, push, sound] =
                        file.array(&effect["effects"], "piercing actions")?
                    else {
                        return Err(unsupported());
                    };
                    let worn = json!({"type": "minecraft:change_item_damage"});
                    self.shape("wear", wear, &["amount"], &worn)?;
                    let tiring = json!({"type": "minecraft:apply_exhaustion"});
                    self.shape("exhaustion", food, &["amount"], &tiring)?;
                    self.shape(
                        "an impulse",
                        push,
                        &["magnitude"],
                        &json!({
                            "type": "minecraft:apply_impulse",
                            "coordinate_scale": [1.0, 0.0, 1.0],
                            "direction": [0.0, 0.0, 1.0],
                        }),
                    )?;
                    raw.providers = self.played(sound)?;
                    raw.sounds = self.sounds(match &sound["sound"] {
                        Value::Array(sounds) => sounds.iter(),
                        one => std::slice::from_ref(one).iter(),
                    })?;
                    (
                        EffectRecord::LUNGE,
                        vec![&wear["amount"], &food["amount"], &push["magnitude"]],
                    )
                }
                ("minecraft:attributes", _) => {
                    raw.name = self.entry("minecraft:attribute", &entry["attribute"])?;
                    let id = entries::full_id(&entry["id"]).map_err(|problem| {
                        file.invalid(format!("attribute modifier: {problem}"))
                    })?;
                    raw.id = self.values.str_shared(&id);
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
                    if entry["enchanted"] == "attacker" && entry["affected"] == "attacker" =>
                {
                    self.shape(
                        kind,
                        effect,
                        &["radius", "knockback_multiplier"],
                        &json!({
                            "type": kind,
                            "block_interaction": "trigger",
                            "immune_blocks": "#minecraft:blocks_wind_charge_explosions",
                            "large_particle": {"type": "minecraft:gust_emitter_large"},
                            "small_particle": {"type": "minecraft:gust_emitter_small"},
                            "sound": "minecraft:entity.wind_charge.wind_burst",
                        }),
                    )?;
                    let requirement = &entry["requirements"];
                    let fall = "minecraft:movement";
                    let min = &requirement["predicate"][fall]["fall_distance"]["min"];
                    parameters.push(self.scalar(min, "fall_distance.min")?);
                    self.shape(
                        "the condition of an explosion",
                        requirement,
                        &[],
                        &json!({
                            "type": "minecraft:entity_properties",
                            "entity": "direct_attacker",
                            "predicate": {
                                "minecraft:flags": {"is_flying": false},
                                fall: {"fall_distance": {"min": min}},
                            },
                        }),
                    )?;
                    (
                        EffectRecord::WIND_BURST,
                        vec![&effect["radius"], &effect["knockback_multiplier"]],
                    )
                }
                ("minecraft:post_attack", "minecraft:ignite") if hits_victim => {
                    self.only(kind, effect, &["type", "duration"])?;
                    (EffectRecord::IGNITE, vec![&effect["duration"]])
                }
                ("minecraft:projectile_spawned", "minecraft:ignite") => {
                    self.only(kind, effect, &["type", "duration"])?;
                    if !entry["requirements"].is_null() {
                        return Err(
                            file.invalid(format!("requirements of {component} aren't supported"))
                        );
                    }
                    (EffectRecord::PROJECTILE_IGNITE, vec![&effect["duration"]])
                }
                ("minecraft:post_attack", "minecraft:apply_mob_effect") if hits_victim => {
                    let amplifier = &effect["min_amplifier"];
                    let read = ["to_apply", "min_duration", "max_duration", "min_amplifier"];
                    self.shape(
                        kind,
                        effect,
                        &read,
                        &json!({"type": kind, "max_amplifier": amplifier}),
                    )?;
                    if !effect["to_apply"].is_string() {
                        return Err(file.invalid(format!("{kind} only supports one mob effect")));
                    }
                    raw.name = self.entry("minecraft:mob_effect", &effect["to_apply"])?;
                    (
                        EffectRecord::INFLICT,
                        vec![&effect["min_duration"], &effect["max_duration"], amplifier],
                    )
                }
                ("minecraft:post_attack", "minecraft:all_of") if hits_attacker => {
                    self.only(kind, effect, &["type", "effects"])?;
                    let [damage, wear] = file.array(&effect["effects"], "effects")? else {
                        return Err(unsupported());
                    };
                    let hurt = json!({
                        "type": "minecraft:damage_entity",
                        "damage_type": "minecraft:thorns",
                    });
                    let least_and_most = ["min_damage", "max_damage"];
                    self.shape("damage to an attacker", damage, &least_and_most, &hurt)?;
                    let worn = json!({"type": "minecraft:change_item_damage"});
                    self.shape("wear", wear, &["amount"], &worn)?;
                    (
                        EffectRecord::RETALIATE,
                        vec![
                            &damage["min_damage"],
                            &damage["max_damage"],
                            &wear["amount"],
                        ],
                    )
                }
                ("minecraft:damage_immunity", _) if same(effect, &json!({})) => {
                    (EffectRecord::DAMAGE_IMMUNITY, Vec::new())
                }
                ("minecraft:location_changed", "minecraft:replace_disk") => {
                    self.shape(
                        kind,
                        effect,
                        &["radius"],
                        &json!({
                            "type": kind,
                            "block_state": {
                                "id": "minecraft:frosted_ice",
                                "properties": {"age": "0"},
                            },
                            "height": 1,
                            "offset": [0, -1, 0],
                            "predicate": {
                                "type": "minecraft:all_of",
                                "predicates": [
                                    {
                                        "type": "minecraft:matching_block_tag",
                                        "offset": [0, 1, 0],
                                        "tag": "minecraft:air",
                                    },
                                    {
                                        "type": "minecraft:matching_blocks",
                                        "blocks": "minecraft:water",
                                    },
                                    {
                                        "type": "minecraft:matching_fluids",
                                        "fluids": "minecraft:water",
                                        "state": {"source": "true"},
                                    },
                                    {"type": "minecraft:unobstructed"},
                                ],
                            },
                            "trigger_game_event": "minecraft:block_place",
                        }),
                    )?;
                    (EffectRecord::FROST, vec![&effect["radius"]])
                }
                _ => return Err(unsupported()),
            };
            self.spend_action(raw.kind)?;
        }
        for amount in amounts {
            parameters.push(self.amount(amount)?);
        }
        raw.amounts = self.out.slice_shared(&parameters);
        if raw.kind != EffectRecord::WIND_BURST {
            raw.predicate = self.predicate(&entry["requirements"], Inputs::for_effect(&raw))?;
        }
        Ok(raw)
    }

    // The wire value can exceed f32. Keep the gameplay copy finite as for level values.
    fn scalar(&mut self, value: &Value, field: &str) -> Result<AmountRecord, Error> {
        self.spend()?;
        let number =
            entries::number(value).map_err(|e| self.file.invalid(format!("{field}: {e}")))?;
        let mut raw = AmountRecord::zeroed();
        raw.values[0] = number as f32;
        Ok(raw)
    }

    fn played(&mut self, sound: &Value) -> Result<Span<FloatProvider>, Error> {
        let played = json!({"type": "minecraft:play_sound"});
        self.shape("a sound", sound, &["sound", "volume", "pitch"], &played)?;
        let volume = self.provider(&sound["volume"], "volume", Some(10.))?;
        let pitch = self.provider(&sound["pitch"], "pitch", Some(2.))?;
        Ok(self.values.slice_shared(&[volume, pitch]))
    }

    fn provider(
        &mut self,
        value: &Value,
        field: &str,
        limit: Option<f32>,
    ) -> Result<FloatProvider, Error> {
        self.spend()?;
        let file = self.file;
        let number = |key: &str| {
            entries::number(&value[key])
                .map(|n| n as f32)
                .map_err(|e| file.invalid(format!("{field}.{key}: {e}")))
        };
        let mut raw = FloatProvider::zeroed();
        match value["type"].as_str() {
            None if value.is_number() => raw.min = value.as_f64().unwrap() as f32,
            Some("minecraft:constant") => raw.min = number("value")?,
            Some("minecraft:uniform") => {
                raw.kind = FloatProvider::UNIFORM;
                raw.min = number("min_inclusive")?;
                raw.max = number("max_exclusive")?;
                if raw.min >= raw.max {
                    return Err(file.invalid(format!("empty uniform range for {field}")));
                }
            }
            Some("minecraft:clamped_normal") => {
                raw.kind = FloatProvider::NORMAL;
                raw.min = number("min")?;
                raw.max = number("max")?;
                raw.mean = number("mean")?;
                raw.deviation = number("deviation")?;
            }
            Some("minecraft:trapezoid") => {
                raw.kind = FloatProvider::TRAPEZOID;
                raw.min = number("min")?;
                raw.max = number("max")?;
                raw.deviation = number("plateau")?;
                if raw.deviation > raw.max - raw.min {
                    return Err(file.invalid(format!("plateau exceeds the range for {field}")));
                }
            }
            _ => return Err(file.invalid(format!("expected a float provider for {field}"))),
        }
        if raw.kind == FloatProvider::CONSTANT {
            raw.max = raw.min;
        }
        if raw.min > raw.max || limit.is_some_and(|max| raw.min < 0.00001 || raw.max > max) {
            return Err(file.invalid(format!("invalid range for {field}")));
        }
        raw.min = raw.min.clamp(f32::MIN, f32::MAX);
        raw.max = raw.max.clamp(f32::MIN, f32::MAX);
        Ok(raw)
    }

    /// Counts an effect that does something in the world.
    fn spend_action(&mut self, kind: u8) -> Result<(), Error> {
        let Spent {
            actions, blasts, ..
        } = &mut *self.spent;
        let (spent, most, what) = match kind {
            EffectRecord::ATTRIBUTE | EffectRecord::DAMAGE_IMMUNITY => return Ok(()),
            EffectRecord::WIND_BURST | EffectRecord::FROST => {
                (blasts, MAX_BLASTS, "explosions and disks of blocks")
            }
            _ => (actions, MAX_ACTIONS, "effects that act on the world"),
        };
        *spent += 1;
        if *spent > most {
            return Err(self.file.invalid(format!(
                "all enchantments together have more than {most} {what}"
            )));
        }
        Ok(())
    }
}

#[test]
fn unsupported_conditions_and_nested_actions_identify_the_resource() {
    let file = File::resource("enchantment", "test:invalid");
    let mut baker = Baker {
        location_groups: &mut 0,
        spent: &mut Spent::default(),
        reader: &mut Reader::default(),
        out: &mut Writer::new(),
        values: &mut Writer::new(),
        file: &file,
    };
    for (component, entries) in [
        (
            "minecraft:damage",
            json!([{"effect":{"type":"minecraft:add","value":1},"requirements":{"type":"minecraft:inverted","term":{"type":"test:unknown"}}}]),
        ),
        (
            "minecraft:location_changed",
            json!([{"effect":{"type":"minecraft:all_of","effects":[{"type":"test:unknown"}]}}]),
        ),
        (
            "minecraft:item_damage",
            json!([{"effect":{"type":"minecraft:all_of","effects":[]},"requirements":{"type":"test:unknown"}}]),
        ),
        (
            "minecraft:damage",
            json!([{"effect":{"type":"minecraft:all_of","effects":[]},"requirements":{"type":"minecraft:random_chance","chance":0.5}}]),
        ),
        (
            "minecraft:projectile_spawned",
            json!([{"effect":{"type":"minecraft:all_of","effects":[{"type":"minecraft:all_of","effects":[{"type":"test:unknown"}]}]}}]),
        ),
        ("test:unknown", json!([{}])),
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
    let file = File::resource("enchantment", "test:invalid");
    let mut baker = Baker {
        out: &mut Writer::new(),
        values: &mut Writer::new(),
        file: &file,
        location_groups: &mut 0,
        spent: &mut Spent::default(),
        reader: &mut Reader::default(),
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
    let tool = Inputs {
        tool: true,
        ..Default::default()
    };
    for mut condition in [
        json!({"type":"match_tool"}),
        json!({"type":"match_tool","predicate":null}),
        json!({"type":"match_tool","predicate":{"items":null,"components":null}}),
        json!({"type":"match_tool","predicate":{"components":{}}}),
    ] {
        qualify(&mut condition);
        assert_eq!(
            baker.predicate(&condition, tool).unwrap().kind,
            Predicate::ALWAYS
        );
    }
    let mut condition = json!({"type":"match_tool","predicate":{"components":{"damage":1.5}}});
    qualify(&mut condition);
    let damage = baker.predicate(&condition, tool).unwrap();
    assert_eq!(damage.kind, Predicate::TOOL_DAMAGE);
    assert_eq!(damage.amount.values[0].to_bits(), 1);
    for count in [
        json!(false),
        json!({"min": 4, "max": 2}),
        json!({"max": "3"}),
    ] {
        let mut condition = json!({"type":"match_tool","predicate":{"count":count}});
        qualify(&mut condition);
        assert!(baker.predicate(&condition, tool).is_err());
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

#[cfg(test)]
fn check_effect(component: &str, entry: &Value, spent: &mut Spent) -> Result<(), Error> {
    Baker {
        file: &File::resource("enchantment", "test:effect"),
        location_groups: &mut 0,
        spent,
        reader: &mut Reader::default(),
        out: &mut Writer::new(),
        values: &mut Writer::new(),
    }
    .effect(component, entry)
    .map(|_| ())
}

#[test]
fn exponential_rejects_undefined_powers_with_the_file_name() {
    for (base, exponent) in [(-2., 0.5), (0., -1.)] {
        let effect = json!({"type":"minecraft:exponential","base":base,"exponent":exponent});
        let error = check_effect(
            "minecraft:crossbow_charge_time",
            &effect,
            &mut Spent::default(),
        )
        .unwrap_err();
        assert!(error.to_string().contains("test/enchantment/effect.json"));
    }
}

#[test]
fn sound_provider_bounds_match_vanilla() {
    let uniform = |min: f32, max: f32| json!({"type":"minecraft:uniform","min_inclusive":min,"max_exclusive":max});
    for (key, max) in [("volume", 10f32), ("pitch", 2f32)] {
        let min = 0.00001f32;
        for (value, valid) in [
            (json!(min.next_down()), false),
            (json!(min), true),
            (json!(max), true),
            (json!(max.next_up()), false),
            (uniform(min, max), true),
            (uniform(1., 1.), false),
            (uniform(2., 1.), false),
            (uniform(0., 1.), false),
            (
                json!({"type":"minecraft:trapezoid","min":1,"max":2,"plateau":2}),
                false,
            ),
            (
                json!({"type":"minecraft:clamped_normal","min":2,"max":1,"mean":1,"deviation":1}),
                false,
            ),
            (uniform(1., max.next_up()), false),
            (
                json!({"type":"minecraft:linear","base":1,"per_level_above_first":0}),
                false,
            ),
            (json!({"type":"minecraft:constant","value":1}), true),
            (
                json!({"type":"minecraft:trapezoid","min":1,"max":2,"plateau":1}),
                true,
            ),
            (
                json!({"type":"minecraft:clamped_normal","min":1,"max":2,"mean":1,"deviation":0.1}),
                true,
            ),
        ] {
            let mut entry = json!({"effect":{"type":"minecraft:play_sound","sound":"minecraft:particle.soul_escape","volume":1,"pitch":1}});
            entry["effect"][key] = value;
            assert_eq!(
                check_effect("minecraft:tick", &entry, &mut Spent::default()).is_ok(),
                valid,
                "{entry}"
            );
        }
    }
}

#[test]
fn extreme_providers_stay_in_range() {
    for (kind, min, max, mean, deviation) in [
        (FloatProvider::UNIFORM, f32::MIN, f32::MAX, 0., 0.),
        (FloatProvider::TRAPEZOID, f32::MIN, f32::MAX, 0., 0.),
        (FloatProvider::TRAPEZOID, 1., 2., 0., -5.),
        (FloatProvider::TRAPEZOID, 1., 2., 0., f32::NEG_INFINITY),
        (FloatProvider::NORMAL, 1., 2., f32::INFINITY, f32::INFINITY),
    ] {
        let provider = FloatProvider {
            min,
            max,
            mean,
            deviation,
            kind,
        };
        for draw in [0., 0.25, 0.5, 1f32.next_down()] {
            let value = provider.sample(|| draw);
            assert!((min..=max).contains(&value), "{provider:?} {draw}: {value}");
        }
    }
}

#[test]
fn particle_and_fall_fields_accept_only_their_own_number_types() {
    for (name, component, path, provider) in [
        (
            "soul_speed",
            "minecraft:tick",
            "/effect/vertical_position/offset",
            false,
        ),
        (
            "soul_speed",
            "minecraft:tick",
            "/effect/horizontal_velocity/movement_scale",
            false,
        ),
        (
            "soul_speed",
            "minecraft:tick",
            "/effect/vertical_velocity/base",
            true,
        ),
        ("soul_speed", "minecraft:tick", "/effect/speed", true),
        (
            "wind_burst",
            "minecraft:post_attack",
            "/requirements/predicate/minecraft:movement/fall_distance/min",
            false,
        ),
    ] {
        let doc = File::resource("enchantment", name)
            .read(&crate::tests::files())
            .unwrap();
        let mut entry = doc["effects"][component][0].clone();
        for (value, valid) in [
            (json!(-1), true),
            (json!(1e40), true),
            (
                json!({"type":"minecraft:linear","base":1,"per_level_above_first":1}),
                false,
            ),
            (
                json!({"type":"minecraft:uniform","min_inclusive":0,"max_exclusive":1}),
                provider,
            ),
        ] {
            *entry.pointer_mut(path).unwrap() = value;
            assert_eq!(
                check_effect(component, &entry, &mut Spent::default()).is_ok(),
                valid,
                "{path}: {entry}"
            );
        }
    }
}

#[test]
fn nested_groups_check_depth_and_remaining_steps_before_expanding() {
    let file = File::resource("enchantment", "test:groups");
    let mut baker = Baker {
        file: &file,
        location_groups: &mut 0,
        spent: &mut Spent::default(),
        reader: &mut Reader::default(),
        out: &mut Writer::new(),
        values: &mut Writer::new(),
    };
    let mut action = json!({"type":"minecraft:add","value":1});
    for _ in 0..32 {
        action = json!({"type":"minecraft:all_of","effects":[action]});
    }
    let mut out = Vec::new();
    baker
        .flatten_effects(&mut out, "minecraft:damage", &action, 0)
        .unwrap();
    assert_eq!(out.len(), 1);
    let too_deep = json!({"type":"minecraft:all_of","effects":[action]});
    assert!(
        baker
            .flatten_effects(&mut out, "minecraft:damage", &too_deep, 0)
            .is_err()
    );
    baker.spent.steps = MAX_STEPS - 2;
    let too_wide = json!({"type":"minecraft:all_of","effects":[{},{}]});
    let error = baker
        .flatten_effects(&mut out, "minecraft:damage", &too_wide, 0)
        .unwrap_err();
    assert!(error.to_string().contains("too many nested effects"));
    assert_eq!(out.len(), 1);
}

#[test]
fn enchantments_share_step_action_and_blast_limits() {
    let mut spent = Spent {
        steps: 16_382,
        ..Default::default()
    };
    let change = json!({"effect":{"type":"minecraft:add","value":1}});
    check_effect("minecraft:damage", &change, &mut spent).unwrap();
    assert!(check_effect("minecraft:damage", &change, &mut spent).is_err());
    for (name, component, count) in [
        ("flame", "minecraft:projectile_spawned", 256),
        ("wind_burst", "minecraft:post_attack", 8),
    ] {
        let doc = File::resource("enchantment", name)
            .read(&crate::tests::files())
            .unwrap();
        let entry = &doc["effects"][component][0];
        let mut spent = Spent::default();
        for _ in 0..count {
            check_effect(component, entry, &mut spent).unwrap();
        }
        assert!(check_effect(component, entry, &mut spent).is_err());
    }
}
