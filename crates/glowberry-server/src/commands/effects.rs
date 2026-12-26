use super::*;
use crate::effects::{Effect, EffectId};
use crate::game::effects::Living;

pub(super) fn register(commands: &mut Dispatcher) {
    let literal = Builder::literal;
    let argument = Builder::argument;
    let targets = || {
        argument(
            "targets",
            CommandArgument::Entity {
                single: false,
                players_only: false,
            },
        )
        .suggests(suggest_entities)
    };
    let effect = || {
        argument("effect", CommandArgument::Resource("minecraft:mob_effect"))
            .suggests(suggest_effects)
    };
    let amplifier = || {
        argument(
            "amplifier",
            CommandArgument::Integer {
                min: Some(0),
                max: Some(255),
            },
        )
        .executes(give)
        .then(argument("hideParticles", CommandArgument::Bool).executes(give))
    };
    let duration = argument(
        "seconds",
        CommandArgument::Integer {
            min: Some(1),
            max: Some(1_000_000),
        },
    )
    .executes(give)
    .then(amplifier());
    let give = literal("give").then(
        targets().then(
            effect()
                .executes(give)
                .then(duration)
                .then(literal("infinite").executes(give).then(amplifier())),
        ),
    );
    let clear = literal("clear")
        .executes(clear)
        .then(targets().executes(clear).then(effect().executes(clear)));
    commands.register(literal("effect").requires(2).then(clear).then(give));
}

fn suggest_effects(_: &Game, _: usize, prefix: &str) -> Vec<Suggestion> {
    EffectId::registry()
        .entries
        .iter()
        .filter(|name| {
            name.starts_with(prefix)
                || name
                    .strip_prefix("minecraft:")
                    .is_some_and(|n| n.starts_with(prefix))
        })
        .map(|name| suggestion(name))
        .collect()
}

fn targets(
    game: &Game,
    source: Sender,
    context: &Context<'_>,
) -> Result<Vec<Living>, CommandError> {
    let Some(Argument::Entity(selector, _)) = context.get("targets") else {
        return Ok(vec![Living::Player(source.player()?)]);
    };
    let targets = selector.select_living(game, source);
    if targets.is_empty() {
        return Err(CommandError::new("argument.entity.notfound.entity"));
    }
    Ok(targets)
}

fn effect(context: &Context<'_>) -> Result<Option<EffectId>, CommandError> {
    let Some(Argument::String(name)) = context.get("effect") else {
        return Ok(None);
    };
    let full = arguments::normalise_id(name);
    EffectId::named(&full).map(Some).ok_or_else(|| {
        CommandError::with_args(
            "argument.resource.not_found",
            [
                full.into_owned().into(),
                "minecraft:mob_effect".to_owned().into(),
            ],
            None,
        )
    })
}

fn name(game: &Game, target: Living) -> Text {
    match target {
        Living::Player(index) => display_name(game.world.board(), &game.players[index]),
        Living::Mob(slot) | Living::Stand(slot) => {
            entity_display_name(game.world.board(), &game.entities, slot)
        }
    }
}

fn display(id: EffectId) -> Text {
    let (namespace, path) = id.name().split_once(':').expect("effect id");
    translated(format!("effect.{namespace}.{path}"))
}

fn translated(key: String) -> Text {
    Text::from_nbt(glowberry_nbt::Tag::compound(
        glowberry_nbt::Compound::new().with("translate", key),
    ))
}

fn give(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let id = effect(context)?.expect("effect argument");
    let amplifier = match context.get("amplifier") {
        Some(Argument::Int(value)) => *value as u8,
        _ => 0,
    };
    let visible = !matches!(context.get("hideParticles"), Some(Argument::Bool(true)));
    let mut effect = Effect::new(id, 1, amplifier, visible);
    effect.duration = match context.get("seconds") {
        Some(Argument::Int(seconds)) if effect.instant() => *seconds,
        Some(Argument::Int(seconds)) => *seconds * 20,
        _ if context.has_literal("infinite") => -1,
        _ if effect.instant() => 1,
        _ => 600,
    };
    let mut changed = targets(game, source, context)?
        .into_iter()
        .filter(|&target| game.add_effect(target, effect.clone()));
    let first = changed
        .next()
        .ok_or_else(|| CommandError::new("commands.effect.give.failed"))?;
    let more = changed.count() as i32;
    let message = if more == 0 {
        Text::translate(
            "commands.effect.give.success.single",
            [
                display(id).into(),
                name(game, first).into(),
                (effect.duration / 20).into(),
            ],
        )
    } else {
        Text::translate(
            "commands.effect.give.success.multiple",
            [
                display(id).into(),
                (more + 1).into(),
                (effect.duration / 20).into(),
            ],
        )
    };
    feedback(game, source, message);
    Ok(())
}

fn clear(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let id = effect(context)?;
    let mut changed = targets(game, source, context)?
        .into_iter()
        .filter(|&target| game.clear_effects(target, id));
    let first = changed.next().ok_or_else(|| {
        CommandError::new(if id.is_some() {
            "commands.effect.clear.specific.failed"
        } else {
            "commands.effect.clear.everything.failed"
        })
    })?;
    let more = changed.count() as i32;
    let message = match (id, more) {
        (Some(id), 0) => Text::translate(
            "commands.effect.clear.specific.success.single",
            [display(id).into(), name(game, first).into()],
        ),
        (Some(id), _) => Text::translate(
            "commands.effect.clear.specific.success.multiple",
            [display(id).into(), (more + 1).into()],
        ),
        (None, 0) => Text::translate(
            "commands.effect.clear.everything.success.single",
            [name(game, first).into()],
        ),
        (None, _) => Text::translate(
            "commands.effect.clear.everything.success.multiple",
            [(more + 1).into()],
        ),
    };
    feedback(game, source, message);
    Ok(())
}

#[test]
fn empty_effect_namespace_means_minecraft() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = crate::game::entity_chunks::tests::open_game(dir.path());
    let _packets = crate::game::entity_chunks::tests::join_probe(&mut game, [0., 80., 0.]);
    for (action, present) in [("give", true), ("clear", false)] {
        dispatch(
            &mut game,
            Sender::Player(0),
            &format!("effect {action} @s :speed"),
            4,
        );
        assert_eq!(
            game.players[0]
                .effects
                .iter()
                .any(|e| e.id.name() == "minecraft:speed"),
            present
        );
    }
}
