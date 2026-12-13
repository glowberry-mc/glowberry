use super::*;
use crate::game::{lightning::NAME as LIGHTNING, mobs::SummonError};

pub(super) fn register(commands: &mut Dispatcher) {
    commands.register(
        Builder::literal("summon").requires(2).then(
            Builder::argument("entity", CommandArgument::Resource("minecraft:entity_type"))
                .suggests(suggest_types)
                .executes(summon)
                .then(
                    Builder::argument("pos", CommandArgument::Vec3 { auto_center: true })
                        .executes(summon)
                        .then(
                            Builder::argument("nbt", CommandArgument::NbtCompound).executes(summon),
                        ),
                ),
        ),
    );
}

fn suggest_types(game: &Game, _: usize, prefix: &str) -> Vec<Suggestion> {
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

fn summon(game: &mut Game, source: usize, context: &Context<'_>) -> Result<(), CommandError> {
    let Some(Argument::String(kind)) = context.get("entity") else {
        unreachable!("summon needs an entity type");
    };
    let kind = match kind.as_ref() {
        "lightning_bolt" | LIGHTNING => LIGHTNING,
        _ => game
            .summonable_name(kind)
            .ok_or_else(|| CommandError::new("commands.summon.failed"))?,
    };
    let player = &game.players[source];
    let pos = match context.get("pos") {
        Some(Argument::Position(coords)) => coords.position(
            context.origin.unwrap_or(player.position),
            player.yaw,
            player.pitch,
        ),
        _ => context.origin.unwrap_or(player.position),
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
        Some(Argument::NbtCompound(nbt)) => nbt.clone(),
        _ => Default::default(),
    };
    let name = if kind == LIGHTNING {
        let [x, y, z] = pos.map(|v| v.floor() as i32);
        game.strike(glowberry_protocol::packets::block::BlockPos::new(x, y, z));
        Text::translate("entity.minecraft.lightning_bolt", [])
    } else {
        let slot = game.summon(kind, pos, nbt).map_err(|error| {
            CommandError::new(match error {
                SummonError::InvalidData => "commands.summon.failed",
                SummonError::DuplicateUuid => "commands.summon.failed.uuid",
            })
        })?;
        entity_display_name(&game.entities, slot)
    };
    feedback(
        game,
        source,
        Text::translate("commands.summon.success", [name.into()]),
    );
    Ok(())
}
