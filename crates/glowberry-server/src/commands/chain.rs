use super::*;
pub(super) mod nbt;
pub(super) mod slots;
mod tree;
pub(super) use tree::register;

#[cfg(test)]
pub(super) mod tests;
use crate::world::chunk::{ChunkPos, HEIGHTMAPS};
use arguments::Target;
use glowberry_protocol::packets::block::BlockPos;
use std::rc::Rc;

type ResultOf<T> = Result<T, CommandError>;

/// Network ids survive player list changes and cannot alias recycled pool slots.
/// Feedback follows the original connection even when 'as' changes the actor.
#[derive(Clone, Copy)]
pub(in crate::game) struct Source {
    pub(super) actor: Option<i32>,
    pub(super) silent: bool,
    pub(super) cart: bool,
    pub(super) reply: Option<ConnId>,
    pub(super) player: Option<usize>,
    pub(super) pos: [f64; 3],
    pub(super) rot: [f32; 2],
    /// The player whose permission level the command needs. A sign or a
    /// cart brings its own.
    owner: Option<Uuid>,
    dim: Dimension,
    eyes: bool,
}

impl Source {
    /// Who runs a command and where, in a form that outlasts this tick.
    pub(super) fn new(game: &Game, sender: Sender, context: &Context<'_>) -> Self {
        if let Sender::Branch(source) = sender {
            return source;
        }
        let (pos, yaw, pitch) = sender.location(game, context);
        let (silent, cart, actor) = match sender {
            Sender::Cart {
                entity_id,
                track_output,
                ..
            } => (!track_output, true, entity_id),
            _ => (
                false,
                false,
                sender.player().ok().map(|i| game.players[i].entity_id),
            ),
        };
        Self {
            pos: context.origin.unwrap_or(pos),
            rot: [yaw, pitch],
            dim: game.dimension(),
            eyes: false,
            owner: match sender {
                Sender::Player(i) if context.origin.is_none() => Some(game.players[i].uuid),
                _ => None,
            },
            reply: sender.conn(game),
            silent,
            cart,
            player: None,
            actor,
        }
    }

    pub(super) fn dimension(self) -> Dimension {
        self.dim
    }

    /// Whether whoever ran a command that waits may still run it, online or
    /// not.
    pub(super) fn may_go_on(self, game: &Game) -> bool {
        self.owner
            .is_none_or(|uuid| game.commands.permission(&game.shared, uuid) >= later::LEVEL)
    }

    pub(super) fn reply(self, game: &Game, text: Text) {
        if self.silent || self.cart {
            return;
        }
        if let Some(conn) = self.reply {
            if let Some(p) = game.all_players().find(|p| p.conn == conn) {
                system(p, text);
            }
        } else {
            remote::console_reply(game, &text);
        }
    }

    pub(super) fn enter(mut self, game: &mut Game) -> Sender {
        game.enter(self.dim);
        self.player = game
            .players
            .iter()
            .position(|p| Some(p.entity_id) == self.actor);
        Sender::Branch(self)
    }

    pub(super) fn anchor(self, game: &Game) -> [f64; 3] {
        let mut pos = self.pos;
        if self.eyes
            && let Some(actor) = self.actor
            && let Some(body) = Body::find(game, actor)
        {
            pos[1] += body.height;
        }
        pos
    }

    fn face(&mut self, game: &Game, target: [f64; 3]) {
        let from = self.anchor(game);
        let [x, y, z] = std::array::from_fn(|i| target[i] - from[i]);
        self.rot = [
            wrap_degrees(z.atan2(x).to_degrees() as f32 - 90.),
            wrap_degrees(-y.atan2(x.hypot(z)).to_degrees() as f32),
        ];
    }
}

struct Body {
    id: i32,
    dim: Dimension,
    pos: [f64; 3],
    rot: [f32; 2],
    height: f64,
}

