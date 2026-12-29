//! Stream shapes for components without dedicated game types. A shape only
//! describes the wire fields. Persistent codecs can have a different layout.

use super::{
    ComponentType, ComponentValue as Value, DecodeError, ItemStack, Limits, ReadContext, Reader,
    check_registry_id, read_compound, read_elements, read_integer, read_len, read_list, read_nbt,
    read_registry_id, read_text, registry_entries,
};

#[derive(Clone, Copy)]
pub(super) enum Shape {
    Unit,
    Bool,
    VarInt,
    Range(i32, i32),
    Int,
    Long,
    Float,
    FloatRange(f32, f32),
    Double,
    String(usize),
    Identifier,
    Uuid,
    Nbt,
    Compound,
    Text,
    TrustedText,
    Optional(&'static Self),
    Either(&'static Self, &'static Self),
    List(&'static Self, usize),
    Record(&'static [Self]),
    Registry(&'static str),
    RegistryOrInline(&'static str, &'static Self),
    RegistrySelection(&'static str),
    Stack,
    EffectDetails,
    ConsumeEffect,
    AttributeDisplay,
    ExactComponent,
}

use Shape::*;

macro_rules! record {
    ($($shape:expr),* $(,)?) => { Record(&[$($shape),*]) };
}

macro_rules! optional {
    ($shape:expr) => {
        Optional(&$shape)
    };
}

macro_rules! list {
    ($shape:expr) => {
        List(&$shape, usize::MAX)
    };
    ($shape:expr, $max:expr) => {
        List(&$shape, $max)
    };
}

const STR: Shape = String(32_767);
const BLOCKS: Shape = RegistrySelection("minecraft:block");
const DAMAGE_TYPES: Shape = RegistrySelection("minecraft:damage_type");
const ENTITY_TYPES: Shape = RegistrySelection("minecraft:entity_type");
const MOB_EFFECT: Shape = Registry("minecraft:mob_effect");
const MOB_EFFECT_INSTANCE: Shape = record!(MOB_EFFECT, EffectDetails);
const SOUND: Shape = RegistryOrInline(
    "minecraft:sound_event",
    &record!(Identifier, optional!(Float)),
);
const TRIM_MATERIAL: Shape =
    RegistryOrInline("minecraft:trim_material", &record!(Identifier, Text));
const TRIM_PATTERN: Shape =
    RegistryOrInline("minecraft:trim_pattern", &record!(Identifier, Text, Bool));
const FIREWORK_EXPLOSION: Shape = record!(VarInt, list!(Int), list!(Int), Bool, Bool);
const POSITIVE_FLOAT: Shape = FloatRange(f32::from_bits(1), f32::MAX);
const KINETIC_CONDITION: Shape = record!(Range(0, i32::MAX), Float, Float);
const FILTERABLE_TEXT: Shape = record!(Text, optional!(Text));
const FILTERABLE_TITLE: Shape = record!(String(32), optional!(String(32)));
const WRITABLE_PAGE: Shape = record!(String(1024), optional!(String(1024)));
const FOUR_LINES: Shape = record!(Text, Text, Text, Text);
const SIGN_TEXT: Shape = record!(FOUR_LINES, optional!(FOUR_LINES), VarInt, Bool);
const PROFILE_PROPERTIES: Shape = list!(record!(String(64), STR, optional!(String(1024))), 16);
const FULL_PROFILE: Shape = record!(Uuid, String(16), PROFILE_PROPERTIES);
const PARTIAL_PROFILE: Shape = record!(optional!(String(16)), optional!(Uuid), PROFILE_PROPERTIES);
const RESOLVABLE_INT: Shape = Either(&Int, &Identifier);
const RESOLVABLE_FLOAT: Shape = Either(&Float, &Identifier);
const STATE_PROPERTY: Shape = record!(STR, Either(&STR, &record!(optional!(STR), optional!(STR))));
const PARTIAL_PREDICATE: Shape = Either(
    &record!(Registry("minecraft:data_component_predicate_type"), Nbt),
    &record!(Registry("minecraft:data_component_type"), Nbt),
);
const BLOCK_PREDICATE: Shape = record!(
    optional!(BLOCKS),
    optional!(list!(STATE_PROPERTY)),
    optional!(Compound),
    list!(ExactComponent),
    list!(PARTIAL_PREDICATE, 64),
);

pub(super) fn component_shape(name: &str) -> Result<Shape, DecodeError> {
    let shape = match name {
        "unbreakable" | "creative_slot_lock" | "glider" | "waxed" => Unit,
        "intangible_projectile"
        | "map_decorations"
        | "debug_stick_state"
        | "recipes"
        | "lock"
        | "container_loot" => Nbt,
        "enchantment_glint_override" => Bool,
        "use_effects" => record!(Bool, Bool, Float),
        "minimum_attack_charge" => FloatRange(0., 1.),
        "potion_duration_scale" => Float,
        "item_model" | "tooltip_style" | "note_block_sound" => Identifier,
        "damage_type" => Registry("minecraft:damage_type"),
        "rarity"
        | "additional_trade_cost"
        | "dye"
        | "map_id"
        | "map_post_processing"
        | "base_color"
        | "wolf/collar"
        | "fox/variant"
        | "salmon/size"
        | "parrot/variant"
        | "tropical_fish/pattern"
        | "tropical_fish/base_color"
        | "tropical_fish/pattern_color"
        | "mooshroom/variant"
        | "rabbit/variant"
        | "horse/variant"
        | "llama/variant"
        | "axolotl/variant"
        | "cat/collar"
        | "sheep/color"
        | "shulker/color"
        | "cushion/color" => VarInt,
        "can_place_on" | "can_break" => list!(BLOCK_PREDICATE),
        "attribute_modifiers" => list!(record!(
            Registry("minecraft:attribute"),
            Identifier,
            Double,
            VarInt,
            VarInt,
            AttributeDisplay,
        )),
        "custom_model_data" => record!(list!(Float), list!(Bool), list!(STR), list!(Int)),
        "tooltip_display" => record!(Bool, Bool, list!(Registry("minecraft:data_component_type"))),
        "food" => record!(Range(0, i32::MAX), Float, Bool),
        "consumable" => record!(Float, VarInt, optional!(SOUND), Bool, list!(ConsumeEffect)),
        "use_remainder" | "sulfur_cube_content" => Stack,
        "use_cooldown" => record!(Float, optional!(Identifier)),
        "damage_resistant" => DAMAGE_TYPES,
        "tool" => record!(
            list!(record!(BLOCKS, optional!(POSITIVE_FLOAT), optional!(Bool))),
            Float,
            VarInt,
            Bool,
        ),
        "weapon" => record!(VarInt, Float),
        "attack_range" => record!(
            FloatRange(0., 64.),
            FloatRange(0., 64.),
            FloatRange(0., 64.),
            FloatRange(0., 64.),
            FloatRange(0., 1.),
            FloatRange(0., 2.),
        ),
        "enchantable" => Range(1, i32::MAX),
        "equippable" => record!(
            VarInt,
            optional!(SOUND),
            optional!(Identifier),
            optional!(Identifier),
            optional!(ENTITY_TYPES),
            Bool,
            Bool,
            Bool,
            Bool,
            Bool,
            optional!(SOUND),
        ),
        "repairable" => RegistrySelection("minecraft:item"),
        "death_protection" => list!(ConsumeEffect),
        "blocks_attacks" => record!(
            Float,
            Float,
            list!(record!(Float, optional!(DAMAGE_TYPES), Float, Float)),
            record!(Float, Float, Float),
            optional!(DAMAGE_TYPES),
            optional!(SOUND),
            optional!(SOUND),
        ),
        "piercing_weapon" => record!(Bool, Bool, optional!(SOUND), optional!(SOUND)),
        "kinetic_weapon" => record!(
            Range(0, i32::MAX),
            Range(0, i32::MAX),
            optional!(KINETIC_CONDITION),
            optional!(KINETIC_CONDITION),
            optional!(KINETIC_CONDITION),
            Float,
            FloatRange(f32::MIN, f32::MAX),
            optional!(SOUND),
            optional!(SOUND),
        ),
        "attack_animation" | "interact_animation" => record!(VarInt, VarInt),
        "block_transformer" => Registry("minecraft:block_transformer"),
        "villager_food" => Range(0, i32::MAX),
        "dyed_color" => Int,
        "charged_projectiles" => list!(Stack, 1024),
        "bundle_contents" => list!(Stack),
        "potion_contents" => record!(
            optional!(Registry("minecraft:potion")),
            optional!(Int),
            list!(MOB_EFFECT_INSTANCE),
            optional!(STR),
        ),
        "suspicious_stew_effects" => list!(record!(MOB_EFFECT, VarInt)),
        "writable_book_content" => list!(WRITABLE_PAGE, 100),
        "written_book_content" => record!(
            FILTERABLE_TITLE,
            STR,
            Range(0, 3),
            list!(FILTERABLE_TEXT),
            Bool,
        ),
        "trim" => record!(TRIM_MATERIAL, TRIM_PATTERN),
        "instrument" => RegistryOrInline(
            "minecraft:instrument",
            &record!(SOUND, Float, Float, VarInt, Text),
        ),
        "provides_trim_material" => TRIM_MATERIAL,
        "ominous_bottle_amplifier" => Range(0, 4),
        "jukebox_playable" => RegistryOrInline(
            "minecraft:jukebox_song",
            &record!(SOUND, Text, Float, VarInt),
        ),
        "provides_banner_patterns" => RegistrySelection("minecraft:banner_pattern"),
        "lodestone_tracker" => record!(optional!(record!(Identifier, Long)), Bool),
        "firework_explosion" => FIREWORK_EXPLOSION,
        "fireworks" => record!(VarInt, list!(FIREWORK_EXPLOSION, 256)),
        "profile" => record!(
            Either(&FULL_PROFILE, &PARTIAL_PROFILE),
            optional!(Identifier),
            optional!(Identifier),
            optional!(Identifier),
            optional!(Bool),
        ),
        "banner_patterns" => list!(record!(
            RegistryOrInline("minecraft:banner_pattern", &record!(Identifier, STR)),
            VarInt,
        )),
        "pot_decorations" => record!(
            optional!(Stack),
            optional!(Stack),
            optional!(Stack),
            optional!(Stack)
        ),
        "bees" => list!(record!(
            Registry("minecraft:entity_type"),
            Compound,
            VarInt,
            VarInt
        )),
        "break_sound" => SOUND,
        "compostable" => RESOLVABLE_INT,
        "cooking_fuel" | "brewing_fuel" => record!(RESOLVABLE_INT, RESOLVABLE_FLOAT),
        "mob_visibility" => record!(ENTITY_TYPES, FloatRange(0., 10.)),
        "villager/variant" => Registry("minecraft:villager_type"),
        "wolf/variant" => Registry("minecraft:wolf_variant"),
        "wolf/sound_variant" => Registry("minecraft:wolf_sound_variant"),
        "pig/variant" => Registry("minecraft:pig_variant"),
        "pig/sound_variant" => Registry("minecraft:pig_sound_variant"),
        "cow/variant" => Registry("minecraft:cow_variant"),
        "cow/sound_variant" => Registry("minecraft:cow_sound_variant"),
        "chicken/variant" => Registry("minecraft:chicken_variant"),
        "chicken/sound_variant" => Registry("minecraft:chicken_sound_variant"),
        "zombie_nautilus/variant" => Registry("minecraft:zombie_nautilus_variant"),
        "frog/variant" => Registry("minecraft:frog_variant"),
        "painting/variant" => RegistryOrInline(
            "minecraft:painting_variant",
            &record!(
                VarInt,
                VarInt,
                Identifier,
                optional!(TrustedText),
                optional!(TrustedText),
            ),
        ),
        "cat/variant" => Registry("minecraft:cat_variant"),
        "cat/sound_variant" => Registry("minecraft:cat_sound_variant"),
        "provides_pottery_pattern" => Registry("minecraft:decorated_pot_pattern"),
        "sign_text_front" | "sign_text_back" => SIGN_TEXT,
        _ => return Err(DecodeError::Invalid("unknown item component schema")),
    };
    Ok(shape)
}

impl Shape {
    pub(super) fn read(
        self,
        r: &mut Reader<'_>,
        context: &mut ReadContext,
        depth: usize,
    ) -> Result<Value, DecodeError> {
        context.read_value(depth)?;
        let mut read = |shape: Shape, r: &mut Reader<'_>| shape.read(r, context, depth + 1);
        Ok(match self {
            Unit => Value::Unit,
            Bool => Value::Bool(r.bool()?),
            VarInt => Value::VarInt(r.varint()?),
            Range(min, max) => Value::VarInt(read_integer(r, context, min, max)?),
            Int => Value::Int(i32::from_be_bytes(r.array()?)),
            Long => Value::Long(r.i64()?),
            Float => Value::Float(r.f32()?.to_bits()),
            FloatRange(min, max) => {
                let value = r.f32()?;
                if !(min..=max).contains(&value) {
                    return Err(DecodeError::Invalid("component float outside range"));
                }
                Value::Float(value.to_bits())
            }
            Double => Value::Double(r.f64()?.to_bits()),
            String(max) => Value::String(r.string(max)?.into()),
            Identifier => Value::String(r.identifier()?.into()),
            Uuid => Value::Uuid(r.uuid()?),
            Nbt => Value::Nbt(read_nbt(r, context, Limits::network())?),
            Compound => Value::Nbt(read_compound(r, context)?.0),
            Text | TrustedText => Value::Nbt(read_text(r, context, matches!(self, TrustedText))?),
            Optional(shape) => Value::Optional(if r.bool()? {
                Some(Box::new(read(*shape, r)?))
            } else {
                None
            }),
            Either(left, right) => {
                let is_left = r.bool()?;
                Value::Record(Box::new([
                    Value::Bool(is_left),
                    read(*(if is_left { left } else { right }), r)?,
                ]))
            }
            List(shape, max) => Value::List(read_list(r, max, |r| read(*shape, r))?),
            Record(fields) => Value::Record(
                fields
                    .iter()
                    .map(|&shape| read(shape, r))
                    .collect::<Result<_, _>>()?,
            ),
            Registry(name) => Value::VarInt(read_registry_id(r, name)?),
            RegistryOrInline(name, direct) => {
                let id = r.varint()?;
                if id == 0 {
                    Value::Record(Box::new([Value::VarInt(0), read(*direct, r)?]))
                } else {
                    check_registry_id(id.wrapping_sub(1), name)?;
                    Value::VarInt(id)
                }
            }
            RegistrySelection(name) => {
                let count = read_len(r, r.remaining().saturating_add(1))?;
                if count == 0 {
                    let id = r.identifier()?;
                    Value::RegistryTag(if id.contains(':') && !id.starts_with(':') {
                        id.into()
                    } else {
                        format!("minecraft:{}", id.trim_start_matches(':')).into()
                    })
                } else {
                    Value::RegistryList(read_elements(r, count - 1, |r| read(Registry(name), r))?)
                }
            }
            Stack => Value::Stack(ItemStack::read_template(r, context, depth + 1)?),
            EffectDetails => read(
                record!(VarInt, VarInt, Bool, Bool, Bool, optional!(EffectDetails)),
                r,
            )?,
            ConsumeEffect => {
                let registry = "minecraft:consume_effect_type";
                let id = read_registry_id(r, registry)?;
                let shape = match registry_entries(registry).unwrap()[id as usize] {
                    "minecraft:apply_effects" => record!(list!(MOB_EFFECT_INSTANCE), Float),
                    "minecraft:remove_effects" => RegistrySelection("minecraft:mob_effect"),
                    "minecraft:clear_all_effects" => Unit,
                    "minecraft:teleport_randomly" => record!(Float, Bool),
                    "minecraft:play_sound" => SOUND,
                    _ => return Err(DecodeError::Invalid("unknown consume effect schema")),
                };
                Value::Record(Box::new([Value::VarInt(id), read(shape, r)?]))
            }
            AttributeDisplay => {
                let display = r.varint()?;
                match display {
                    0 | 1 => Value::VarInt(display),
                    2 => Value::Record(Box::new([Value::VarInt(display), read(Text, r)?])),
                    _ => return Err(DecodeError::Invalid("unknown attribute modifier display")),
                }
            }
            ExactComponent => {
                let ty = ComponentType::read(r)?;
                Value::Record(Box::new([
                    Value::VarInt(i32::from(ty.0)),
                    Value::Component(Box::new(ty.read_value(r, context, depth + 1)?)),
                ]))
            }
        })
    }
}
