//! What a sulphur cube becomes with a block inside it. Each archetype names
//! the blocks it covers by item tag and brings attribute modifiers, sounds
//! and whatever else the cube then does.
use std::sync::OnceLock;

use glowberry_bake::{Error, Pod, Section, Source, Span, Str, View, Writer, Zeroable};
use serde_json::{Value, json};

use crate::{DamageKind, ItemId, SoundEventId, TagKey};

pub(super) type Root = Section<Span<Record>>;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct Record {
    modifiers: Span<Modifier>,
    contact_kind: u32,
    contact: f32,
    /// Sideways and upwards shares of a blow.
    power: [f32; 2],
    push_cooldown: f32,
    push_threshold: f32,
    blast: f32,
    frost: f32,
    /// Negative without an explosion.
    fuse: i32,
    items: u16,
    hit: SoundEventId,
    push: SoundEventId,
    buoyant: u8,
    blast_fires: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Modifier {
    attribute: Str,
    id: Str,
    amount: f64,
    operation: u32,
    padding: u32,
}

#[derive(Debug, PartialEq)]
pub struct AttributeModifier {
    pub attribute: &'static str,
    pub id: &'static str,
    pub amount: f64,
    pub operation: u8,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Blast {
    pub power: f32,
    pub fire: bool,
    pub fuse: i32,
}

#[derive(Debug, PartialEq)]
pub struct Archetype {
    items: TagKey,
    pub modifiers: Vec<AttributeModifier>,
    /// Sideways and upwards shares of a blow.
    pub power: [f64; 2],
    pub hit_sound: SoundEventId,
    pub push_sound: SoundEventId,
    pub push_sound_ticks: u8,
    /// The weakest shove that makes a sound.
    pub push_sound_threshold: f64,
    pub buoyant: bool,
    /// Damage type and amount for whatever living thing touches it.
    pub contact: Option<(DamageKind, f32)>,
    pub blast: Option<Blast>,
    /// How far around it water freezes while it rests on the ground.
    pub frost: f32,
}

/// In the order of their ids.
fn archetypes() -> &'static [Archetype] {
    static ARCHETYPES: OnceLock<Vec<Archetype>> = OnceLock::new();
    ARCHETYPES.get_or_init(|| {
        let view: View<Span<Record>> = super::section(|root| root.archetypes);
        view.slice(*view).iter().map(|r| r.read(view)).collect()
    })
}

/// The archetype whose tag has this item. If two had it the first would win,
/// but no two share an item in the stock data and packs can't change it.
pub fn archetype(item: ItemId) -> Option<&'static Archetype> {
    archetypes().iter().find(|a| a.items.contains(item.0))
}

impl Record {
    fn read(&self, view: View<Span<Record>>) -> Archetype {
        Archetype {
            items: TagKey {
                index: self.items,
                ..crate::tags::item::SULFUR_CUBE_SWALLOWABLE
            },
            modifiers: view
                .slice(self.modifiers)
                .iter()
                .map(|modifier| AttributeModifier {
                    attribute: view.str(modifier.attribute),
                    id: view.str(modifier.id),
                    amount: modifier.amount,
                    operation: modifier.operation as u8,
                })
                .collect(),
            power: self.power.map(f64::from),
            hit_sound: self.hit,
            push_sound: self.push,
            push_sound_ticks: (self.push_cooldown * 20.0) as u8,
            push_sound_threshold: f64::from(self.push_threshold),
            buoyant: self.buoyant != 0,
            contact: (self.contact > 0.0).then(|| {
                let kind = DamageKind::from_index(self.contact_kind as u16);
                (kind, self.contact)
            }),
            blast: (self.fuse >= 0).then_some(Blast {
                power: self.blast,
                fire: self.blast_fires != 0,
                fuse: self.fuse,
            }),
            frost: self.frost,
        }
    }
}

