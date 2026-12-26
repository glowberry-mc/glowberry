//! Templates from the world's `generated` folder and the jar, and the saves
//! and loads of structure blocks. Built to
//! `tools/admin-probe/structure_blocks.py`.
//!
//! Vanilla reads and writes the files while its tick waits. Here the work
//! waits in [`Game::later`] like a command, and only for a file that isn't in
//! memory or a chunk that isn't loaded.

pub(in crate::game) mod instances;

use std::{
    ops::ControlFlow,
    sync::{
        Arc,
        mpsc::{Receiver, TryRecvError},
    },
    task::{Poll, ready},
};

use glowberry_block_updates::block::shape::is_full_block;
use glowberry_data::{Aabb, block};
use glowberry_features::random::FeatureRandom;
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::packets::block::{BlockPos, StructureMode};
use glowberry_structures::{
    saved::{Capture, MAX_BLOCKS, Saved},
    template::{self, Laying, Template},
};
use glowberry_terrain::random::{Legacy, Rng};

use super::{
    chain,
    edit::{Area, Edit},
    later::{self, Job, Outcome},
    place::{EVERYWHERE, draw},
    *,
};
use crate::{
    block::canvas::Canvas,
    block_entity::{
        BlockEntityData,
        structure::{StructureBlock, with_mode},
    },
    entity::intersects,
    world::structures::{Found, Reading, UNKNOWN, Written},
};

/// How far a structure block looks for corners along x and z.
const CORNERS: i32 = 80;
const TOO_MUCH: &str = "Glowberry can't save %s: %s.";
const TOO_LARGE: &str = "Glowberry can't load %s: %s.";

/// Something to lay into the world: the world's own, or the jar's.
pub(super) enum Model {
    Jar(Template),
    Saved(Arc<Saved>),
}

impl Model {
    fn size(&self) -> [i32; 3] {
        match self {
            Self::Jar(template) => template.size.map(i32::from),
            Self::Saved(saved) => saved.size,
        }
    }

    /// The box it writes to, if it writes anywhere.
    fn area(&self, laying: &Laying<'_>, entities: bool) -> Option<Area> {
        if self.size().iter().any(|&side| side < 1) {
            return None;
        }
        match self {
            Self::Jar(_) => {
                let corner = |at| {
                    let [x, y, z] = laying.block(at);
                    BlockPos::new(x, y, z)
                };
                let far = self.size().map(|side| side - 1);
                Some(Area::new(corner([0; 3]), corner(far)))
            }
            Self::Saved(saved) => saved.bounds(laying, entities).map(Area::from),
        }
    }

    fn palettes(&self) -> usize {
        match self {
            Self::Jar(template) => template.palettes(),
            Self::Saved(saved) => saved.palettes(),
        }
    }

    /// `keep` is asked about each block in the file's order.
    fn place(
        &self,
        canvas: &mut Canvas<'_, '_>,
        random: &mut FeatureRandom,
        laying: &Laying<'_>,
        mut keep: impl FnMut() -> bool,
    ) {
        match self {
            Self::Jar(template) => template.place_with(
                canvas,
                random,
                laying,
                None,
                |_, _, state| keep().then_some(state),
                |_, _, _, _| {},
            ),
            Self::Saved(saved) => saved.place(canvas, random, laying, keep),
        }
    }
}

/// How a template goes down.
pub(super) struct Turned {
    pub origin: BlockPos,
    pub mirror: glowberry_structures::transform::Mirror,
    pub rotation: glowberry_structures::transform::Rotation,
    pub integrity: f32,
    /// Zero for a new one every time.
    pub seed: i64,
    pub strict: bool,
    pub entities: bool,
}

