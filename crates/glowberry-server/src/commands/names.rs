//! Command feedback sends the component. Selectors compare its English text.

use std::borrow::Cow;

use glowberry_data::{StaticRegistry, name_translation};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{
    Text,
    item::{Component, ComponentType, ComponentValue as V, ItemStack},
};
use uuid::Uuid;

use crate::entity::{Entities, FALLING_BLOCKS, ITEMS, Slot};

const FALLING: &str = "entity.minecraft.falling_block_type";

enum Name<'a> {
    Empty,
    Custom(&'a Tag),
    Translated(Cow<'static, str>),
    Head(String),
    Falling(String),
}

fn name(entities: &Entities, slot: Slot) -> (&'static str, Name<'_>) {
    let (kind, custom) = entities.description(slot);
    let name = match custom {
        Some(tag) => Name::Custom(tag),
        None if slot.is_mob() => {
            let mob = entities.mob(slot);
            let key = mob.ty.translation;
            Name::Translated(match mob.villager() {
                // Villagers go by their trade.
                Some(villager) => {
                    let trade = villager.profession_name().trim_start_matches("minecraft:");
                    format!("{key}.{trade}").into()
                }
                None => key.into(),
            })
        }
        None if slot.pool() == ITEMS => item_name(&entities.item(slot).stack),
        None if slot.pool() == FALLING_BLOCKS => {
            let block = entities.falling_block(slot).state.block();
            Name::Falling(format!("block.{}", block.name().replace(':', ".")))
        }
        None => Name::Translated(format!("entity.{}", kind.replace(':', ".")).into()),
    };
    (kind, name)
}

/// Dropped items use this name directly, ignoring anvil renames and book titles.
fn item_name(stack: &ItemStack) -> Name<'_> {
    let component = |id| stack.patch()?.get(ComponentType::from_name(id)?);
    let key = stack.item().translation_key();
    match key {
        "block.minecraft.player_head" => {
            if let Some(ty) = ComponentType::from_name("minecraft:profile")
                && let Some(Some(profile)) = stack.patch().and_then(|patch| patch.get(ty))
                && let Some(tag) = ty.encode_nbt(profile)
                && let Some(owner) = tag.as_compound().and_then(|data| data.str("name"))
            {
                return Name::Head(owner.to_owned());
            }
        }
        "item.minecraft.shield" => {
            if let Some(Some(Component::Other(V::VarInt(id)))) = component("minecraft:base_color")
                && let Some(colour) = glowberry_protocol::item::dye_name(*id as u8)
            {
                return Name::Translated(format!("{key}.{colour}").into());
            }
        }
        "item.minecraft.compass"
            if matches!(component("minecraft:lodestone_tracker"), Some(Some(_))) =>
        {
            return Name::Translated("item.minecraft.lodestone_compass".into());
        }
        "item.minecraft.potion"
        | "item.minecraft.splash_potion"
        | "item.minecraft.lingering_potion"
        | "item.minecraft.tipped_arrow" => {
            let suffix = match component("minecraft:potion_contents") {
                Some(None) => None,
                Some(Some(Component::Other(V::Record(fields)))) => Some(potion_name(fields)),
                _ => Some("empty"),
            };
            if let Some(suffix) = suffix {
                return Name::Translated(format!("{key}.effect.{suffix}").into());
            }
        }
        _ => {}
    }
    match component("minecraft:item_name") {
        Some(Some(Component::Text(name))) => Name::Custom(name),
        Some(None) => Name::Empty,
        _ => Name::Translated(key.into()),
    }
}

// Vanilla counts the four ASCII separators as blank, but keeps NEXT LINE.
fn title_whitespace(c: char) -> bool {
    matches!(c, '\x1c'..='\x1f') || (c != '\u{85}' && c.is_whitespace())
}

/// Stack feedback prefers a rename, then a non-blank book title on any item.
fn stack_name(stack: &ItemStack) -> Text {
    // A lone string, even an empty one, stays a string inside the extra list.
    let literal = |tag: Tag| {
        Text::from_nbt(Tag::compound(
            Compound::new().with("text", "").with("extra", vec![tag]),
        ))
    };
    if let Some(Some(Component::Text(tag))) =
        crate::enchantments::component(stack, "minecraft:custom_name")
    {
        return literal(tag.clone()).italic();
    }
    if let Some(Some(Component::Other(V::Record(book)))) =
        crate::enchantments::component(stack, "minecraft:written_book_content")
        && let Some(V::Record(title)) = book.first()
        && let Some(V::String(raw)) = title.first()
        && !raw.chars().all(title_whitespace)
    {
        return literal(Tag::string(raw.as_ref()));
    }
    match item_name(stack) {
        Name::Custom(tag) => literal(tag.clone()),
        Name::Empty => literal(Tag::string("")),
        name => Text::default().append(shown(name)),
    }
}

