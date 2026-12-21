//! World editing and environment commands: `setblock`, `fill`, `clone`,
//! `setworldspawn`, `spawnpoint`, `time`, `weather` and `gamerule`.

use glowberry_anvil::{RespawnPoint, RuleKind, RuleValue, VANILLA_RULES, gamerules, level::Spawn};
use glowberry_data::BlockState;
use glowberry_protocol::packets::block::BlockPos;

use super::*;
use crate::{
    block::{self, BlockWorld},
    block_entity::BlockEntityData,
    player_data::OVERWORLD,
    world::chunk::ChunkPos,
};

const PLAYERS: CommandArgument = CommandArgument::Entity {
    single: false,
    players_only: true,
};

pub(super) fn register(commands: &mut Dispatcher, has_feature: &dyn Fn(&str) -> bool) {
    let literal = Builder::literal;
    let argument = Builder::argument;

    commands.register(
        literal("setblock").requires(2).then(
            argument("pos", CommandArgument::BlockPos).then(
                argument("block", CommandArgument::BlockState)
                    .executes_world(setblock)
                    .then(literal("replace").executes_world(setblock))
                    .then(literal("destroy").executes_world(setblock))
                    .then(literal("keep").executes_world(setblock)),
            ),
        ),
    );

    commands.register(
        literal("fill").requires(2).then(
            argument("from", CommandArgument::BlockPos).then(
                argument("to", CommandArgument::BlockPos).then(
                    argument("block", CommandArgument::BlockState)
                        .executes_world(fill)
                        .then(
                            literal("replace").executes_world(fill).then(
                                argument("filter", CommandArgument::BlockPredicate)
                                    .executes_world(fill),
                            ),
                        )
                        .then(literal("keep").executes_world(fill))
                        .then(literal("hollow").executes_world(fill))
                        .then(literal("outline").executes_world(fill))
                        .then(literal("destroy").executes_world(fill)),
                ),
            ),
        ),
    );

    let clone_modes = |branch: Builder| {
        branch
            .executes_world(clone_blocks)
            .then(literal("normal").executes_world(clone_blocks))
            .then(literal("force").executes_world(clone_blocks))
            .then(literal("move").executes_world(clone_blocks))
    };
    commands.register(
        literal("clone").requires(2).then(
            argument("begin", CommandArgument::BlockPos).then(
                argument("end", CommandArgument::BlockPos).then(
                    argument("destination", CommandArgument::BlockPos)
                        .executes_world(clone_blocks)
                        .then(clone_modes(literal("replace")))
                        .then(clone_modes(literal("masked")))
                        .then(literal("filtered").then(clone_modes(argument(
                            "filter",
                            CommandArgument::BlockPredicate,
                        )))),
                ),
            ),
        ),
    );

    commands.register(
        literal("setworldspawn")
            .requires(2)
            .executes(setworldspawn)
            .then(
                argument("pos", CommandArgument::BlockPos)
                    .executes(setworldspawn)
                    .then(argument("rotation", CommandArgument::Rotation).executes(setworldspawn)),
            ),
    );

    commands.register(
        literal("spawnpoint").requires(2).executes(spawnpoint).then(
            argument("targets", PLAYERS)
                .suggests(suggest_entities)
                .executes(spawnpoint)
                .then(
                    argument("pos", CommandArgument::BlockPos)
                        .executes(spawnpoint)
                        .then(argument("rotation", CommandArgument::Rotation).executes(spawnpoint)),
                ),
        ),
    );

    commands.register(
        literal("time")
            .requires(2)
            .then(
                literal("set")
                    .then(literal("day").executes_world(time_set))
                    .then(literal("noon").executes_world(time_set))
                    .then(literal("night").executes_world(time_set))
                    .then(literal("midnight").executes_world(time_set))
                    .then(
                        argument("time", CommandArgument::Time { min: 0 }).executes_world(time_set),
                    ),
            )
            .then(literal("add").then(
                argument("time", CommandArgument::Time { min: i32::MIN }).executes_world(time_add),
            ))
            .then(
                literal("query")
                    .then(literal("gametime").executes(time_query))
                    .then(literal("day").executes(time_query))
                    .then(literal("time").executes(time_query)),
            ),
    );

    let weather_branch = |name: &'static str| {
        literal(name)
            .executes_world(weather)
            .then(argument("duration", CommandArgument::Time { min: 1 }).executes_world(weather))
    };
    commands.register(
        literal("weather")
            .requires(2)
            .then(weather_branch("clear"))
            .then(weather_branch("rain"))
            .then(weather_branch("thunder")),
    );

    let mut gamerule_root = literal("gamerule").requires(2);
    for rule in VANILLA_RULES {
        if !rule.enabled(has_feature) {
            continue;
        }
        let value_arg = match rule.kind {
            RuleKind::Bool(_) => CommandArgument::Bool,
            RuleKind::Int { min, max, .. } => CommandArgument::Integer {
                min: Some(min),
                max,
            },
        };
        for name in [rule.name, rule.id] {
            gamerule_root = gamerule_root.then(
                literal(name)
                    .executes(gamerule_query)
                    .then(argument("value", value_arg).executes_world(gamerule_set)),
            );
        }
    }
    commands.register(gamerule_root);
}

