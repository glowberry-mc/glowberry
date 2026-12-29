use super::*;
use crate::game::mobs::SummonError;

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
    let prefix = prefix.to_ascii_lowercase();
    game.summonable_types()
        .filter(|name| locate::fits(name, &prefix))
        .map(|name| Suggestion {
            text: name.into(),
            tooltip: Some(Text::translate(
                format!("entity.{}", name.replace(':', ".")),
                [],
            )),
        })
        .collect()
}

fn summon(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<i32, CommandError> {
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
    let slot = spawn(game, context, pos)?;
    let name = entity_display_name(game.world.board(), &game.entities, slot);
    feedback(
        game,
        source,
        Text::translate("commands.summon.success", [name.into()]),
    );
    Ok(1)
}

pub(super) fn spawn(
    game: &mut Game,
    context: &Context<'_>,
    pos: [f64; 3],
) -> Result<crate::entity::Slot, CommandError> {
    let Some(Argument::String(kind)) = context.get("entity") else {
        unreachable!("summon needs an entity type");
    };
    let kind = game.summonable_name(kind).ok_or_else(|| {
        CommandError::with_args("entity.not_summonable", [kind.to_string().into()], None)
    })?;
    const LIMITS: [f64; 3] = [30_000_000.0, 20_000_000.0, 30_000_000.0];
    if pos
        .iter()
        .zip(LIMITS)
        .any(|(&coordinate, limit)| !(-limit..limit).contains(&coordinate))
    {
        return Err(CommandError::new("commands.summon.invalidPosition"));
    }
    if let Some(ty) = glowberry_data::EntityTypeId::from_name(kind)
        .and_then(|id| game.world.mob_registry().get(id))
        && !ty.can_hatch(game.world.difficulty())
    {
        return Err(CommandError::new("commands.summon.failed.peaceful"));
    }
    let nbt = match context.get("nbt") {
        Some(Argument::NbtCompound(nbt)) => {
            let mut data = nbt.clone();
            arguments::item_names(&mut data);
            Some(data)
        }
        _ => None,
    };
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
    Ok(slot)
}

#[test]
fn peaceful_summon_rejects_before_inserting() {
    let (_dir, mut game, _packets) = crate::game::tests::joined_game();
    game.world
        .set_difficulty(glowberry_anvil::Difficulty::Peaceful);
    assert_eq!(probe_run(&mut game, "summon zombie 8 -60 8"), [None]);
    assert_eq!(probe_run(&mut game, "summon piglin 8 -60 8"), [Some(1)]);
    game.shutdown();
}
