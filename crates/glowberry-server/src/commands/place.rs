//! `/place`: features, structures, jigsaws and templates, put down by the
//! same code that generates them. Built to `tools/admin-probe/world_edit.py`
//! and the `command_feature` and `command_template` layouts of
//! `tools/redstone-probe`.

use std::{
    ops::ControlFlow,
    sync::mpsc::Receiver,
    task::{Poll, ready},
};

use glowberry_features::{Worldgen, random::FeatureRandom};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::packets::block::BlockPos;
use glowberry_structures::{
    Bounds, Piece,
    command::Plan,
    start, template,
    transform::{Mirror, Rotation},
};
use glowberry_terrain::random::Xoroshiro;

use super::{
    edit::{Area, Edit, when_loaded},
    later::{Job, Outcome},
    locate::STRUCTURES,
    structures::{Turned, Work},
    world::{check_pos_loaded, resolve_block_pos, sender_block_pos},
    *,
};
use crate::{block::canvas::Canvas, world::locate as layouts};

pub(super) const FEATURES: &str = "minecraft:worldgen/feature";
pub(super) const POOLS: &str = "minecraft:worldgen/template_pool";

/// Every turn by name, in the order they are suggested.
pub(super) const ROTATIONS: [(&str, Rotation); 4] = [
    ("180", Rotation::Half),
    ("clockwise_90", Rotation::Quarter),
    ("counterclockwise_90", Rotation::ThreeQuarters),
    ("none", Rotation::None),
];
pub(super) const MIRRORS: [(&str, Mirror); 3] = [
    ("front_back", Mirror::FrontBack),
    ("left_right", Mirror::LeftRight),
    ("none", Mirror::None),
];

pub(super) fn register(commands: &mut Dispatcher) {
    let literal = Builder::literal;
    let argument = Builder::argument;
    let at = |name, run| argument(name, CommandArgument::BlockPos).executes_world(run);

    let feature = literal("feature").then(
        argument("feature", CommandArgument::Feature)
            .executes_world(feature)
            .then(at("pos", feature)),
    );
    let depth = CommandArgument::Integer {
        min: Some(1),
        max: Some(20),
    };
    let jigsaw = literal("jigsaw").then(
        argument("pool", CommandArgument::Resource(POOLS)).then(
            argument("target", CommandArgument::ResourceId).then(
                argument("max_depth", depth)
                    .executes_world(jigsaw)
                    .then(at("position", jigsaw)),
            ),
        ),
    );
    let structure = literal("structure").then(
        argument("structure", CommandArgument::Resource(STRUCTURES))
            .executes_world(structure)
            .then(at("pos", structure)),
    );
    let integrity = CommandArgument::Float {
        min: Some(0.0),
        max: Some(1.0),
    };
    let seed = CommandArgument::Integer {
        min: None,
        max: None,
    };
    let template = literal("template").then(
        argument("template", CommandArgument::ResourceId)
            .lists_templates(suggest_templates)
            .executes_world(template)
            .then(
                at("pos", template).then(
                    argument("rotation", CommandArgument::TemplateRotation)
                        .executes_world(template)
                        .then(
                            argument("mirror", CommandArgument::TemplateMirror)
                                .executes_world(template)
                                .then(
                                    argument("integrity", integrity)
                                        .executes_world(template)
                                        .then(
                                            argument("seed", seed)
                                                .executes_world(template)
                                                .then(literal("strict").executes_world(template)),
                                        ),
                                ),
                        ),
                ),
            ),
    );
    commands.register(
        literal("place")
            .requires(2)
            .then(feature)
            .then(jigsaw)
            .then(structure)
            .then(template),
    );
}

fn suggest_templates(_: &Game, _: usize, prefix: &str) -> Vec<Suggestion> {
    let prefix = prefix.to_ascii_lowercase();
    template::TemplateId::all()
        .map(template::TemplateId::name)
        .filter(|name| locate::fits(name, &prefix))
        .take(SUGGESTIONS)
        .map(suggestion)
        .collect()
}

/// Where a command places something: where it says, or where it is run.
fn origin(
    game: &Game,
    source: Sender,
    ctx: &Context<'_>,
    key: &str,
) -> Result<BlockPos, CommandError> {
    let pos =
        resolve_block_pos(game, source, ctx, key).unwrap_or_else(|| sender_block_pos(game, source));
    check_pos_loaded(game, pos)?;
    Ok(pos)
}

