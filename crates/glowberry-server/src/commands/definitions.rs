//! Loot tables, predicates, item modifiers and numbers as arguments: the name
//! of one, or all of it written out. Built to the datapack probe's `loot`
//! recordings.

use std::rc::Rc;

use glowberry_data::definitions::{self, Kind};
use glowberry_nbt::Compound;

use super::*;
use crate::{
    entity::Entities,
    game::{
        dimensions::Parked,
        tables::{self, Cast, Definition, Ran, Roll, Scene, Stopped, Who},
    },
};

/// A definition to use, by the name it was asked for.
pub(super) struct Given<T> {
    pub name: Option<String>,
    /// `None` for a table vanilla has baked.
    pub found: Option<Rc<T>>,
}

impl<T: Definition> Given<T> {
    /// `context` is the set of parameters the command has for it.
    pub(super) fn parse(reader: &mut Cursor<'_>, context: &str) -> Result<Self, CommandError> {
        let named = |c: char| matches!(c, 'a'..='z' | '0'..='9' | '_' | '-' | '.' | '/' | ':');
        let invalid = || CommandError::new("argument.resource.validation_failed");
        if !reader.peek().is_some_and(named) {
            let tag = snbt::parse(reader)?;
            let (read, fits) = tables::inline(&tag, context).map_err(|why| {
                CommandError::with_args(
                    "argument.resource_or_id.failed_to_parse",
                    [why.into()],
                    Some(reader.pos),
                )
            })?;
            return fits.then_some(read).ok_or_else(invalid).map(|read| Self {
                name: None,
                found: Some(Rc::new(read)),
            });
        }
        let id = arguments::normalise_id(arguments::parse_resource_location(reader)?).into_owned();
        // The empty table has a name that no command knows.
        if id == "minecraft:empty" || !definitions::find(T::KIND, &id, |found| found.is_some()) {
            return Err(CommandError::with_args(
                "argument.resource_or_id.no_such_element",
                [id.into(), tables::registry(T::KIND).to_owned().into()],
                Some(reader.pos),
            ));
        }
        if !tables::fits(T::KIND, &id, context) {
            return Err(invalid());
        }
        let found = tables::find(&id);
        Ok(Self {
            name: Some(id),
            found,
        })
    }

    /// For the kinds none of which are baked.
    pub(super) fn whole(self) -> Rc<T> {
        self.found.expect("only tables are baked")
    }

    pub(super) fn get(&self) -> &T {
        self.found.as_deref().expect("only tables are baked")
    }
}

/// Whether a loot table is known.
pub(super) fn exists(table: &str) -> bool {
    definitions::find(Kind::LootTable, table, |found| found.is_some())
}

pub(super) fn suggest(kind: Kind, prefix: &str) -> Vec<Suggestion> {
    let names = definitions::names(kind);
    let names = names.iter().map(String::as_str);
    suggest_ids(names.filter(|name| *name != "minecraft:empty"), prefix)
}

/// Everybody around whoever has this id, and them as the one it is about.
/// They can be in another dimension than the command.
pub(super) fn cast<'a>(
    players: &'a [Player],
    entities: &'a Entities,
    parked: &'a [Parked],
    actor: Option<i32>,
) -> Cast<'a> {
    let here = Cast::around(players, entities);
    let parked = parked
        .iter()
        .map(|other| Cast::around(&other.players, &other.entities));
    let mut all = std::iter::once(here).chain(parked);
    let found = actor.and_then(|id| all.find_map(|cast| Some(cast.by(cast.find(id)?))));
    found.unwrap_or(here)
}

/// Asks something of a definition for a command, with the level's randoms.
/// One that is stopped fails the command and draws none. `this` is the network id of who it is about, `block` what a block saves.
pub(super) fn ask<T>(
    game: &mut Game,
    this: Option<i32>,
    origin: [f64; 3],
    block: Option<&Compound>,
    set: impl FnOnce(&mut Scene<'_>),
    ask: impl FnOnce(&mut Roll<'_>) -> Ran<T>,
) -> Result<T, CommandError> {
    game.flush_scores();
    let mut rng = game.world.rng.clone();
    let cast = cast(&game.players, &game.entities, &game.parked, this);
    let mut scene = Scene::new(&game.world, cast, origin);
    scene.block = block;
    set(&mut scene);
    let failed = || CommandError::new("command.failed");
    let answer = scene.roll(&mut rng, ask).map_err(|Stopped| failed())?;
    let ruined = scene.failed.get();
    game.world.rng = rng;
    if ruined {
        return Err(failed());
    }
    Ok(answer)
}

/// Whether a selector's predicate lets somebody through, asked where they
/// are. One that doesn't exist or is stopped lets nobody, `inverted` or not.
pub(super) fn picks(game: &Game, name: &str, who: Who<'_>, inverted: bool) -> bool {
    let Some(test) = tables::find::<tables::Test>(name) else {
        return false;
    };
    let mut sets = game.entity_sets().zip(game.entity_worlds());
    let found = sets.find(|((_, players, pool), _)| match who {
        Who::Player(player) => players.iter().any(|other| std::ptr::eq(other, player)),
        Who::Slot(own, _) => std::ptr::eq(*pool, own),
        Who::Mob(_) => false,
    });
    let Some(((_, players, pool), (world, _))) = found else {
        return false;
    };
    let mut scene = Scene::new(world, Cast::around(players, pool).by(who), who.position());
    scene.level = &game.world;
    scene.passes(&test).is_ok_and(|passes| passes != inverted)
}