impl Turned {
    fn laying(&self) -> Laying<'static> {
        Laying {
            origin: [self.origin.x, self.origin.y, self.origin.z],
            mirror: self.mirror,
            rotation: self.rotation,
            pivot: [0; 2],
            clip: &EVERYWHERE,
            known_shape: self.strict,
            keep_water: true,
            whole: true,
            keep_jigsaws: true,
            palette: None,
        }
    }

    /// Has the chunks under `model` loaded, lays it down and goes on with
    /// `then`, telling it whether there was anything to lay.
    pub fn lay(
        self,
        game: &mut Game,
        model: Model,
        then: impl FnOnce(&mut Game, Sender, bool) -> Step + 'static,
    ) -> Step {
        let area = model.area(&self.laying(), self.entities);
        let areas: Vec<_> = area
            .map(|area| (game.dimension(), area))
            .into_iter()
            .collect();
        when_loaded(game, &areas, move |game, source| {
            if area.is_some() {
                self.put(game, &model);
            }
            then(game, source, area.is_some())
        })
    }

    fn put(&self, game: &mut Game, model: &Model) {
        let seed = match self.seed {
            0 => game.rng.next_u64() as i64,
            seed => seed,
        };
        let mut wear = Legacy::new(seed);
        let worn = self.integrity < 1.0;
        let palettes = model.palettes().max(1) as i32;
        let laying = Laying {
            palette: worn.then(|| wear.next_int_below(palettes) as usize),
            ..self.laying()
        };
        draw(game, self.strict, |canvas, random| {
            model.place(canvas, random, &laying, || {
                !worn || wear.next_float() <= self.integrity
            });
            if !self.entities {
                canvas.entities.clear();
            }
        });
    }
}

/// What to do next, or the result.
pub(super) type Step = Result<ControlFlow<i32, Stage>, CommandError>;

type Then = Box<dyn FnOnce(&mut Game, Sender) -> Step>;
type Look = Box<dyn FnOnce(&mut Game, Sender, Option<Known>) -> Step>;

/// A template that was found, and who saved it.
pub(super) type Known = (Model, Arc<str>);

pub(super) enum Stage {
    /// Looking for a template, on disk once there is an answer to wait for.
    Find(Box<str>, Option<Reading>, Look),
    Load(Edit, Then),
    /// Writing the file for a structure block.
    Write(Box<str>, Written),
    SaveTest(BlockPos, Written, bool),
    /// Listing the world's templates for whoever is typing a command.
    List(Receiver<Vec<String>>, Option<Completion>),
}

/// Looks for the template `id`: one of the world's own hides the jar's.
pub(super) fn find(
    id: &str,
    then: impl FnOnce(&mut Game, Sender, Option<Known>) -> Step + 'static,
) -> Stage {
    Stage::Find(id.into(), None, Box::new(then))
}

fn when_loaded(
    game: &mut Game,
    areas: &[(Dimension, Area)],
    then: impl FnOnce(&mut Game, Sender) -> Step + 'static,
) -> Step {
    let edit = Edit::new(game, areas, |_, _| Ok(0))?;
    Ok(ControlFlow::Continue(Stage::Load(edit, Box::new(then))))
}

/// Work with templates that can wait for the disk and for chunks.
pub(super) struct Work {
    /// Empty once it is done.
    stage: Option<Stage>,
    /// The structure block everybody sees afresh once this is done.
    shows: Option<BlockPos>,
    /// Stop and replacement also cancel a run still waiting on IO.
    test: Option<(u64, u16)>,
}

impl Work {
    pub fn new(stage: Stage) -> Self {
        Self {
            stage: Some(stage),
            shows: None,
            test: None,
        }
    }

    pub fn edit(&self) -> Option<&Edit> {
        match &self.stage {
            Some(Stage::Load(edit, _)) => Some(edit),
            _ => None,
        }
    }

    pub fn poll(&mut self, game: &mut Game, source: Sender, reads: &mut usize) -> Poll<Outcome> {
        if let Some((generation, left)) = &mut self.test {
            let over = *generation != game.test_generation
                || *left == 0
                || instances::authorised(game, source).is_none();
            *left = left.saturating_sub(1);
            if over {
                // Lets go of the chunks it was waiting for.
                if let Some(edit) = self.edit() {
                    edit.views_changed(game);
                }
                return Poll::Ready(Ok(0));
            }
        }
        let outcome = loop {
            match ready!(self.step(game, source, reads)) {
                Ok(ControlFlow::Continue(stage)) => self.stage = Some(stage),
                Ok(ControlFlow::Break(value)) => break Ok(value),
                Err(error) => break Err(error),
            }
        };
        if let Some(pos) = self.shows {
            show(game, pos);
        }
        Poll::Ready(outcome)
    }