fn sender_block_pos(game: &Game, source: Sender) -> BlockPos {
    let p = source.origin(game).position();
    BlockPos::new(
        p[0].floor() as i32,
        p[1].floor() as i32,
        p[2].floor() as i32,
    )
}

pub(super) fn resolve_block_pos(
    game: &Game,
    source: impl Into<Sender>,
    context: &Context<'_>,
    name: &str,
) -> Option<BlockPos> {
    let Some(Argument::Position(coords)) = context.get(name) else {
        return None;
    };
    let source = source.into();
    let (pos, yaw, pitch) = source.location(game, context);
    let pos = match source {
        Sender::Branch(s) if coords.local => s.anchor(game),
        _ => pos,
    };
    Some(coords.block_pos(pos, yaw, pitch))
}

pub(super) fn check_pos_loaded(game: &Game, pos: BlockPos) -> Result<(), CommandError> {
    if !(game.world.min_y()..=game.world.max_y()).contains(&pos.y) {
        return Err(CommandError::new("argument.pos.outofworld"));
    }
    if game.world.loaded(ChunkPos::of_block(pos)).is_none() {
        return Err(CommandError::new("argument.pos.unloaded"));
    }
    Ok(())
}

pub(super) fn check_region_loaded(
    game: &Game,
    min: BlockPos,
    max: BlockPos,
) -> Result<(), CommandError> {
    if min.y < game.world.min_y() || max.y > game.world.max_y() {
        return Err(CommandError::new("argument.pos.outofworld"));
    }
    let min_cx = min.x >> 4;
    let max_cx = max.x >> 4;
    let min_cz = min.z >> 4;
    let max_cz = max.z >> 4;
    for cx in min_cx..=max_cx {
        for cz in min_cz..=max_cz {
            if game.world.loaded(ChunkPos { x: cx, z: cz }).is_none() {
                return Err(CommandError::new("argument.pos.unloaded"));
            }
        }
    }
    Ok(())
}

pub(super) fn bounding_box(a: BlockPos, b: BlockPos) -> (BlockPos, BlockPos) {
    (
        BlockPos::new(a.x.min(b.x), a.y.min(b.y), a.z.min(b.z)),
        BlockPos::new(a.x.max(b.x), a.y.max(b.y), a.z.max(b.z)),
    )
}

pub(super) fn box_volume(min: BlockPos, max: BlockPos) -> i64 {
    let dx = i64::from(max.x) - i64::from(min.x) + 1;
    let dy = i64::from(max.y) - i64::from(min.y) + 1;
    let dz = i64::from(max.z) - i64::from(min.z) + 1;
    dx.saturating_mul(dy).saturating_mul(dz)
}