impl Body {
    fn find(game: &Game, id: i32) -> Option<Self> {
        game.entity_sets().find_map(|(dim, players, pool)| {
            if let Some(p) = players.iter().find(|p| p.entity_id == id) {
                return Some(Self::player(dim, p));
            }
            pool.by_id(id).map(|slot| Self::entity(dim, pool, slot))
        })
    }
    fn player(dim: Dimension, p: &Player) -> Self {
        Self {
            id: p.entity_id,
            dim,
            pos: p.position,
            rot: [p.yaw, p.pitch],
            height: p.eye_height().into(),
        }
    }
    fn entity(dim: Dimension, pool: &crate::entity::Entities, slot: crate::entity::Slot) -> Self {
        let (id, _, pos) = pool.identity(slot);
        let (rot, height) = if slot.is_mob() {
            let m = pool.mob(slot);
            let height =
                m.ty.breeding
                    .as_ref()
                    .filter(|_| m.age < 0)
                    .map_or(m.ty.eye_height, |b| b.baby_eye_height);
            ([m.yaw, m.pitch], height)
        } else if slot.pool() == crate::entity::BOATS {
            (pool.boat(slot).rotation, 0.)
        } else {
            ([0.; 2], 0.)
        };
        Self {
            id,
            dim,
            pos,
            rot,
            height,
        }
    }
    fn target(game: &Game, target: Target) -> Option<Self> {
        game.entity_sets()
            .find_map(|(dim, players, pool)| match target {
                Target::Player(conn) => players
                    .iter()
                    .find(|p| p.conn == conn)
                    .map(|p| Self::player(dim, p)),
                Target::Entity(d, slot) => (d == dim).then(|| Self::entity(dim, pool, slot)),
            })
    }
}

impl Context<'_> {
    pub(super) fn word(&self, key: &str) -> &str {
        match self.get(key) {
            Some(Argument::String(s)) => s,
            _ => unreachable!("missing {key}"),
        }
    }
    fn path(&self) -> &Rc<nbt::Path> {
        let Some(Argument::NbtPath(path)) = self.get("path") else {
            unreachable!()
        };
        path
    }
    pub(super) fn selection(&self, key: &str, game: &Game, sender: Sender) -> Vec<Target> {
        let Some(Argument::Entity(selector, _)) = self.get(key) else {
            unreachable!()
        };
        selector.select_entities(game, sender.origin(game))
    }
}

#[derive(Clone)]
struct Branch {
    source: Source,
    stores: Option<Rc<Store>>,
}