    fn step(&mut self, game: &mut Game, source: Sender, reads: &mut usize) -> Poll<Step> {
        match self.stage.as_mut().expect("work ends once") {
            Stage::Find(id, answer, _) => {
                let shelf = game.world.structures();
                let reading = match answer {
                    Some(reading) => reading,
                    None => match shelf.find(id) {
                        Found::Here(saved, author) => {
                            let found = Some((Model::Saved(saved), author));
                            return Poll::Ready(self.found(game, source, found));
                        }
                        Found::Reading(reading) => answer.insert(reading),
                    },
                };
                let read = match ready!(poll(&reading.answer)).unwrap_or(Ok(None)) {
                    Ok(read) => read,
                    Err(why) => {
                        let told = [id.to_string().into(), why.into()];
                        return Poll::Ready(Err(CommandError::with_args(TOO_LARGE, told, None)));
                    }
                };
                let saved = read.map(|saved| {
                    let (saved, author) = shelf.read(id, saved, reading);
                    (Model::Saved(saved), author)
                });
                let jar = || template::find(id).map(|id| (Model::Jar(id.get()), UNKNOWN.into()));
                let found = saved.or_else(jar);
                Poll::Ready(self.found(game, source, found))
            }
            Stage::Load(edit, _) => {
                let loaded = ready!(edit.poll(game, source, reads));
                let Some(Stage::Load(_, then)) = self.stage.take() else {
                    unreachable!("the stage just polled")
                };
                Poll::Ready(loaded.and_then(|_| then(game, source)))
            }
            Stage::SaveTest(pos, written, export) => {
                let Some(&written) = written.get() else {
                    return Poll::Pending;
                };
                game.world.structures().trim();
                instances::saved(game, source, *pos, written, *export);
                Poll::Ready(Ok(ControlFlow::Break(i32::from(written))))
            }
            Stage::Write(id, written) => {
                let Some(&written) = written.get() else {
                    return Poll::Pending;
                };
                game.world.structures().trim();
                say(game, source, saved_as(written), Some(id));
                Poll::Ready(Ok(ControlFlow::Break(1)))
            }
            Stage::List(answer, completion) => {
                let names = ready!(poll(answer)).unwrap_or_default();
                let mut completion = completion.take().expect("a list comes once");
                let names = names.iter().map(|name| suggestion(name));
                completion.suggestions.extend(names);
                completion.send(game);
                Poll::Ready(Ok(ControlFlow::Break(1)))
            }
        }
    }

    fn found(&mut self, game: &mut Game, source: Sender, found: Option<Known>) -> Step {
        let Some(Stage::Find(_, _, then)) = self.stage.take() else {
            unreachable!("only a search finds anything")
        };
        then(game, source, found)
    }
}

/// What the IO thread has answered, or nothing if it went away.
fn poll<T>(answer: &Receiver<T>) -> Poll<Option<T>> {
    match answer.try_recv() {
        Ok(answer) => Poll::Ready(Some(answer)),
        Err(TryRecvError::Empty) => Poll::Pending,
        Err(TryRecvError::Disconnected) => Poll::Ready(None),
    }
}

/// Adds the world's own templates to what is offered for a word, then sends
/// it. With no room to wait it only sends the rest.
pub(super) fn complete(game: &mut Game, index: usize, completion: Completion) {
    let prefix = completion.prefix.to_ascii_lowercase();
    let fits = Box::new(move |name: &str| locate::fits(name, &prefix));
    if later::room(game).is_err() {
        return completion.send(game);
    }
    let names = game.world.structures().list(fits, SUGGESTIONS);
    let source = chain::Source::new(game, Sender::Player(index));
    let work = Work::new(Stage::List(names, Some(completion)));
    later::begin(game, source, Job::Structures(work));
}

fn say(game: &Game, source: Sender, key: &'static str, name: Option<&str>) {
    let args: Vec<TranslationArg> = name
        .map(|name| name.to_owned().into())
        .into_iter()
        .collect();
    source.reply(game, Text::translate(key, args));
}

