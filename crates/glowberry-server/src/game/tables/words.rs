//! Text that a modifier puts on an item.

use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{item::ComponentType, text::Text};

use super::{
    Ran, Roll, Who,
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

    pub fn shown(&self, roll: &Roll<'_>) -> Ran<Tag> {
        let mut text = self.text.clone();
        if let Some(who) = self.person.and_then(|person| person.of(&roll.scene.cast)) {
            fill(&mut text, who, roll, 0, &mut None)?;
        }
        Ok(text)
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
        // As in command text, an explicit source wins. Otherwise entity
        // comes before block and storage, even if several keys are present.
        match source(fields) {
            Some("entity") if fields.str("entity") == Some("@s") => {}
            Some("storage") if fields.str("storage").is_some() => {}
            Some(key) => {
                return Err(unsupported(&format!(
                    "NBT source {key} in a modifier's text"
                )));
            }
            None => return Err("missing NBT source in a modifier's text".into()),
        }
        if fields.bool("plain") == Some(true) && fields.bool("interpret") == Some(true) {
            return Err("NBT text cannot be both plain and interpreted".into());
        }
    }
    let nested = ["extra", "with", "separator"].into_iter();
    nested.filter_map(|key| fields.get(key)).try_for_each(check)
}

fn source(fields: &Compound) -> Option<&str> {
    fields.str("source").or_else(|| {
        ["entity", "block", "storage"]
            .into_iter()
            .find(|key| fields.contains(key))
    })
}

fn fill(
    tag: &mut Tag,
    who: Who<'_>,
    roll: &Roll<'_>,
    depth: u8,
    snapshot: &mut Option<Tag>,
) -> Ran {
    if depth >= 64 {
        return Ok(());
    }
    if let Tag::List(parts) = tag {
        return parts
            .iter_mut()
            .try_for_each(|part| fill(part, who, roll, depth + 1, snapshot));
    }
    let Some(fields) = tag.as_compound_mut() else {
        return Ok(());
    };
    for key in ["extra", "with", "separator"] {
        if let Some(parts) = fields.get_mut(key) {
            fill(parts, who, roll, depth + 1, snapshot)?;
        }
    }
    let found = if fields.contains("selector") {
        fields.remove("selector");
        fields.remove("separator");
        name(who, roll).to_nbt()
    } else if let Some(path) = fields.remove("nbt") {
        let result = data(
            path.as_str().unwrap_or_default(),
            fields,
            who,
            roll,
            depth,
            snapshot,
        )?;
        for key in [
            "source",
            "entity",
            "block",
            "storage",
            "interpret",
            "plain",
            "separator",
        ] {
            fields.remove(key);
        }
        result
    } else if let Some(score) = fields.remove("score").and_then(Tag::into_compound) {
        let holder = match score.str("name") {
            Some("@s" | "*") | None => who.holder(),
            Some(name) => name.into(),
        };
        let objective = score.str("objective").unwrap_or_default();
        let score = score_of(roll.scene, &holder, objective);
        Tag::string(score.map_or(String::new(), |score| score.to_string()))
    } else {
        return Ok(());
    };
    let style = std::mem::take(fields);
    *tag = commands::decorate(found, style);
    Ok(())
}

fn data(
    path: &str,
    fields: &Compound,
    who: Who<'_>,
    roll: &Roll<'_>,
    depth: u8,
    snapshot: &mut Option<Tag>,
) -> Ran<Tag> {
    let Some(path) = commands::whole_path(if path.is_empty() { "{}" } else { path }) else {
        return Ok(Tag::string(""));
    };
    let root = if source(fields) == Some("storage") {
        let id = commands::normalise_id(fields.str("storage").unwrap_or_default());
        let Some(root) = roll.scene.level.command_storage_tag(&id) else {
            return Ok(Tag::string(""));
        };
        root
    } else {
        if snapshot.is_none() {
            roll.spend(50)?;
            let Some(root) = who.nbt(roll.scene) else {
                return Ok(Tag::string(""));
            };
            super::spend_data(&root)?;
            *snapshot = Some(Tag::compound(root));
        }
        snapshot.as_ref().unwrap()
    };
    super::spend_search(path.raw.len(), root)?;
    let interpret = fields.bool("interpret") == Some(true);
    let plain = fields.bool("plain") == Some(true);
    // Use the same eight bytes per step as saved entity data. The writer
    // checks this allowance before copying values or emitting styled tokens.
    let budget = super::NOW.get();
    let bytes = (budget.left as usize).saturating_mul(8);
    let Some(values) = commands::nbt_words(root, &path, plain, interpret, bytes) else {
        return super::charge(budget, false, budget.given == super::PER_ROLL)
            .map(|_| unreachable!());
    };
    let mut first = None;
    let mut tail = Vec::new();
    for mut value in values {
        roll.spend(1 + super::steps(super::bytes(&value) / 8))?;
        if interpret {
            let Some(text) = commands::tidy_text(&value) else {
                continue;
            };
            value = text;
            if check(&value).is_err() {
                continue;
            }
            fill(&mut value, who, roll, depth + 1, snapshot)?;
        }
        if first.is_none() {
            first = Some(value);
        } else {
            let separator = fields.get("separator");
            if let Some(separator) = separator {
                super::spend_search(0, separator)?;
            }
            tail.push(separator.cloned().unwrap_or_else(|| Tag::string(", ")));
            tail.push(value);
        }
    }
    let first = first.unwrap_or_else(|| Tag::string(""));
    Ok(if tail.is_empty() {
        first
    } else {
        commands::decorate(first, Compound::new().with("extra", tail))
    })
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
