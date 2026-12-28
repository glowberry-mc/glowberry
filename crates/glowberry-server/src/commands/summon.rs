use super::*;
use crate::game::{lightning::NAME as LIGHTNING, mobs::SummonError};

pub(super) fn register(commands: &mut Dispatcher) {
    let mut kind = Builder::argument("entity", CommandArgument::Resource("minecraft:entity_type"))
        .suggests(suggest_types);
    kind.node.hints = Hints::Summonable;
    commands.register(
        Builder::literal("summon").requires(2).then(
            kind.executes(summon).then(
                Builder::argument("pos", CommandArgument::Vec3 { auto_center: true })
                    .executes(summon)
                    .then(Builder::argument("nbt", CommandArgument::NbtCompound).executes(summon)),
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
    let (origin, yaw, pitch) = source.location(game);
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
    let id = spawn(game, context, pos)?;
    let name = game.entities.by_id(id).map_or_else(
        || Text::translate("entity.minecraft.lightning_bolt", []),
        |slot| entity_display_name(game.world.board(), &game.entities, slot),
    );
    feedback(
        game,
        source,
        Text::translate("commands.summon.success", [name.into()]),
    );
    Ok(())
}

pub(super) fn spawn(
    game: &mut Game,
    context: &Context<'_>,
    pos: [f64; 3],
) -> Result<i32, CommandError> {
    let Some(Argument::String(kind)) = context.get("entity") else {
        unreachable!("summon needs an entity type");
    };
    let kind = match kind.as_ref() {
        "lightning_bolt" | LIGHTNING => LIGHTNING,
        _ => game
            .summonable_name(kind)
            .ok_or_else(|| CommandError::new("commands.summon.failed"))?,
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
        Some(Argument::NbtCompound(nbt)) => {
            let mut data = nbt.clone();
            arguments::item_names(&mut data);
            Some(data)
        }
        _ => None,
    };
    if kind == LIGHTNING {
        Ok(game.strike(
            pos,
            nbt.as_ref().and_then(|n| n.bool("visual")).unwrap_or(false),
            None,
        ))
    } else {
        let slot = game.summon_command(kind, pos, nbt).map_err(|error| {
            CommandError::new(match error {
                SummonError::InvalidData => "commands.summon.failed",
                SummonError::DuplicateUuid => "commands.summon.failed.uuid",
            })
        })?;
        if slot.pool() == crate::entity::PEARLS {
            let owner = game.entities.fireball(slot).owner;
            let player = game
                .all_players()
                .find(|p| p.uuid.as_u128() == owner)
                .map(|p| p.entity_id);
            if let Some(id) = player {
                let pearl = game.entities.fireball_mut(slot);
                pearl.owner_id = id;
                pearl.player_pearl = true;
                game.views_changed = true;
            }
        }
        if context.get("nbt").is_none() {
            game.finalise_raider(slot);
        }
        Ok(game.entities.identity(slot).0)
    }
}