fn setblock(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let pos = resolve_block_pos(game, source, context, "pos").expect("pos argument");
    let Some(&Argument::BlockState(state, ref nbt)) = context.get("block") else {
        unreachable!()
    };
    check_pos_loaded(game, pos)?;
    if context.has_literal("keep") && !game.world.block(pos).data().is_air() {
        return Err(CommandError::new("commands.setblock.failed"));
    }
    // `destroy` behaves as `replace` until item drops exist.
    let changed = {
        let mut level = BlockWorld::new(&mut game.world, &game.rules, &mut game.changes);
        let changed = level.set_block(pos, state, block::flags::DEFAULT);
        let effects = level.effects;
        game.apply_effects(effects);
        changed
    };
    // Block entity data only lands on a block that has one.
    let kind = state.block().data().block_entity_type();
    let stored = match (nbt, kind) {
        (Some(data), Some(kind)) => {
            let mut data = data.clone();
            data.insert("id", kind.name());
            data.insert("x", pos.x);
            data.insert("y", pos.y);
            data.insert("z", pos.z);
            let mut entity = BlockEntityData::from_nbt(data);
            writing::resolve_block(game, pos, &mut entity);
            game.world.set_block_entity(pos, entity);
            if !changed {
                game.send_block_entity(pos);
            }
            true
        }
        _ => false,
    };
    if !changed && !stored {
        return Err(CommandError::new("commands.setblock.failed"));
    }
    feedback(
        game,
        source,
        Text::translate(
            "commands.setblock.success",
            [pos.x.into(), pos.y.into(), pos.z.into()],
        ),
    );
    Ok(())
}

fn fill(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let from = resolve_block_pos(game, source, context, "from").expect("from argument");
    let to = resolve_block_pos(game, source, context, "to").expect("to argument");
    let Some(&Argument::BlockState(block_state, _)) = context.get("block") else {
        unreachable!()
    };
    let (min, max) = bounding_box(from, to);
    let volume = box_volume(min, max);
    let limit = game.world.game_rules().max_block_modifications();
    if volume > i64::from(limit) {
        return Err(CommandError::with_args(
            "commands.fill.toobig",
            [
                limit.into(),
                (volume.min(i64::from(i32::MAX)) as i32).into(),
            ],
            None,
        ));
    }
    check_region_loaded(game, min, max)?;

    let filter = match context.get("filter") {
        Some(Argument::BlockPredicate(predicate)) => Some(predicate),
        _ => None,
    };
    let keep = context.has_literal("keep");
    let hollow = context.has_literal("hollow");
    let outline = context.has_literal("outline");

    let mut changed = 0i32;
    {
        let mut level = BlockWorld::new(&mut game.world, &game.rules, &mut game.changes);
        for y in min.y..=max.y {
            let on_y_edge = y == min.y || y == max.y;
            for z in min.z..=max.z {
                let on_z_edge = z == min.z || z == max.z;
                for x in min.x..=max.x {
                    let pos = BlockPos::new(x, y, z);
                    let on_shell = on_y_edge || on_z_edge || x == min.x || x == max.x;
                    let target = if hollow {
                        if on_shell {
                            block_state
                        } else {
                            BlockState::AIR
                        }
                    } else if outline {
                        if !on_shell {
                            continue;
                        }
                        block_state
                    } else if keep {
                        if !level.block(pos).data().is_air() {
                            continue;
                        }
                        block_state
                    } else if let Some(filter) = filter {
                        if !filter.matches(level.block(pos)) {
                            continue;
                        }
                        block_state
                    } else {
                        block_state
                    };
                    if level.set_block(
                        pos,
                        target,
                        block::flags::DEFAULT | block::flags::NO_RESHAPE,
                    ) {
                        changed += 1;
                    }
                }
            }
        }
        let effects = level.effects;
        game.apply_effects(effects);
    }
    if changed == 0 {
        return Err(CommandError::new("commands.fill.failed"));
    }
    context.result.set(Some(changed));
    feedback(
        game,
        source,
        Text::translate("commands.fill.success", [changed.into()]),
    );
    Ok(())
}