pub(super) fn bake(source: &dyn Source, out: &mut Writer) -> Result<Span<Record>, Error> {
    let mut files = source.resources("sulfur_cube_archetype")?;
    files.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    let records = files
        .into_iter()
        .map(|file| {
            record(&source.json(&file.path)?, out)
                .map_err(|field| Error::new(format!("{}: unsupported {field}", file.id)))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(out.slice(&records))
}

fn number(value: &Value) -> Option<f32> {
    value.as_f64().map(|v| v as f32).filter(|v| v.is_finite())
}

fn record(value: &Value, out: &mut Writer) -> Result<Record, &'static str> {
    const FIELDS: [&str; 8] = [
        "attribute_modifiers",
        "buoyant",
        "contact_damage",
        "explosion",
        "items",
        "knockback_modifiers",
        "location_based_effects",
        "sound_settings",
    ];
    let known = |key: &String| FIELDS.contains(&key.as_str());
    if !value.as_object().is_some_and(|map| map.keys().all(known)) {
        return Err("field");
    }
    let tag = value["items"]
        .as_str()
        .and_then(|tag| tag.strip_prefix('#'));
    let items = tag
        .and_then(|name| TagKey::lookup("minecraft:item", name))
        .ok_or("items")?;
    let mut modifiers = Vec::new();
    for entry in value["attribute_modifiers"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let text = |key: &str| entry[key].as_str().ok_or("attribute_modifiers");
        modifiers.push(Modifier {
            attribute: out.str_shared(text("attribute")?),
            id: out.str(text("id")?),
            amount: entry["amount"].as_f64().ok_or("attribute_modifiers")?,
            operation: match text("operation")? {
                "add_value" => 0,
                "add_multiplied_base" => 1,
                "add_multiplied_total" => 2,
                _ => return Err("attribute_modifiers"),
            },
            padding: 0,
        });
    }
    let knock = &value["knockback_modifiers"];
    let sounds = &value["sound_settings"];
    let sound = |key: &str| {
        let name = sounds[key].as_str()?;
        SoundEventId::from_name(name)
    };
    let mut record = Record {
        modifiers: out.slice(&modifiers),
        contact_kind: 0,
        contact: 0.0,
        power: [
            number(&knock["horizontal_power"]).ok_or("knockback_modifiers")?,
            number(&knock["vertical_power"]).ok_or("knockback_modifiers")?,
        ],
        push_cooldown: number(&sounds["push_sound_cooldown"]).ok_or("sound_settings")?,
        push_threshold: number(&sounds["push_sound_impulse_threshold"]).ok_or("sound_settings")?,
        blast: 0.0,
        frost: 0.0,
        fuse: -1,
        items: items.index,
        hit: sound("hit_sound").ok_or("sound_settings")?,
        push: sound("push_sound").ok_or("sound_settings")?,
        buoyant: (value["buoyant"] == true).into(),
        blast_fires: 0,
    };
    if let Some(contact) = value.get("contact_damage") {
        if contact["attribute_to_source"] == true {
            return Err("contact_damage");
        }
        record.contact = number(&contact["amount"]).ok_or("contact_damage")?;
        let kind = contact["damage_type"].as_str().and_then(DamageKind::named);
        record.contact_kind = kind.ok_or("contact_damage.damage_type")?.index().into();
    }
    if let Some(blast) = value.get("explosion") {
        record.blast = number(&blast["power"]).ok_or("explosion")?;
        record.blast_fires = (blast["causes_fire"] == true).into();
        record.fuse = blast["fuse"]
            .as_i64()
            .and_then(|fuse| fuse.try_into().ok())
            .filter(|&fuse: &i32| fuse >= 0)
            .ok_or("explosion")?;
    }
    for effect in value["location_based_effects"]
        .as_array()
        .into_iter()
        .flatten()
    {
        record.frost = frost(effect).ok_or("location_based_effects")?;
    }
    Ok(record)
}

/// The one effect the game has for these is Frost Walker's disc of ice.
fn frost(value: &Value) -> Option<f32> {
    let effect = &value["effect"];
    let grounded = json!({"type": "minecraft:all_of", "terms": [
        {"type": "minecraft:entity_properties", "entity": "this",
            "predicate": {"minecraft:flags": {"is_on_ground": true}}},
        {"type": "minecraft:inverted", "term":
            {"type": "minecraft:entity_properties", "entity": "this",
                "predicate": {"minecraft:vehicle": {}}}},
    ]});
    (effect["type"] == "minecraft:replace_disk"
        && effect["block_state"]["id"] == "minecraft:frosted_ice"
        && effect["offset"] == json!([0, -1, 0])
        && value["requirements"] == grounded)
        .then(|| number(&effect["radius"]))?
}

#[test]
fn archetypes_keep_what_the_jar_says() {
    let of = |name: &str| archetype(ItemId::from_name(name).unwrap()).unwrap();
    let ice = of("minecraft:blue_ice");
    assert_eq!((ice.frost, ice.buoyant, ice.blast), (3.0, false, None));
    assert_eq!(
        ice.push_sound.name(),
        "minecraft:entity.sulfur_cube.fast_sliding.push"
    );
    let magma = of("minecraft:magma_block");
    assert_eq!(magma.contact, Some((DamageKind::SulfurCubeHot, 1.0)));
    let tnt = of("minecraft:tnt").blast.unwrap();
    assert_eq!((tnt.power, tnt.fire, tnt.fuse), (3.0, false, 120));
    let wool = of("minecraft:white_wool");
    assert_eq!((wool.push_sound_ticks, wool.modifiers.len()), (14, 5));
    assert!(archetype(ItemId::from_name("minecraft:stick").unwrap()).is_none());
}

#[test]
fn every_block_a_cube_swallows_has_one_archetype() {
    let swallowable = crate::tags::item::SULFUR_CUBE_SWALLOWABLE;
    let mut claimed: Vec<_> = archetypes().iter().flat_map(|a| a.items.ids()).collect();
    claimed.sort_unstable();
    let mut wanted: Vec<_> = swallowable.ids().iter().collect();
    wanted.sort_unstable();
    assert_eq!(claimed, wanted);
}

#[test]
fn what_it_cannot_bake_names_its_field() {
    let read = |value| record(&value, &mut Writer::default()).err();
    let mut value = json!({
        "items": "#minecraft:sulfur_cube_archetype/cold",
        "knockback_modifiers": {"horizontal_power": 1.0, "vertical_power": 1.0},
        "sound_settings": {
            "hit_sound": "minecraft:entity.sulfur_cube.hot.hit",
            "push_sound": "minecraft:entity.sulfur_cube.hot.push",
            "push_sound_cooldown": 1.0, "push_sound_impulse_threshold": 1.0},
    });
    assert_eq!(read(value.clone()), None);
    let burn = |kind: &str| json!({"amount": 1.0, "damage_type": kind});
    value["contact_damage"] = burn("minecraft:sulfur_cube_hot");
    assert_eq!(read(value.clone()), None);
    value["contact_damage"] = burn("minecraft:sulfur_cube_hto");
    assert_eq!(read(value.clone()), Some("contact_damage.damage_type"));
    value["contact_damage"] = burn("minecraft:sulfur_cube_hot");
    value["location_based_effects"] = json!([{"effect": {"type": "minecraft:ignite"}}]);
    assert_eq!(read(value.clone()), Some("location_based_effects"));
    value["sparkles"] = json!(true);
    assert_eq!(read(value), Some("field"));
}
