//! A pattern item supplies a selection, usually just one pattern. Without
//! one the order of the no-item tag is the order of the client's buttons.

use glowberry_data::{TagKey, tags};
use glowberry_protocol::item::{
    Component, ComponentType, ComponentValue as Value, ItemStack, dye_id,
};

enum Patterns<'a> {
    Tag(TagKey),
    List(&'a [Value]),
}

impl Patterns<'_> {
    fn len(&self) -> usize {
        match self {
            Self::Tag(tag) => tag.ids().len(),
            Self::List(ids) => ids.len(),
        }
    }

    fn get(&self, row: usize) -> Option<i32> {
        match self {
            Self::Tag(tag) => Some(i32::from(*tag.ids().get(row)?)),
            Self::List(ids) => match ids.get(row)? {
                Value::VarInt(id) => Some(*id),
                _ => None,
            },
        }
    }
}

fn patterns(item: &ItemStack) -> Option<Patterns<'_>> {
    if item.is_empty() {
        return Some(Patterns::Tag(tags::banner_pattern::NO_ITEM_REQUIRED));
    }
    let ty = ComponentType::from_name("minecraft:provides_banner_patterns")?;
    let name = match item.patch().and_then(|p| p.get(ty)) {
        Some(Some(Component::Other(Value::RegistryList(ids)))) => return Some(Patterns::List(ids)),
        Some(Some(Component::Other(Value::RegistryTag(name)))) => name.as_ref(),
        Some(_) => return None,
        None => item.item().banner_patterns()?.strip_prefix('#')?,
    };
    TagKey::lookup("minecraft:banner_pattern", name).map(Patterns::Tag)
}

fn dye(stack: &ItemStack) -> Option<i32> {
    let ty = ComponentType::from_name("minecraft:dye")?;
    match stack.patch().and_then(|p| p.get(ty)) {
        Some(Some(Component::Other(Value::VarInt(id)))) if (0..16).contains(id) => Some(*id),
        Some(_) => None,
        None => dye_id(stack.item().dye()?),
    }
}

pub(super) fn accepts(slot: usize, item: &ItemStack) -> bool {
    match slot {
        0 => tags::item::BANNERS.contains(item.item().0),
        1 => dye(item).is_some(),
        2 => patterns(item).is_some(),
        _ => false,
    }
}

pub(super) fn weave(
    [banner, colour, pattern]: &[ItemStack; 3],
    selection: &mut i16,
) -> Option<ItemStack> {
    let ty = ComponentType::from_name("minecraft:banner_patterns")?;
    let layers: &[Value] = match banner.patch().and_then(|p| p.get(ty)) {
        Some(Some(Component::Other(Value::List(layers)))) => layers,
        _ => &[],
    };
    if !accepts(0, banner) || layers.len() >= 6 {
        return None;
    }
    let colour = dye(colour)?;
    let patterns = patterns(pattern)?;
    if patterns.len() == 1 && *selection < 0 {
        *selection = 0;
    }
    let pattern = patterns.get(usize::try_from(*selection).ok()?)?;
    let mut result = Vec::with_capacity(layers.len() + 1);
    result.extend_from_slice(layers);
    result.push(Value::Record(
        [Value::VarInt(pattern + 1), Value::VarInt(colour)].into(),
    ));
    Some(
        banner
            .with_count(1)
            .with_component(ty, Some(Component::Other(Value::List(result.into())))),
    )
}
