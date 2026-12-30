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

/// Dropped items ignore anvil renames. Potion contents, when present on
/// bottles or tipped arrows, supply a more specific translation.
fn item_name(stack: &ItemStack) -> Name<'_> {
    let component = |id| stack.patch()?.get(ComponentType::from_name(id)?);
    let key = stack.item().translation_key();
    if matches!(
        key,
        "item.minecraft.potion"
            | "item.minecraft.splash_potion"
            | "item.minecraft.lingering_potion"
            | "item.minecraft.tipped_arrow"
    ) {
        let suffix = match component("minecraft:potion_contents") {
            Some(None) => None,
            Some(Some(Component::Other(V::Record(fields)))) => Some(potion_name(fields)),
            _ => Some("empty"),
        };
        if let Some(suffix) = suffix {
            return Name::Translated(format!("{key}.effect.{suffix}").into());
        }
    }
    match component("minecraft:item_name") {
        Some(Some(Component::Text(name))) => Name::Custom(name),
        Some(None) => Name::Empty,
        _ => Name::Translated(key.into()),
    }
}

/// Vanilla's `[Item Name]`, which shows the item when pointed at.
pub(crate) fn item_display_name(stack: &ItemStack) -> Text {
    let stack = stack.public();
    let saved = stack.to_nbt(|_| {});
    let components = saved.as_ref().and_then(|item| item.compound("components"));
    let name = if let Some(tag) = components.and_then(|patch| patch.get("minecraft:custom_name")) {
        literal_label(tag).italic()
    } else if stack.item().translation_key() == "block.minecraft.player_head"
        && let Some(owner) = components
            .and_then(|patch| patch.compound("minecraft:profile"))
            .and_then(|profile| profile.str("name"))
    {
        Text::default().append(Text::translate(
            "block.minecraft.player_head.named",
            [owner.to_owned().into()],
        ))
    } else {
        match item_name(&stack) {
            Name::Custom(tag) => literal_label(tag),
            name => Text::default().append(shown(name)),
        }
    };
    let text = Text::translate("chat.square_brackets", [name.into()]);
    match saved {
        Some(mut saved) => text
            .color(item_colour(&stack, &mut saved))
            .hover_item(saved),
        None => text,
    }
}

// A single plain name stays a string in the extra list.
fn literal_label(tag: &Tag) -> Text {
    Text::from_nbt(Tag::compound(
        Compound::new()
            .with("text", "")
            .with("extra", vec![tag.clone()]),
    ))
}

fn item_colour(stack: &ItemStack, saved: &mut Compound) -> &'static str {
    const RARITY: &str = "minecraft:rarity";
    let default = stack.item().default_component(RARITY);
    let base = default
        .as_ref()
        .and_then(|v| v.as_str())
        .unwrap_or("common");
    // Vanilla omits explicit defaults from the hover patch. An explicit
    // removal still appears and makes even a rare item common.
    if let Some(patch) = saved.compound_mut("components")
        && patch.str(RARITY) == Some(base)
    {
        patch.remove(RARITY);
        if patch.is_empty() {
            saved.remove("components");
        }
    }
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
    Text::plain(plain(&shown(item_name(stack))))
}

fn shown(name: Name<'_>) -> Text {
    let translated =
        |key: String| Text::from_nbt(Tag::compound(Compound::new().with("translate", key)));
    match name {
        Name::Empty => Text::default(),
        Name::Custom(tag) => Text::from_nbt(tag.clone()),
        Name::Translated(Cow::Borrowed(key)) => Text::translate(key, []),
        Name::Translated(Cow::Owned(key)) => translated(key),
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
