//! `/recipe give|take <targets> <recipe|*>`: teaches or forgets recipes.

use glowberry_data::recipe_book::{
    book_recipe, book_recipe_ids, learnable_recipe_count, recipe_count, recipe_exists,
};

use super::*;
use crate::recipe_book::RecipeBook;

pub(super) fn register(commands: &mut Dispatcher) {
    let literal = Builder::literal;
    let argument = Builder::argument;
    let players = CommandArgument::Entity {
        single: false,
        players_only: true,
    };
    let action = |name, execute: NativeExecute| {
        literal(name).then(
            argument("targets", players)
                .suggests(suggest_entities)
                .then(
                    argument("recipe", CommandArgument::Resource("minecraft:recipe"))
                        .suggests(suggest_recipes)
                        .executes(execute),
                )
                .then(literal("*").executes(execute)),
        )
    };
    commands.register(
        literal("recipe")
            .requires(2)
            .then(action("give", give))
            .then(action("take", take)),
    );
}

/// Every recipe, as the client can't list a registry it never receives.
fn suggest_recipes(_: &Game, _: usize, prefix: &str) -> Vec<Suggestion> {
    let bare = !prefix.contains(':');
    book_recipe_ids()
        .filter(|id| {
            id.starts_with(prefix)
                || bare
                    && id
                        .strip_prefix("minecraft:")
                        .is_some_and(|path| path.starts_with(prefix))
        })
        .map(suggestion)
        .collect()
}

/// The recipes named: one, or all of them for `*`. Recipes that exist but
/// can't be learnt come back as `None`; they count but change nothing.
fn named(context: &Context<'_>) -> Result<Option<Option<u16>>, CommandError> {
    let Some(Argument::String(raw)) = context.get("recipe") else {
        return Ok(None);
    };
    let id = if raw.contains(':') {
        raw.to_string()
    } else {
        format!("minecraft:{raw}")
    };
    if !recipe_exists(&id) {
        return Err(CommandError::with_args(
            "recipe.notFound",
            [id.into()],
            None,
        ));
    }
    Ok(Some(book_recipe(&id)))
}

fn change(
    game: &mut Game,
    source: Sender,
    context: &Context<'_>,
    giving: bool,
) -> Result<(), CommandError> {
    let Some(Argument::Entity(selector, _)) = context.get("targets") else {
        unreachable!("recipe needs targets");
    };
    let targets = selector.select(game, source);
    if targets.is_empty() {
        return Err(CommandError::new("argument.entity.notfound.player"));
    }
    let named = named(context)?;
    let recipes: Vec<u16> = match named {
        Some(one) => one.into_iter().collect(),
        None => (0..learnable_recipe_count()).collect(),
    };
    let mut changed = 0;
    for &index in &targets {
        let Player { inventory, out, .. } = &mut game.players[index];
        let book: &mut RecipeBook = inventory.recipe_book_mut();
        if giving {
            changed += recipes.iter().map(|&r| book.award(r)).sum::<usize>();
            game.flush_book(index);
        } else {
            let removed: Vec<u16> = recipes.iter().flat_map(|&r| book.take(r)).collect();
            changed += removed.len();
            RecipeBook::send_removed(&removed, &mut Player::sink(out));
        }
    }
    let [failed, single, multiple] = if giving {
        [
            "commands.recipe.give.failed",
            "commands.recipe.give.success.single",
            "commands.recipe.give.success.multiple",
        ]
    } else {
        [
            "commands.recipe.take.failed",
            "commands.recipe.take.success.single",
            "commands.recipe.take.success.multiple",
        ]
    };
    if changed == 0 {
        return Err(CommandError::new(failed));
    }
    // The count is of recipes named, learnable or not, as vanilla counts.
    let count = if named.is_some() { 1 } else { recipe_count() } as i32;
    let text = if let [only] = targets[..] {
        Text::translate(
            single,
            [
                count.into(),
                display_name(game.world.board(), &game.players[only]).into(),
            ],
        )
    } else {
        Text::translate(multiple, [count.into(), (targets.len() as i32).into()])
    };
    feedback(game, source, text);
    Ok(())
}

fn give(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    change(game, source, context, true)
}

fn take(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    change(game, source, context, false)
}