fn clone_blocks(
    game: &mut Game,
    source: Sender,
    context: &Context<'_>,
) -> Result<(), CommandError> {
    let begin = resolve_block_pos(game, source, context, "begin").expect("begin argument");
    let end = resolve_block_pos(game, source, context, "end").expect("end argument");
    let dest =
        resolve_block_pos(game, source, context, "destination").expect("destination argument");

    let (src_min, src_max) = bounding_box(begin, end);
    let size = BlockPos::new(
        src_max.x - src_min.x,
        src_max.y - src_min.y,
        src_max.z - src_min.z,
    );
    let dst_min = dest;
    let dst_max = BlockPos::new(dest.x + size.x, dest.y + size.y, dest.z + size.z);

    let force = context.has_literal("force");
    let move_mode = context.has_literal("move");
    let overlaps = src_min.x <= dst_max.x
        && src_max.x >= dst_min.x
        && src_min.y <= dst_max.y
        && src_max.y >= dst_min.y
        && src_min.z <= dst_max.z
        && src_max.z >= dst_min.z;
    if overlaps && !force && !move_mode {
        return Err(CommandError::new("commands.clone.overlap"));
    }

    let volume = box_volume(src_min, src_max);
    let limit = game.world.game_rules().max_block_modifications();
    if volume > i64::from(limit) {
        return Err(CommandError::with_args(
            "commands.clone.toobig",
            [
                limit.into(),
                (volume.min(i64::from(i32::MAX)) as i32).into(),
            ],
            None,
        ));
    }
    check_region_loaded(game, src_min, src_max)?;
    check_region_loaded(game, dst_min, dst_max)?;

    let masked = context.has_literal("masked");
    let filter = match context.get("filter") {
        Some(Argument::BlockPredicate(predicate)) => Some(predicate),
        _ => None,
    };

    let mut copies = Vec::new();
    let offset = [
        dst_min.x - src_min.x,
        dst_min.y - src_min.y,
        dst_min.z - src_min.z,
    ];
    for y in src_min.y..=src_max.y {
        for z in src_min.z..=src_max.z {
            for x in src_min.x..=src_max.x {
                let from = BlockPos::new(x, y, z);
                let state = game.world.block(from);
                if masked && state.data().is_air() {
                    continue;
                }
                if let Some(filter) = filter
                    && !filter.matches(state)
                {
                    continue;
                }
                let to = BlockPos::new(x + offset[0], y + offset[1], z + offset[2]);
                copies.push((from, to, state));
            }
        }
    }

    let mut changed = 0i32;
    {
        let mut level = BlockWorld::new(&mut game.world, &game.rules, &mut game.changes);
        if move_mode {
            for &(from, _, _) in &copies {
                level.set_block(
                    from,
                    BlockState::AIR,
                    block::flags::DEFAULT | block::flags::NO_RESHAPE,
                );
            }
        }
        for &(_, to, state) in &copies {
            if level.set_block(to, state, block::flags::DEFAULT | block::flags::NO_RESHAPE) {
                changed += 1;
            }
        }
        let effects = level.effects;
        game.apply_effects(effects);
    }
    if changed == 0 {
        return Err(CommandError::new("commands.clone.failed"));
    }
    context.result.set(Some(changed));
    feedback(
        game,
        source,
        Text::translate("commands.clone.success", [changed.into()]),
    );
    Ok(())
}

fn setworldspawn(
    game: &mut Game,
    source: Sender,
    context: &Context<'_>,
) -> Result<(), CommandError> {
    let pos = resolve_block_pos(game, source, context, "pos")
        .unwrap_or_else(|| sender_block_pos(game, source));
    if !(game.world.min_y()..=game.world.max_y()).contains(&pos.y) {
        return Err(CommandError::new("argument.pos.outofbounds"));
    }
    let [yaw, pitch] = match context.get("rotation") {
        Some(Argument::Rotation(rot)) => {
            let (_, yaw, pitch) = source.location(game, context);
            rot.rotation([yaw, pitch])
        }
        _ => [0.0, 0.0],
    };
    let spawn = Spawn {
        pos: [pos.x, pos.y, pos.z],
        yaw,
        pitch,
    };
    game.world.set_spawn(spawn);
    game.spawn = [
        f64::from(pos.x) + 0.5,
        f64::from(pos.y),
        f64::from(pos.z) + 0.5,
    ];
    game.broadcast(&play::SetDefaultSpawnPosition {
        dimension: OVERWORLD,
        pos,
        yaw,
        pitch,
    });
    feedback(
        game,
        source,
        Text::translate(
            "commands.setworldspawn.success.new",
            [
                pos.x.into(),
                pos.y.into(),
                pos.z.into(),
                format!("{yaw}").into(),
                format!("{pitch}").into(),
                OVERWORLD.to_owned().into(),
            ],
        ),
    );
    Ok(())
}

