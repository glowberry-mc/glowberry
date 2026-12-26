use super::*;
use crate::effects::{Effect, EffectId};
use crate::game::effects::Living;

const REGISTRY: &str = "minecraft:mob_effect";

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
    let effect = || argument("effect", CommandArgument::ResourceOrTag(REGISTRY));
    let amplifier = || {
        argument(
            "amplifier",
            CommandArgument::Integer {
                min: Some(0),
                max: Some(255),
            },
        )
        .executes(change)
        .then(argument("hideParticles", CommandArgument::Bool).executes(change))
    };
    let duration = argument(
        "seconds",
        CommandArgument::Integer {
            min: Some(1),
            max: Some(1_000_000),
        },
    )
    .executes(change)
    .then(amplifier());
    let give = literal("give").then(
        targets().then(
            effect()
                .executes(change)
                .then(duration)
                .then(literal("infinite").executes(change).then(amplifier())),
        ),
    );
    let clear = literal("clear")
        .executes(clear)
        .then(targets().executes(clear).then(effect().executes(change)));
    commands.register(literal("effect").requires(2).then(clear).then(give));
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

fn name(game: &Game, target: Living) -> Text {
    match target {
        Living::Player(index) => display_name(game.world.board(), &game.players[index]),
        Living::Mob(slot) | Living::Stand(slot) => {
            entity_display_name(game.world.board(), &game.entities, slot)
        }
    }
}

fn instance(context: &Context<'_>, id: EffectId) -> Effect {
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
    effect
}

/// A target counts once, however many effects in the tag changed for it.
fn change(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let targets = targets(game, source, context)?;
    let effects = locate::members(REGISTRY, context.word("effect"));
    if effects.is_empty() {
        return Err(CommandError::new("commands.effect.no_effects"));
    }
    let give = context.has_literal("give");
    let mut changed = 0;
    let mut affected = 0;
    let mut single = targets[0];
    for &target in &targets {
        let before = changed;
        for &index in &effects {
            let id = EffectId(u8::try_from(index).expect("effect id"));
            let applied = if give {
                game.add_effect(target, instance(context, id))
            } else {
                game.clear_effects(target, Some(id))
            };
            changed += i32::from(applied);
        }
        if changed != before {
            affected += 1;
            single = target;
        }
    }
    if affected == 0 {
        let count = effects.len() as i32;
        let total = targets.len() as i32;
        let (key, args): (_, Vec<TranslationArg>) = match (give, total) {
            (true, 1) => (
                "commands.effect.give.failed.single",
                vec![count.into(), name(game, single).into()],
            ),
            (true, _) => (
                "commands.effect.give.failed.multiple",
                vec![count.into(), total.into()],
            ),
            (false, 1) => (
                "commands.effect.clear.specific.failed.single",
                vec![name(game, single).into()],
            ),
            (false, _) => (
                "commands.effect.clear.specific.failed.multiple",
                vec![total.into()],
            ),
        };
        return Err(CommandError::with_args(key, args, None));
    }
    let key = match (give, affected) {
        (true, 1) => "commands.effect.give.success.single",
        (true, _) => "commands.effect.give.success.multiple",
        (false, 1) => "commands.effect.clear.specific.success.single",
        (false, _) => "commands.effect.clear.specific.success.multiple",
    };
    let who = if affected == 1 {
        name(game, single).into()
    } else {
        TranslationArg::Number(affected)
    };
    context.result.set(Some(changed));
    feedback(game, source, Text::translate(key, [changed.into(), who]));
    Ok(())
}

fn clear(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let mut changed = targets(game, source, context)?
        .into_iter()
        .filter(|&target| game.clear_effects(target, None));
    let first = changed
        .next()
        .ok_or_else(|| CommandError::new("commands.effect.clear.everything.failed"))?;
    let more = changed.count() as i32;
    context.result.set(Some(more + 1));
    let message = match more {
        0 => Text::translate(
            "commands.effect.clear.everything.success.single",
            [name(game, first).into()],
        ),
        _ => Text::translate(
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

#[test]
fn effect_replies_count_changes_and_targets_separately() {
    use super::replay::{Replay, json};
    use crate::packs::tests::{Server, alone};
    if !alone() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    Server::write(
        &dir.path().join("datapacks/test"),
        &[(
            "data/t/tags/mob_effect/two.json",
            r#"{"values":["speed","luck"]}"#,
        )],
    );
    let mut replay = Replay::open(dir, "minecraft:flat");
    replay.join("Alice");
    replay.arrive();
    replay.run("tp @s 0 -60 0");
    replay.arrive();
    for x in [2, 3] {
        replay.run(&format!("summon pig {x} -60 2 {{NoAI:1b,Tags:[pair]}}"));
    }
    for (command, key, counts) in [
        (
            "give @e[tag=pair] #t:two 60",
            "give.success.multiple",
            vec![4, 2],
        ),
        (
            "give @e[tag=pair] speed 10",
            "give.failed.multiple",
            vec![1, 2],
        ),
        (
            "clear @e[tag=pair] speed",
            "clear.specific.success.multiple",
            vec![2, 2],
        ),
        (
            "clear @e[tag=pair]",
            "clear.everything.success.multiple",
            vec![2],
        ),
    ] {
        let (replies, [_, result]) = replay.value(&format!("effect {command}"));
        // A command that changes nothing stores 0.
        let first = if key.contains("failed") { 0 } else { counts[0] };
        assert_eq!(result, first.to_string(), "{command}");
        let [reply] = &replies[..] else {
            panic!("{command}: {replies:?}")
        };
        let reply = json(reply);
        let message = reply.get("extra").map_or(&reply, |extra| &extra[0]);
        assert_eq!(
            message["translate"],
            format!("commands.effect.{key}"),
            "{command}"
        );
        assert_eq!(message["with"], serde_json::json!(counts), "{command}");
    }
}
