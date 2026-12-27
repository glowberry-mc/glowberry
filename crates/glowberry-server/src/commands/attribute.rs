//! `/attribute`. Built to the datapack probe's `attributes`,
//! `attribute_bases` and `attribute_lives` recordings.
use super::{
    chain::Source,
    teleport::{name_of, pick},
    vanilla::ENTITY,
    *,
};
use crate::entity::attributes::{Change, OPERATIONS};
use crate::game::effects::Living;

pub(super) fn register(commands: &mut Dispatcher) {
    let literal = Builder::literal;
    let argument = Builder::argument;
    let read = |node: Builder| {
        let scale = argument("scale", CommandArgument::Double).executes(get);
        node.executes(get).then(scale)
    };
    let id = || argument("id", CommandArgument::ResourceId);
    let base = literal("base")
        .then(literal("set").then(argument("value", CommandArgument::Double).executes(set)))
        .then(read(literal("get")))
        .then(literal("reset").executes(set));
    let mut value = argument("value", CommandArgument::Double);
    for operation in OPERATIONS {
        value = value.then(literal(operation).executes(modify));
    }
    // Clients ask for these, and `complete` answers with the target in hand.
    let present = || id().suggests(|_, _, _| Vec::new());
    let modifier = literal("modifier")
        .then(literal("add").then(id().then(value)))
        .then(literal("remove").then(present().executes(modify)))
        .then(literal("value").then(literal("get").then(read(present()))));
    commands.register(
        literal("attribute").requires(2).then(
            argument("target", ENTITY).then(
                argument(
                    "attribute",
                    CommandArgument::Resource("minecraft:attribute"),
                )
                .lists_registry(|_, _, prefix| {
                    suggest_ids(registry().entries.iter().copied(), prefix)
                })
                .then(read(literal("get")))
                .then(base)
                .then(modifier),
            ),
        ),
    );
}

fn registry() -> &'static glowberry_data::StaticRegistry {
    glowberry_data::StaticRegistry::get("minecraft:attribute").expect("vanilla attributes")
}

/// Runs a branch in the target's dimension, on a living entity that has the
/// attribute.
fn on_target(
    game: &mut Game,
    sender: Sender,
    context: &Context<'_>,
    act: impl FnOnce(&mut Game, Living, &str, [TranslationArg; 2]) -> Result<(i32, Text), CommandError>,
) -> Result<(), CommandError> {
    let source = Source::new(game, sender);
    let id = pick(game, source, context.get("target"))?[0];
    let Some(Argument::String(name)) = context.get("attribute") else {
        unreachable!()
    };
    let who = name_of(game, id);
    let shown = Text::translate(
        format!("attribute.name.{}", name.trim_start_matches("minecraft:")),
        [],
    );
    let done = match Living::enter(game, id) {
        None => Err(CommandError::with_args(
            "commands.attribute.failed.entity",
            [who.into()],
            None,
        )),
        Some(target) if target.attribute_base(game, name).is_none() => {
            Err(CommandError::with_args(
                "commands.attribute.failed.no_attribute",
                [who.into(), shown.into()],
                None,
            ))
        }
        Some(target) => act(game, target, name, [shown.into(), who.into()]),
    };
    game.enter(source.dimension());
    let (result, text) = done?;
    context.result.set(Some(result));
    feedback(game, sender, text);
    Ok(())
}

fn id<'a>(context: &'a Context<'_>) -> Option<Cow<'a, str>> {
    match context.get("id") {
        Some(Argument::String(id)) => Some(arguments::normalise_id(id)),
        _ => None,
    }
}

fn get(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let scale = match context.get("scale") {
        Some(&Argument::Double(scale)) => scale,
        _ => 1.,
    };
    on_target(game, source, context, |game, target, name, [shown, who]| {
        let found = |value: f64, key: &'static str, args: Vec<TranslationArg>| {
            Ok(((value * scale) as i32, Text::translate(key, args)))
        };
        if let Some(id) = id(context) {
            let modifiers = target.attribute_modifiers(game, name);
            let amount = modifiers.iter().find(|m| m.id == id).map(|m| m.amount);
            let id: TranslationArg = id.into_owned().into();
            return match amount {
                Some(amount) => found(
                    amount,
                    "commands.attribute.modifier.value.get.success",
                    vec![id, shown, who, amount.into()],
                ),
                None => Err(CommandError::with_args(
                    "commands.attribute.failed.no_modifier",
                    [shown, who, id],
                    None,
                )),
            };
        }
        let (value, key) = if context.has_literal("base") {
            let base = target.attribute_base(game, name);
            (base, "commands.attribute.base_value.get.success")
        } else {
            let value = target.attribute(game, name);
            (value, "commands.attribute.value.get.success")
        };
        let value = value.unwrap_or_default();
        found(value, key, vec![shown, who, value.into()])
    })
}

fn set(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    on_target(game, source, context, |game, target, name, [shown, who]| {
        let (value, key) = match context.get("value") {
            Some(&Argument::Double(value)) => (value, "commands.attribute.base_value.set.success"),
            _ => (
                target.default_attribute(game, name).unwrap_or_default(),
                "commands.attribute.base_value.reset.success",
            ),
        };
        // Setting the current value lists it in /data. Resetting an untouched one doesn't.
        if context.get("value").is_some() || target.attribute_base(game, name) != Some(value) {
            game.change_attribute(target, name, Change::Base(value));
        }
        Ok((1, Text::translate(key, [shown, who, value.into()])))
    })
}

fn modify(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    on_target(game, source, context, |game, target, name, [shown, who]| {
        let id = id(context).expect("a modifier's id");
        let shown_id = || id.clone().into_owned().into();
        if let Some(&Argument::Double(amount)) = context.get("value") {
            let known = target.attribute_modifiers(game, name);
            if known.iter().any(|modifier| modifier.id == id) {
                return Err(CommandError::with_args(
                    "commands.attribute.failed.modifier_already_present",
                    [shown_id(), shown, who],
                    None,
                ));
            }
            let operation = OPERATIONS.iter().position(|name| context.has_literal(name));
            let added = Change::Add(play::AttributeModifier {
                id: &id,
                amount,
                operation: operation.expect("one of the three") as i32,
            });
            game.change_attribute(target, name, added);
            let key = "commands.attribute.modifier.add.success";
            return Ok((1, Text::translate(key, [shown_id(), shown, who])));
        }
        if !target.remove_modifier(game, name, &id) {
            return Err(CommandError::with_args(
                "commands.attribute.failed.no_modifier",
                [shown, who, shown_id()],
                None,
            ));
        }
        let key = "commands.attribute.modifier.remove.success";
        Ok((1, Text::translate(key, [shown_id(), shown, who])))
    })
}

/// The modifiers a command can name, for a client typing one.
pub(super) fn suggest_modifiers(
    game: &Game,
    source: usize,
    context: &Context<'_>,
    prefix: &str,
) -> Vec<Suggestion> {
    let Some(Argument::String(name)) = context.get("attribute") else {
        return Vec::new();
    };
    let Some(Argument::Entity(selector, _)) = context.get("target") else {
        return Vec::new();
    };
    let targets = selector.select_living(game, Sender::Player(source));
    let modifiers = targets
        .first()
        .map(|target| target.attribute_modifiers(game, name))
        .unwrap_or_default();
    suggest_ids(modifiers.iter().map(|modifier| &*modifier.id), prefix)
}