pub(super) fn run(
    game: &mut Game,
    sender: Sender,
    input: &str,
    context: &Context<'_>,
    run: Execute,
    mut observe: impl FnMut(Option<i32>),
) {
    let home = game.dimension();
    let source = Source::new(game, sender, context);
    let reply = source.reply;
    let mut branches = vec![Branch {
        source,
        stores: None,
    }];
    let mut next = Vec::new();
    let mut step = context;
    let limit = game
        .world
        .game_rules()
        .get_int("minecraft:max_command_forks", 65536) as usize;
    // A summon changes the executor but does not itself fork the chain.
    let mut forked = false;
    while let Some(inner) = step.next.as_deref() {
        forked |= (step.get("targets").is_some() && !step.has_literal("store"))
            || step.has_literal("on")
            || step.has_literal("if")
            || step.has_literal("unless");
        if step.has_literal("function") {
            // A missing function ends the branch silently, even for unless.
            if let Some(branch) = branches.first() {
                let name = step.word("name");
                let (prefix, id) = name.strip_prefix('#').map_or(("", name), |id| ("#", id));
                let id = format!("{prefix}{}", arguments::normalise_id(id));
                if game.world.packs().has_function(&id) {
                    let sender = branch.source.enter(game);
                    sender.reply(
                        game,
                        Text::plain(format!("Function execution is unsupported: {name}"))
                            .color("red"),
                    );
                }
            }
            branches.clear();
            break;
        }
        if !step.has_literal("run") {
            let mut reported = false;
            for branch in branches.drain(..) {
                let sender = branch.source.enter(game);
                if let Err(error) = branch.expand(game, sender, step, &mut next) {
                    // Report an unsupported destination once, even in a fork.
                    if error.key == nbt::UNSUPPORTED {
                        if !reported {
                            sender.reply(
                                game,
                                Text::plain(format!("{}: {}", error.key, step.path().raw))
                                    .color("red"),
                            );
                            reported = true;
                        }
                    } else if !forked {
                        error.send(game, sender, input);
                    }
                }
                if next.len() > limit {
                    CommandError::with_args("command.forkLimit", [(limit as i32).into()], None)
                        .send(game, sender, input);
                    next.clear();
                    break;
                }
            }
            std::mem::swap(&mut branches, &mut next);
        }
        step = inner;
    }
    let max = game
        .world
        .game_rules()
        .get_int("minecraft:max_command_sequence_length", 65536) as usize;
    let mut refused = false;
    for branch in branches.into_iter().take(max) {
        let sender = branch.source.enter(game);
        step.result.set(None);
        let outcome = match run {
            Execute::Condition => condition(game, sender, step, true),
            Execute::Native(f) | Execute::World(f) => {
                f(game, sender, step).map(|()| step.result.get().unwrap_or(1))
            }
            #[cfg(feature = "plugins")]
            Execute::Plugin { slot, handler } => sender.player().map(|i| {
                game.plugin_command(i, slot, handler);
                1
            }),
            Execute::Guest => Err(CommandError::new(
                "Fabric commands cannot run through execute",
            )),
        };
        if later::queue(
            game,
            branch.source,
            step,
            input,
            forked,
            branch.stores.clone(),
        ) {
            // As good as passed for a command block. Stores wait.
            observe(Some(1));
            continue;
        }
        observe(outcome.as_ref().ok().copied());
        if let Some(store) = branch.stores {
            store.write(game, outcome.as_ref().ok().copied());
        }
        // Reported once, even in a fork.
        let mut full = |error: &CommandError| {
            error.key == later::FULL && !std::mem::replace(&mut refused, true)
        };
        if let Err(error) = outcome
            && (!forked || full(&error))
        {
            error.send(game, sender, input);
        }
    }
    if reply.is_none_or(|conn| game.locate(conn).is_none()) {
        game.enter(home);
    }
}

