//! The preview is the ordinary component list, newest stack first. Only
//! the highlighted index is local to the viewer's open menu.
use super::*;
use crate::enchantments::component;
use ComponentValue as Value;
use glowberry_data::tags;

const CONTENTS: &str = "minecraft:bundle_contents";

pub(crate) fn contents(stack: &ItemStack) -> Option<&[Value]> {
    stack.item().default_component(CONTENTS)?;
    match component(stack, CONTENTS) {
        Some(Some(Component::Other(Value::List(items)))) => Some(items),
        // Never cover an unreadable saved list with a new, empty one.
        None if stack
            .patch()
            .is_none_or(|p| p.kept().get(CONTENTS).is_none()) =>
        {
            Some(&[])
        }
        _ => None,
    }
}

fn weight(stack: &ItemStack) -> f64 {
    // A patched list contributes nested weight even on an ordinary item.
    if let Some(Some(Component::Other(Value::List(items)))) = component(stack, CONTENTS) {
        return 1. / 16. + used(items);
    }
    if contents(stack).is_some() {
        return 1. / 16.;
    }
    if matches!(component(stack, "minecraft:bees"), Some(Some(Component::Other(Value::List(bees)))) if !bees.is_empty())
    {
        return 1.;
    }
    1. / f64::from(stack.max_stack_size().max(1))
}

fn used(items: &[Value]) -> f64 {
    items
        .iter()
        .map(|v| match v {
            Value::Stack(s) => weight(s) * f64::from(s.count()),
            _ => 1.,
        })
        .sum()
}

fn replace(bundle: &mut ItemStack, items: Vec<Value>) -> bool {
    let value = (!items.is_empty()).then(|| Component::Other(Value::List(items.into())));
    let next = bundle.with_component(ComponentType::from_name(CONTENTS).unwrap(), value);
    // A deeply nested creative stack can exceed the protocol limits.
    if same_kind(&next, bundle) {
        return false;
    }
    *bundle = next;
    true
}

fn insert(bundle: &mut ItemStack, source: &mut ItemStack) -> bool {
    let items = contents(bundle).unwrap();
    if tags::item::SHULKER_BOXES.contains(source.item().0) {
        return false;
    }
    let room = ((1. - used(items)) / weight(source) + 1e-10).floor() as i32;
    let count = room.min(source.count());
    if count <= 0 {
        return false;
    }
    let mut items = items.to_vec();
    let mut moved = source.with_count(count);
    if source.max_stack_size() > 1
        && let Some(i) = items
            .iter()
            .position(|v| matches!(v, Value::Stack(s) if same_kind(s, source)))
        && let Value::Stack(old) = items.remove(i)
    {
        moved = moved.with_count(count + old.count());
    }
    items.insert(0, Value::Stack(moved));
    if !replace(bundle, items) {
        return false;
    }
    *source = source.with_count(source.count() - count);
    true
}

/// What a bundle would save after being handed these one by one.
pub(crate) fn packed(items: impl Iterator<Item = ItemStack>) -> Vec<glowberry_nbt::Tag> {
    let bundle = glowberry_data::ItemId::from_name("minecraft:bundle").expect("a vanilla item");
    let mut bundle = ItemStack::new(bundle, 1, None);
    for mut item in items {
        insert(&mut bundle, &mut item);
    }
    let held = contents(&bundle).unwrap_or_default().iter();
    held.filter_map(|value| match value {
        Value::Stack(stack) => stack.to_nbt(|_| {}).map(Into::into),
        _ => None,
    })
    .collect()
}

pub(crate) fn remove(
    bundle: &mut ItemStack,
    index: usize,
    limit: impl FnOnce(&ItemStack) -> i32,
) -> Option<ItemStack> {
    let mut items = contents(bundle)?.to_vec();
    let Value::Stack(stack) = items.get_mut(index)? else {
        return None;
    };
    let count = limit(stack).min(stack.count());
    if count <= 0 {
        return None;
    }
    let moved = take(stack, count);
    if stack.is_empty() {
        items.remove(index);
    }
    replace(bundle, items).then_some(moved)
}

pub(super) fn click(
    menu: &(impl MenuSlots + ?Sized),
    slot: usize,
    cursor: &mut ItemStack,
    target: &mut ItemStack,
    left: bool,
    selected: usize,
    result: &mut ClickResult,
) -> bool {
    let on_cursor = contents(cursor).is_some();
    let inserted = if on_cursor && left && !target.is_empty() {
        insert(cursor, target)
    } else if !on_cursor && contents(target).is_some() && left && !cursor.is_empty() {
        insert(target, cursor)
    } else {
        let removed = if on_cursor && !left && target.is_empty() {
            remove(cursor, 0, |stack| {
                if menu.accepts(slot, stack) {
                    menu.limit(slot, stack)
                } else {
                    0
                }
            })
        } else if !left && cursor.is_empty() && contents(target).is_some() {
            remove(target, selected, ItemStack::count)
        } else {
            return false;
        };
        if let Some(stack) = removed {
            if on_cursor {
                *target = stack;
            } else {
                *cursor = stack;
            }
            result.sound = Some("minecraft:item.bundle.remove_one");
        }
        return true;
    };
    result.sound = Some(if inserted {
        "minecraft:item.bundle.insert"
    } else {
        "minecraft:item.bundle.insert_fail"
    });
    true
}
