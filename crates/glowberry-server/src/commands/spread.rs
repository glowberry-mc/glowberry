//! `/spreadplayers`. Vanilla scatters the groups at random, so only the
//! distances and the ground they land on can be compared with it.

use std::task::Poll;

use glowberry_protocol::packets::block::BlockPos;

use super::{
    arguments::Target,
    later::{Job, Outcome},
    *,
};
use crate::world::{View, World, chunk::ChunkPos};

/// How often groups are moved apart or off bad ground before giving up.
const ROUNDS: u32 = 10_000;
/// How far out vanilla still finds ground, near enough.
const REACH: f64 = 33_553_000.0;
/// The edge of the world, where whoever lands further out is put.
const EDGE: f64 = 3.0e7;
/// Pairs compared in a tick, so impossible ground can't hold the game up.
const SLICE: usize = 200_000;

pub(super) fn register(commands: &mut Dispatcher) {
    let arg = Builder::argument;
    let least = |min| CommandArgument::Float {
        min: Some(min),
        max: None,
    };
    let targets = || {
        arg("respectTeams", CommandArgument::Bool).then(
            arg(
                "targets",
                CommandArgument::Entity {
                    single: false,
                    players_only: false,
                },
            )
            .executes_world(start),
        )
    };
    let height = CommandArgument::Integer {
        min: None,
        max: None,
    };
    commands.register(
        Builder::literal("spreadplayers")
            .requires(later::LEVEL)
            .then(arg("center", CommandArgument::Vec2).then(
                arg("spreadDistance", least(0.)).then(
                    arg("maxRange", least(1.)).then(targets()).then(
                        Builder::literal("under").then(arg("maxHeight", height).then(targets())),
                    ),
                ),
            )),
    );
}

/// A slot can be used again while chunks load, so entities go by their ids.
#[derive(Clone, Copy)]
enum Member {
    Player(ConnId),
    Entity(i32),
}

/// Entities that land together: a team, or one entity on its own.
struct Group {
    members: Vec<Member>,
    at: [f64; 2],
    /// The feet height found at `at`, once its chunk has been looked at.
    ground: Option<f64>,
}

pub(super) struct Spread {
    /// Who the feedback comes from, even once they have gone.
    name: Text,
    center: [f64; 2],
    apart: f64,
    range: f64,
    /// The highest block feet may be in.
    ceiling: i32,
    teams: bool,
    groups: Vec<Group>,
    rounds: u32,
    /// Chunks looked at or needed since the groups last moved.
    waiting: Vec<ChunkPos>,
    /// Chunks asked for that aren't here yet, even if the group that needed
    /// one has moved on.
    asked: Vec<ChunkPos>,
}