/// Vanilla's `[Item Name]`, which shows the item when pointed at.
pub(crate) fn item_display_name(stack: &ItemStack) -> Text {
    let stack = stack.public();
    let saved = stack.to_nbt(|_| {});
    let name = stack_name(&stack);
    let text = Text::translate("chat.square_brackets", [name.into()]);
    match saved {
        Some(mut saved) => {
            trim_defaults(&stack, &mut saved);
            text.color(item_colour(&stack, &saved)).hover_item(saved)
        }
        None => text,
    }
}

// The hover event contains only changes from this item's default components.
fn trim_defaults(stack: &ItemStack, saved: &mut Compound) {
    let Some(patch) = saved.compound_mut("components") else {
        return;
    };
    for (key, value) in std::mem::take(patch) {
        let redundant = if let Some(id) = key.strip_prefix('!') {
            stack.item().default_component(id).is_none()
        } else {
            stack.item().default_component(&key).is_some_and(|default| {
                let tag = super::json_to_nbt(&default);
                tag == value
                    || ComponentType::from_name(&key)
                        .and_then(|ty| ty.canonical_nbt(&tag))
                        .as_ref()
                        == Some(&value)
            })
        };
        if !redundant {
            patch.insert(key, value);
        }
    }
    if patch.is_empty() {
        saved.remove("components");
    }
}

fn item_colour(stack: &ItemStack, saved: &Compound) -> &'static str {
    const RARITY: &str = "minecraft:rarity";
    let default = stack.item().default_component(RARITY);
    let base = default
        .as_ref()
        .and_then(|v| v.as_str())
        .unwrap_or("common");
    let rarity = match saved.compound("components") {
        Some(patch) if patch.get("!minecraft:rarity").is_some() => "common",
        Some(patch) => patch.str(RARITY).unwrap_or(base),
        None => base,
    };
    let enchanted = !crate::enchantments::list(stack, false).is_empty();
    match (rarity, enchanted) {
        ("epic", _) | ("rare", true) => "light_purple",
        ("rare", _) | (_, true) => "aqua",
        ("uncommon", _) => "yellow",
        _ => "white",
    }
}

/// An item's name in English, for the messages that send it as such.
pub(super) fn item_plain_name(stack: &ItemStack) -> Text {
    Text::plain(plain(&stack_name(stack)))
}

fn shown(name: Name<'_>) -> Text {
    let translated =
        |key: String| Text::from_nbt(Tag::compound(Compound::new().with("translate", key)));
    match name {
        Name::Empty => Text::default(),
        Name::Custom(tag) => Text::from_nbt(tag.clone()),
        Name::Translated(Cow::Borrowed(key)) => Text::translate(key, []),
        Name::Translated(Cow::Owned(key)) => translated(key),
        Name::Head(owner) => Text::translate("block.minecraft.player_head.named", [owner.into()]),
        Name::Falling(key) => Text::translate(FALLING, [translated(key).into()]),
    }
}

fn potion_name(fields: &[V]) -> &str {
    let [V::Optional(potion), _, _, V::Optional(custom)] = fields else {
        return "empty";
    };
    if let Some(V::String(name)) = custom.as_deref() {
        return name;
    }
    let Some(V::VarInt(id)) = potion.as_deref() else {
        return "empty";
    };
    let name = StaticRegistry::get("minecraft:potion")
        .and_then(|registry| registry.entries.get(*id as usize))
        .and_then(|id| id.strip_prefix("minecraft:"))
        .unwrap_or("empty");
    name.trim_start_matches("long_")
        .trim_start_matches("strong_")
}

pub(in crate::game) fn entity_display_name(
    board: &crate::world::scoreboard::Board,
    entities: &Entities,
    slot: Slot,
) -> Text {
    let (kind, text) = entity_name(entities, slot);
    let uuid = Uuid::from_u128(entities.identity(slot).1);
    let holder = uuid.to_string();
    super::team_name(board, &holder, text.clone())
        .hover_entity(kind, uuid, text)
        .insertion(holder)
}

pub(super) fn entity_name(entities: &Entities, slot: Slot) -> (&'static str, Text) {
    let (kind, name) = name(entities, slot);
    (kind, shown(name))
}