fn saved_as(written: bool) -> &'static str {
    if written {
        "structure_block.save_success"
    } else {
        "structure_block.save_failure"
    }
}

/// Shows everybody a structure block as it now is. The block follows the mode
/// its data has.
pub(in crate::game) fn show(game: &mut Game, pos: BlockPos) {
    follow_mode(game, pos);
    if game.world.structure_block(pos).is_some() {
        game.edit_blocks(|level| level.sync_block_entity(pos));
    }
}

/// Turns a structure block's state to the mode in its data, for
/// [`show`] or a sync to send.
pub(in crate::game) fn follow_mode(game: &mut Game, pos: BlockPos) {
    let Some(mode) = game.world.structure_block(pos).map(|block| block.mode) else {
        return;
    };
    let state = game.world.block(pos);
    let shown = with_mode(state, mode);
    if shown != state {
        game.edit_blocks(|level| level.set_block(pos, shown, 0));
    }
}

/// What the structure block at `pos` was asked to do.
#[derive(Clone, Copy, PartialEq)]
pub(in crate::game) enum Task {
    Save,
    Load,
}

/// Carries out what a player asked of the block they edited.
pub(in crate::game) fn act(game: &mut Game, index: usize, pos: BlockPos, task: Task) {
    let source = chain::Source::new(game, Sender::Player(index));
    begin(game, source, pos, task, false);
}

/// Tells a player that a structure can't have this name.
pub(in crate::game) fn refuse_name(game: &mut Game, index: usize, pos: BlockPos, name: &str) {
    let key = "structure_block.invalid_structure_name";
    say(game, Sender::Player(index), key, Some(name));
    show(game, pos);
}

/// Works the size out from the corner blocks around.
pub(in crate::game) fn measure(game: &mut Game, index: usize, pos: BlockPos) {
    let source = Sender::Player(index);
    match detect(game, pos) {
        Some(name) => say(game, source, "structure_block.size_success", Some(&name)),
        None => say(game, source, "structure_block.size_failure", None),
    }
    show(game, pos);
}

/// Runs the structure block at `pos`, which has just been powered. Nobody is
/// told how it went. What it saves stays in memory until the server stops or
/// a corner of the same name is powered.
pub(in crate::game) fn pulse(game: &mut Game, pos: BlockPos) {
    let task = match game.world.structure_block(pos) {
        Some(block) if block.name.is_empty() => return,
        Some(block) => match block.mode {
            StructureMode::Save => Task::Save,
            StructureMode::Load => Task::Load,
            StructureMode::Corner => {
                let name = block.name.clone();
                return game.world.structures().forget(&name);
            }
            StructureMode::Data => return,
        },
        None => return,
    };
    let at = [pos.x, pos.y, pos.z].map(|n| f64::from(n) + 0.5);
    let source = chain::Source::at_post(game, at, [0.0; 2], None).silenced();
    begin(game, source, pos, task, true);
}

fn begin(game: &mut Game, source: chain::Source, pos: BlockPos, task: Task, powered: bool) {
    let Some(block) = game.world.structure_block(pos) else {
        return;
    };
    let block = block.clone();
    let shows = (!powered).then_some(pos);
    let sender = Sender::Branch(source);
    let step = match task {
        Task::Save => save(game, sender, block, pos, powered),
        Task::Load if block.mode != StructureMode::Load => {
            say(
                game,
                sender,
                "structure_block.load_not_found",
                Some(&block.name),
            );
            Ok(ControlFlow::Break(0))
        }
        Task::Load => {
            let name = block.name.clone();
            Ok(ControlFlow::Continue(find(
                &name.clone(),
                move |game, source, found| load(game, source, pos, name, found),
            )))
        }
    };
    let stage = match step {
        Ok(ControlFlow::Continue(stage)) => stage,
        Ok(ControlFlow::Break(_)) => {
            if !powered {
                show(game, pos);
            }
            return;
        }
        Err(error) => {
            error.send(game, sender, "");
            if !powered {
                show(game, pos);
            }
            return;
        }
    };
    let work = Work {
        shows,
        ..Work::new(stage)
    };
    later::begin(game, source, Job::Structures(work));
}