/// The outcome of placing `id` at `pos`, unless nobody is to be told.
fn answer(
    game: &mut Game,
    source: Sender,
    keys: Option<[&'static str; 2]>,
    id: Option<&str>,
    pos: BlockPos,
    placed: bool,
) -> Outcome {
    let Some([success, failed]) = keys else {
        return Ok(i32::from(placed));
    };
    if !placed {
        return Err(CommandError::new(failed));
    }
    let named = id.map(|id| id.to_owned().into());
    let args = [pos.x, pos.y, pos.z].map(TranslationArg::from);
    let args: Vec<TranslationArg> = named.into_iter().chain(args).collect();
    feedback(game, source, Text::translate(success, args));
    Ok(1)
}

/// Draws on the world, then lets what that set off and any entities loose.
pub(in crate::game) fn draw<T>(
    game: &mut Game,
    strict: bool,
    draw: impl FnOnce(&mut Canvas<'_, '_>, &mut FeatureRandom) -> T,
) -> T {
    let mut random = FeatureRandom::new(game.rng.next_u64() as i64);
    let level_random = Xoroshiro::from_seed(random.next_i64());
    let (drawn, entities) = game.edit_blocks(|level| {
        let mut canvas = Canvas::new(level, strict, level_random);
        let drawn = draw(&mut canvas, &mut random);
        (drawn, canvas.entities)
    });
    for mut entity in entities {
        let (Some(id), Some(pos)) = (entity.str("id").map(str::to_owned), position(&entity)) else {
            continue;
        };
        // Saved with the file, so every copy would share it.
        entity.remove("UUID");
        // The template turns the mob after loading it. Keep any whole turn
        // that loading the already transformed NBT would otherwise lose.
        let yaw = entity.list("Rotation").and_then(|r| r.first()?.as_float());
        if let Ok(slot) = game.summon_command(&id, pos, Some(entity))
            && slot.is_mob()
            && let Some(yaw) = yaw.filter(|yaw| yaw.abs() >= 360.)
        {
            let mob = game.entities.mob_mut(slot);
            mob.yaw = yaw;
            mob.head_yaw = yaw;
        }
    }
    drawn
}

fn position(entity: &Compound) -> Option<[f64; 3]> {
    match entity.list("Pos")? {
        &[Tag::Double(x), Tag::Double(y), Tag::Double(z)] => Some([x, y, z]),
        _ => None,
    }
}

fn feature(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<(), CommandError> {
    let pos = origin(game, source, ctx, "pos")?;
    let id = ctx.word("feature").to_owned();
    let feature = Worldgen::load().configured_feature(&id);
    if !feature.is_built() {
        return Err(unbuilt(&id));
    }
    // Decoration writes to a chunk and its neighbours.
    let around = Area {
        min: BlockPos::new(pos.x - 16, pos.y, pos.z - 16),
        max: BlockPos::new(pos.x + 16, pos.y, pos.z + 16),
    };
    let areas = [(game.dimension(), around)];
    when_loaded(game, source, ctx, &areas, move |game, source| {
        let placed = draw(game, false, |canvas, random| {
            feature.place(canvas, random, [pos.x, pos.y, pos.z], &|_, _| true)
        });
        let keys = [
            "commands.place.feature.success",
            "commands.place.feature.failed",
        ];
        answer(game, source, Some(keys), Some(&id), pos, placed)
    })
}

fn unbuilt(id: &str) -> CommandError {
    CommandError::with_args(
        "Glowberry can't place %s yet.",
        [id.to_owned().into()],
        None,
    )
}

fn structure(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<(), CommandError> {
    let pos = origin(game, source, ctx, "pos")?;
    let id = ctx.word("structure").to_owned();
    let plan = Plan::structure(&id, (pos.x >> 4, pos.z >> 4)).ok_or_else(|| unbuilt(&id))?;
    let keys = [
        "commands.place.structure.success",
        "commands.place.structure.failed",
    ];
    let placing = Placing {
        keys: Some(keys),
        id,
        pos,
        keep: false,
    };
    lay_out(game, source, ctx, plan, placing)
}

fn jigsaw(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<(), CommandError> {
    let pos = origin(game, source, ctx, "position")?;
    let Some(&Argument::Int(depth)) = ctx.get("max_depth") else {
        unreachable!()
    };
    let named = ctx.word("pool");
    let pool = glowberry_structures::command::pools()
        .find(|pool| *pool == named)
        .expect("a pool the parser knew");
    let plan = Plan::Jigsaw {
        pool,
        target: arguments::normalise_id(ctx.word("target")).into_owned(),
        depth: depth as u8,
        pos: [pos.x, pos.y, pos.z],
    };
    let keys = [
        "commands.place.jigsaw.success",
        "commands.place.jigsaw.failed",
    ];
    let placing = Placing {
        keys: Some(keys),
        id: String::new(),
        pos,
        keep: false,
    };
    lay_out(game, source, ctx, plan, placing)
}

/// Lays out `pool` from `pos` for a jigsaw block. Only trouble is reported.
pub(in crate::game) fn generate(
    game: &mut Game,
    index: usize,
    pool: &str,
    target: String,
    depth: u8,
    pos: BlockPos,
    keep: bool,
) {
    let source = chain::Source::new(game, Sender::Player(index));
    let known = glowberry_structures::command::pools().find(|known| *known == pool);
    let (Some(pool), Ok(())) = (known, later::room(game)) else {
        return;
    };
    // Jigsaw placement in the End is still unsupported.
    if game.dimension() == Dimension::End {
        return;
    }
    let stage = Stage::Layout(game.world.lay_out(Plan::Jigsaw {
        pool,
        target,
        depth,
        pos: [pos.x, pos.y, pos.z],
    }));
    let placing = Placing {
        keys: None,
        id: String::new(),
        pos,
        keep,
    };
    later::begin(game, source, Job::Place(Place { placing, stage }));
}

impl From<Bounds> for Area {
    fn from(Bounds { min, max }: Bounds) -> Self {
        let [min, max] = [min, max].map(|[x, y, z]| BlockPos::new(x, y, z));
        Self { min, max }
    }
}

/// What a layout is for.
#[derive(Clone)]
struct Placing {
    /// What is said when it is placed or can't be.
    keys: Option<[&'static str; 2]>,
    /// Empty for a jigsaw, whose reply names only the place.
    id: String,
    pos: BlockPos,
    /// Whether the jigsaw blocks in it stay.
    keep: bool,
}

impl Placing {
    fn answer(&self, game: &mut Game, source: Sender, placed: bool) -> Outcome {
        let id = (!self.id.is_empty()).then_some(self.id.as_str());
        answer(game, source, self.keys, id, self.pos, placed)
    }
}

/// A structure being worked out by a worker, then waiting for its chunks.
pub(super) struct Place {
    placing: Placing,
    stage: Stage,
}

enum Stage {
    Layout(Receiver<Option<Vec<Piece>>>),
    Build(Edit),
}

fn lay_out(
    game: &mut Game,
    source: Sender,
    ctx: &Context<'_>,
    plan: Plan,
    placing: Placing,
) -> Result<(), CommandError> {
    if game.dimension() == Dimension::End && placing.id != "minecraft:end_city" {
        return Err(CommandError::new(
            "Glowberry can only place End cities in the End.",
        ));
    }
    // A worker would lay it out even if nobody waited for that.
    later::room(game)?;
    let stage = Stage::Layout(game.world.lay_out(plan));
    later::start(game, source, ctx, Job::Place(Place { placing, stage }))
}

impl Place {
    /// The chunks it waits for, once it knows them.
    pub fn edit(&self) -> Option<&Edit> {
        match &self.stage {
            Stage::Build(edit) => Some(edit),
            Stage::Layout(_) => None,
        }
    }

    pub fn poll(&mut self, game: &mut Game, source: Sender, reads: &mut usize) -> Poll<Outcome> {
        if let Stage::Layout(layout) = &mut self.stage {
            let Some(pieces) = ready!(layouts::poll(layout)) else {
                return Poll::Ready(self.placing.answer(game, source, false));
            };
            let area = Area::from(start::bounds(&pieces));
            // Only pieces in `area` are placed, but some write past it.
            let overhangs = start::overhangs(&pieces).map(Area::from);
            let areas: Vec<_> = std::iter::once(area)
                .chain(overhangs)
                .map(|area| (game.dimension(), area))
                .collect();
            let placing = self.placing.clone();
            self.stage = Stage::Build(Edit::new(game, &areas, move |game, source| {
                let whole = placing.id.is_empty().then_some(placing.keep);
                build(game, pieces, area, whole);
                placing.answer(game, source, true)
            })?);
        }
        match &mut self.stage {
            Stage::Build(edit) => edit.poll(game, source, reads),
            Stage::Layout(_) => unreachable!("the layout just came in"),
        }
    }
}

/// Puts pieces down a chunk at a time, as they would generate. A jigsaw's go
/// down in one go, and `whole` says whether its own jigsaw blocks stay.
fn build(game: &mut Game, mut pieces: Vec<Piece>, area: Area, whole: Option<bool>) {
    if let Some(keep) = whole {
        draw(game, false, |canvas, random| {
            start::place_jigsaws(&pieces, canvas, random, &EVERYWHERE, keep);
        });
        return;
    }
    for at in area.chunks() {
        draw(game, false, |canvas, random| {
            let clip = Bounds::of_chunk((at.x, at.z));
            start::place_pieces(&mut pieces, canvas, random, &clip);
        });
    }
}

pub(super) static EVERYWHERE: Bounds = Bounds {
    min: [i32::MIN / 2; 3],
    max: [i32::MAX / 2; 3],
};

fn template(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<(), CommandError> {
    let pos = origin(game, source, ctx, "pos")?;
    let id = arguments::normalise_id(ctx.word("template")).into_owned();
    let turned = Turned {
        origin: pos,
        rotation: match ctx.get("rotation") {
            Some(Argument::Turn(rotation)) => *rotation,
            _ => Rotation::None,
        },
        mirror: match ctx.get("mirror") {
            Some(Argument::Flip(mirror)) => *mirror,
            _ => Mirror::None,
        },
        integrity: match ctx.get("integrity") {
            Some(Argument::Float(integrity)) => *integrity,
            _ => 1.0,
        },
        seed: match ctx.get("seed") {
            Some(Argument::Int(seed)) => i64::from(*seed),
            _ => 0,
        },
        strict: ctx.has_literal("strict"),
        entities: true,
    };
    let search = structures::find(&id.clone(), move |game, _, found| {
        let Some((model, _)) = found else {
            return Err(CommandError::with_args(
                "commands.place.template.invalid",
                [id.into()],
                None,
            ));
        };
        turned.lay(game, model, move |game, source, placed| {
            let keys = [
                "commands.place.template.success",
                "commands.place.template.failed",
            ];
            answer(game, source, Some(keys), Some(&id), pos, placed).map(ControlFlow::Break)
        })
    });
    later::start(game, source, ctx, Job::Structures(Work::new(search)))
}

/// Reads a feature's id. Vanilla also takes a feature written out in place.
pub(super) fn parse_feature<'a>(reader: &mut Cursor<'a>) -> Result<Argument<'a>, CommandError> {
    if reader.peek() == Some('{') {
        return Err(CommandError::at(
            "Glowberry can't place a feature written out in the command yet",
            reader.pos,
        ));
    }
    if !reader.peek().is_some_and(is_id) {
        return Err(CommandError::at(
            "snbt.parser.expected_unquoted_string",
            reader.pos,
        ));
    }
    let id = arguments::normalise_id(arguments::parse_resource_location(reader)?);
    if !Worldgen::feature_ids().any(|known| known == id) {
        return Err(CommandError::with_args(
            "argument.resource_or_id.no_such_element",
            [id.into_owned().into(), FEATURES.into()],
            Some(reader.pos),
        ));
    }
    Ok(Argument::String(id))
}

fn is_id(ch: char) -> bool {
    ch.is_ascii_lowercase() || ch.is_ascii_digit() || matches!(ch, '_' | '-' | '.' | ':' | '/')
}

/// Reads one of these names.
pub(super) fn parse_named<T: Copy>(
    reader: &mut Cursor<'_>,
    names: &[(&str, T)],
) -> Result<T, CommandError> {
    let name = reader.word();
    names
        .iter()
        .find_map(|&(known, value)| (known == name).then_some(value))
        .ok_or_else(|| {
            CommandError::with_args(
                "argument.enum.invalid",
                [name.to_owned().into()],
                Some(reader.pos),
            )
        })
}