impl Branch {
    fn expand(
        mut self,
        game: &mut Game,
        sender: Sender,
        ctx: &Context<'_>,
        out: &mut Vec<Self>,
    ) -> ResultOf<()> {
        let s = &mut self.source;
        if ctx.has_literal("if") || ctx.has_literal("unless") {
            if condition(game, sender, ctx, false)? == 0 {
                return Ok(());
            }
        } else if ctx.has_literal("store") {
            self.stores = Some(Rc::new(Store::bind(game, sender, ctx, self.stores)?));
        } else if ctx.has_literal("on") {
            if let Some(id) = s.actor {
                for actor in relations(game, id, ctx.literals[0]) {
                    let mut fork = self.clone();
                    fork.source.actor = Some(actor);
                    out.push(fork);
                }
            }
            return Ok(());
        } else if ctx.get("targets").is_some() {
            for target in ctx.selection("targets", game, sender) {
                let Some(body) = Body::target(game, target) else {
                    continue;
                };
                let mut fork = self.clone();
                let s = &mut fork.source;
                if ctx.has_literal("at") {
                    s.pos = body.pos;
                    s.rot = body.rot;
                    s.dim = body.dim;
                } else if ctx.has_literal("positioned") {
                    s.pos = body.pos;
                } else if ctx.has_literal("rotated") {
                    s.rot = body.rot;
                } else if ctx.has_literal("facing") {
                    let mut pos = body.pos;
                    if matches!(ctx.get("anchor"), Some(Argument::Eyes(true))) {
                        pos[1] += body.height;
                    }
                    s.face(game, pos);
                } else {
                    s.actor = Some(body.id);
                }
                out.push(fork);
            }
            return Ok(());
        } else if let Some(Argument::Dimension(dim)) = ctx.get("dimension") {
            let scale = s.dim.coordinate_scale() / dim.coordinate_scale();
            s.pos[0] *= scale;
            s.pos[2] *= scale;
            s.dim = *dim;
        } else if let Some(Argument::Rotation(rot)) = ctx.get("rot") {
            s.rot = rot.rotation(s.rot);
        } else if let Some(Argument::Position(pos)) = ctx.get("pos") {
            let origin = if pos.local { s.anchor(game) } else { s.pos };
            let pos = pos.position(origin, s.rot[0], s.rot[1]);
            if ctx.has_literal("facing") {
                s.face(game, pos);
            } else {
                s.pos = pos;
                s.eyes = false;
            }
        } else if let Some(Argument::Eyes(eyes)) = ctx.get("anchor") {
            s.eyes = *eyes;
        } else if ctx.has_literal("align") {
            for (axis, value) in "xyz".chars().zip(&mut s.pos) {
                if ctx.word("axes").contains(axis) {
                    *value = value.floor();
                }
            }
        } else if ctx.has_literal("over") {
            let kind = HEIGHTMAPS
                .iter()
                .position(|(key, _)| key.eq_ignore_ascii_case(ctx.word("heightmap")))
                .ok_or_else(|| CommandError::new("argument.heightmap.invalid"))?;
            let [x, _, z] = s.pos.map(|n| n.floor() as i32);
            let chunk = game
                .world
                .loaded(ChunkPos::of_block(BlockPos { x, y: 0, z }))
                .ok_or_else(|| CommandError::new("argument.pos.unloaded"))?;
            s.pos[1] = chunk
                .height(kind, (x & 15) as usize, (z & 15) as usize)
                .into();
        } else if ctx.has_literal("summon") {
            s.actor = Some(summon::spawn(game, ctx, s.pos)?);
        }
        out.push(self);
        Ok(())
    }
}

fn relations(game: &Game, id: i32, relation: &str) -> Vec<i32> {
    for (_, players, pool) in game.entity_sets() {
        let slot = pool.by_id(id);
        if slot.is_none() && !players.iter().any(|p| p.entity_id == id) {
            continue;
        }
        let links = &pool.links;
        let mob = slot.filter(|s| s.is_mob()).map(|s| pool.mob(s));
        let by_uuid = |uuid: u128| {
            if uuid == 0 {
                return None;
            }
            players
                .iter()
                .find(|p| p.uuid.as_u128() == uuid)
                .map(|p| p.entity_id)
                .or_else(|| pool.find_mob_by_uuid(uuid).map(|slot| pool.mob(slot).id))
        };
        let target = match relation {
            "passengers" => return links.riders(id).collect(),
            "vehicle" => links.vehicle(id),
            "controller" => links.riders(id).next().filter(|&rider| {
                if slot.is_some_and(|s| s.pool() == crate::entity::BOATS) {
                    return players.iter().any(|p| p.entity_id == rider)
                        || pool.by_id(rider).is_some_and(|s| s.is_mob());
                }
                if pool.by_id(rider).is_some_and(|s| s.is_mob()) {
                    return mob.is_some_and(|m| !m.no_ai);
                }
                players
                    .iter()
                    .find(|p| p.entity_id == rider)
                    .is_some_and(|p| mob.is_some_and(|m| crate::game::riding::controls(p, m)))
            }),
            "leasher" => links.lead(id).map(|i| links.leads[i].holder),
            "attacker" => players
                .iter()
                .find(|p| p.entity_id == id && p.combat.credit > 0)
                .map(|p| p.combat.last_attacker)
                .or_else(|| {
                    let &(attacker, tick) = pool.attackers.get(&id)?;
                    (mob?.ticks.wrapping_sub(tick) <= 100).then_some(attacker)
                }),
            "target" => mob.map(|m| m.goal_target),
            "owner" => mob
                .and_then(crate::entity::mob::vanilla::companions::owner)
                .and_then(|uuid| by_uuid(uuid.as_u128())),
            "origin" => slot.and_then(|s| {
                use crate::entity::*;
                match s.pool() {
                    ARROWS => by_uuid(pool.arrow(s).owner).or(Some(pool.arrow(s).owner_id)),
                    FIREBALLS | LARGE_FIREBALLS | ICE_BALLS..=WIND_CHARGES => {
                        by_uuid(pool.fireball(s).owner).or(Some(pool.fireball(s).owner_id))
                    }
                    BOBBERS => Some(pool.bobber(s).owner),
                    FANGS => by_uuid(pool.fangs(s).owner),
                    CLOUDS => by_uuid(pool.cloud(s).owner),
                    TNT => pool.tnt(s).cause_id.map(|id| id.get()),
                    _ => None,
                }
            }),
            _ => None,
        };
        return target
            .filter(|&id| {
                id != 0
                    && (players.iter().any(|p| p.entity_id == id)
                        || pool.by_id(id).is_some_and(|s| !pool.removed(s)))
            })
            .into_iter()
            .collect();
    }
    vec![]
}

