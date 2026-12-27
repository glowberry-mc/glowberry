//! One replacement batch at a time, as in the two frozen requests in
//! test_instances.py. Only a live batch owns the model and chunk views.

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

pub(super) fn stop(game: &mut Game) {
    game.test_generation = game.test_generation.wrapping_add(1);
    if let Some(batch) = game.game_tests.take() {
        let here = game.dimension();
        game.enter(batch.dimension);
        game.views_changed = true;
        game.enter(here);
    }
}

pub(in crate::game::commands) fn authorised(game: &Game, source: Sender) -> Option<usize> {
    let conn = source.conn(game)?;
    game.players
        .iter()
        .position(|p| p.conn == conn)
        .filter(|&i| game.is_builder(i))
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

    pub fn prepare(self, game: &mut Game, test: TestInfo) -> Work {
        stop(game);
        let mut work = Work::new(find(test.structure, move |game, source, found| {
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
            self.load(game, test, model)
        }));
        work.test = Some((game.test_generation, 1200));
        work
    }

    fn load(self, game: &mut Game, test: TestInfo, model: Model) -> Step {
        let size = model.size();
        if !fits_size(size) || size.contains(&0) {
            return Err(too_large());
        }
        let mut sites = Vec::new();
        let mut areas = Vec::new();
        let mut cells = 0;
        let mut add = |pos: BlockPos, mut block: Instance| {
            block.test = Some(test.id.into());
            if !matches!(self.target, Target::Reset) {
                block.size = size;
            }
            block.status = TestStatus::Cleared;
            block.error = None;
            let plan = layout(pos, &block, &model).ok_or_else(too_large)?;
            let mut space = if matches!(self.target, Target::Reset) {
                plan.needed.around(Area::new(pos, pos))
            } else {
                plan.enclosed()
            };
            if self.verify {
                for rotation in &Rotation::ALL[1..] {
                    let mut turned = block.clone();
                    turned.rotation = *rotation;
                    let other = layout(pos, &turned, &model).ok_or_else(too_large)?;
                    space = space.around(other.enclosed());
                }
            }
            let site = Site {
                pos,
                block,
                plan,
                signals: Vec::new(),
            };
            check_area(game, space)?;
            cells += space.volume();
            if cells > CELLS || sites.len() >= COPIES {
                return Err(CommandError::new("Too many blocks in this test batch."));
            }
            if areas
                .iter()
                .any(|(_, other): &(Dimension, Area)| other.overlaps(&space))
            {
                return Err(CommandError::new("Test boxes overlap."));
            }
            areas.push((game.dimension(), space));
            sites.push(site);
            Ok(())
        };
        if let Target::New {
            first,
            copies,
            columns,
            rotation,
        } = self.target
        {
            let [mut width, _, mut depth] = size;
            if self.verify {
                width = width.max(depth);
                depth = width;
            } else if rotation.swaps_axes() {
                std::mem::swap(&mut width, &mut depth);
            }
            for i in 0..copies {
                let mut block = Instance::default();
                block.rotation = rotation;
                let pos = first.offset([
                    (i % columns) as i32 * (width + 5),
                    0,
                    (i / columns) as i32 * (depth + 7),
                ]);
                add(pos, block)?;
            }
        } else {
            for (pos, block) in &self.existing {
                add(*pos, block.clone())?;
            }
        }
        if sites.is_empty() {
            return Ok(ControlFlow::Break(0));
        }
        if let Model::Saved(saved) = &model
            && saved.weight().saturating_mul(sites.len()) > 16 << 20
        {
            return Err(CommandError::new(
                "Too much structure data in this test batch.",
            ));
        }
        when_loaded(game, &areas.clone(), move |game, source| {
            if authorised(game, source).is_none()
                || self
                    .existing
                    .iter()
                    .any(|(pos, block)| game.world.instance(*pos) != Some(block))
            {
                return Ok(ControlFlow::Break(0));
            }
            let count = sites.len() as i32;
            if matches!(self.target, Target::Reset) {
                for site in sites {
                    site.place(game, &model, false);
                    reset_message(game, source, test.id);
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
                    Text::translate("test_instance_block.starting", [test.id.into()]),
                );
            } else if !self.verify {
                source.reply(
                    game,
                    Text::translate("commands.test.run.running", [count.into()]),
                );
            }
            let mut batch = Batch {
                dimension: game.dimension(),
                test,
                model,
                sites,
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
                began: Instant::now(),
            };
            batch.start(game);
            game.views_changed = true;
            game.game_tests = Some(Box::new(batch));
            Ok(ControlFlow::Break(1))
        })
    }
}

