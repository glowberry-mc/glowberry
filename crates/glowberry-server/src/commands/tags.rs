//! Tags live in the same compound as other saved entity fields.
use super::*;
use arguments::Target;
use glowberry_nbt::{Compound, Tag};
use std::{collections::BTreeSet, sync::Arc};

pub(super) fn register(commands: &mut Dispatcher) {
    let lit = Builder::literal;
    let name = || Builder::argument("name", CommandArgument::Word).executes(tag);
    commands.register(
        lit("tag").requires(2).then(
            Builder::argument("targets", vanilla::ENTITIES)
                .then(lit("add").then(name()))
                .then(lit("remove").then(name().suggests(suggest)))
                .then(lit("list").executes(tag)),
        ),
    );
}

fn tags(data: Option<&Compound>) -> impl Iterator<Item = &str> {
    data.and_then(|n| n.list("Tags"))
        .unwrap_or_default()
        .iter()
        .filter_map(Tag::as_str)
}

fn suggest(game: &Game, _: usize, prefix: &str) -> Vec<Suggestion> {
    let mut names = BTreeSet::new();
    for p in game.all_players() {
        names.extend(tags(p.data.as_ref().map(|d| &d.data)));
    }
    for (_, _, pool) in game.entity_sets() {
        for slot in pool.all_slots() {
            names.extend(tags(pool.saved_fields(slot).1));
        }
    }
    names
        .into_iter()
        .filter(|n| n.starts_with(prefix))
        .map(suggestion)
        .collect()
}

fn update(data: &mut Compound, name: &str, add: bool) -> bool {
    let list = data.list("Tags").unwrap_or_default();
    let present = list.iter().any(|v| v.as_str() == Some(name));
    if present == add || add && list.len() >= 1024 {
        return false;
    }
    let mut list = list.to_vec();
    if add {
        list.push(Tag::string(name));
    } else {
        list.retain(|t| t.as_str() != Some(name));
    }
    if list.is_empty() {
        data.remove("Tags");
    } else {
        data.insert("Tags", Tag::list(list));
    }
    true
}

fn tag(game: &mut Game, sender: Sender, ctx: &Context<'_>) -> Result<i32, CommandError> {
    let result;
    let Some(Argument::Entity(selector, _)) = ctx.get("targets") else {
        unreachable!()
    };
    let targets = selector.select_entities(game, sender.origin(game));
    if targets.is_empty() {
        return Err(CommandError::new("argument.entity.notfound.entity"));
    }
    let mut single = targets[0];
    let selected = targets.len() as i32;
    let home = game.dimension();
    let add = ctx.has_literal("add");
    let mut changed = 0;
    let mut found = BTreeSet::new();
    let name = match ctx.get("name") {
        Some(Argument::String(name)) => Some(name.as_ref()),
        _ => None,
    };
    for target in targets {
        let fields = match target {
            Target::Player(conn) => game
                .all_players_mut()
                .find(|p| p.conn == conn)
                .and_then(|p| p.data.as_mut())
                .map(|d| &mut d.data),
            Target::Entity(dim, slot) => {
                game.enter(dim);
                let extra = game.entities.extra_mut(slot);
                if name.is_none() {
                    found.extend(tags(extra.as_deref()).map(str::to_owned));
                    continue;
                }
                if !add && extra.is_none() {
                    continue;
                }
                Some(Arc::make_mut(extra.get_or_insert_with(Default::default)))
            }
        };
        if let Some(data) = fields {
            if let Some(name) = name {
                if update(data, name, add) {
                    changed += 1;
                    single = target;
                }
            } else {
                found.extend(tags(Some(data)).map(str::to_owned));
            }
        }
    }
    game.enter(home);
    let count = if name.is_some() { changed } else { selected };
    let (number, who): (_, TranslationArg) = if count == 1 {
        ("single", target_name(game, single).unwrap().into())
    } else {
        ("multiple", count.into())
    };
    if let Some(name) = name {
        if changed == 0 {
            return Err(CommandError::new(if add {
                "commands.tag.add.failed"
            } else {
                "commands.tag.remove.failed"
            }));
        }
        let action = if add { "add" } else { "remove" };
        feedback(
            game,
            sender,
            Text::translate(
                format!("commands.tag.{action}.success.{number}"),
                [name.to_owned().into(), who],
            ),
        );
        result = changed;
    } else {
        result = found.len() as i32;
        let message = if found.is_empty() {
            Text::translate(format!("commands.tag.list.{number}.empty"), [who])
        } else {
            Text::translate(
                format!("commands.tag.list.{number}.success"),
                [
                    who,
                    (found.len() as i32).into(),
                    list_text(found.into_iter().map(Text::plain)).into(),
                ],
            )
        };
        sender.reply(game, message);
    }
    Ok(result)
}