fn spawnpoint(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let targets = match context.get("targets") {
        Some(Argument::Entity(selector, _)) => {
            let found = selector.select(game, source);
            if found.is_empty() {
                return Err(CommandError::new("argument.entity.notfound.player"));
            }
            found
        }
        _ => vec![source.player()?],
    };
    let pos = resolve_block_pos(game, source, context, "pos")
        .unwrap_or_else(|| sender_block_pos(game, source));
    if !(game.world.min_y()..=game.world.max_y()).contains(&pos.y) {
        return Err(CommandError::new("argument.pos.outofbounds"));
    }
    let [yaw, pitch] = match context.get("rotation") {
        Some(Argument::Rotation(rot)) => {
            let (_, yaw, pitch) = source.location(game, context);
            rot.rotation([yaw, pitch])
        }
        _ => [0.0, 0.0],
    };
    let dimension = game.world.dimension().id();
    let point = RespawnPoint {
        pos: [pos.x, pos.y, pos.z],
        yaw,
        pitch,
        dimension: dimension.to_owned(),
        forced: true,
    };
    for &index in &targets {
        if let Some(data) = game.players[index].data.as_mut() {
            data.set_respawn(Some(&point));
        }
    }
    let response = if targets.len() == 1 {
        let who = display_name(game.world.board(), &game.players[targets[0]]);
        Text::translate(
            "commands.spawnpoint.success.single.new",
            [
                pos.x.into(),
                pos.y.into(),
                pos.z.into(),
                format!("{yaw}").into(),
                format!("{pitch}").into(),
                dimension.to_owned().into(),
                who.into(),
            ],
        )
    } else {
        Text::translate(
            "commands.spawnpoint.success.multiple.new",
            [
                pos.x.into(),
                pos.y.into(),
                pos.z.into(),
                format!("{yaw}").into(),
                format!("{pitch}").into(),
                dimension.to_owned().into(),
                (targets.len() as i32).into(),
            ],
        )
    };
    feedback(game, source, response);
    Ok(())
}

const OVERWORLD_CLOCK: &str = "minecraft:overworld";
const DAY_PERIOD: i64 = 24_000;

fn time_set(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    if let Some(&Argument::Int(ticks)) = context.get("time") {
        let target = i64::from(ticks);
        if game.world.day_time() == target {
            return Err(CommandError::with_args(
                "commands.time.set.already_at_time",
                [OVERWORLD_CLOCK.into(), ticks.into()],
                None,
            ));
        }
        game.world.set_day_time(target);
        game.broadcast_time();
        context.result.set(Some(ticks));
        feedback(
            game,
            source,
            Text::translate(
                "commands.time.set.absolute",
                [OVERWORLD_CLOCK.into(), ticks.into()],
            ),
        );
        return Ok(());
    }
    let (marker, offset) = if context.has_literal("day") {
        ("minecraft:day", 1_000)
    } else if context.has_literal("noon") {
        ("minecraft:noon", 6_000)
    } else if context.has_literal("night") {
        ("minecraft:night", 13_000)
    } else if context.has_literal("midnight") {
        ("minecraft:midnight", 18_000)
    } else {
        unreachable!()
    };
    let current = game.world.day_time();
    let rem = current.rem_euclid(DAY_PERIOD);
    if rem == offset {
        return Err(CommandError::with_args(
            "commands.time.set.already_at_time_marker",
            [OVERWORLD_CLOCK.into(), marker.into()],
            None,
        ));
    }
    let advance = (offset - rem).rem_euclid(DAY_PERIOD);
    let next = current.saturating_add(advance);
    game.world.set_day_time(next);
    game.broadcast_time();
    context
        .result
        .set(Some((next % i64::from(i32::MAX)) as i32));
    feedback(
        game,
        source,
        Text::translate(
            "commands.time.set.time_marker",
            [OVERWORLD_CLOCK.into(), marker.into()],
        ),
    );
    Ok(())
}

