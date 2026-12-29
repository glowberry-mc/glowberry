//! Operator changes use the same completion and reward path as gameplay.
use super::super::advancements::display_name as title;
use super::*;
use glowberry_data::advancements as tree;

pub(super) fn register(commands: &mut Dispatcher) {
    let action = |verb| {
        let mut targets = Builder::argument(
            "targets",
            CommandArgument::Entity {
                single: false,
                players_only: true,
            },
        )
        .suggests(suggest_entities)
        .then(Builder::literal("everything").executes(change));
        for scope in ["only", "from", "through", "until"] {
            let mut id = Builder::argument(
                "advancement",
                CommandArgument::Resource("minecraft:advancement"),
            )
            .suggests(suggest)
            .executes(change);
            if scope == "only" {
                let mut criterion =
                    Builder::argument("criterion", CommandArgument::GreedyString).executes(change);
                criterion.node.hints = Hints::Context(suggest_criteria);
                id = id.then(criterion);
            }
            targets = targets.then(Builder::literal(scope).then(id));
        }
        Builder::literal(verb).then(targets)
    };
    commands.register(
        Builder::literal("advancement")
            .requires(2)
            .then(action("grant"))
            .then(action("revoke")),
    );
}

fn suggest(_: &Game, _: usize, prefix: &str) -> Vec<Suggestion> {
    (0..tree::count() as u16)
        .map(|i| tree::get(i).id())
        .filter(|id| {
            id.starts_with(prefix)
                || id
                    .strip_prefix("minecraft:")
                    .is_some_and(|path| path.starts_with(prefix))
        })
        .map(suggestion)
        .collect()
}

fn suggest_criteria(context: &Context<'_>, prefix: &str, out: &mut Vec<Suggestion>) {
    let Some(Argument::String(id)) = context.get("advancement") else {
        return;
    };
    if let Some(index) = tree::find(id) {
        out.extend(criteria(
            tree::get(index).criteria().map(tree::criterion_name),
            prefix,
        ));
    }
}

fn criteria<'a>(
    names: impl Iterator<Item = &'static str> + 'a,
    prefix: &'a str,
) -> impl Iterator<Item = Suggestion> + 'a {
    names
        .filter(move |name| name.to_lowercase().starts_with(prefix))
        .map(suggestion)
}

#[test]
fn mixed_case_criterion_keeps_its_spelling() {
    let mut offered = criteria(["MixedCase", "miss"].into_iter(), "mixedc");
    assert_eq!(offered.next().unwrap().text, "MixedCase");
    assert!(offered.next().is_none());
}

fn scope(context: &Context<'_>) -> Result<(Vec<u16>, Option<u16>), CommandError> {
    let Some(Argument::String(id)) = context.get("advancement") else {
        return Ok(((0..tree::count() as u16).collect(), None));
    };
    let i = tree::find(id).expect("the parser checks the id");
    if let Some(Argument::String(name)) = context.get("criterion") {
        let c = tree::get(i)
            .criteria()
            .find(|&c| tree::criterion_name(c) == name)
            .ok_or_else(|| {
                CommandError::with_args(
                    "commands.advancement.criterionNotFound",
                    [title(i).into(), name.to_string().into()],
                    None,
                )
            })?;
        return Ok((vec![i], Some(c)));
    }
    let mut entries = Vec::new();
    if context.has_literal("through") || context.has_literal("until") {
        entries.extend(std::iter::successors(tree::get(i).parent(), |&p| {
            tree::get(p).parent()
        }));
    }
    entries.push(i);
    if context.has_literal("through") || context.has_literal("from") {
        let mut stack = tree::get(i).children().to_vec();
        while let Some(next) = stack.pop() {
            entries.push(next);
            stack.extend_from_slice(tree::get(next).children());
        }
    }
    Ok((entries, None))
}

fn change(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<i32, CommandError> {
    let Some(Argument::Entity(selector, _)) = context.get("targets") else {
        unreachable!()
    };
    let targets = selector.select_players(game, source);
    if targets.is_empty() {
        return Err(CommandError::new("argument.entity.notfound.player"));
    }
    let source = source.pinned(game);
    let source_name = source.name(game);
    let home = game.dimension();
    let grant = context.has_literal("grant");
    let (entries, criterion) = scope(context)?;
    let mut changed = 0;
    let mut target_name = None;
    let mut affected = 0;
    for &conn in &targets {
        let Some(index) = game.locate(conn) else {
            continue;
        };
        let before = changed;
        for &i in &entries {
            changed += i32::from(game.change_advancement(index, i, criterion, grant));
        }
        if changed != before {
            affected += 1;
        }
        if targets.len() == 1 || (changed != before && affected == 1) {
            target_name = Some(display_name(game.world.board(), &game.players[index]));
        }
        game.flush_book(index);
        if grant && context.has_literal("everything") {
            game.flush_advancements(index, false, false);
        }
    }
    game.enter(home);
    let mut args = Vec::<TranslationArg>::new();
    if let Some(c) = criterion {
        args.push(tree::criterion_name(c).to_owned().into());
    }
    args.push(if let [i] = entries[..] {
        title(i).into()
    } else {
        (entries.len() as i32).into()
    });
    let count = if changed == 0 {
        targets.len()
    } else {
        affected
    };
    args.push(match (count, target_name) {
        (1, Some(name)) => name.into(),
        _ => (count as i32).into(),
    });
    macro_rules! keys {
        ($scope:literal) => {
            match (grant, changed != 0) {
                (true, true) => concat!("commands.advancement.grant.", $scope, ".success"),
                (true, false) => concat!("commands.advancement.grant.", $scope, ".failure"),
                (false, true) => concat!("commands.advancement.revoke.", $scope, ".success"),
                (false, false) => concat!("commands.advancement.revoke.", $scope, ".failure"),
            }
        };
    }
    let key = match (criterion.is_some(), entries.len() == 1, count == 1) {
        (true, _, true) => keys!("criterion.to.one"),
        (true, _, false) => keys!("criterion.to.many"),
        (_, true, true) => keys!("one.to.one"),
        (_, true, false) => keys!("one.to.many"),
        (_, false, true) => keys!("many.to.one"),
        (_, false, false) => keys!("many.to.many"),
    };
    if changed == 0 {
        return Err(CommandError::with_args(key, args, None));
    }
    feedback_from(game, source, &source_name, Text::translate(key, args));
    Ok(changed)
}
