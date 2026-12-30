//! One replacement batch at a time, as in the two frozen requests in
//! test_instances.py. Only a live batch owns the models and chunk views.

use super::*;
use crate::block::flags::SEND;
use crate::{host::Instant, world::View};
use glowberry_data::property::TestBlockAction;

pub(super) const COPIES: usize = 100;
pub(super) const CELLS: i64 = (LONGEST as i64 + 2).pow(3);
const TIME: u32 = 24_000;
const REPORTS: usize = 400;

#[derive(Default)]
pub(super) enum Target {
    #[default]
    Editor,
    Existing,
    New {
        first: BlockPos,
        copies: usize,
        columns: usize,
        rotation: Rotation,
    },
    Reset,
}

#[derive(Default)]
pub(super) struct Request {
    pub target: Target,
    pub existing: Vec<(BlockPos, Instance)>,
    pub times: usize,
    pub until_failed: bool,
    pub verify: bool,
}

pub(super) fn cancel(game: &mut Game) {
    // A stop issued by setup runs teardown after the original settings
    // return. A replacement instead tears down with the overrides in force.
    if game
        .game_tests
        .as_ref()
        .is_some_and(|batch| batch.setting_up)
    {
        environment::restore(game);
    }
    stop(game);
}

pub(super) fn stop(game: &mut Game) {
    game.test_generation = game.test_generation.wrapping_add(1);
    if let Some(batch) = game.game_tests.take() {
        let here = game.dimension();
        game.enter(batch.dimension);
        environment::finish(game, &batch.groups[batch.active].changes);
        game.views_changed = true;
        game.enter(here);
    } else {
        // A teardown can itself replace the batch. Do not run its hooks twice.
        environment::restore(game);
    }
}

pub(in crate::game::commands) fn authorised(game: &Game, source: Sender) -> Option<usize> {
    let index = if let Some(conn) = source.conn(game) {
        game.players.iter().position(|p| p.conn == conn)?
    } else {
        // A function using execute as has an actor but no reply connection.
        let Sender::Branch(branch) = source else {
            return None;
        };
        let actor = branch.actor?;
        game.players.iter().position(|p| p.entity_id == actor)?
    };
    game.is_builder(index).then_some(index)
}

pub(super) fn too_large() -> CommandError {
    CommandError::with_args("commands.test.error.too_large", [LONGEST.into()], None)
}

pub(super) fn check_area(game: &Game, space: Area) -> Result<(), CommandError> {
    if space.min.y < game.world.min_y()
        || space.max.y > game.world.max_y()
        || [space.min, space.max].iter().any(|p| {
            !(-30_000_000..30_000_000).contains(&p.x) || !(-30_000_000..30_000_000).contains(&p.z)
        })
    {
        return Err(CommandError::new("argument.pos.outofworld"));
    }
    Ok(())
}

pub(super) fn install(game: &mut Game, pos: BlockPos, block: Instance) {
    game.edit_blocks(|level| {
        level.set_block(pos, block::TEST_INSTANCE_BLOCK, SEND);
    });
    game.world
        .set_block_entity(pos, BlockEntityData::Instance(Box::new(block)));
    game.edit_blocks(|level| level.sync_block_entity(pos));
}

impl Request {
    pub fn editor(pos: BlockPos, block: Instance) -> Self {
        Self {
            existing: vec![(pos, block)],
            times: 1,
            ..Self::default()
        }
    }

    pub fn prepare(self, game: &mut Game, tests: Vec<TestInfo>) -> Result<Work, CommandError> {
        if tests.len() > COPIES {
            return Err(CommandError::new("Too many tests in this batch."));
        }
        let mut groups = Vec::<Group>::new();
        for test in &tests {
            if !groups.iter().any(|g| g.name == test.environment) {
                groups.push(Group {
                    name: test.environment,
                    changes: if matches!(self.target, Target::Reset) {
                        Default::default()
                    } else {
                        environment::parse(*test)?.into()
                    },
                    sites: Vec::new(),
                });
            }
        }
        let generation = game.test_generation.wrapping_add(1);
        stop(game);
        let stage = self.templates(tests, groups, Vec::new(), 16 << 20);
        let mut work = Work::new(stage);
        work.test = Some((generation, 1200));
        Ok(work)
    }

