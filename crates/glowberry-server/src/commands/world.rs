//! World editing and environment commands: `setblock`, `fill`, `clone`,
//! `setworldspawn`, `spawnpoint`, `time`, `weather` and `gamerule`.

use glowberry_anvil::{RespawnPoint, RuleKind, RuleValue, VANILLA_RULES, gamerules, level::Spawn};
use glowberry_data::BlockState;
use glowberry_protocol::packets::block::BlockPos;

use glowberry_block_updates::scheduled::TickStorage;

use super::*;
use crate::{
    block::{self, BlockWorld},
    block_entity::BlockEntityData,
    player_data::OVERWORLD,
    world::{chunk::ChunkPos, scheduled::Kind},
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

    register_time(commands);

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

fn register_time(commands: &mut Dispatcher) {
    let literal = Builder::literal;
    let argument = Builder::argument;
    let time_subcommands = |with_gametime: bool| {
        let mut query = literal("query")
            .then(literal("time").executes(time_query))
            .then(
                argument("timeline", CommandArgument::Resource("minecraft:timeline"))
                    .suggests(suggest_timelines)
                    .executes(time_query)
                    .then(literal("repetition").executes(time_query)),
            );
        if with_gametime {
            query = query.then(literal("gametime").executes(time_query));
        }
        [
            literal("set")
                .then(argument("time", CommandArgument::Time { min: 0 }).executes_world(time_set))
                .then(
                    argument("timemarker", CommandArgument::ResourceId)
                        .suggests(suggest_time_markers)
                        .executes_world(time_set),
                ),
            literal("add").then(
                argument("time", CommandArgument::Time { min: i32::MIN }).executes_world(time_add),
            ),
            literal("pause").executes_world(time_pause),
            literal("resume").executes_world(time_resume),
            literal("rate").then(
                argument(
                    "rate",
                    CommandArgument::Float {
                        min: Some(1e-5),
                        max: Some(1000.0),
                    },
                )
                .executes_world(time_rate),
            ),
            query,
        ]
    };
    let mut time_root = literal("time").requires(2);
    for branch in time_subcommands(true) {
        time_root = time_root.then(branch);
    }
    let mut of_clock = argument("clock", CommandArgument::Resource("minecraft:world_clock"));
    for branch in time_subcommands(false) {
        of_clock = of_clock.then(branch);
    }
    commands.register(time_root.then(literal("of").then(of_clock)));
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
    let (pos, yaw, pitch) = source.location(game);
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

/// Gives a block that was just put down its block entity data, if its kind
/// has any.
fn furnish(game: &mut Game, pos: BlockPos, data: Box<glowberry_nbt::Compound>) -> bool {
    game.world.running_commands.retain(|(at, _)| *at != pos);
    store_data(game, pos, data, &glowberry_nbt::Compound::new())
}

/// Rewrites the block entity data of the block at `pos`, if its kind has any.
/// Gives a block what a command says it holds, which was `before`.
pub(super) fn store_data(
    game: &mut Game,
    pos: BlockPos,
    mut data: Box<glowberry_nbt::Compound>,
    before: &glowberry_nbt::Compound,
) -> bool {
    let Some(kind) = game.world.block(pos).block().data().block_entity_type() else {
        return false;
    };
    if let Some(name) = data.get("CustomName")
        && before.get("CustomName") != Some(name)
        && resolve_words(game, Origin::Block(pos), name.clone()).is_none()
    {
        data.remove("CustomName");
    }
    crate::block_entity::tidy(&mut data, before);
    data.insert("id", kind.name());
    data.insert("x", pos.x);
    data.insert("y", pos.y);
    data.insert("z", pos.z);
    let mut entity = BlockEntityData::from_nbt(data);
    writing::resolve_block(game, pos, &mut entity);
    let was_auto = game.is_always_active(pos);
    game.world.rewrite_block_entity(pos, entity);
    game.command_block_rewritten(pos, was_auto);
    true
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
    let changed = {
        let mut level = BlockWorld::new(&mut game.world, &game.rules, &mut game.changes);
        let destroyed = context.has_literal("destroy") && !level.block(pos).data().is_air();
        if destroyed {
            level.break_unsupported(pos);
        }
        let changed = level.set_block(pos, state, block::flags::DEFAULT);
        let effects = level.effects;
        game.apply_effects(effects);
        changed || destroyed
    };
    let stored = nbt
        .as_ref()
        .is_some_and(|data| furnish(game, pos, data.clone()));
    if stored && !changed {
        // The block is still the same one, so nothing else says what it holds.
        game.edit_blocks(|level| block::redstone::notify_comparators(level, pos));
        game.send_block_entity(pos);
    }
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
    let Some(&Argument::BlockState(block_state, ref nbt)) = context.get("block") else {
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
    let destroy = context.has_literal("destroy");
    let mut furnished = Vec::new();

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
                    let destroyed = destroy && !level.block(pos).data().is_air();
                    if destroyed {
                        level.break_unsupported(pos);
                    }
                    if level.set_block(
                        pos,
                        target,
                        block::flags::DEFAULT | block::flags::NO_RESHAPE,
                    ) || destroyed
                    {
                        changed += 1;
                    }
                    if target == block_state && nbt.is_some() {
                        furnished.push(pos);
                    }
                }
            }
        }
        let effects = level.effects;
        game.apply_effects(effects);
    }
    if let Some(nbt) = nbt {
        for pos in furnished {
            furnish(game, pos, nbt.clone());
        }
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

/// The block and fluid ticks waiting inside a box, which a clone takes
/// along, in the order they were asked for.
fn pending_ticks(game: &Game, min: BlockPos, max: BlockPos) -> Vec<(Kind, BlockPos, u16, u32, i8)> {
    let now = game.world.game_time();
    let mut found = Vec::new();
    for x in min.x >> 4..=max.x >> 4 {
        for z in min.z >> 4..=max.z >> 4 {
            let at = ChunkPos { x, z };
            let Some(ticks) = game.world.ticks(at) else {
                continue;
            };
            for kind in [Kind::Block, Kind::Fluid] {
                ticks.for_each_pending(kind, at, now, |id, pos, delay, priority| {
                    if (min.x..=max.x).contains(&pos.x)
                        && (min.y..=max.y).contains(&pos.y)
                        && (min.z..=max.z).contains(&pos.z)
                    {
                        found.push((kind, pos, id, delay.max(0) as u32, priority));
                    }
                });
            }
        }
    }
    found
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
                let data = game
                    .world
                    .block_entity(from)
                    .map(|entity| Box::new(entity.data.save_nbt(from, game.world.game_time())));
                copies.push((from, to, state, data));
            }
        }
    }
    let ticks = pending_ticks(game, src_min, src_max);

    let mut changed = 0i32;
    {
        let mut level = BlockWorld::new(&mut game.world, &game.rules, &mut game.changes);
        if move_mode {
            for &(from, ..) in &copies {
                level.set_block(
                    from,
                    BlockState::AIR,
                    block::flags::DEFAULT | block::flags::NO_RESHAPE,
                );
            }
        }
        for &(_, to, state, _) in &copies {
            if level.set_block(to, state, block::flags::DEFAULT | block::flags::NO_RESHAPE) {
                changed += 1;
            }
        }
        let effects = level.effects;
        game.apply_effects(effects);
    }
    for (_, to, _, data) in copies {
        if let Some(data) = data {
            furnish(game, to, data);
            game.send_block_entity(to);
        }
    }
    for (kind, pos, id, delay, priority) in ticks {
        let to = BlockPos::new(pos.x + offset[0], pos.y + offset[1], pos.z + offset[2]);
        game.world.schedule_tick(kind, to, id, delay, priority);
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
            let (_, yaw, pitch) = source.location(game);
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
            let (_, yaw, pitch) = source.location(game);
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

fn suggest_time_markers(game: &Game, _source: usize, prefix: &str) -> Vec<Suggestion> {
    let Some(clock_id) = game.dimension().default_clock_id() else {
        return Vec::new();
    };
    let prefix = prefix.to_ascii_lowercase();
    glowberry_data::command_time_markers(clock_id)
        .filter(|key| {
            key.starts_with(&prefix)
                || key
                    .strip_prefix("minecraft:")
                    .is_some_and(|p| p.starts_with(&prefix))
        })
        .map(suggestion)
        .collect()
}

fn suggest_timelines(game: &Game, _source: usize, prefix: &str) -> Vec<Suggestion> {
    let Some(clock_id) = game.dimension().default_clock_id() else {
        return Vec::new();
    };
    let prefix = prefix.to_ascii_lowercase();
    glowberry_data::clock_timelines(clock_id)
        .filter(|key| {
            key.starts_with(&prefix)
                || key
                    .strip_prefix("minecraft:")
                    .is_some_and(|p| p.starts_with(&prefix))
        })
        .map(suggestion)
        .collect()
}

fn resolve_clock(game: &Game, context: &Context<'_>) -> Result<(u32, &'static str), CommandError> {
    let clocks = glowberry_data::world_clocks();
    if let Some(Argument::String(clock_id)) = context.get("clock") {
        let id = glowberry_data::world_clock_id(clock_id).expect("validated world clock");
        return Ok((id, clocks[id as usize]));
    }
    let Some(id) = game.dimension().default_clock_id() else {
        return Err(CommandError::with_args(
            "commands.time.no_default_clock",
            [game.dimension().id().into()],
            None,
        ));
    };
    Ok((id, clocks[id as usize]))
}

fn time_set(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let (clock_id, clock_name) = resolve_clock(game, context)?;
    if let Some(&Argument::Int(ticks)) = context.get("time") {
        let target = i64::from(ticks);
        if game.world.clock(clock_id).total_ticks == target {
            return Err(CommandError::with_args(
                "commands.time.set.already_at_time",
                [clock_name.into(), ticks.into()],
                None,
            ));
        }
        game.world.set_clock_ticks(clock_id, target);
        game.broadcast_clock(clock_id);
        context.result.set(Some(ticks));
        feedback(
            game,
            source,
            Text::translate(
                "commands.time.set.absolute",
                [clock_name.into(), ticks.into()],
            ),
        );
        return Ok(());
    }
    let Some(Argument::String(raw_marker)) = context.get("timemarker") else {
        unreachable!()
    };
    let marker_id = arguments::normalise_id(raw_marker);
    let Some(marker) = glowberry_data::find_time_marker(clock_id, &marker_id) else {
        // Vanilla resends the unchanged clock whenever a marker set fails.
        game.broadcast_clock(clock_id);
        return Err(CommandError::with_args(
            "commands.time.no_time_marker_found",
            [marker_id.into_owned().into(), clock_name.into()],
            None,
        ));
    };
    let current = game.world.clock(clock_id).total_ticks;
    let next = if let Some(period) = marker.period_ticks {
        let period = i64::from(period);
        let offset = i64::from(marker.ticks);
        let rem = current.rem_euclid(period);
        if rem == offset {
            game.broadcast_clock(clock_id);
            return Err(CommandError::with_args(
                "commands.time.set.already_at_time_marker",
                [clock_name.into(), marker.id.into()],
                None,
            ));
        }
        let advance = (offset - rem).rem_euclid(period);
        current.saturating_add(advance)
    } else {
        let target = i64::from(marker.ticks);
        if current == target {
            game.broadcast_clock(clock_id);
            return Err(CommandError::with_args(
                "commands.time.set.already_at_time_marker",
                [clock_name.into(), marker.id.into()],
                None,
            ));
        }
        target
    };
    game.world.set_clock_ticks(clock_id, next);
    game.broadcast_clock(clock_id);
    context
        .result
        .set(Some((next % i64::from(i32::MAX)) as i32));
    feedback(
        game,
        source,
        Text::translate(
            "commands.time.set.time_marker",
            [clock_name.into(), marker.id.into()],
        ),
    );
    Ok(())
}

fn time_add(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let (clock_id, clock_name) = resolve_clock(game, context)?;
    let Some(&Argument::Int(delta)) = context.get("time") else {
        unreachable!()
    };
    let current = game.world.add_clock_ticks(clock_id, i64::from(delta));
    game.broadcast_clock(clock_id);
    context
        .result
        .set(Some((current % i64::from(i32::MAX)) as i32));
    feedback(
        game,
        source,
        Text::translate(
            "commands.time.set.absolute",
            [clock_name.into(), current.into()],
        ),
    );
    Ok(())
}

fn time_pause(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let (clock_id, clock_name) = resolve_clock(game, context)?;
    if !game.world.set_clock_paused(clock_id, true) {
        return Err(CommandError::with_args(
            "commands.time.pause.already_paused",
            [clock_name.into()],
            None,
        ));
    }
    game.broadcast_clock(clock_id);
    context.result.set(Some(1));
    feedback(
        game,
        source,
        Text::translate("commands.time.pause", [clock_name.into()]),
    );
    Ok(())
}

fn time_resume(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let (clock_id, clock_name) = resolve_clock(game, context)?;
    if !game.world.set_clock_paused(clock_id, false) {
        return Err(CommandError::with_args(
            "commands.time.pause.already_running",
            [clock_name.into()],
            None,
        ));
    }
    game.broadcast_clock(clock_id);
    context.result.set(Some(1));
    feedback(
        game,
        source,
        Text::translate("commands.time.resume", [clock_name.into()]),
    );
    Ok(())
}

fn time_rate(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let (clock_id, clock_name) = resolve_clock(game, context)?;
    let Some(&Argument::Float(rate)) = context.get("rate") else {
        unreachable!()
    };
    if !game.world.set_clock_rate(clock_id, rate) {
        return Err(CommandError::with_args(
            "commands.time.rate.already_same",
            [clock_name.into(), rate.into()],
            None,
        ));
    }
    game.broadcast_clock(clock_id);
    context.result.set(Some(1));
    feedback(
        game,
        source,
        Text::translate("commands.time.rate", [clock_name.into(), rate.into()]),
    );
    Ok(())
}

fn time_query(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    if context.has_literal("gametime") {
        let raw = game.world.game_time();
        context.result.set(Some((raw % i64::from(i32::MAX)) as i32));
        source.reply(
            game,
            Text::translate("commands.time.query.gametime", [raw.into()]),
        );
        return Ok(());
    }
    let (clock_id, clock_name) = resolve_clock(game, context)?;
    let total = game.world.clock(clock_id).total_ticks;
    let (response, result) = if let Some(Argument::String(timeline_id)) = context.get("timeline") {
        let timeline = glowberry_data::timeline(timeline_id).expect("validated timeline");
        if timeline.clock_id != clock_id {
            return Err(CommandError::with_args(
                "commands.time.wrong_timeline_for_clock",
                [timeline.id.into(), clock_name.into()],
                None,
            ));
        }
        if context.has_literal("repetition") {
            let reps = timeline
                .period_ticks
                .map_or(0, |p| total.div_euclid(i64::from(p)));
            (
                Text::translate(
                    "commands.time.query.timeline.repetitions",
                    [timeline.id.into(), reps.into()],
                ),
                (reps % i64::from(i32::MAX)) as i32,
            )
        } else {
            let val = timeline
                .period_ticks
                .map_or(total, |p| total.rem_euclid(i64::from(p)));
            (
                Text::translate(
                    "commands.time.query.timeline",
                    [timeline.id.into(), val.into()],
                ),
                (val % i64::from(i32::MAX)) as i32,
            )
        }
    } else {
        (
            Text::translate(
                "commands.time.query.absolute",
                [clock_name.into(), total.into()],
            ),
            (total % i64::from(i32::MAX)) as i32,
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
        // The failed marker set resends the unchanged clock before the error.
        let err = std::iter::from_fn(|| packets.try_recv().ok())
            .find_map(|p| {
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

    fn decode_hex(hex: &str) -> Vec<u8> {
        hex.as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect()
    }

    fn read_varlong(r: &mut Reader<'_>) -> i64 {
        let mut value = 0u64;
        let mut shift = 0u32;
        loop {
            let byte = r.u8().unwrap();
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return value as i64;
            }
            shift += 7;
        }
    }

    type ClockUpdate = (i32, i64, f32, f32);
    type SetTimePacket = (i64, Vec<ClockUpdate>);

    fn decode_set_time(body: &[u8]) -> SetTimePacket {
        let mut r = Reader::new(body);
        let game_time = r.i64().unwrap();
        let count = r.varint().unwrap() as usize;
        let mut clocks = Vec::with_capacity(count);
        for _ in 0..count {
            let id = r.varint().unwrap();
            let ticks = read_varlong(&mut r);
            let partial = r.f32().unwrap();
            let rate = r.f32().unwrap();
            clocks.push((id, ticks, partial, rate));
        }
        assert_eq!(r.remaining(), 0);
        (game_time, clocks)
    }

    fn drain_packets(
        rx: &mut crate::net::OutboundReceiver,
    ) -> (Vec<glowberry_nbt::Tag>, Vec<SetTimePacket>) {
        let mut chat = Vec::new();
        let mut times = Vec::new();
        while let Ok(packet) = rx.try_recv() {
            let mut r = Reader::new(&packet);
            match r.varint().unwrap() {
                clientbound::SYSTEM_CHAT => {
                    let mut payload = r.bytes(r.remaining()).unwrap();
                    chat.push(read_network_slice(&mut payload, Limits::network()).unwrap());
                }
                clientbound::SET_TIME => {
                    let payload = r.bytes(r.remaining()).unwrap();
                    times.push(decode_set_time(payload));
                }
                _ => {}
            }
        }
        (chat, times)
    }

    fn unwrap_arg(tag: &glowberry_nbt::Tag) -> &glowberry_nbt::Tag {
        if let Some(c) = tag.as_compound()
            && c.len() == 1
            && let Some(v) = c.get("")
        {
            return v;
        }
        tag
    }

    fn translation_key(tag: &glowberry_nbt::Tag) -> Option<(&str, &[glowberry_nbt::Tag])> {
        let c = tag.as_compound()?;
        if let Some(key) = c.str("translate") {
            return Some((key, c.list("with").unwrap_or(&[])));
        }
        if let Some(extra) = c.list("extra")
            && let Some(first) = extra.first()
        {
            return translation_key(first);
        }
        None
    }

    fn run_and_capture(game: &mut Game, cmd: &str) -> Option<(bool, i32)> {
        let parsed = game.commands.dispatcher.parse(cmd, 0, 4);
        if let Some(run_cmd) = parsed.execute.filter(|_| parsed.cursor == cmd.len()) {
            let mut outcome = None;
            run::line(
                game,
                Sender::Player(0),
                cmd,
                &parsed.context,
                run_cmd,
                |n| {
                    outcome = Some(match n {
                        Some(v) => (true, v),
                        None => (false, 0),
                    });
                },
            );
            outcome
        } else {
            let err = parsed.error.unwrap_or_else(|| {
                let key = if parsed.cursor != cmd.len() && parsed.node != 0 {
                    "command.unknown.argument"
                } else {
                    "command.unknown.command"
                };
                CommandError::at(key, parsed.cursor)
            });
            err.send(game, Sender::Player(0), cmd);
            None
        }
    }

    fn step_clock_tick(game: &mut Game) {
        game.world.tick();
        let step = game.world.step_time_and_weather();
        game.apply_time_weather(step);
        game.tick_block_entities();
    }

    fn clock_set_equal(
        mut actual: Vec<(i32, i64, f32, f32)>,
        mut expected: Vec<(i32, i64, f32, f32)>,
    ) -> bool {
        actual.sort_by_key(|c| c.0);
        expected.sort_by_key(|c| c.0);
        actual.len() == expected.len()
            && actual.iter().zip(&expected).all(|(a, b)| {
                a.0 == b.0
                    && a.1 == b.1
                    && (a.2 - b.2).abs() <= 1e-5
                    && a.3.to_bits() == b.3.to_bits()
            })
    }

    /// `/time` supports clocks, timelines, repetitions, pause, resume, rate,
    /// Nether failure, separate End clock, tab completions and restart saves.
    #[test]
    fn time_clocks_timelines_dimensions_and_restart() {
        let dir = TestWorld(
            std::env::temp_dir().join(format!("glowberry-time-clocks-{}", Uuid::new_v4())),
        );
        let mut game = open_game(&dir.0);
        let uuid = Uuid::from_u128(1);
        game.shared.admin.write().unwrap().op(uuid, "alice".into());
        let (out, mut rx) = play_channel();
        game.join(
            Joining {
                conn: 1,
                ip: std::net::Ipv4Addr::LOCALHOST.into(),
                uuid,
                name: "alice".into(),
                properties: Vec::new(),
                client: Default::default(),
                out,
            },
            Ok(None),
        );
        drain_packets(&mut rx);

        // Nether has no default clock, but `query gametime` and `of <clock>` work.
        assert_eq!(
            run_and_capture(&mut game, "execute in minecraft:the_nether run time set 0"),
            Some((false, 0)),
        );
        let (chat, times) = drain_packets(&mut rx);
        let (key, args) = translation_key(&chat[0]).unwrap();
        assert_eq!(key, "commands.time.no_default_clock");
        assert_eq!(unwrap_arg(&args[0]).as_str(), Some("minecraft:the_nether"));
        assert!(times.is_empty());

        assert_eq!(
            run_and_capture(
                &mut game,
                "execute in minecraft:the_nether run time query gametime"
            ),
            Some((true, game.world.game_time() as i32)),
        );
        drain_packets(&mut rx);

        // Timelines and repetitions (including period-less `early_game`).
        assert_eq!(
            run_and_capture(&mut game, "time set 192000"),
            Some((true, 192000))
        );
        assert_eq!(
            run_and_capture(&mut game, "time query moon"),
            Some((true, 0))
        );
        assert_eq!(
            run_and_capture(&mut game, "time query moon repetition"),
            Some((true, 1))
        );
        assert_eq!(
            run_and_capture(&mut game, "time query day repetition"),
            Some((true, 8))
        );
        assert_eq!(
            run_and_capture(&mut game, "time query early_game"),
            Some((true, 192000))
        );
        assert_eq!(
            run_and_capture(&mut game, "time query early_game repetition"),
            Some((true, 0))
        );
        drain_packets(&mut rx);

        // Separate End clock via `time of minecraft:the_end` and direct End entry.
        assert_eq!(
            run_and_capture(&mut game, "time of minecraft:the_end set 500"),
            Some((true, 500))
        );
        drain_packets(&mut rx);
        assert_eq!(
            run_and_capture(&mut game, "time of minecraft:the_end query day"),
            Some((false, 0))
        );
        let (chat, _) = drain_packets(&mut rx);
        assert_eq!(
            translation_key(&chat[0]).unwrap().0,
            "commands.time.wrong_timeline_for_clock"
        );
        assert_eq!(
            run_and_capture(&mut game, "time of minecraft:the_end set minecraft:day"),
            Some((false, 0))
        );
        let (chat, _) = drain_packets(&mut rx);
        assert_eq!(
            translation_key(&chat[0]).unwrap().0,
            "commands.time.no_time_marker_found"
        );

        // Direct End dimension uses `minecraft:the_end` as default clock.
        game.enter(crate::world::Dimension::End);
        let parsed = game.commands.dispatcher.parse("time query time", 0, 4);
        let mut end_res = None;
        run::line(
            &mut game,
            Sender::Console,
            "time query time",
            &parsed.context,
            parsed.execute.unwrap(),
            |n| end_res = n,
        );
        assert_eq!(end_res, Some(500));
        game.enter(crate::world::Dimension::Overworld);
        drain_packets(&mut rx);

        // Pause, rate, partial_tick, and restart persistence via overworld IO thread.
        assert_eq!(
            run_and_capture(&mut game, "time set 12500"),
            Some((true, 12500))
        );
        assert_eq!(run_and_capture(&mut game, "time rate 2.5"), Some((true, 1)));
        assert_eq!(
            run_and_capture(&mut game, "time of minecraft:the_end set 300"),
            Some((true, 300))
        );
        assert_eq!(
            run_and_capture(&mut game, "time of minecraft:the_end rate 0.3"),
            Some((true, 1))
        );
        step_clock_tick(&mut game);
        assert_eq!(run_and_capture(&mut game, "time pause"), Some((true, 1)));
        step_clock_tick(&mut game);
        game.save_and_flush();
        game.world.shutdown();

        // Reopen from disk and check paused/rate/partial_tick survived.
        let mut game = open_game(&dir.0);
        game.shared.admin.write().unwrap().op(uuid, "alice".into());
        let (out, mut rx) = play_channel();
        game.join(
            Joining {
                conn: 1,
                ip: std::net::Ipv4Addr::LOCALHOST.into(),
                uuid,
                name: "alice".into(),
                properties: Vec::new(),
                client: Default::default(),
                out,
            },
            Ok(None),
        );
        let (_, join_times) = drain_packets(&mut rx);
        assert!(clock_set_equal(
            join_times[0].1.clone(),
            vec![(0, 12502, 0.5, 0.0), (1, 300, 0.6, 0.3)],
        ));
        assert_eq!(run_and_capture(&mut game, "time pause"), Some((false, 0)));
        assert_eq!(
            run_and_capture(&mut game, "time rate 2.5"),
            Some((false, 0))
        );
        assert_eq!(run_and_capture(&mut game, "time resume"), Some((true, 1)));
        step_clock_tick(&mut game);
        assert_eq!(
            run_and_capture(&mut game, "time query time"),
            Some((true, 12505))
        );

        // Tab completions reflect command-visible markers and clock-bound timelines.
        let complete_for = |game: &mut Game, rx: &mut crate::net::OutboundReceiver, input: &str| {
            drain_packets(rx);
            complete(game, 0, 1, input);
            let mut out = Vec::new();
            while let Ok(packet) = rx.try_recv() {
                let mut r = Reader::new(&packet);
                if r.varint().unwrap() == clientbound::COMMAND_SUGGESTIONS {
                    let _id = r.varint().unwrap();
                    let _start = r.varint().unwrap();
                    let _len = r.varint().unwrap();
                    let n = r.varint().unwrap() as usize;
                    for _ in 0..n {
                        out.push(r.string(256).unwrap().to_owned());
                        if r.bool().unwrap() {
                            let mut rest = r.bytes(r.remaining()).unwrap();
                            let _ = read_network_slice(&mut rest, Limits::network());
                        }
                    }
                }
            }
            out
        };
        assert_eq!(
            complete_for(&mut game, &mut rx, "time set "),
            vec![
                "minecraft:day",
                "minecraft:midnight",
                "minecraft:night",
                "minecraft:noon"
            ]
        );
        assert_eq!(
            complete_for(&mut game, &mut rx, "time query "),
            vec![
                "gametime",
                "minecraft:day",
                "minecraft:early_game",
                "minecraft:moon",
                "minecraft:villager_schedule",
                "time",
            ]
        );
        assert_eq!(
            complete_for(&mut game, &mut rx, "time of "),
            vec!["minecraft:overworld", "minecraft:the_end"]
        );
        assert!(complete_for(&mut game, &mut rx, "time of minecraft:the_end set ").is_empty());
        assert_eq!(
            complete_for(&mut game, &mut rx, "time of minecraft:the_end query "),
            vec!["time"]
        );
        game.world.shutdown();
    }

    /// Replays the `time-clocks` and `time-clocks-restart` fixtures from
    /// `tools/scoreboard-probe` against Glowberry.
    #[test]
    fn time_clocks_match_vanilla() {
        let Some(ref_dir) = std::env::var_os("GLOWBERRY_TIME_CLOCKS_TRACE") else {
            return;
        };
        let ref_dir = std::path::PathBuf::from(ref_dir);
        let trace = std::fs::read_to_string(ref_dir.join("vanilla.tsv")).unwrap();
        let restart_trace = std::fs::read_to_string(ref_dir.join("restart.tsv")).unwrap();

        // 1. Compare isolated `/time` command tree wire bytes at all 5 permission levels.
        let mut time_only = Dispatcher::new();
        register_time(&mut time_only);
        for line in trace.lines() {
            let Some(rest) = line.strip_prefix("time-tree\t") else {
                continue;
            };
            let (level_str, hex) = rest.split_once('\t').unwrap();
            let level: u8 = level_str.parse().unwrap();
            let nodes = time_only.visible_nodes(level);
            let encoded = glowberry_protocol::encode(&DeclareCommands {
                nodes: &nodes,
                root: 0,
            });
            let mut r = Reader::new(&encoded);
            assert_eq!(r.varint().unwrap(), clientbound::COMMANDS);
            let actual_body = r.bytes(r.remaining()).unwrap();
            assert_eq!(
                actual_body,
                decode_hex(hex).as_slice(),
                "time command tree mismatch at level {level}"
            );
        }

        // Enable End for the gated vanilla replay so `execute in minecraft:the_end` runs.
        crate::world::enable_experimental_end();

        let dir = TestWorld(
            std::env::temp_dir().join(format!("glowberry-time-clocks-replay-{}", Uuid::new_v4())),
        );
        let open_and_join = |path: &std::path::Path| {
            let mut game = open_game(path);
            let alice_uuid = Uuid::from_u128(1);
            game.shared
                .admin
                .write()
                .unwrap()
                .op(alice_uuid, "alice".into());
            let (out, rx) = play_channel();
            game.join(
                Joining {
                    conn: 1,
                    ip: std::net::Ipv4Addr::LOCALHOST.into(),
                    uuid: alice_uuid,
                    name: "alice".into(),
                    properties: Vec::new(),
                    client: Default::default(),
                    out,
                },
                Ok(None),
            );
            crate::game::entity_chunks::tests::load(&mut game, ChunkPos { x: 0, z: 0 });
            game.players[0].position = [0.5, 140.0, 2.5];
            (game, rx)
        };

        let replay_phase = |game: &mut Game,
                            rx: &mut crate::net::OutboundReceiver,
                            text: &str,
                            check_join_time: bool| {
            let normal_pos = BlockPos::new(2, 140, 2);
            let inv_pos = BlockPos::new(3, 140, 2);
            let mut lines = text.lines().peekable();
            if check_join_time {
                let (_, join_times) = drain_packets(rx);
                let expected_hex = lines
                    .clone()
                    .find_map(|l| l.strip_prefix("alice\tclientbound/minecraft:set_time\t"))
                    .expect("join SetTime in restart trace");
                let (_, expected_clocks) = decode_set_time(&decode_hex(expected_hex));
                assert!(
                    clock_set_equal(join_times[0].1.clone(), expected_clocks.clone()),
                    "restart join SetTime mismatch: actual={:?}, expected={expected_clocks:?}",
                    join_times[0].1
                );
            } else {
                drain_packets(rx);
            }

            while let Some(line) = lines.next() {
                if let Some(setup) = line.strip_prefix("setup\t") {
                    dispatch(game, Sender::Player(0), setup, 4);
                    drain_packets(rx);
                    continue;
                }
                if line == "tick" {
                    step_clock_tick(game);
                    let (_, times) = drain_packets(rx);
                    // Periodic syncs must carry no per-clock entries.
                    for (_, clocks) in times {
                        assert!(
                            clocks.is_empty(),
                            "expected empty clocks on periodic tick sync, got {clocks:?}"
                        );
                    }
                    continue;
                }
                if let Some(rest) = line.strip_prefix("state\t") {
                    let fields: Vec<_> = rest.split('\t').collect();
                    let label = fields[0];
                    let expected_sky: u8 = fields[2].strip_prefix("sky=").unwrap().parse().unwrap();
                    let expected_normal: u8 =
                        fields[3].strip_prefix("normal=").unwrap().parse().unwrap();
                    let expected_inv: u8 = fields[4].strip_prefix("inv=").unwrap().parse().unwrap();
                    let actual_sky = game.world.sky_darken();
                    let actual_normal = game
                        .world
                        .block(normal_pos)
                        .get(glowberry_data::property::POWER)
                        .unwrap();
                    let actual_inv = game
                        .world
                        .block(inv_pos)
                        .get(glowberry_data::property::POWER)
                        .unwrap();
                    assert_eq!(
                        (actual_sky, actual_normal, actual_inv),
                        (expected_sky, expected_normal, expected_inv),
                        "state mismatch at {label}"
                    );
                    continue;
                }
                if let Some(rest) = line
                    .strip_prefix("saved-before-restart\tworld_clocks.dat\t")
                    .or_else(|| line.strip_prefix("saved-after-restart\tworld_clocks.dat\t"))
                {
                    game.save_and_flush();
                    let actual = glowberry_anvil::WorldClocks::read(&dir.0)
                        .unwrap()
                        .expect("world_clocks.dat saved");
                    let expected = probe_tag(rest);
                    assert_eq!(
                        actual.data, expected,
                        "world_clocks.dat mismatch:\n  actual:   {:?}\n  expected: {:?}",
                        actual.data, expected
                    );
                    continue;
                }
                let Some(cmd) = line.strip_prefix("cmd\t") else {
                    continue;
                };
                let mut expected_packets = Vec::new();
                let mut expected_outcome = None;
                let mut expected_times = Vec::new();
                while lines.peek().is_some_and(|l| {
                    !l.starts_with("cmd\t")
                        && !l.starts_with("phase\t")
                        && !l.starts_with("setup\t")
                        && !l.starts_with("state\t")
                        && !l.starts_with("saved-")
                        && *l != "tick"
                }) {
                    let row = lines.next().unwrap();
                    if let Some(hex) = row.strip_prefix("packet\t") {
                        let bytes = decode_hex(hex);
                        let mut slice = bytes.as_slice();
                        expected_packets
                            .push(read_network_slice(&mut slice, Limits::network()).unwrap());
                    } else if let Some(rest) = row.strip_prefix("outcome\t") {
                        let (ok, val) = rest.split_once('\t').unwrap();
                        expected_outcome = Some((ok == "true", val.parse::<i32>().unwrap()));
                    } else if let Some(hex) =
                        row.strip_prefix("alice\tclientbound/minecraft:set_time\t")
                    {
                        expected_times.push(decode_set_time(&decode_hex(hex)).1);
                    }
                }

                drain_packets(rx);
                let actual_outcome = run_and_capture(game, cmd);
                let (actual_packets, actual_times) = drain_packets(rx);

                if cmd.ends_with("query gametime") && !cmd.contains(" of ") {
                    let expected_gt = (game.world.game_time() % i64::from(i32::MAX)) as i32;
                    assert_eq!(actual_outcome, Some((true, expected_gt)), "{cmd}");
                    let (key, args) = translation_key(&actual_packets[0]).unwrap();
                    assert_eq!(key, "commands.time.query.gametime", "{cmd}");
                    assert_eq!(
                        unwrap_arg(&args[0]),
                        &glowberry_nbt::Tag::Long(game.world.game_time()),
                        "{cmd}"
                    );
                    continue;
                }

                assert_eq!(
                    actual_outcome, expected_outcome,
                    "outcome mismatch for `{cmd}`"
                );
                assert!(
                    !actual_packets.is_empty(),
                    "missing chat packet for `{cmd}`"
                );
                let (exp_key, exp_args) =
                    translation_key(&expected_packets[0]).expect("vanilla translation key");
                let (act_key, act_args) =
                    translation_key(&actual_packets[0]).expect("glowberry translation key");
                assert_eq!(act_key, exp_key, "translation key mismatch for `{cmd}`");
                assert_eq!(
                    act_args.len(),
                    exp_args.len(),
                    "arg count mismatch for `{cmd}`"
                );
                for (i, (a, e)) in act_args.iter().zip(exp_args).enumerate() {
                    assert_eq!(unwrap_arg(a), unwrap_arg(e), "arg {i} mismatch for `{cmd}`");
                }

                // Compare SetTime on every command, including failed marker sets,
                // where vanilla resends the unchanged clock.
                {
                    assert_eq!(
                        actual_times.len(),
                        expected_times.len(),
                        "SetTime count mismatch for `{cmd}`"
                    );
                    for (act, exp) in actual_times.iter().zip(&expected_times) {
                        assert!(
                            clock_set_equal(act.1.clone(), exp.clone()),
                            "SetTime mismatch for `{cmd}`: actual={:?}, expected={exp:?}",
                            act.1
                        );
                    }
                }
            }
        };

        let (mut game, mut rx) = open_and_join(&dir.0);
        // Align game_time % 20 == 0 and reset both clocks to 0, just like the probe.
        while game.world.game_time() % 20 != 0 {
            step_clock_tick(&mut game);
        }
        for id in 0..glowberry_data::world_clocks().len() as u32 {
            game.world.set_clock_ticks(id, 0);
        }
        replay_phase(&mut game, &mut rx, &trace, false);
        game.world.shutdown();

        let (mut game, mut rx) = open_and_join(&dir.0);
        replay_phase(&mut game, &mut rx, &restart_trace, true);
        game.world.shutdown();
    }
}