fn save(
    game: &mut Game,
    source: Sender,
    block: StructureBlock,
    pos: BlockPos,
    powered: bool,
) -> Step {
    let failed = |game: &Game| {
        let key = "structure_block.save_failure";
        say(game, source, key, Some(&block.name));
        Ok(ControlFlow::Break(0))
    };
    if block.mode != StructureMode::Save {
        return failed(game);
    }
    let empty = block.size.iter().any(|&side| side < 1);
    let volume = |sides: [i32; 3]| {
        let sides = sides.map(i64::from).into_iter();
        sides.fold(1i64, i64::saturating_mul)
    };
    if !empty && volume(block.size) > MAX_BLOCKS as i64 {
        tracing::warn!(name = %block.name, size = ?block.size, "too large a structure to save");
        return failed(game);
    }
    let origin = pos.offset(block.offset);
    let area = (!empty).then(|| Area::new(origin, origin.offset(block.size.map(|side| side - 1))));
    let areas: Vec<_> = area
        .map(|area| (game.dimension(), area))
        .into_iter()
        .collect();
    when_loaded(game, &areas, move |game, _| {
        if !powered {
            // Once it is on its way to the disk there is no taking it back.
            later::room(game)?;
        }
        let saved = match area {
            Some(area) => capture(game, area, block.size, !block.ignore_entities, false),
            None => Ok(Capture::new([0; 3]).finish()),
        };
        let saved = saved.map_err(|why| {
            tracing::warn!(name = %block.name, %why, "can't save a structure");
            let told = [block.name.to_string().into(), why.into()];
            CommandError::with_args(TOO_MUCH, told, None)
        })?;
        let shelf = game.world.structures();
        if powered {
            shelf.remember(&block.name, saved, &block.author);
            return Ok(ControlFlow::Break(1));
        }
        let written = shelf.save(&block.name, saved, &block.author);
        Ok(ControlFlow::Continue(Stage::Write(block.name, written)))
    })
}

/// Takes a box of the world as a template, unless there is more in its
/// entities than a file can hold.
fn capture(
    game: &Game,
    area: Area,
    size: [i32; 3],
    entities: bool,
    skip_air: bool,
) -> Result<Saved, String> {
    let mut taken = Capture::new(size);
    let time = game.world.game_time();
    let (min, max) = (area.min, area.max);
    let world = game.world.min_y()..=game.world.max_y();
    for y in min.y..=max.y {
        for x in min.x..=max.x {
            for z in min.z..=max.z {
                let pos = BlockPos::new(x, y, z);
                // Beyond the world there is only void air, which saves as air.
                let state = match world.contains(&y) {
                    true => game.world.block(pos),
                    false => block::AIR,
                };
                if state.block() == block::STRUCTURE_VOID.block()
                    || (skip_air && state.data().is_air())
                {
                    continue;
                }
                let data = state.block().data().block_entity_type().and_then(|kind| {
                    let mut data = match game.world.block_entity(pos) {
                        Some(holder) => holder.data.view_nbt(pos, time),
                        // What a piston carries has none of its own.
                        None if state.block() == block::MOVING_PISTON.block() => return None,
                        None => {
                            let blank = Compound::new().with("id", kind.name());
                            BlockEntityData::from_nbt(Box::new(blank)).view_nbt(pos, time)
                        }
                    };
                    for key in ["x", "y", "z"] {
                        data.remove(key);
                    }
                    Some(data)
                });
                let at = [x - min.x, y - min.y, z - min.z].map(|n| n as i16);
                let cube = is_full_block(state.data().collision.boxes());
                taken.block(at, state, cube, data);
            }
        }
    }
    if entities {
        capture_entities(game, area, &mut taken)?;
    }
    Ok(taken.finish())
}

fn entity_bounds(area: Area) -> Aabb {
    Aabb {
        min: [area.min.x, area.min.y, area.min.z].map(f64::from),
        max: [area.max.x, area.max.y, area.max.z].map(|n| f64::from(n) + 1.0),
    }
}