fn holders(game: &Game, sender: Sender, ctx: &Context<'_>, key: &str) -> ResultOf<Vec<String>> {
    let names = match ctx.get(key) {
        Some(Argument::String(s)) if s == "*" => game
            .world
            .board()
            .holders
            .keys()
            .map(ToString::to_string)
            .collect(),
        Some(Argument::String(s)) => vec![s.to_string()],
        _ => ctx
            .selection(key, game, sender)
            .into_iter()
            .filter_map(|t| scoreboard::holder(game, t))
            .collect(),
    };
    if names.is_empty() {
        return Err(CommandError::new("argument.entity.notfound.entity"));
    }
    Ok(names)
}

fn condition(game: &mut Game, sender: Sender, ctx: &Context<'_>, terminal: bool) -> ResultOf<i32> {
    let unless = ctx.has_literal("unless");
    let mut counted = false;
    let pos = |key| world::resolve_block_pos(game, sender, ctx, key).unwrap();
    let mut matched_empty = false;
    let value = if let Some(Argument::Entity(selector, _)) = ctx.get("entities") {
        counted = true;
        selector.count_entities(game, sender.origin(game)) as i32
    } else if let Some(Argument::Dimension(d)) = ctx.get("dimension") {
        i32::from(game.dimension() == *d)
    } else if ctx.has_literal("items") || ctx.has_literal("slots") {
        counted = true;
        slots::count(game, sender, ctx)?
    } else if ctx.has_literal("data") {
        counted = true;
        nbt::Address::bind(game, sender, ctx, "source")?.count(game, ctx.path())
    } else if ctx.has_literal("blocks") {
        counted = true;
        let result = compare_blocks(
            game,
            pos("start"),
            pos("end"),
            pos("destination"),
            ctx.has_literal("masked"),
        )?;
        matched_empty = result == Some(0);
        result.unwrap_or(0)
    } else if ctx.has_literal("loaded") {
        i32::from(
            game.world
                .ticking_chunk(ChunkPos::of_block(pos("pos")))
                .is_some(),
        )
    } else if let Some(Argument::BlockPredicate(predicate)) = ctx.get("block") {
        let p = pos("pos");
        world::check_pos_loaded(game, p)?;
        i32::from(predicate.matches(game.world.block(p)))
    } else if ctx.has_literal("biome") {
        let p = pos("pos");
        world::check_pos_loaded(game, p)?;
        let biome = game.world.biome([p.x, p.y, p.z]);
        let key = ctx.word("biome");
        let registry = "minecraft:worldgen/biome";
        i32::from(if let Some(tag) = key.strip_prefix('#') {
            glowberry_data::TagKey::lookup(registry, &arguments::normalise_id(tag))
                .is_some_and(|t| t.contains(biome))
        } else {
            glowberry_data::SyncedRegistry::get(registry)
                .and_then(|r| r.id_of(&arguments::normalise_id(key)))
                .is_some_and(|i| i as u16 == biome)
        })
    } else if ctx.has_literal("stopwatch") {
        let id = arguments::normalise_id(ctx.word("id"));
        return Err(CommandError::with_args(
            "commands.stopwatch.does_not_exist",
            [id.into_owned().into()],
            None,
        ));
    } else if ctx.has_literal("predicate") {
        match ctx.get("predicate") {
            Some(Argument::NbtCompound(n)) => i32::from(predicate(game, n)?),
            // Built-in match_tool and match_block predicates have no tool
            // or block state in a command context.
            _ => 0,
        }
    } else if ctx.has_literal("score") {
        game.flush_scores();
        let board = game.world.board();
        let score = |holder, objective| -> ResultOf<Option<i32>> {
            let id = scoreboard::scores::objective(board, ctx.word(objective))?;
            let names = holders(game, sender, ctx, holder)?;
            if names.len() != 1 {
                return Err(CommandError::new("argument.entity.toomany"));
            }
            Ok(board.score(&names[0], id).map(|s| s.value))
        };
        let a = score("target", "targetObjective")?;
        i32::from(if let Some(Argument::Range(range)) = ctx.get("range") {
            a.is_some_and(|a| range.contains(&a))
        } else {
            let b = score("source", "sourceObjective")?;
            a.zip(b).is_some_and(|(a, b)| match ctx.literals[0] {
                "=" => a == b,
                "<" => a < b,
                "<=" => a <= b,
                ">" => a > b,
                ">=" => a >= b,
                _ => false,
            })
        })
    } else {
        return Err(CommandError::new("command.unknown.argument"));
    };
    let passed = (value > 0 || matched_empty) != unless;
    if !terminal {
        return Ok(i32::from(passed));
    }
    if !passed {
        return Err(if counted && unless {
            CommandError::with_args(
                "commands.execute.conditional.fail_count",
                [value.into()],
                None,
            )
        } else {
            CommandError::new("commands.execute.conditional.fail")
        });
    }
    if counted && !unless {
        feedback(
            game,
            sender,
            Text::translate("commands.execute.conditional.pass_count", [value.into()]),
        );
        Ok(value)
    } else {
        feedback(
            game,
            sender,
            Text::translate("commands.execute.conditional.pass", []),
        );
        Ok(1)
    }
}