pub(super) fn entity_name_matches(entities: &Entities, slot: Slot, filter: &str) -> bool {
    match name(entities, slot).1 {
        Name::Empty => filter.is_empty(),
        Name::Custom(tag) => {
            let mut text = String::new();
            append_text(tag, &mut text);
            text == filter
        }
        Name::Translated(key) => name_translation(&key).unwrap_or(&key) == filter,
        head @ Name::Head(_) => plain(&shown(head)) == filter,
        Name::Falling(key) => {
            let block = name_translation(&key).unwrap_or(&key);
            name_translation(FALLING)
                .unwrap_or(FALLING)
                .replace("%s", block)
                == filter
        }
    }
}

pub(super) fn plain(message: &Text) -> String {
    let mut text = String::new();
    append_text(&message.to_nbt(), &mut text);
    text
}

fn append_text(tag: &Tag, text: &mut String) {
    match tag {
        Tag::Int(n) => text.push_str(&n.to_string()),
        Tag::Long(n) => text.push_str(&n.to_string()),
        Tag::Float(n) => text.push_str(&format!("{n:?}")),
        Tag::String(value) => text.push_str(value),
        Tag::List(parts) => {
            for part in parts {
                append_text(part, text);
            }
        }
        Tag::Compound(component) => {
            if let Some(value) = component.str("text") {
                text.push_str(value);
            } else if let Some(key) = component.str("translate") {
                let mut template = name_translation(key)
                    .or_else(|| component.str("fallback"))
                    .unwrap_or(key);
                let args = component.list("with").unwrap_or_default();
                let mut next = 0;
                while let Some((before, rest)) = template.split_once('%') {
                    text.push_str(before);
                    template = rest;
                    if let Some(tail) = rest.strip_prefix('%') {
                        text.push('%');
                        template = tail;
                        continue;
                    }
                    let (index, tail) = if let Some(tail) = rest.strip_prefix('s') {
                        next += 1;
                        (next - 1, tail)
                    } else if let Some((n, tail)) = rest.split_once("$s")
                        && let Some(index) = n.parse::<usize>().ok().and_then(|n| n.checked_sub(1))
                    {
                        (index, tail)
                    } else {
                        text.push('%');
                        continue;
                    };
                    if let Some(value) = args.get(index) {
                        append_text(value, text);
                    }
                    template = tail;
                }
                text.push_str(template);
            }
            if let Some(extra) = component.get("extra") {
                append_text(extra, text);
            }
        }
        _ => {}
    }
}

#[test]
fn enchanted_item_colour_does_not_rewrite_hover_rarity() {
    let components = Compound::new().with("minecraft:rarity", "rare").with(
        "minecraft:enchantments",
        Compound::new().with("minecraft:sharpness", 1),
    );
    let stack = ItemStack::from_nbt(
        &Compound::new()
            .with("id", "minecraft:diamond_sword")
            .with("components", components.clone()),
    )
    .unwrap();
    let label = item_display_name(&stack).to_nbt().into_compound().unwrap();
    assert_eq!(label.str("color"), Some("light_purple"));
    let hover = label.compound("hover_event").unwrap();
    assert_eq!(hover.compound("components"), Some(&components));
}

#[test]
fn hover_omits_unchanged_components_but_keeps_a_rename() {
    let components = Compound::new()
        .with("minecraft:max_stack_size", 64)
        .with("minecraft:enchantments", Compound::new())
        .with("!minecraft:profile", Compound::new())
        .with("minecraft:custom_name", "Rock");
    let stack = ItemStack::from_nbt(
        &Compound::new()
            .with("id", "minecraft:stone")
            .with("components", components),
    )
    .unwrap();
    assert_eq!(item_plain_name(&stack).to_nbt(), Tag::string("Rock"));
    let label = item_display_name(&stack).to_nbt().into_compound().unwrap();
    let hover = label.compound("hover_event").unwrap();
    assert_eq!(
        hover.compound("components"),
        Some(&Compound::new().with("minecraft:custom_name", "Rock"))
    );
}

#[test]
fn blank_book_titles_fall_back_without_trimming_other_titles() {
    for (title, expected) in [
        (" \t\n\x1c\u{a0}\u{2007}\u{202f}", "Stone"),
        ("\u{85}", "\u{85}"),
        (" Story ", " Story "),
    ] {
        let book = Compound::new()
            .with("title", Compound::new().with("raw", title))
            .with("author", "Alice");
        let stack = ItemStack::from_nbt(&Compound::new().with("id", "minecraft:stone").with(
            "components",
            Compound::new().with("minecraft:written_book_content", book),
        ))
        .unwrap();
        assert_eq!(item_plain_name(&stack).to_nbt(), Tag::string(expected));
    }
}