fn capture_entities(game: &Game, area: Area, taken: &mut Capture) -> Result<(), String> {
    let origin = [area.min.x, area.min.y, area.min.z];
    let space = entity_bounds(area);
    for slot in game.entities.all_slots() {
        if !intersects(&game.entities.volume(slot), &space) {
            continue;
        }
        let at = game.entities.identity(slot).2;
        let point: [f64; 3] = std::array::from_fn(|i| at[i] - f64::from(origin[i]));
        // A rider is saved with what carries it, and leaves a blank here.
        let nbt = game
            .entities
            .snapshot(slot)
            .and_then(|entity| entity.into_nbt().ok())
            .unwrap_or_default();
        let hangs = match nbt.get("block_pos") {
            Some(Tag::IntArray(at)) => <[i32; 3]>::try_from(&at[..]).ok(),
            _ => None,
        };
        let cell = hangs.map_or_else(
            || point.map(|n| n.floor() as i32),
            |at| std::array::from_fn(|i| at[i] - origin[i]),
        );
        taken.entity(point, cell, nbt)?;
    }
    Ok(())
}

/// Lays down the template `name` that was found for the structure block at
/// `pos`, or if the block has another size only takes the template's.
fn load(
    game: &mut Game,
    source: Sender,
    pos: BlockPos,
    name: Box<str>,
    found: Option<Known>,
) -> Step {
    // It may have gone or been edited while the file was read.
    let block = game.world.structure_block(pos);
    let Some(block) = block.filter(|block| block.mode == StructureMode::Load && block.name == name)
    else {
        return Ok(ControlFlow::Break(0));
    };
    let block = block.clone();
    let Some((model, author)) = found else {
        say(game, source, "structure_block.load_not_found", Some(&name));
        return Ok(ControlFlow::Break(0));
    };
    let fits = model.size() == block.size;
    if (!fits || *block.author != *author)
        && let Some(block) = game.world.structure_block_mut(pos)
    {
        block.size = model.size();
        block.author = (*author).into();
    }
    if !fits {
        say(game, source, "structure_block.load_prepare", Some(&name));
        return Ok(ControlFlow::Break(0));
    }
    let turned = Turned {
        origin: pos.offset(block.offset),
        mirror: block.mirror,
        rotation: block.rotation,
        integrity: block.integrity,
        seed: block.seed,
        strict: block.strict,
        entities: !block.ignore_entities,
    };
    turned.lay(game, model, move |game, source, _| {
        say(game, source, "structure_block.load_success", Some(&name));
        Ok(ControlFlow::Break(1))
    })
}

/// Fits a structure block that saves round the corner blocks of its name, and
/// returns the name if it could.
fn detect(game: &mut Game, pos: BlockPos) -> Option<Box<str>> {
    let block = game.world.structure_block(pos)?;
    if block.mode != StructureMode::Save {
        return None;
    }
    let name = block.name.clone();
    let (mut low, mut high) = ([i32::MAX; 3], [i32::MIN; 3]);
    let mut take = |at: BlockPos| {
        for (i, n) in [at.x, at.y, at.z].into_iter().enumerate() {
            low[i] = low[i].min(n);
            high[i] = high[i].max(n);
        }
    };
    let reach = Area::new(
        pos.offset([-CORNERS, 0, -CORNERS]),
        pos.offset([CORNERS, 0, CORNERS]),
    );
    let mut corners = 0;
    for chunk in reach.chunks() {
        for (at, other) in game.world.structure_blocks(chunk) {
            if other.mode == StructureMode::Corner
                && other.name == name
                && (at.x - pos.x).abs() <= CORNERS
                && (at.z - pos.z).abs() <= CORNERS
            {
                corners += 1;
                take(at);
            }
        }
    }
    match corners {
        0 => return None,
        // One corner lies opposite the block itself.
        1 => take(pos),
        _ => {}
    }
    let size: [i32; 3] = std::array::from_fn(|i| high[i] - low[i] - 1);
    if size.iter().any(|&side| side < 1) {
        return None;
    }
    let block = game.world.structure_block_mut(pos)?;
    let own = [pos.x, pos.y, pos.z];
    block.offset = std::array::from_fn(|i| low[i] + 1 - own[i]);
    block.size = size;
    Some(name)
}