fn start(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<(), CommandError> {
    let (
        Some(&Argument::Horizontal(center)),
        Some(&Argument::Float(apart)),
        Some(&Argument::Float(range)),
        Some(&Argument::Bool(teams)),
    ) = (
        ctx.get("center"),
        ctx.get("spreadDistance"),
        ctx.get("maxRange"),
        ctx.get("respectTeams"),
    )
    else {
        unreachable!()
    };
    let targets = ctx.selection("targets", game, source);
    if targets.is_empty() {
        return Err(CommandError::new("argument.entity.notfound.entity"));
    }
    let top = game.world.max_y() + 1;
    let ceiling = match ctx.get("maxHeight") {
        Some(&Argument::Int(height)) if height < game.world.min_y() => {
            return Err(CommandError::with_args(
                "commands.spreadplayers.failed.invalid.height",
                [height.into(), game.world.min_y().into()],
                None,
            ));
        }
        Some(&Argument::Int(height)) => height.min(top),
        _ => top,
    };
    let mut spread = Spread {
        name: source.name(game),
        center: center.horizontal(source.location(game).0),
        apart: apart.into(),
        range: range.into(),
        ceiling,
        teams,
        groups: Vec::new(),
        rounds: 0,
        waiting: Vec::new(),
        asked: Vec::new(),
    };
    for members in group(game, targets, teams) {
        let at = spread.scatter(&mut game.world);
        spread.groups.push(Group {
            members,
            at,
            ground: None,
        });
    }
    later::start(game, source, ctx, Job::Spread(spread))
}

/// Gathers team mates. Everything that isn't a player on a team counts as
/// one more team.
fn group(game: &Game, targets: Vec<Target>, teams: bool) -> Vec<Vec<Member>> {
    let mut groups: Vec<(Option<String>, Vec<Member>)> = Vec::new();
    for target in targets {
        let mut team = None;
        let member = match target {
            Target::Player(conn) => {
                team = scoreboard::holder(game, target)
                    .and_then(|name| Some(game.world.board().team(&name)?.name().to_owned()));
                Member::Player(conn)
            }
            Target::Entity(dimension, slot) => {
                let mut sets = game.entity_sets();
                let Some((.., pool)) = sets.find(|(d, ..)| *d == dimension) else {
                    continue;
                };
                Member::Entity(pool.identity(slot).0)
            }
        };
        match groups.iter_mut().find(|(key, _)| teams && *key == team) {
            Some((_, members)) => members.push(member),
            None => groups.push((team, vec![member])),
        }
    }
    groups.into_iter().map(|(_, members)| members).collect()
}

fn distance(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

impl Spread {
    /// The chunks to keep while the ground is looked at.
    pub fn views(&self) -> impl Iterator<Item = View> {
        self.waiting
            .iter()
            .map(|&center| View { center, radius: 1 })
    }

    pub fn reading(&self) -> usize {
        self.asked.len()
    }

    fn scatter(&self, world: &mut World) -> [f64; 2] {
        self.center
            .map(|n| n - self.range + world.rng.next_f64() * 2. * self.range)
    }

    /// The least distance between two groups, or zero for a single one.
    fn least(&self) -> f64 {
        let groups = self.groups.iter().enumerate();
        groups
            .flat_map(|(i, a)| self.groups[i + 1..].iter().map(|b| distance(a.at, b.at)))
            .min_by(f64::total_cmp)
            .unwrap_or(0.)
    }

    /// Moves groups that are too close away from each other. Returns
    /// whether any had to move.
    fn push(&mut self, world: &mut World) -> bool {
        let mut moved = false;
        for index in 0..self.groups.len() {
            let at = self.groups[index].at;
            let mut away = [0.; 2];
            let mut crowded = false;
            for (other, group) in self.groups.iter().enumerate() {
                if other != index && distance(at, group.at) < self.apart {
                    crowded = true;
                    away[0] += at[0] - group.at[0];
                    away[1] += at[1] - group.at[1];
                }
            }
            if !crowded {
                continue;
            }
            moved = true;
            let length = away[0].hypot(away[1]);
            let to = if length > 0. {
                // Part of the way, as the others move too.
                let step = self.apart / 2. / length;
                std::array::from_fn(|i| {
                    (at[i] + away[i] * step)
                        .clamp(self.center[i] - self.range, self.center[i] + self.range)
                })
            } else {
                at
            };
            // Groups on one spot or pinned in a corner can't be pushed.
            let to = if to == at { self.scatter(world) } else { to };
            self.place(index, to);
        }
        moved
    }

    fn place(&mut self, index: usize, at: [f64; 2]) {
        self.groups[index].at = at;
        self.groups[index].ground = None;
    }

    /// `reads` is how many more chunks may be asked for.
    pub fn poll(&mut self, game: &mut Game, source: Sender, reads: &mut usize) -> Poll<Outcome> {
        *reads += self.asked.len();
        self.asked.retain(|&pos| game.world.is_loading(pos));
        *reads -= self.asked.len();
        let pairs = self.groups.len().pow(2);
        for _ in 0..(SLICE / pairs).max(1) {
            if self.rounds == ROUNDS {
                return Poll::Ready(Err(self.failure()));
            }
            if self.push(&mut game.world) {
                self.rounds += 1;
                continue;
            }
            self.waiting.clear();
            let mut loading = false;
            let mut moved = false;
            for index in 0..self.groups.len() {
                let group = &self.groups[index];
                let found = if !group.at.iter().all(|n| n.abs() <= REACH) {
                    // Nor is there any at a place that isn't a number.
                    None
                } else {
                    // Whoever lands past the edge ends up on it, so that is
                    // the ground that matters. No chunk past it is loaded.
                    let [x, z] = group.at.map(|n| n.floor().clamp(-EDGE, EDGE - 1.) as i32);
                    let pos = ChunkPos::of_block(BlockPos { x, y: 0, z });
                    if !self.waiting.contains(&pos) {
                        self.waiting.push(pos);
                    }
                    if group.ground.is_some() {
                        continue;
                    }
                    if game.world.loaded(pos).is_none() {
                        loading = true;
                        if *reads > 0 && !self.asked.contains(&pos) {
                            *reads -= 1;
                            self.asked.push(pos);
                            game.world.chunk(pos);
                        }
                        continue;
                    }
                    ground(&game.world, x, z, self.ceiling)
                };
                match found {
                    Some(y) => self.groups[index].ground = Some(y),
                    None => {
                        let at = self.scatter(&mut game.world);
                        self.place(index, at);
                        moved = true;
                    }
                }
            }
            if moved {
                self.rounds += 1;
            } else if loading {
                return Poll::Pending;
            } else {
                return Poll::Ready(Ok(self.finish(game, source)));
            }
        }
        Poll::Pending
    }

    fn key(&self, teams: &'static str, entities: &'static str) -> &'static str {
        if self.teams { teams } else { entities }
    }

    /// The count, the centre and a distance, as both replies show them.
    fn figures(&self, distance: f64) -> [TranslationArg; 4] {
        let [x, z] = self.center.map(|n| n as f32);
        let distance = if distance.is_finite() {
            // Java rounds halves up when it formats.
            format!("{:.2}", (distance * 100.).round() / 100.)
        } else {
            "Infinity".to_owned()
        };
        [
            (self.groups.len() as i32).into(),
            x.into(),
            z.into(),
            distance.into(),
        ]
    }

    fn failure(&self) -> CommandError {
        CommandError::with_args(
            self.key(
                "commands.spreadplayers.failed.teams",
                "commands.spreadplayers.failed.entities",
            ),
            self.figures(self.least()),
            None,
        )
    }

    fn finish(&self, game: &mut Game, source: Sender) -> i32 {
        let dimension = game.dimension();
        let mut total = 0.;
        let mut count = 0;
        for (index, group) in self.groups.iter().enumerate() {
            let y = group.ground.expect("ground was found");
            // Measured between the spots chosen, not the blocks landed on.
            let nearest = self
                .groups
                .iter()
                .enumerate()
                .filter(|&(other, _)| other != index)
                .map(|(_, other)| distance(group.at, other.at))
                .fold(f64::INFINITY, f64::min);
            for &member in &group.members {
                total += nearest;
                count += 1;
                // A player past the edge ends up right on it. Anything else
                // stays in the last chunk that is loaded.
                let edge = match member {
                    Member::Player(_) => EDGE,
                    Member::Entity(_) => EDGE - 0.5,
                };
                let [x, z] = group.at.map(|n| (n.floor() + 0.5).clamp(-edge, edge));
                game.spread_to(member, dimension, [x, y, z]);
                game.enter(dimension);
            }
        }
        let average = if count < 2 {
            0.
        } else {
            total / f64::from(count)
        };
        feedback_from(
            game,
            source,
            &self.name,
            Text::translate(
                self.key(
                    "commands.spreadplayers.success.teams",
                    "commands.spreadplayers.success.entities",
                ),
                self.figures(average),
            ),
        );
        self.groups.len() as i32
    }
}

/// Where feet land in a column: the highest two blocks of air with
/// something under them, provided that will hold a player up.
fn ground(world: &World, x: i32, z: i32, ceiling: i32) -> Option<f64> {
    let state = |y| world.block(BlockPos { x, y, z });
    let mut air = [state(ceiling + 1), state(ceiling)].map(|state| state.data().is_air());
    for y in (world.min_y()..ceiling).rev() {
        let below = state(y);
        if air == [true; 2] && !below.data().is_air() {
            return below.data().is_ocean_floor().then_some(f64::from(y + 1));
        }
        air = [air[1], below.data().is_air()];
    }
    None
}

impl Game {
    /// Puts an entity down at `to`, crossing dimensions if it has to.
    fn spread_to(&mut self, member: Member, dimension: Dimension, to: [f64; 3]) {
        match member {
            Member::Player(conn) => {
                let Some(index) = self.locate(conn) else {
                    return;
                };
                let player = &self.players[index];
                // Vanilla counts the dead but leaves them be, once the body
                // has had its second to go.
                if player.vitals.is_dead() {
                    return;
                }
                let angles = [player.yaw, player.pitch];
                if self.dimension() == dimension {
                    let relative = [false, false, false, true, true];
                    self.teleport_player(index, to, angles, relative);
                } else {
                    self.change_dimension(index, dimension, to, angles, false);
                }
            }
            Member::Entity(id) => {
                if let Some(slot) = self.move_entity(id, dimension, to) {
                    self.settle_entity(slot, None);
                }
            }
        }
    }
}