    fn templates(
        self,
        tests: Vec<TestInfo>,
        groups: Vec<Group>,
        mut models: Vec<(&'static str, Model)>,
        mut remaining: usize,
    ) -> Stage {
        let test = tests
            .iter()
            .copied()
            .find(|test| !models.iter().any(|(id, _)| *id == test.structure))
            .expect("a selection needs a template");
        find(test.structure, move |game, source, found| {
            if authorised(game, source).is_none() {
                return Ok(ControlFlow::Break(0));
            }
            let Some((model, _)) = found else {
                if matches!(self.target, Target::Editor) {
                    error(game, source, self.existing[0].0, NO_STRUCTURE);
                } else {
                    CommandError::with_args(
                        "commands.test.error.structure_not_found",
                        [test.structure.into()],
                        None,
                    )
                    .send(game, source, "");
                    if matches!(self.target, Target::Reset) {
                        return Err(CommandError::new("commands.test.clear.error.no_tests"));
                    }
                    source.reply(game, Text::translate("commands.test.no_tests", []));
                }
                return Ok(ControlFlow::Break(0));
            };
            let size = model.size();
            if !fits_size(size) || size.contains(&0) {
                return Err(too_large());
            }
            if let Model::Saved(saved) = &model {
                let copies = match self.target {
                    Target::New { copies, .. } => copies,
                    _ => 1,
                };
                let count = tests
                    .iter()
                    .filter(|t| t.structure == test.structure)
                    .count()
                    * copies;
                remaining = remaining
                    .checked_sub(saved.weight().saturating_mul(count))
                    .ok_or_else(|| {
                        CommandError::new("Too much structure data in this test batch.")
                    })?;
            }
            models.push((test.structure, model));
            if tests
                .iter()
                .any(|test| !models.iter().any(|(id, _)| *id == test.structure))
            {
                return Ok(ControlFlow::Continue(
                    self.templates(tests, groups, models, remaining),
                ));
            }
            self.load(game, tests, groups, models)
        })
    }

    fn load(
        self,
        game: &mut Game,
        tests: Vec<TestInfo>,
        mut groups: Vec<Group>,
        models: Vec<(&'static str, Model)>,
    ) -> Step {
        let mut areas = Vec::new();
        let mut loads = Vec::new();
        let mut cells = 0;
        let ordered_names: Vec<_> = groups.iter().map(|g| g.name).collect();
        let mut add = |test: TestInfo, pos: BlockPos, mut block: Instance| {
            let index = models
                .iter()
                .position(|(id, _)| *id == test.structure)
                .expect("loaded template");
            let model = &models[index].1;
            let size = model.size();
            block.test = Some(test.id.into());
            if !matches!(self.target, Target::Reset) {
                block.size = size;
            }
            block.status = TestStatus::Cleared;
            block.error = None;
            let plan = layout(pos, &block, model).ok_or_else(too_large)?;
            let mut space = if matches!(self.target, Target::Reset) {
                plan.needed.around(Area::new(pos, pos))
            } else {
                plan.enclosed()
            };
            if self.verify {
                for rotation in &Rotation::ALL[1..] {
                    let mut turned = block.clone();
                    turned.rotation = *rotation;
                    let other = layout(pos, &turned, model).ok_or_else(too_large)?;
                    space = space.around(other.enclosed());
                }
            }
            let site = Site {
                test,
                model: index,
                pos,
                block,
                plan,
                signals: Vec::new(),
                began: Instant::now(),
            };
            check_area(game, space)?;
            cells += space.volume();
            if cells > CELLS || areas.len() >= COPIES {
                return Err(CommandError::new("Too many blocks in this test batch."));
            }
            if areas
                .iter()
                .any(|(_, other): &(Dimension, Area)| other.overlaps(&space))
            {
                return Err(CommandError::new("Test boxes overlap."));
            }
            areas.push((game.dimension(), space));
            // Scheduled ticks need all eight neighbours before a block
            // test starts. Keep the extra chunks out of overlap checks.
            let load = if test.function.is_none() && !matches!(self.target, Target::Reset) {
                Area::new(
                    space.min.offset([-16, 0, -16]),
                    space.max.offset([16, 0, 16]),
                )
            } else {
                space
            };
            loads.push((game.dimension(), load));
            groups
                .iter_mut()
                .find(|g| g.name == test.environment)
                .expect("selected group")
                .sites
                .push(site);
            Ok(size)
        };
        if let Target::New {
            first,
            copies,
            columns,
            rotation,
        } = self.target
        {
            let mut offset = [0; 3];
            let mut row = 0;
            let mut ordered = tests;
            ordered.sort_by_key(|test| {
                ordered_names
                    .iter()
                    .position(|name| *name == test.environment)
            });
            for (i, test) in ordered
                .into_iter()
                .flat_map(|test| std::iter::repeat_n(test, copies))
                .enumerate()
            {
                let mut block = Instance::default();
                block.rotation = rotation;
                let [mut width, _, mut depth] = add(test, first.offset(offset), block)?;
                if self.verify {
                    width = width.max(depth);
                    depth = width;
                } else if rotation.swaps_axes() {
                    std::mem::swap(&mut width, &mut depth);
                }
                row = row.max(depth);
                offset[0] += width + 5;
                if (i + 1).is_multiple_of(columns) {
                    offset[0] = 0;
                    offset[2] += row + 7;
                    row = 0;
                }
            }
        } else {
            for (test, (pos, block)) in tests.into_iter().zip(&self.existing) {
                add(test, *pos, block.clone())?;
            }
        }
        let edit = Edit::new(game, &areas, |_, _| Ok(0))?.with_test_neighbours(&loads);
        let start = move |game: &mut Game, source: Sender| {
            if authorised(game, source).is_none()
                || self
                    .existing
                    .iter()
                    .any(|(pos, block)| game.world.instance(*pos) != Some(block))
            {
                return Ok(ControlFlow::Break(0));
            }
            let count = areas.len() as i32;
            if matches!(self.target, Target::Reset) {
                for site in groups.into_iter().flat_map(|g| g.sites) {
                    site.place(game, &models[site.model].1, false);
                    reset_message(game, source, site.test.id);
                }
                feedback(
                    game,
                    source,
                    Text::translate("commands.test.reset.success", [count.into()]),
                );
                return Ok(ControlFlow::Break(count));
            }
            let editor = matches!(self.target, Target::Editor);
            if editor {
                source.reply(
                    game,
                    Text::translate(
                        "test_instance_block.starting",
                        [groups[0].sites[0].test.id.into()],
                    ),
                );
            } else if !self.verify {
                source.reply(
                    game,
                    Text::translate("commands.test.run.running", [count.into()]),
                );
            }
            let batch = Batch {
                dimension: game.dimension(),
                groups,
                active: 0,
                setting_up: false,
                models,
                optional: 0,
                areas,
                source: chain::Source::new(game, source),
                editor,
                verify: self.verify,
                times: self.times,
                until_failed: self.until_failed,
                round: 0,
                total: 0,
                failed: 0,
                elapsed: 0,
                age: 0,
            };
            Box::new(batch).start(game);
            Ok(ControlFlow::Break(1))
        };
        Ok(ControlFlow::Continue(Stage::Load(edit, Box::new(start))))
    }
}

struct Group {
    name: &'static str,
    changes: std::sync::Arc<[environment::Change]>,
    sites: Vec<Site>,
}

struct Site {
    test: TestInfo,
    model: usize,
    pos: BlockPos,
    block: Instance,
    plan: Layout,
    signals: Vec<BlockPos>,
    began: Instant,
}

impl Layout {
    fn enclosed(&self) -> Area {
        walled(self.needed)
    }
}

/// The box and the layer of blocks around it.
pub(super) fn walled(inside: Area) -> Area {
    Area::new(inside.min.offset([-1; 3]), inside.max.offset([1; 3]))
}

fn wall(inside: Area) -> impl Iterator<Item = BlockPos> {
    let cells = walled(inside).cells().map(|(_, at)| at);
    cells.filter(move |&at| !inside.contains(at))
}

/// Takes away what a run put around its box, and nothing else there.
pub(super) fn remove_barriers(game: &mut Game, inside: Area) {
    game.edit_blocks(|level| {
        for at in wall(inside) {
            if level.block(at) == block::BARRIER {
                level.set_block(at, block::AIR, SEND);
            }
        }
    });
}

impl Site {
    fn build_barriers(&self, game: &mut Game) {
        game.edit_blocks(|level| {
            for at in wall(self.plan.inside).filter(|&at| at != self.pos) {
                level.set_block(at, block::BARRIER, SEND);
            }
        });
    }

    fn place(&self, game: &mut Game, model: &Model, run: bool) {
        install(game, self.pos, self.block.clone());
        if run {
            self.build_barriers(game);
        }
        self.plan.restore(game, model);
    }

    fn status(&mut self, game: &mut Game, status: TestStatus, message: Option<Tag>) {
        self.block.status = status;
        self.block.error = message;
        game.world.set_block_entity(
            self.pos,
            BlockEntityData::Instance(Box::new(self.block.clone())),
        );
        game.edit_blocks(|level| level.sync_block_entity(self.pos));
    }

    fn step(&mut self, game: &mut Game, test: TestInfo, tick: u32) -> Option<Result<(), Text>> {
        use TestBlockAction::*;
        if let Some(function) = test.function {
            return Some(if function == "minecraft:always_pass" {
                Ok(())
            } else {
                Err(Text::plain("Unknown test function"))
            });
        }
        let failure = |why: TranslationArg| {
            Some(Err(Text::translate(
                "test.error.tick",
                [why, (tick as i32).into()],
            )))
        };
        let missing =
            |key, mode| failure(Text::translate(key, [Text::translate(mode, []).into()]).into());
        if tick == 0 {
            let mut start = None;
            for (_, at) in self.plan.inside.cells() {
                let Some(BlockEntityData::Test(signal)) =
                    game.world.block_entity(at).map(|e| &e.data)
                else {
                    continue;
                };
                match signal.mode {
                    Start if start.replace(at).is_some() => {
                        return missing("test_block.error.too_many", "test_block.mode.start");
                    }
                    Accept | Fail => {
                        if self.signals.len() == 512 {
                            return Some(Err(Text::plain("Too many test blocks")));
                        }
                        self.signals.push(at);
                    }
                    _ => {}
                }
            }
            let Some(at) = start else {
                return missing("test_block.error.missing", "test_block.mode.start");
            };
            if let Some(entity) = game.world.block_entity_mut(at)
                && let BlockEntityData::Test(signal) = &mut entity.data
            {
                signal.powered = true;
            }
            game.edit_blocks(|level| {
                level.sync_block_entity(at);
                level.notify_neighbours(at, block::TEST_BLOCK.block());
            });
        }
        let mut accept = false;
        for &at in &self.signals {
            if let Some(BlockEntityData::Test(signal)) =
                game.world.block_entity(at).map(|e| &e.data)
            {
                match signal.mode {
                    Accept => {
                        accept = true;
                        if signal.powered {
                            return Some(Ok(()));
                        }
                    }
                    Fail if signal.powered && tick > 0 => {
                        let message = signal.message.chars().take(512).collect::<String>();
                        return failure(if message.is_empty() {
                            Text::translate("test.error.fail", []).into()
                        } else {
                            message.into()
                        });
                    }
                    _ => {}
                }
            }
        }
        if tick > 0 && !accept {
            return missing("test_block.error.missing", "test_block.mode.accept");
        }
        if tick >= test.limit {
            return Some(Err(Text::plain(format!(
                "Didn't succeed or fail within {} ticks",
                test.limit
            ))));
        }
        None
    }
}

pub(in crate::game) struct Batch {
    dimension: Dimension,
    source: chain::Source,
    groups: Vec<Group>,
    active: usize,
    setting_up: bool,
    models: Vec<(&'static str, Model)>,
    optional: usize,
    areas: Vec<(Dimension, Area)>,
    editor: bool,
    verify: bool,
    times: usize,
    until_failed: bool,
    round: usize,
    total: usize,
    failed: usize,
    age: u32,
    elapsed: u32,
}

enum Progress {
    Waiting,
    Next(usize),
    Done,
}

impl Batch {
    pub(in crate::game) fn views(&self, dimension: Dimension) -> impl Iterator<Item = View> + '_ {
        self.areas
            .iter()
            .filter(move |(there, _)| *there == dimension)
            .flat_map(|(_, area)| area.chunks().map(|center| View { center, radius: 1 }))
    }

    fn start(mut self: Box<Self>, game: &mut Game) {
        // Make the batch visible to /test stop even inside its own setup.
        let changes = self.groups[self.active].changes.clone();
        game.views_changed = true;
        self.setting_up = true;
        game.game_tests = Some(self);
        if environment::start(game, &changes) {
            let mut batch = game.game_tests.take().expect("unchanged batch");
            batch.setting_up = false;
            batch.place(game);
            game.game_tests = Some(batch);
        }
    }

    fn place(&mut self, game: &mut Game) {
        let group = &mut self.groups[self.active];
        if !self.editor {
            let n = if self.verify { self.round as i32 } else { 0 };
            feedback(
                game,
                Sender::Branch(self.source),
                Text::translate(
                    "commands.test.batch.starting",
                    [group.name.into(), n.into()],
                ),
            );
        }
        for site in &mut group.sites {
            site.block.status = TestStatus::Cleared;
            site.block.error = None;
            site.signals.clear();
            if self.verify {
                // A turned box may not cover all of the last one.
                if self.round > 0 {
                    clear(game, site.plan.inside);
                }
                site.block.rotation = Rotation::ALL[self.round];
                site.plan = layout(site.pos, &site.block, &self.models[site.model].1)
                    .expect("checked rotation");
            }
            site.place(game, &self.models[site.model].1, true);
        }
        self.age = 0;
    }

    fn advance(&mut self, game: &mut Game, frozen: bool) -> Progress {
        let source = Sender::Branch(self.source);
        let group = &mut self.groups[self.active];
        if authorised(game, source).is_none()
            || group
                .sites
                .iter()
                .any(|site| game.world.instance(site.pos) != Some(&site.block))
        {
            return Progress::Done;
        }
        if frozen {
            return Progress::Waiting;
        }
        self.age += 1;
        self.elapsed += 1;
        let mut waiting = false;
        for site in &mut group.sites {
            if site.block.status == TestStatus::Finished {
                continue;
            }
            let Some(tick) = self.age.checked_sub(site.test.setup + 2) else {
                waiting = true;
                continue;
            };
            if tick == 0 {
                site.began = Instant::now();
            }
            let result = if self.elapsed >= TIME {
                Some(Err(Text::plain("Test batch timed out")))
            } else {
                site.step(game, site.test, tick)
            };
            let Some(result) = result else {
                if tick == 0 {
                    site.status(game, TestStatus::Running, None);
                }
                waiting = true;
                continue;
            };
            self.total += 1;
            let name = site.test.id;
            let ms = site.began.elapsed().as_millis();
            let (mut line, color, error) = match result {
                Ok(()) => (
                    format!("{name} passed! ({ms}ms / {tick}gameticks)"),
                    "green",
                    None,
                ),
                Err(message) => {
                    self.failed += 1;
                    self.optional += usize::from(!site.test.required);
                    (
                        format!("{name} failed! {}", names::plain(&message)),
                        if site.test.required { "red" } else { "yellow" },
                        Some(message.to_nbt()),
                    )
                }
            };
            if !self.verify && self.times != 1 {
                let left = if self.times == 0 {
                    String::new()
                } else {
                    format!(", Left: {:4}", self.times - self.round - 1)
                };
                let prefix = format!(
                    "[Run: {:4}, Ok: {:4}, Fail: {:4}{left}]",
                    self.total,
                    self.total - self.failed,
                    self.failed
                );
                if error.is_none() {
                    line = format!("{name} passed! {ms}ms");
                }
                line = format!("{prefix:<53}{line}");
            }
            game.broadcast(&play::SystemChat {
                text: &Text::plain(line).color(color),
                overlay: false,
            });
            site.status(game, TestStatus::Finished, error);
            remove_barriers(game, site.plan.inside);
        }
        if waiting {
            return Progress::Waiting;
        }
        self.round += 1;
        let next = if self.times == 0 || self.round < self.times {
            self.active
        } else {
            self.active + 1
        };
        if let Some(group) = self.groups.get(next)
            && self.total + group.sites.len() <= REPORTS
            && self.elapsed < TIME
            && !(self.until_failed && self.failed != 0)
        {
            return Progress::Next(next);
        }
        if !self.editor {
            feedback(
                game,
                Sender::Branch(self.source),
                Text::translate("commands.test.summary", [(self.total as i32).into()])
                    .color("white"),
            );
            if self.failed == self.optional {
                feedback(
                    game,
                    Sender::Branch(self.source),
                    Text::translate("commands.test.summary.all_required_passed", []).color("green"),
                );
            }
            for (count, key) in [
                (self.failed - self.optional, "commands.test.summary.failed"),
                (self.optional, "commands.test.summary.optional_failed"),
            ] {
                if count != 0 {
                    CommandError::with_args(key, [(count as i32).into()], None)
                        .send(game, source, "");
                }
            }
        }
        Progress::Done
    }
}

impl Game {
    pub(in crate::game) fn tick_game_tests(&mut self, frozen: bool) {
        let Some(mut batch) = self.game_tests.take() else {
            return;
        };
        let progress = if batch.dimension == self.dimension() {
            batch.advance(self, frozen)
        } else {
            Progress::Waiting
        };
        if matches!(progress, Progress::Waiting) {
            self.game_tests = Some(batch);
            return;
        }
        self.views_changed = true;
        if environment::finish(self, &batch.groups[batch.active].changes)
            && let Progress::Next(next) = progress
        {
            if next != batch.active {
                batch.active = next;
                batch.round = 0;
            }
            batch.start(self);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::{GameMode, entity_chunks::tests::load, tests::joined_game};
    use crate::world::{chunk::ChunkPos, wait::Wait};

    const POS: BlockPos = BlockPos::new(2, -60, 2);

    fn builder(game: &mut Game) {
        game.shared
            .admin
            .write()
            .unwrap()
            .grant(game.players[0].uuid, "alice".into(), 2);
        game.players[0].game_mode = GameMode::Creative;
        game.players[0].position = [2.5, -60., -1.];
        game.players[0].awaiting_teleport = None;
        load(game, ChunkPos::of_block(POS));
    }

    fn ready(game: &mut Game) {
        let mut wait = Wait::new("a test structure");
        while !game.later.is_empty() {
            wait.on_world(&game.world);
            game.tick();
        }
    }

    #[test]
    fn game_test_environments_restore_named_settings_even_on_disk() {
        use crate::game::commands::replay::Replay;
        use glowberry_anvil::{Difficulty, GameRules, LevelData, WeatherData, WorldClocks};
        if !crate::packs::tests::alone() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let pack = dir.path().join("datapacks/tests");
        let write = |name: &str, body: &str| {
            let file = pack.join(name);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, body).unwrap();
        };
        write(
            "pack.mcmeta",
            r#"{"pack":{"description":"Tests","min_format":129,"max_format":129}}"#,
        );
        write(
            "data/p/test_environment/a.json",
            r#"{"type":"all_of","definitions":[
            {"type":"timeline_attributes","timelines":["day"]},
            {"type":"clock_time","clock":"overworld","time":7000},
            {"type":"game_rules","rules":{"random_tick_speed":13}},
            {"type":"weather","weather":"thunder"},
            {"type":"difficulty","difficulty":"hard"},
            {"type":"function","setup":"p:up","teardown":"p:down"}
        ]}"#,
        );
        write(
            "data/p/function/up.mcfunction",
            "gamerule fall_damage false",
        );
        write(
            "data/p/function/down.mcfunction",
            "data merge storage p:s {done:1b}",
        );
        write(
            "data/p/test_environment/b.json",
            r#"{"type":"difficulty","difficulty":"normal"}"#,
        );
        write(
            "data/p/test_environment/unsupported.json",
            r#"{"type":"all_of","definitions":[{"type":"timeline_attributes","timelines":["p:missing"]}]}"#,
        );
        for stage in ["setup", "teardown"] {
            for action in ["stop", "replace"] {
                let name = format!("{stage}_{action}");
                let command = if action == "stop" {
                    "stop"
                } else {
                    "run p:run_b"
                };
                write(
                    &format!("data/p/function/{name}.mcfunction"),
                    &format!("execute as @a[name=Alice] at @s run test {command}"),
                );
                write(
                    &format!("data/p/test_environment/{name}.json"),
                    &format!(
                        r#"{{"type":"all_of","definitions":[
                        {{"type":"difficulty","difficulty":"hard"}},
                        {{"type":"function","{stage}":"p:{name}"}},
                        {{"type":"game_rules","rules":{{"random_tick_speed":23}}}}
                    ]}}"#
                    ),
                );
                write(
                    &format!("data/p/test_instance/{name}.json"),
                    &format!(
                        r#"{{"type":"function","function":"minecraft:always_pass","structure":"minecraft:empty","environment":"p:{name}","max_ticks":20}}"#
                    ),
                );
            }
        }
        for (name, environment) in [
            ("run_a", "a"),
            ("run_b", "b"),
            ("run_c", "a"),
            ("bad", "unsupported"),
        ] {
            write(
                &format!("data/p/test_instance/{name}.json"),
                &format!(
                    r#"{{"type":"function","function":"minecraft:always_pass","structure":"minecraft:empty","environment":"p:{environment}","max_ticks":20,"setup_ticks":10}}"#
                ),
            );
        }
        let mut replay = Replay::open_on_threads(dir, r#"{"level-type":"minecraft:flat"}"#);
        replay.join("Alice");
        replay.arrive();
        let game = &mut replay.game;
        builder(game);
        let clock = glowberry_data::world_clock_id("minecraft:overworld").unwrap();
        for cmd in [
            "tick freeze",
            "time set 1200",
            "difficulty easy",
            "gamerule random_tick_speed 7",
            "weather clear",
        ] {
            execute(game, 0, cmd);
        }
        execute(game, 0, "test run p:*");
        assert!(game.game_tests.is_none() && game.later.is_empty());
        execute(game, 0, "test run p:run*");
        ready(game);
        assert_eq!(game.world.clock(clock).total_ticks, 7000);
        execute(game, 0, "time set 18000");
        assert_eq!(game.world.sky_level(), 4. * (4. / 15.));
        game.world.settle_sky();
        assert_eq!(game.world.sky_darken(), 13);
        assert_eq!(game.world.difficulty(), Difficulty::Hard);
        assert_eq!(
            game.world
                .game_rules()
                .get_int("minecraft:random_tick_speed", 0),
            13
        );
        assert!(
            !game
                .world
                .game_rules()
                .get_bool("minecraft:fall_damage", true)
        );
        for cmd in [
            "time set 4000",
            "difficulty normal",
            "gamerule random_tick_speed 23",
        ] {
            execute(game, 0, cmd);
        }
        game.save_and_flush();
        let path = replay.dir.path();
        let clocks = WorldClocks::read(path).unwrap().unwrap();
        assert_eq!(clocks.overworld_ticks(), 1200);
        assert_eq!(
            LevelData::read(path).unwrap().unwrap().difficulty(),
            Difficulty::Easy
        );
        let rules = GameRules::read(path).unwrap().unwrap();
        assert_eq!(rules.get_int("minecraft:random_tick_speed", 0), 7);
        assert!(!rules.get_bool("minecraft:fall_damage", true));
        assert!(!WeatherData::read(path).unwrap().unwrap().raining);
        execute(game, 0, "test stop");
        assert_eq!(game.world.clock(clock).total_ticks, 1200);
        assert_eq!(game.world.extra_days(), 0);
        assert_eq!(game.world.difficulty(), Difficulty::Easy);
        assert!(game.world.command_storage("p:s").unwrap().contains("done"));
        execute(game, 0, "test run p:run*");
        ready(game);
        for _ in 0..12 {
            game.tick_game_tests(false);
        }
        assert_eq!(game.world.difficulty(), Difficulty::Normal);
        assert_eq!(game.world.clock(clock).total_ticks, 1200);
        assert_eq!(game.world.extra_days(), 0);
        for _ in 0..12 {
            game.tick_game_tests(false);
        }
        assert!(game.game_tests.is_none());
        assert_eq!(game.world.difficulty(), Difficulty::Easy);
        for stage in ["setup", "teardown"] {
            for action in ["stop", "replace"] {
                execute(game, 0, &format!("test run p:{stage}_{action}"));
                ready(game);
                if stage == "teardown" {
                    assert_eq!(game.world.difficulty(), Difficulty::Hard);
                    game.tick_game_tests(false);
                    game.tick_game_tests(false);
                    ready(game);
                }
                assert_eq!(
                    game.game_tests.is_some(),
                    action == "replace",
                    "{stage}_{action}"
                );
                if action == "replace" {
                    assert_eq!(game.world.difficulty(), Difficulty::Normal);
                    execute(game, 0, "test stop");
                }
                assert_eq!(game.world.difficulty(), Difficulty::Easy);
                assert_eq!(
                    game.world
                        .game_rules()
                        .get_int("minecraft:random_tick_speed", 0),
                    7
                );
            }
        }
        execute(game, 0, "test run p:run_a 2");
        ready(game);
        execute(game, 0, "difficulty normal");
        for _ in 0..12 {
            game.tick_game_tests(false);
        }
        assert_eq!(game.world.difficulty(), Difficulty::Hard);
        execute(game, 0, "test stop");
        for until_failed in [false, true] {
            execute(game, 0, "test run p:run*");
            ready(game);
            let batch = game.game_tests.as_mut().unwrap();
            batch.until_failed = until_failed;
            if until_failed {
                batch.failed = 1;
            } else {
                batch.total = REPORTS - 2;
            }
            for _ in 0..12 {
                game.tick_game_tests(false);
            }
            assert!(game.game_tests.is_none());
        }
    }

    #[test]
    fn game_test_weather_restores_the_overworld_from_another_dimension() {
        use glowberry_protocol::encode;
        let (_dir, mut game, mut rx) = joined_game();
        game.world.set_weather(0, 1000, true, false);
        game.world.set_rain_level(0.1);
        game.world.settle_sky();
        let sky = game.world.sky_darken();
        game.enter(Dimension::Nether);
        let changes = [environment::Change::Weather {
            rain: true,
            thunder: true,
        }];
        environment::start(&mut game, &changes);
        game.world.set_rain_level(1.);
        game.world.settle_sky();
        while rx.try_recv().is_ok() {}
        environment::finish(&mut game, &changes);
        assert_eq!(game.dimension(), Dimension::Nether);
        game.enter(Dimension::Overworld);
        assert_eq!(game.world.sky_darken(), sky);
        let packets: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        for (kind, param) in [
            (play::GameEventKind::RainLevelChange, 0.1),
            (play::GameEventKind::StopRaining, 0.),
        ] {
            assert!(packets.contains(&encode(&play::GameEvent { kind, param })));
        }
    }

    #[test]
    fn game_test_budget_counts_each_copy_across_environments() {
        let (_dir, mut game, mut rx) = joined_game();
        builder(&mut game);
        let mut test = glowberry_data::test_info("minecraft:always_pass").unwrap();
        test.structure = "probe:large";
        let mut capture = Capture::new([30, 30, 30]);
        for i in 0..27000 {
            capture.block(
                [i % 30, i / 30 % 30, i / 900],
                block::GOLD_BLOCK,
                true,
                None,
            );
        }
        let saved = capture.finish();
        assert!(saved.weight() * 50 <= 16 << 20 && saved.weight() * 100 > 16 << 20);
        game.world
            .structures()
            .remember(test.structure, saved, UNKNOWN);
        let request = Request {
            target: Target::New {
                first: POS,
                copies: 50,
                columns: 10,
                rotation: Rotation::ALL[0],
            },
            times: 1,
            ..Default::default()
        };
        let work = request
            .prepare(
                &mut game,
                vec![
                    test,
                    TestInfo {
                        environment: "probe:b",
                        ..test
                    },
                ],
            )
            .ok()
            .unwrap();
        let source = chain::Source::new(&game, Sender::Player(0));
        later::begin(&mut game, source, Job::Structures(work));
        ready(&mut game);
        let key = b"Too much structure data";
        assert!(
            std::iter::from_fn(|| rx.try_recv().ok())
                .any(|packet| packet.windows(key.len()).any(|s| s == key))
        );
        test.settings = r#"{"type":"timeline_attributes"}"#;
        assert!(
            Request {
                target: Target::Reset,
                ..Default::default()
            }
            .prepare(&mut game, vec![test])
            .is_ok()
        );
    }

    #[test]
    fn distant_game_test_ticks_through_unload_and_releases_its_chunks() {
        delayed_repeaters(4096, 1, &["finish", "stop", "leave"]);
    }

    #[test]
    fn game_test_neighbours_do_not_consume_the_edit_budget() {
        delayed_repeaters(10000, 100, &["finish"]);
    }

    fn delayed_repeaters(x: i32, copies: usize, endings: &[&str]) {
        let (_dir, mut game, _rx) = joined_game();
        builder(&mut game);
        console(&mut game, "fill 2 -59 3 4 -59 3 stone");
        console(&mut game, "setblock 2 -58 3 test_block[mode=start]");
        console(&mut game, "setblock 3 -58 3 repeater[facing=west,delay=2]");
        console(&mut game, "setblock 4 -58 3 test_block[mode=accept]");
        load(&mut game, ChunkPos { x: 0, z: 1 });
        let size = [3, 2, 20];
        let saved = capture(&game, area(POS, size).unwrap(), size, false, true).unwrap();
        let mut test = glowberry_data::test_info("minecraft:always_pass").unwrap();
        test.function = None;
        test.setup = 22;
        test.limit = 12;
        test.structure = "probe:delayed";
        game.world
            .structures()
            .remember(test.structure, saved, UNKNOWN);
        let first = BlockPos::new(x, -60, x);
        let pos = ChunkPos::of_block(first);
        for &end in endings {
            let request = Request {
                target: Target::New {
                    first,
                    copies,
                    columns: 1,
                    rotation: Rotation::ALL[0],
                },
                times: 1,
                ..Default::default()
            };
            let work = request.prepare(&mut game, vec![test]).ok().unwrap();
            let source = chain::Source::new(&game, Sender::Player(0));
            later::begin(&mut game, source, Job::Structures(work));
            ready(&mut game);
            game.tick();
            assert!(game.world.ticking_chunk(pos).is_some());
            match end {
                "stop" => execute(&mut game, 0, "test stop"),
                "leave" => game.leave(1, None),
                _ => {
                    let mut wait = Wait::new("the delayed repeater");
                    while game.game_tests.is_some() {
                        wait.on_world(&game.world);
                        game.tick();
                    }
                    for i in 0..copies {
                        let at = first.offset([0, 0, i as i32 * 27]);
                        let instance = game.world.instance(at).unwrap();
                        assert_eq!(instance.status, TestStatus::Finished);
                        assert!(instance.error.is_none(), "{:?}", instance.error);
                    }
                }
            }
            game.tick();
            assert!(game.game_tests.is_none());
            game.unload_chunks();
            assert!(game.world.loaded(pos).is_none(), "{end}");
        }
        game.shutdown();
    }

    #[test]
    fn game_test_replacement_stop_and_demotion_release_views() {
        let (_dir, mut game, _rx) = joined_game();
        builder(&mut game);
        // Both the file read and the distant chunks can outlive the command.
        let command = "execute positioned 4096 -60 4096 run test run always_pass";
        execute(&mut game, 0, command);
        assert!(!game.later.is_empty());
        execute(&mut game, 0, "test stop");
        ready(&mut game);
        assert!(game.game_tests.is_none());
        let far = BlockPos::new(4096, -60, 4099);
        assert!(game.world.instance(far).is_none());
        execute(&mut game, 0, command);
        ready(&mut game);
        let views = game.game_tests.as_ref().unwrap().views(game.dimension());
        assert!(
            views
                .into_iter()
                .any(|view| view.center == ChunkPos::of_block(far))
        );
        execute(&mut game, 0, "test run always_pass");
        ready(&mut game);
        assert!(
            !game
                .game_tests
                .as_ref()
                .unwrap()
                .views(game.dimension())
                .any(|view| view.center == ChunkPos::of_block(far))
        );
        game.players[0].game_mode = GameMode::Survival;
        game.tick();
        assert!(game.game_tests.is_none());
        execute(&mut game, 0, "test run always_pass");
        assert!(game.later.is_empty() && game.game_tests.is_none());
        assert_eq!(
            game.world.instance(POS).unwrap().status,
            TestStatus::Cleared
        );
    }

    #[test]
    fn game_test_editor_uses_the_saved_model_and_keeps_running_on_disk() {
        let (dir, mut game, _rx) = joined_game();
        builder(&mut game);
        console(&mut game, "setblock 2 -60 2 test_instance_block");
        let mut test = glowberry_data::test_info("minecraft:always_pass").unwrap();
        test.function = None;
        test.limit = 5;
        test.required = true;
        for mode in ["accept", "fail", "log", "restart"] {
            console(&mut game, "fill 2 -59 3 4 -59 3 air");
            console(&mut game, "setblock 2 -59 3 test_block[mode=start]");
            let input = if mode == "restart" { "log" } else { mode };
            console(
                &mut game,
                &format!(
                    r#"setblock 3 -59 3 test_block[mode={input}]{{mode:"{input}",message:"probe"}}"#
                ),
            );
            console(&mut game, "setblock 4 -59 3 test_block[mode=accept]");
            let saved =
                capture(&game, area(POS, [3, 1, 1]).unwrap(), [3, 1, 1], false, true).unwrap();
            let _ = game.world.structures().save(test.structure, saved, UNKNOWN);
            console(&mut game, "fill 2 -59 3 4 -59 3 air");
            let block = game.world.instance(POS).unwrap().clone();
            let work = Request::editor(POS, block)
                .prepare(&mut game, vec![test])
                .unwrap_or_else(|_| panic!("valid editor request"));
            let source = chain::Source::new(&game, Sender::Player(0));
            later::begin(&mut game, source, Job::Structures(work));
            ready(&mut game);
            let wall = POS.offset([-1, 0, 0]);
            assert_eq!(game.world.block(wall), block::BARRIER);
            for _ in 0..3 {
                game.tick();
            }
            if mode == "restart" {
                assert_eq!(
                    game.world.instance(POS).unwrap().status,
                    TestStatus::Running
                );
                break;
            }
            for _ in 0..5 {
                game.tick();
            }
            assert!(game.game_tests.is_none());
            let instance = game.world.instance(POS).unwrap();
            assert_eq!(instance.status, TestStatus::Finished);
            let error = instance
                .error
                .as_ref()
                .map(|tag| names::plain(&Text::from_nbt(tag.clone())));
            match mode {
                "accept" => assert_eq!(error, None),
                "fail" => assert_eq!(error.as_deref(), Some("probe on tick 1")),
                _ => assert_eq!(
                    error.as_deref(),
                    Some("Didn't succeed or fail within 5 ticks")
                ),
            }
            assert_eq!(game.world.block(wall), block::AIR);
        }
        game.shutdown();
        let mut game = crate::game::entity_chunks::tests::open_game(&dir.0);
        load(&mut game, ChunkPos::of_block(POS));
        assert_eq!(
            game.world.instance(POS).unwrap().status,
            TestStatus::Running
        );
        assert!(game.game_tests.is_none());
        game.shutdown();
    }

    #[test]
    fn game_test_missing_and_oversized_models_never_build() {
        let (_dir, mut game, mut rx) = joined_game();
        builder(&mut game);
        console(&mut game, "setblock 2 -60 2 test_instance_block");
        let mut test = glowberry_data::test_info("minecraft:always_pass").unwrap();
        test.structure = "probe:absent";
        for size in [None, Some([49, 48, 48]), Some([1, 1, 1])] {
            if let Some(size) = size {
                let mut capture = Capture::new(size);
                capture.block([48, 0, 0], block::GOLD_BLOCK, true, None);
                game.world
                    .structures()
                    .remember(test.structure, capture.finish(), UNKNOWN);
            }
            let instance = game.world.instance(POS).unwrap().clone();
            let work = Request::editor(POS, instance)
                .prepare(&mut game, vec![test])
                .unwrap_or_else(|_| panic!("valid editor request"));
            let source = chain::Source::new(&game, Sender::Player(0));
            later::begin(&mut game, source, Job::Structures(work));
            ready(&mut game);
            let key = if size.is_some() {
                "commands.test.error.too_large"
            } else {
                NO_STRUCTURE
            };
            assert!(
                std::iter::from_fn(|| rx.try_recv().ok())
                    .any(|packet| packet.windows(key.len()).any(|s| s == key.as_bytes()))
            );
            assert!(game.game_tests.is_none());
            assert_ne!(game.world.block(POS.offset([-1, 0, 0])), block::BARRIER);
        }
    }

    /// Around the box, vanilla only takes the barriers of a run that stopped.
    #[test]
    fn game_test_clear_empties_the_box_and_spares_what_is_around_it() {
        let (_dir, mut game, _rx) = joined_game();
        builder(&mut game);
        console(&mut game, "gamerule spawn_mobs false");
        console(&mut game, "setblock 10 -60 10 test_instance_block");
        execute(
            &mut game,
            0,
            "execute positioned 2 -60 -1 run test create always_pass 3",
        );
        ready(&mut game);
        let block = game.world.instance(POS).unwrap();
        assert_eq!(block.size, [3; 3]);
        for wall in ["1 -59 4", "5 -59 4", "3 -59 6", "3 -56 4"] {
            console(&mut game, &format!("setblock {wall} gold_block"));
        }
        console(
            &mut game,
            r#"setblock 3 -58 4 campfire{Items:[{Slot:0b,id:"minecraft:beef",count:1}]}"#,
        );
        for wall in ["1 -58 4", "2 -57 6", "0 -58 4"] {
            console(&mut game, &format!("setblock {wall} barrier"));
        }
        console(&mut game, "summon armor_stand 3.5 -58 4.5");
        console(&mut game, "summon armor_stand 3.5 -58 8.5");
        execute(&mut game, 0, "test clearall 100");
        ready(&mut game);
        for pos in [POS, BlockPos::new(10, -60, 10), BlockPos::new(3, -58, 4)] {
            assert_eq!(game.world.block(pos), block::AIR, "{pos:?}");
        }
        let barrier = |x, y, z| game.world.block(BlockPos::new(x, y, z)) == block::BARRIER;
        assert!(!barrier(1, -58, 4) && !barrier(2, -57, 6) && barrier(0, -58, 4));
        for [x, y, z] in [[1, -59, 4], [5, -59, 4], [3, -59, 6], [3, -56, 4]] {
            let wall = game.world.block(BlockPos::new(x, y, z));
            assert_eq!(wall, block::GOLD_BLOCK, "{x} {y} {z}");
        }
        // Neither the first stand nor the beef is left.
        assert_eq!(game.entities.all_slots().count(), 1);
    }

    #[test]
    fn game_test_verify_leaves_nothing_of_the_earlier_turns() {
        let (_dir, mut game, _rx) = joined_game();
        builder(&mut game);
        console(&mut game, "gamerule spawn_mobs false");
        console(&mut game, "setblock 2 -59 3 gold_block");
        console(&mut game, "summon armor_stand 2.5 -59 6.5 {NoGravity:1b}");
        let size = [2, 1, 4];
        let saved = capture(&game, area(POS, size).unwrap(), size, true, true).unwrap();
        let test = glowberry_data::test_info("minecraft:always_pass").unwrap();
        let _ = game.world.structures().save(test.structure, saved, UNKNOWN);
        console(&mut game, "setblock 2 -59 3 air");
        console(&mut game, "kill @e[type=armor_stand]");
        let command = "execute positioned 2 -60 -1 run test verify always_pass";
        execute(&mut game, 0, command);
        ready(&mut game);
        assert!(game.game_tests.is_some());
        for _ in 0..200 {
            game.tick();
        }
        assert!(game.game_tests.is_none());
        let last = area(POS, [4, 1, 2]).unwrap();
        let near = Area::new(last.min.offset([-1; 3]), last.max.offset([1, 1, 3]));
        let gold: Vec<_> = near
            .cells()
            .filter(|&(_, at)| game.world.block(at) == block::GOLD_BLOCK)
            .collect();
        assert!(
            matches!(gold[..], [(_, at)] if last.contains(at)),
            "{gold:?}"
        );
        let bounds = entity_bounds(near);
        let stands = game.entities.all_slots();
        let stands = stands.filter(|&slot| intersects(&game.entities.volume(slot), &bounds));
        assert_eq!(stands.count(), 1);
    }

    #[test]
    fn game_test_that_is_aimed_at_from_afar_is_found() {
        let (_dir, mut game, _rx) = joined_game();
        builder(&mut game);
        execute(
            &mut game,
            0,
            "execute positioned 2 -60 -1 run test create always_pass 5",
        );
        ready(&mut game);
        game.players[0].position = [4.5, -59., -24.];
        [game.players[0].yaw, game.players[0].pitch] = [0., 0.];
        execute(&mut game, 0, "test clearthat");
        ready(&mut game);
        assert!(game.world.instance(POS).is_none());
        // One fresh from the menu has no box to aim at.
        console(&mut game, "setblock 4 -58 3 test_instance_block");
        execute(&mut game, 0, "test clearthat");
        ready(&mut game);
        assert!(game.world.instance(BlockPos::new(4, -58, 3)).is_none());
    }

    /// The builder may leave or lose the right while the chunks load.
    #[test]
    fn game_test_called_off_while_loading_lets_its_chunks_go() {
        for demoted in [false, true] {
            let (_dir, mut game, _rx) = joined_game();
            builder(&mut game);
            let command = "execute positioned 4096 -60 4096 run test run always_pass";
            execute(&mut game, 0, command);
            let mut wait = Wait::new("the test to ask for its chunks");
            while game.later[0].views(game.dimension()).next().is_none() {
                wait.on_world(&game.world);
                game.tick();
            }
            game.views_changed = false;
            if demoted {
                game.players[0].game_mode = GameMode::Survival;
            } else {
                execute(&mut game, 0, "test stop");
                game.views_changed = false;
            }
            game.run_later();
            assert!(game.later.is_empty(), "{demoted}");
            assert!(game.views_changed, "{demoted}");
        }
    }
}
