//! What people see of an item that someone else holds or that is on show.
//!
//! An item copied from a command block carries its command, and vanilla
//! sends that to everyone who can see the item. Here only whoever has the
//! item, or the container it is in, open in front of them gets it.

use std::{borrow::Cow, sync::Arc};

use super::{Component, ComponentPatch, ComponentValue, CompoundData, EntityData, ItemStack};
use crate::nbt::{Compound, Tag};

/// What command blocks and command minecarts save that others may not read.
const PRIVATE: [&str; 2] = ["Command", "LastOutput"];

impl ItemStack {
    /// The stack as others see it, without the commands in it or in the
    /// items it holds. A stack that has none is borrowed.
    pub fn public(&self) -> Cow<'_, Self> {
        public_stack(self).map_or(Cow::Borrowed(self), Cow::Owned)
    }
}

/// Block entity data that shows items, as others see it.
pub fn public_data(data: Compound) -> Tag {
    let mut data = Tag::compound(data);
    hide(&mut data);
    data
}

// Each of these returns nothing when there is nothing to hide.

fn public_stack(stack: &ItemStack) -> Option<ItemStack> {
    let patch = stack.patch.as_deref()?;
    let added = replace(&patch.added, |(kind, value)| {
        Some((*kind, public_component(value)?))
    });
    // Saved data with no protocol value never reaches a client in an item,
    // so nobody else gets it here either.
    if added.is_none() && patch.kept.is_empty() {
        return None;
    }
    Some(ItemStack {
        patch: Some(Arc::new(ComponentPatch {
            added: added.unwrap_or_else(|| patch.added.clone()),
            removed: patch.removed.clone(),
            kept: Compound::new(),
            block_predicates: None,
        })),
        ..*stack
    })
}

fn public_component(component: &Component) -> Option<Component> {
    Some(match component {
        Component::Text(text) => Component::Text(public_tag(text)?),
        Component::Lore(lines) => Component::Lore(replace(lines, public_tag)?),
        Component::CustomData(data) => Component::CustomData(CompoundData(public_tag(&data.0)?)),
        Component::EntityData(entity) => Component::EntityData(EntityData {
            kind: entity.kind,
            data: CompoundData(public_tag(&entity.data.0)?),
        }),
        Component::Container(slots) => Component::Container(replace(slots, |slot| {
            public_stack(slot.as_ref()?).map(Some)
        })?),
        Component::Other(value) => Component::Other(public_value(value)?),
        _ => return None,
    })
}

fn public_value(value: &ComponentValue) -> Option<ComponentValue> {
    use ComponentValue::*;
    Some(match value {
        Nbt(tag) => Nbt(public_tag(tag)?),
        Optional(value) => Optional(Some(public_value(value.as_deref()?)?.into())),
        List(values) => List(replace(values, public_value)?),
        Record(values) => Record(replace(values, public_value)?),
        Stack(stack) => Stack(public_stack(stack)?),
        Component(component) => Component(public_component(component)?.into()),
        _ => return None,
    })
}

fn public_tag(tag: &Tag) -> Option<Tag> {
    tells(tag).then(|| {
        let mut tag = tag.clone();
        hide(&mut tag);
        tag
    })
}

/// The values with those that `change` has something for replaced.
fn replace<T: Clone>(values: &[T], change: impl Fn(&T) -> Option<T>) -> Option<Box<[T]>> {
    let (first, value) = values
        .iter()
        .enumerate()
        .find_map(|(index, value)| Some((index, change(value)?)))?;
    let mut values: Box<[T]> = values.into();
    values[first] = value;
    for value in &mut values[first + 1..] {
        if let Some(new) = change(value) {
            *value = new;
        }
    }
    Some(values)
}

fn command_click(tag: &Tag) -> bool {
    tag.as_compound().and_then(|c| c.str("action")) == Some("run_command")
}

fn tells(tag: &Tag) -> bool {
    match tag {
        Tag::Compound(data) => data.iter().any(|(key, value)| {
            PRIVATE.contains(&key) || (key == "click_event" && command_click(value)) || tells(value)
        }),
        Tag::List(values) => values.iter().any(tells),
        _ => false,
    }
}

fn hide(tag: &mut Tag) {
    match tag {
        Tag::Compound(data) => {
            if data.get("click_event").is_some_and(command_click) {
                data.remove("click_event");
            }
            for key in PRIVATE {
                data.remove(key);
            }
            data.iter_mut().for_each(|(_, value)| hide(value));
        }
        Tag::List(values) => values.iter_mut().for_each(hide),
        _ => {}
    }
}
