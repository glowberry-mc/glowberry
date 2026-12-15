use super::*;
use crate::game::{lightning::NAME as LIGHTNING, mobs::SummonError};

pub(super) fn register(commands: &mut Dispatcher) {
    commands.register(
        Builder::literal("summon").requires(2).then(
            Builder::argument("entity", CommandArgument::Resource("minecraft:entity_type"))
                .suggests(suggest_types)
                .executes_world(summon)
                .then(
                    Builder::argument("pos", CommandArgument::Vec3 { auto_center: true })
                        .executes_world(summon)
                        .then(
                            Builder::argument("nbt", CommandArgument::NbtCompound)
                                .executes_world(summon),
                        ),
                ),
        ),
    );
}

pub(super) fn suggest_types(game: &Game, _: usize, prefix: &str) -> Vec<Suggestion> {
    game.summonable_types()
        .chain([LIGHTNING])
        .filter(|name| {
            name.starts_with(prefix)
                || name
                    .strip_prefix("minecraft:")
                    .is_some_and(|path| path.starts_with(prefix))
        })
        .map(|name| Suggestion {
            text: name.into(),
            tooltip: None,
        })
        .collect()
}

fn summon(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let Some(Argument::String(kind)) = context.get("entity") else {
        unreachable!("summon needs an entity type");
    };
    let kind = match kind.as_ref() {
        "lightning_bolt" | LIGHTNING => LIGHTNING,
        _ => game
            .summonable_name(kind)
            .ok_or_else(|| CommandError::new("commands.summon.failed"))?,
    };
    let (origin, yaw, pitch) = source.location(game, context);
    let pos = match context.get("pos") {
        Some(Argument::Position(coords)) => {
            let origin = match source {
                Sender::Branch(s) if coords.local => s.anchor(game),
                _ => origin,
            };
            coords.position(origin, yaw, pitch)
        }
        _ => origin,
    };
    const LIMITS: [f64; 3] = [30_000_000.0, 20_000_000.0, 30_000_000.0];
    if pos
        .iter()
        .zip(LIMITS)
        .any(|(&coordinate, limit)| !(-limit..limit).contains(&coordinate))
    {
        return Err(CommandError::new("commands.summon.invalidPosition"));
    }
    let nbt = match context.get("nbt") {
        Some(Argument::NbtCompound(nbt)) => Some(nbt.clone()),
        _ => None,
    };
    let name = if kind == LIGHTNING {
        game.strike(
            pos,
            nbt.as_ref().and_then(|n| n.bool("visual")).unwrap_or(false),
            None,
        );
        Text::translate("entity.minecraft.lightning_bolt", [])
    } else {
        let slot = game.summon_command(kind, pos, nbt).map_err(|error| {
            CommandError::new(match error {
                SummonError::InvalidData => "commands.summon.failed",
                SummonError::DuplicateUuid => "commands.summon.failed.uuid",
            })
        })?;
        if context.get("nbt").is_none() {
            game.finalise_raider(slot);
        }
        entity_display_name(game.world.board(), &game.entities, slot)
    };
    feedback(
        game,
        source,
        Text::translate("commands.summon.success", [name.into()]),
    );
    Ok(())
}
