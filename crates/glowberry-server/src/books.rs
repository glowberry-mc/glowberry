//! Book contents stay in the item's shared component patch. Only editing,
//! resolving a previously unopened book and crafting create new pages.

use glowberry_data::ItemId;
use glowberry_nbt::Tag;
use glowberry_protocol::item::{Component, ComponentType, ComponentValue as V, ItemStack};

const DRAFT: &str = "minecraft:writable_book_content";
const SIGNED: &str = "minecraft:written_book_content";

fn content<'a>(stack: &'a ItemStack, name: &str) -> Option<&'a V> {
    let Some(Component::Other(value)) = stack.patch()?.get(ComponentType::from_name(name)?)? else {
        return None;
    };
    Some(value)
}

pub fn pages(stack: &ItemStack) -> usize {
    if let Some(V::Record(fields)) = content(stack, SIGNED)
        && let V::List(pages) = &fields[3]
    {
        return pages.len();
    }
    match content(stack, DRAFT) {
        Some(V::List(pages)) => pages.len(),
        _ => 0,
    }
}

fn page(raw: String, filtered: Option<String>, only_filtered: bool, signed: bool) -> V {
    let value = |s: String| {
        if signed {
            V::Nbt(Tag::string(s))
        } else {
            V::String(s.into())
        }
    };
    let (raw, filtered) = if only_filtered {
        (filtered.unwrap_or(raw), None)
    } else {
        (raw, filtered)
    };
    V::Record([value(raw), V::Optional(filtered.map(value).map(Box::new))].into())
}

/// An edit always supplies plain strings, even when a page looks like SNBT.
pub fn edit(
    stack: &ItemStack,
    pages: Vec<String>,
    title: Option<String>,
    author: &str,
    mut filter: impl FnMut(&str) -> Option<String>,
    only_filtered: bool,
) -> ItemStack {
    let draft = ComponentType::from_name(DRAFT).unwrap();
    let pages = V::List(
        pages
            .into_iter()
            .map(|s| {
                let clean = filter(&s);
                page(s, clean, only_filtered, title.is_some())
            })
            .collect(),
    );
    let Some(title) = title else {
        return stack.with_component(draft, Some(Component::Other(pages)));
    };
    let clean = filter(&title);
    let signed = V::Record(
        [
            page(title, clean, only_filtered, false),
            V::String(author.into()),
            V::VarInt(0),
            pages,
            V::Bool(true),
        ]
        .into(),
    );
    let base = stack.with_component(draft, None);
    ItemStack::new(
        ItemId::from_name("written_book").unwrap(),
        1,
        base.patch().cloned(),
    )
    .with_component(
        ComponentType::from_name(SIGNED).unwrap(),
        Some(Component::Other(signed)),
    )
}

pub fn copy(stack: &ItemStack, count: i32) -> Option<ItemStack> {
    let V::Record(fields) = content(stack, SIGNED)? else {
        return None;
    };
    let V::VarInt(generation @ 0..=1) = fields[2] else {
        return None;
    };
    let mut fields = fields.clone();
    fields[2] = V::VarInt(generation + 1);
    Some(stack.with_count(count).with_component(
        ComponentType::from_name(SIGNED).unwrap(),
        Some(Component::Other(V::Record(fields))),
    ))
}

pub fn resolve(stack: &ItemStack, mut resolve_text: impl FnMut(&mut Tag)) -> Option<ItemStack> {
    let V::Record(fields) = content(stack, SIGNED)? else {
        return None;
    };
    if !matches!(fields[4], V::Bool(false)) {
        return None;
    }
    let mut fields = fields.clone();
    let V::List(pages) = &mut fields[3] else {
        return None;
    };
    for page in pages {
        let V::Record(values) = page else { return None };
        for value in values {
            let text = match value {
                V::Optional(Some(filtered)) => filtered.as_mut(),
                other => other,
            };
            if let V::Nbt(tag) = text {
                resolve_text(tag);
            }
        }
    }
    fields[4] = V::Bool(true);
    Some(stack.with_component(
        ComponentType::from_name(SIGNED).unwrap(),
        Some(Component::Other(V::Record(fields))),
    ))
}
