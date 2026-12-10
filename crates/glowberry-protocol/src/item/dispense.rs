//! Validation and canonical NBT for the dispenser behaviour component.

use std::borrow::Cow;

use glowberry_data::{StaticRegistry, SyncedRegistry};

use crate::{
    codec::valid_identifier,
    nbt::{Compound, Tag},
};

pub(super) fn canonical(tag: &Tag) -> Option<Tag> {
    if tag.as_str().is_some() {
        return Some(Tag::from(synced_id(tag, "minecraft:dispense_behavior")?));
    }
    Some(Tag::list(
        tag.as_list()?
            .iter()
            .map(behaviour)
            .collect::<Option<Box<[_]>>>()?,
    ))
}

fn identifier(tag: &Tag) -> Option<Cow<'_, str>> {
    let id = tag.as_str()?;
    if !valid_identifier(id) {
        return None;
    }
    Some(if let Some(path) = id.strip_prefix(':') {
        Cow::Owned(format!("minecraft:{path}"))
    } else if id.contains(':') {
        Cow::Borrowed(id)
    } else {
        Cow::Owned(format!("minecraft:{id}"))
    })
}

fn synced_id(tag: &Tag, registry: &str) -> Option<&'static str> {
    let registry = SyncedRegistry::get(registry)?;
    let id = registry.id_of(&identifier(tag)?)?;
    registry.entries.get(id as usize).copied()
}

fn behaviour(tag: &Tag) -> Option<Tag> {
    let data = tag.as_compound()?;
    let kind = identifier(data.get("type")?)?;
    let mut canonical = Compound::new().with("type", kind.as_ref());
    match kind.strip_prefix("minecraft:")? {
        "brush_armadillo"
        | "charge_respawn_anchor"
        | "convert_to_mud"
        | "drop_item"
        | "empty_bucket"
        | "equip"
        | "equip_chest"
        | "equip_sulfur_cube"
        | "fill_bottle"
        | "fill_bucket"
        | "grow_plant"
        | "ignite"
        | "insert_into_container"
        | "place_armor_stand"
        | "place_boat"
        | "place_minecart"
        | "place_block"
        | "shear"
        | "spawn_golem_from_carved_pumpkin"
        | "spawn_mob"
        | "spawn_tnt"
        | "spawn_wither_from_wither_skeleton_skull" => {}
        "transform_block" => {
            canonical.insert(
                "transformer",
                synced_id(data.get("transformer")?, "minecraft:block_transformer")?,
            );
        }
        "shoot_projectile" => {
            canonical.insert("offset", offset(data.get("offset")?)?);
            canonical.insert("scale", data.get("scale")?.as_double()?);
            for field in ["uncertainty", "power"] {
                let value = data.float(field)?;
                if value.is_sign_negative() || !(0.0..=128.0).contains(&value) {
                    return None;
                }
                canonical.insert(field, value);
            }
            if let Some(tag) = data.get("sound") {
                let data = tag.as_compound()?;
                canonical.insert(
                    "sound",
                    Compound::new()
                        .with("sound", sound(data.get("sound")?)?)
                        .with("volume", float_provider(data.get("volume")?)?)
                        .with("pitch", float_provider(data.get("pitch")?)?),
                );
            }
        }
        _ => return None,
    }
    Some(Tag::compound(canonical))
}

fn offset(tag: &Tag) -> Option<Tag> {
    let offset = match tag {
        Tag::List(values) => {
            let [x, y, z] = values.as_ref() else {
                return None;
            };
            [x.as_double()?, y.as_double()?, z.as_double()?]
        }
        Tag::ByteArray(values) => <[i8; 3]>::try_from(values.as_ref()).ok()?.map(f64::from),
        Tag::IntArray(values) => <[i32; 3]>::try_from(values.as_ref()).ok()?.map(f64::from),
        Tag::LongArray(values) => <[i64; 3]>::try_from(values.as_ref())
            .ok()?
            .map(|v| v as f64),
        _ => return None,
    };
    Some(Tag::list(offset.map(Tag::Double)))
}

fn sound(tag: &Tag) -> Option<Tag> {
    if tag.as_str().is_some() {
        let id = identifier(tag)?;
        let registry = StaticRegistry::get("minecraft:sound_event")?;
        registry.id_of(&id)?;
        return Some(Tag::from(id.into_owned()));
    }
    let data = tag.as_compound()?;
    let mut sound = Compound::new().with("sound_id", identifier(data.get("sound_id")?)?.as_ref());
    if let Some(range) = data.float("range") {
        sound.insert("range", range);
    }
    Some(Tag::compound(sound))
}

fn float_provider(tag: &Tag) -> Option<Tag> {
    if let Some(value) = tag.as_float() {
        return Some(Tag::Float(value));
    }
    let data = tag.as_compound()?;
    let kind = identifier(data.get("type")?)?;
    let fields: &[_] = match kind.as_ref() {
        "minecraft:constant" => return Some(Tag::Float(data.float("value")?)),
        "minecraft:uniform" => {
            if data.float("max_exclusive")? <= data.float("min_inclusive")? {
                return None;
            }
            &["min_inclusive", "max_exclusive"]
        }
        "minecraft:clamped_normal" => {
            if data.float("max")? < data.float("min")? {
                return None;
            }
            &["mean", "deviation", "min", "max"]
        }
        "minecraft:trapezoid" => {
            let span = data.float("max")? - data.float("min")?;
            if span < 0.0 || data.float("plateau")? > span {
                return None;
            }
            &["min", "max", "plateau"]
        }
        _ => return None,
    };
    let mut provider = Compound::new().with("type", kind.as_ref());
    for &field in fields {
        provider.insert(field, data.float(field)?);
    }
    Some(Tag::compound(provider))
}