fn time_add(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let Some(&Argument::Int(delta)) = context.get("time") else {
        unreachable!()
    };
    game.world.add_day_time(i64::from(delta));
    game.broadcast_time();
    let current = game.world.day_time();
    context
        .result
        .set(Some((current % i64::from(i32::MAX)) as i32));
    feedback(
        game,
        source,
        Text::translate(
            "commands.time.set.absolute",
            [OVERWORLD_CLOCK.into(), current.into()],
        ),
    );
    Ok(())
}

fn time_query(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let (response, result) = if context.has_literal("gametime") {
        let raw = game.world.game_time();
        (
            Text::translate("commands.time.query.gametime", [raw.into()]),
            (raw % i64::from(i32::MAX)) as i32,
        )
    } else if context.has_literal("day") {
        let raw = game.world.day_time().rem_euclid(DAY_PERIOD);
        (
            Text::translate(
                "commands.time.query.timeline",
                ["minecraft:day".into(), raw.into()],
            ),
            raw as i32,
        )
    } else {
        // `time query time`. The root literal is also `time`, so this is
        // the branch left over rather than one matched by name.
        let raw = game.world.day_time();
        (
            Text::translate(
                "commands.time.query.absolute",
                [OVERWORLD_CLOCK.into(), raw.into()],
            ),
            (raw % i64::from(i32::MAX)) as i32,
        )
    };
    context.result.set(Some(result));
    source.reply(game, response);
    Ok(())
}

fn weather(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let explicit = match context.get("duration") {
        Some(&Argument::Int(ticks)) => Some(ticks),
        _ => None,
    };
    let rand_ticks = |min: i32, max: i32| {
        let span = (max - min).max(1) as u64;
        min + (crate::host::entropy().unwrap_or(0) % span) as i32
    };
    let key = if context.has_literal("rain") {
        let duration = explicit.unwrap_or_else(|| rand_ticks(12_000, 24_000));
        game.world.set_weather(0, duration, true, false);
        "commands.weather.set.rain"
    } else if context.has_literal("thunder") {
        let duration = explicit.unwrap_or_else(|| rand_ticks(3_600, 15_600));
        game.world.set_weather(0, duration, true, true);
        "commands.weather.set.thunder"
    } else {
        let duration = explicit.unwrap_or_else(|| rand_ticks(12_000, 180_000));
        game.world.set_weather(duration, 0, false, false);
        "commands.weather.set.clear"
    };
    feedback(game, source, Text::translate(key, []));
    Ok(())
}