struct Site {
    pos: BlockPos,
    block: Instance,
    plan: Layout,
    signals: Vec<BlockPos>,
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
    test: TestInfo,
    model: Model,
    sites: Vec<Site>,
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
    began: Instant,
}

impl Batch {
    pub(in crate::game) fn views(&self, dimension: Dimension) -> impl Iterator<Item = View> + '_ {
        self.areas
            .iter()
            .filter(move |(there, _)| *there == dimension)
            .flat_map(|(_, area)| area.chunks().map(|center| View { center, radius: 1 }))
    }

    fn start(&mut self, game: &mut Game) {
        if !self.editor {
            let n = if self.verify { self.round as i32 } else { 0 };
            feedback(
                game,
                Sender::Branch(self.source),
                Text::translate(
                    "commands.test.batch.starting",
                    [self.test.environment.into(), n.into()],
                ),
            );
        }
        for site in &mut self.sites {
            site.block.status = TestStatus::Cleared;
            site.block.error = None;
            site.signals.clear();
            if self.verify {
                // A turned box may not cover all of the last one.
                if self.round > 0 {
                    clear(game, site.plan.inside);
                }
                site.block.rotation = Rotation::ALL[self.round];
                site.plan = layout(site.pos, &site.block, &self.model).expect("checked rotation");
            }
            site.place(game, &self.model, true);
        }
        self.age = 0;
    }

    fn advance(&mut self, game: &mut Game, frozen: bool) -> bool {
        let source = Sender::Branch(self.source);
        if authorised(game, source).is_none()
            || self
                .sites
                .iter()
                .any(|site| game.world.instance(site.pos) != Some(&site.block))
        {
            return false;
        }
        if frozen {
            return true;
        }
        self.age += 1;
        self.elapsed += 1;
        let Some(tick) = self.age.checked_sub(self.test.setup + 2) else {
            return true;
        };
        if tick == 0 {
            self.began = Instant::now();
        }
        let mut waiting = false;
        for site in &mut self.sites {
            if site.block.status == TestStatus::Finished {
                continue;
            }
            let result = if self.elapsed >= TIME {
                Some(Err(Text::plain("Test batch timed out")))
            } else {
                site.step(game, self.test, tick)
            };
            let Some(result) = result else {
                if tick == 0 {
                    site.status(game, TestStatus::Running, None);
                }
                waiting = true;
                continue;
            };
            self.total += 1;
            let name = self.test.id;
            let ms = self.began.elapsed().as_millis();
            let (mut line, color, error) = match result {
                Ok(()) => (
                    format!("{name} passed! ({ms}ms / {tick}gameticks)"),
                    "green",
                    None,
                ),
                Err(message) => {
                    self.failed += 1;
                    (
                        format!("{name} failed! {}", names::plain(&message)),
                        if self.test.required { "red" } else { "yellow" },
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
            return true;
        }
        self.round += 1;
        if (self.times == 0 || self.round < self.times)
            && self.total + self.sites.len() <= REPORTS
            && self.elapsed < TIME
            && !(self.until_failed && self.failed != 0)
        {
            self.start(game);
            return true;
        }
        if !self.editor {
            feedback(
                game,
                Sender::Branch(self.source),
                Text::translate("commands.test.summary", [(self.total as i32).into()])
                    .color("white"),
            );
            if !self.test.required || self.failed == 0 {
                feedback(
                    game,
                    Sender::Branch(self.source),
                    Text::translate("commands.test.summary.all_required_passed", []).color("green"),
                );
            }
            if self.failed > 0 {
                let key = if self.test.required {
                    "commands.test.summary.failed"
                } else {
                    "commands.test.summary.optional_failed"
                };
                CommandError::with_args(key, [(self.failed as i32).into()], None)
                    .send(game, source, "");
            }
        }
        false
    }
}

impl Game {
    pub(in crate::game) fn tick_game_tests(&mut self, frozen: bool) {
        let Some(mut batch) = self.game_tests.take() else {
            return;
        };
        if batch.dimension != self.dimension() || batch.advance(self, frozen) {
            self.game_tests = Some(batch);
        } else {
            self.views_changed = true;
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
            let work = Request::editor(POS, block).prepare(&mut game, test);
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
            let work = Request::editor(POS, instance).prepare(&mut game, test);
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