pub(super) struct Store {
    previous: Option<Rc<Self>>,
    success: bool,
    target: Destination,
}

enum Destination {
    Score(Vec<String>, String),
    Data(nbt::Address, Rc<nbt::Path>, String, f64),
    Bar(String, &'static str),
}

impl Store {
    fn bind(
        game: &Game,
        sender: Sender,
        ctx: &Context<'_>,
        previous: Option<Rc<Self>>,
    ) -> ResultOf<Self> {
        let target = if ctx.has_literal("score") {
            let key = ctx.word("objective");
            scoreboard::scores::objective(game.world.board(), key)?;
            Destination::Score(holders(game, sender, ctx, "targets")?, key.to_owned())
        } else if ctx.has_literal("bossbar") {
            let key = arguments::normalise_id(ctx.word("id")).into_owned();
            if !game.world.board().bars.contains_key(key.as_str()) {
                return Err(CommandError::with_args(
                    "commands.bossbar.unknown",
                    [key.into()],
                    None,
                ));
            }
            Destination::Bar(
                key,
                if ctx.has_literal("max") {
                    "Max"
                } else {
                    "Value"
                },
            )
        } else {
            let Some(Argument::Double(scale)) = ctx.get("scale") else {
                unreachable!()
            };
            let address = nbt::Address::bind(game, sender, ctx, "target")?;
            address.validate_store(game, ctx.path())?;
            Destination::Data(
                address,
                Rc::clone(ctx.path()),
                ctx.literals[0].to_owned(),
                *scale,
            )
        };
        Ok(Self {
            target,
            success: ctx.has_literal("success"),
            previous,
        })
    }
    pub(super) fn write(&self, game: &mut Game, result: Option<i32>) {
        if let Some(previous) = &self.previous {
            previous.write(game, result);
        }
        let value = if self.success {
            i32::from(result.is_some())
        } else {
            result.unwrap_or(0)
        };
        match &self.target {
            Destination::Data(address, path, ty, scale) => {
                address.write(game, path, ty, *scale * f64::from(value))
            }
            Destination::Score(names, key) => {
                if let Some(id) = game.world.board().objective(key) {
                    for name in names {
                        game.world.board_mut().score_mut(name, id).value = value;
                        scoreboard::scores::value_changed(game, name, id);
                    }
                }
            }
            Destination::Bar(key, field) => {
                use glowberry_protocol::packets::scoreboard::{BossChange, BossEvent};
                let board = game.world.board_mut();
                let Some(bar) = board.bars.get_mut(key.as_str()) else {
                    return;
                };
                board.bars_changed = true;
                bar.data.insert(*field, value);
                let body = encode(&BossEvent(bar.id, BossChange::Progress(bar.progress())));
                let bar = &game.world.board().bars[key.as_str()];
                for player in game.all_players().filter(|p| bar.shown(p.uuid)) {
                    player.send_bytes(body.clone());
                }
            }
        }
    }
}

fn compare_blocks(
    game: &Game,
    from: BlockPos,
    to: BlockPos,
    dest: BlockPos,
    masked: bool,
) -> ResultOf<Option<i32>> {
    let (lo, hi) = world::bounding_box(from, to);
    let volume = world::box_volume(lo, hi);
    let limit = 32768;
    if volume > limit {
        return Err(CommandError::with_args(
            "commands.execute.blocks.toobig",
            [(limit as i32).into(), volume.to_string().into()],
            None,
        ));
    }
    let translate = |p: BlockPos| {
        BlockPos::new(
            dest.x.saturating_add(p.x - lo.x),
            dest.y.saturating_add(p.y - lo.y),
            dest.z.saturating_add(p.z - lo.z),
        )
    };
    world::check_region_loaded(game, lo, hi)?;
    world::check_region_loaded(game, dest, translate(hi))?;
    let data = |pos| {
        game.world.block_entity(pos).map(|be| {
            let mut data = be.data.save_nbt(pos, game.world.game_time());
            for key in ["x", "y", "z"] {
                data.remove(key);
            }
            data
        })
    };
    let mut count = 0;
    for z in lo.z..=hi.z {
        for y in lo.y..=hi.y {
            for x in lo.x..=hi.x {
                let p = BlockPos::new(x, y, z);
                let state = game.world.block(p);
                if masked && state.data().is_air() {
                    continue;
                }
                let q = translate(p);
                if state != game.world.block(q) || data(p) != data(q) {
                    return Ok(None);
                }
                count += 1;
            }
        }
    }
    Ok(Some(count))
}

fn predicate(game: &mut Game, n: &glowberry_nbt::Compound) -> ResultOf<bool> {
    let invalid = || CommandError::new("argument.resource_or_id.failed_to_parse");
    let ty = n.str("type").ok_or_else(invalid)?;
    Ok(match ty.strip_prefix("minecraft:").unwrap_or(ty) {
        "random_chance" => game.world.rng.next_f32() < n.float("chance").ok_or_else(invalid)?,
        "inverted" => !predicate(game, n.compound("term").ok_or_else(invalid)?)?,
        "all_of" | "any_of" => {
            let all = ty.ends_with("all_of");
            for term in n.list("terms").ok_or_else(invalid)? {
                if predicate(game, term.as_compound().ok_or_else(invalid)?)? != all {
                    return Ok(!all);
                }
            }
            all
        }
        "match_block" | "match_tool" => false,
        _ => return Err(invalid()),
    })
}
