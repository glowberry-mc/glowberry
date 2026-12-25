//! Text that a modifier puts on an item.

use glowberry_nbt::Tag;
use glowberry_protocol::{item::ComponentType, text::Text};

use super::{
    Roll, Who,
    decode::{Decoded, shown, unsupported},
    entity::Person,
    numbers::score_of,
};
use crate::game::commands;

/// A text component. With somebody to go by, the parts that ask about them
/// are filled in.
pub(super) struct Words {
    text: Tag,
    person: Option<Person>,
}

impl Words {
    pub fn read(tag: &Tag, person: Option<Person>) -> Decoded<Self> {
        let name = ComponentType::from_name("minecraft:custom_name").expect("a component");
        let text = name
            .canonical_nbt(tag)
            .ok_or_else(|| format!("Not a text component: {}", shown(tag)))?;
        if person.is_some() {
            check(&text)?;
        }
        Ok(Self { text, person })
    }

    pub fn shown(&self, roll: &Roll<'_>) -> Tag {
        let mut text = self.text.clone();
        if let Some(who) = self.person.and_then(|person| person.of(&roll.scene.cast)) {
            fill(&mut text, who, roll);
        }
        text
    }
}

/// Refuses what `fill` can't look up.
fn check(tag: &Tag) -> Decoded<()> {
    if let Some(parts) = tag.as_list() {
        return parts.iter().try_for_each(check);
    }
    let Some(fields) = tag.as_compound() else {
        return Ok(());
    };
    let other = |name: Option<&str>| name.is_some_and(|name| name.starts_with('@') && name != "@s");
    let score = fields.compound("score").and_then(|score| score.str("name"));
    if other(fields.str("selector")) || other(score) {
        return Err(unsupported("selectors other than @s in a modifier's text"));
    }
    if fields.contains("nbt") {
        return Err(unsupported("nbt in a modifier's text"));
    }
    let nested = ["extra", "with", "separator"].into_iter();
    nested.filter_map(|key| fields.get(key)).try_for_each(check)
}

fn fill(tag: &mut Tag, who: Who<'_>, roll: &Roll<'_>) {
    if let Tag::List(parts) = tag {
        return parts.iter_mut().for_each(|part| fill(part, who, roll));
    }
    let Some(fields) = tag.as_compound_mut() else {
        return;
    };
    for key in ["extra", "with"] {
        if let Some(parts) = fields.get_mut(key) {
            fill(parts, who, roll);
        }
    }
    let found = if fields.contains("selector") {
        fields.remove("selector");
        fields.remove("separator");
        name(who, roll).to_nbt()
    } else if let Some(score) = fields.remove("score").and_then(Tag::into_compound) {
        let holder = match score.str("name") {
            Some("@s" | "*") | None => who.holder(),
            Some(name) => name.into(),
        };
        let objective = score.str("objective").unwrap_or_default();
        let score = score_of(roll.scene, &holder, objective);
        Tag::string(score.map_or(String::new(), |score| score.to_string()))
    } else {
        return;
    };
    let style = std::mem::take(fields);
    *tag = commands::decorate(found, style);
}

fn name(who: Who<'_>, roll: &Roll<'_>) -> Text {
    let board = roll.scene.level.board();
    match who {
        Who::Player(player) => commands::display_name(board, player),
        Who::Slot(pool, slot) => commands::entity_display_name(board, pool, slot),
        Who::Mob(mob) => match who.custom_name() {
            Some(name) => Text::from_nbt(name.clone()),
            None => {
                let kind = mob.type_id.name().replace(':', ".");
                Text::translate(format!("entity.{kind}"), [])
            }
        },
    }
}