fn matched_rule(context: &Context<'_>) -> &'static glowberry_anvil::RuleDef {
    context
        .literals
        .iter()
        .find_map(|name| gamerules::find_rule(name))
        .expect("gamerule literal matched")
}

fn gamerule_query(
    game: &mut Game,
    source: Sender,
    context: &Context<'_>,
) -> Result<(), CommandError> {
    let rule = matched_rule(context);
    let value = game.world.game_rules().get(rule);
    context.result.set(Some(value.as_result()));
    source.reply(
        game,
        Text::translate(
            "commands.gamerule.query",
            [rule.name.to_owned().into(), value.to_string().into()],
        ),
    );
    Ok(())
}

fn gamerule_set(
    game: &mut Game,
    source: Sender,
    context: &Context<'_>,
) -> Result<(), CommandError> {
    let rule = matched_rule(context);
    let value = match context.get("value") {
        Some(&Argument::Bool(v)) => RuleValue::Bool(v),
        Some(&Argument::Int(v)) => RuleValue::Int(v),
        _ => unreachable!(),
    };
    if game.world.game_rules().get(rule) == value {
        return Err(CommandError::with_args(
            "commands.gamerule.not_set",
            [rule.name.to_owned().into(), value.to_string().into()],
            None,
        ));
    }
    game.apply_game_rule(rule, value);
    context.result.set(Some(value.as_result()));
    feedback(
        game,
        source,
        Text::translate(
            "commands.gamerule.set",
            [rule.name.to_owned().into(), value.to_string().into()],
        ),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use glowberry_data::packets::play::clientbound;
    use glowberry_protocol::{
        Reader,
        nbt::{Limits, read_network_slice},
    };
    use uuid::Uuid;

    use super::*;
    use crate::{
        game::{
            Joining,
            entity_chunks::tests::{TestWorld, open_game},
        },
        net::play_channel,
    };

    /// Each `time query` form answers with its own value, as vanilla does.
    #[test]
    fn time_query_reports_each_form() {
        let dir = TestWorld(
            std::env::temp_dir().join(format!("glowberry-time-query-{}", Uuid::new_v4())),
        );
        let mut game = open_game(&dir.0);
        let uuid = Uuid::new_v4();
        game.shared.admin.write().unwrap().op(uuid, "Clock".into());
        let (out, mut packets) = play_channel();
        game.join(
            Joining {
                conn: 1,
                ip: std::net::Ipv4Addr::LOCALHOST.into(),
                uuid,
                name: "Clock".into(),
                properties: Vec::new(),
                client: Default::default(),
                out,
            },
            Ok(None),
        );
        game.world.set_day_time(25_000);
        for (form, expected_key, expected_val) in [
            ("day", "commands.time.query.timeline", 1_000i64),
            ("time", "commands.time.query.absolute", 25_000i64),
        ] {
            while packets.try_recv().is_ok() {}
            execute(&mut game, 0, &format!("time query {form}"));
            let mut answers = Vec::new();
            while let Ok(packet) = packets.try_recv() {
                let mut reader = Reader::new(&packet);
                if reader.varint().unwrap() == clientbound::SYSTEM_CHAT {
                    let mut payload = reader.bytes(reader.remaining()).unwrap();
                    let message = read_network_slice(&mut payload, Limits::network()).unwrap();
                    let message = message.as_compound().unwrap();
                    assert_eq!(message.str("translate"), Some(expected_key));
                    let arg = &message.list("with").unwrap()[1];
                    let val = arg
                        .as_compound()
                        .and_then(|c| c.get(""))
                        .unwrap_or(arg)
                        .as_long();
                    answers.push(val);
                }
            }
            assert_eq!(answers, [Some(expected_val)], "time query {form}");
        }
        game.world.set_day_time(0);
        // Repeating the current tick fails with already_at_time.
        while packets.try_recv().is_ok() {}
        execute(&mut game, 0, "time set 0");
        let err = packets
            .try_recv()
            .ok()
            .and_then(|p| {
                let mut r = Reader::new(&p);
                (r.varint().ok()? == clientbound::SYSTEM_CHAT).then(|| {
                    let mut body = r.bytes(r.remaining()).unwrap();
                    read_network_slice(&mut body, Limits::network()).unwrap()
                })
            })
            .unwrap();
        let inner = err.as_compound().unwrap().list("extra").unwrap()[0]
            .as_compound()
            .unwrap();
        assert_eq!(
            inner.str("translate"),
            Some("commands.time.set.already_at_time")
        );

        // `time set day` from 18000 advances to the next day (25000).
        game.world.set_day_time(18_000);
        execute(&mut game, 0, "time set day");
        assert_eq!(game.world.day_time(), 25_000);
        // Repeating `time set day` at 25000 (25000 % 24000 == 1000) fails.
        while packets.try_recv().is_ok() {}
        execute(&mut game, 0, "time set day");
        let err = packets
            .try_recv()
            .ok()
            .and_then(|p| {
                let mut r = Reader::new(&p);
                (r.varint().ok()? == clientbound::SYSTEM_CHAT).then(|| {
                    let mut body = r.bytes(r.remaining()).unwrap();
                    read_network_slice(&mut body, Limits::network()).unwrap()
                })
            })
            .unwrap();
        let inner = err.as_compound().unwrap().list("extra").unwrap()[0]
            .as_compound()
            .unwrap();
        assert_eq!(
            inner.str("translate"),
            Some("commands.time.set.already_at_time_marker")
        );
        game.world.shutdown();
    }
}
