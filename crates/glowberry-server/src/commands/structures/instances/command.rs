//! The dedicated /test tree, recorded by tools/admin-probe/game_tests.py.
use super::runner::{self, CELLS, COPIES, Request, Target, authorised, check_area, too_large};
use super::*;
use crate::game::ray::Ray;
use glowberry_protocol::packets::block::TestHighlight;

const REGISTRY: &str = "minecraft:test_instance";
const EMPTY: &str = "commands.test.clear.error.no_tests";

pub(in crate::game::commands) fn register(commands: &mut Dispatcher) {
    use CommandArgument::{Bool, Integer, ResourceId, ResourceSelector, Word};
    let lit = Builder::literal;
    let arg = Builder::argument;
    let int = |name| {
        arg(
            name,
            Integer {
                min: None,
                max: None,
            },
        )
        .executes(command)
    };
    let tests = || {
        arg("tests", ResourceSelector(REGISTRY))
            .suggests(suggest)
            .executes(command)
    };
    let repeats = |full| {
        let mut until = arg("untilFailed", Bool).executes(command);
        if full {
            until = until.then(
                arg(
                    "rotationSteps",
                    Integer {
                        min: Some(0),
                        max: Some(3),
                    },
                )
                .executes(command)
                .then(int("testsPerRow")),
            );
        }
        arg(
            "numberOfTimes",
            Integer {
                min: Some(0),
                max: None,
            },
        )
        .executes(command)
        .then(until)
    };
    let run = |name| lit(name).executes(command);
    let mut root = lit("test")
        .requires(2)
        .then(lit("run").then(tests().then(repeats(true))))
        .then(lit("runmultiple").then(tests().then(int("amount"))));
    for name in ["runthese", "runclosest", "runthat"] {
        root = root.then(run(name).then(repeats(false)));
    }
    root = root
        .then(
            run("runfailed")
                .then(
                    arg("onlyRequiredTests", Bool)
                        .executes(command)
                        .then(repeats(true)),
                )
                .then(repeats(true)),
        )
        .then(lit("verify").then(tests()))
        .then(lit("locate").then(tests()));
    for name in [
        "resetclosest",
        "resetthese",
        "resetthat",
        "clearthat",
        "clearthese",
    ] {
        root = root.then(run(name));
    }
    commands.register(
        root.then(run("clearall").then(int("radius")))
            .then(run("stop"))
            .then(run("pos").then(arg("var", Word).executes(command)))
            .then(
                lit("create").then(
                    arg("id", ResourceId).executes(command).then(
                        int("width").then(
                            arg(
                                "height",
                                Integer {
                                    min: None,
                                    max: None,
                                },
                            )
                            .then(int("depth")),
                        ),
                    ),
                ),
            ),
    );
}

fn suggest(_: &Game, _: usize, prefix: &str) -> Vec<Suggestion> {
    let prefix = prefix.to_ascii_lowercase();
    glowberry_data::game_tests()
        .filter(|test| locate::fits(test.id, &prefix))
        .take(SUGGESTIONS)
        .map(|test| suggestion(test.id.strip_prefix("minecraft:").unwrap_or(test.id)))
        .collect()
}

fn matches_id(pattern: &str, name: &str) -> bool {
    // Resource ids are ASCII. Only the most recent star needs a retry.
    let (pattern, name) = (pattern.as_bytes(), name.as_bytes());
    let (mut p, mut n) = (0, 0);
    let mut star = None;
    while n < name.len() {
        match pattern.get(p) {
            Some(b'*') => {
                p += 1;
                star = Some((p, n));
            }
            Some(&ch) if ch == b'?' || ch == name[n] => {
                p += 1;
                n += 1;
            }
            _ => {
                let Some((after, consumed)) = &mut star else {
                    return false;
                };
                *consumed += 1;
                p = *after;
                n = *consumed;
            }
        }
    }
    pattern[p..].iter().all(|ch| *ch == b'*')
}

fn number(ctx: &Context<'_>, key: &str, default: i32) -> i32 {
    match ctx.get(key) {
        Some(Argument::Int(n)) => *n,
        _ => default,
    }
}

fn name<'a>(ctx: &'a Context<'_>, key: &str) -> Option<&'a str> {
    match ctx.get(key) {
        Some(Argument::String(s)) => Some(s),
        _ => None,
    }
}

fn command(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<(), CommandError> {
    let has = |key| ctx.has_literal(key);
    let origin = world::sender_block_pos(game, source);
    check_area(game, Area::new(origin, origin))?;
    let first = origin.offset([0, 0, 3]);
    let mut selected = Vec::new();
    if let Some(raw) = name(ctx, "tests") {
        let pattern = normalise_id(raw);
        selected.extend(glowberry_data::game_tests().filter(|test| matches_id(&pattern, test.id)));
        if selected.is_empty() {
            return Err(CommandError::with_args(
                "argument.resource_selector.not_found",
                [pattern.into_owned().into(), REGISTRY.into()],
                None,
            ));
        }
    }
    if has("locate") {
        return locate_tests(game, source, ctx, origin, &selected);
    }
    let player =
        authorised(game, source).ok_or_else(|| CommandError::new("commands.generic.permission"))?;
    if has("stop") {
        runner::cancel(game);
        return Ok(());
    }
    if has("create") {
        return create(game, source, ctx, first);
    }
    let mut request = Request {
        verify: has("verify"),
        times: if has("verify") {
            4
        } else {
            number(ctx, "numberOfTimes", 1) as usize
        },
        until_failed: matches!(ctx.get("untilFailed"), Some(Argument::Bool(true))),
        ..Request::default()
    };
    let rotation = Rotation::ALL[number(ctx, "rotationSteps", 0) as usize];
    if selected.is_empty() {
        let aimed = has("runthat") || has("resetthat") || has("clearthat") || has("pos");
        let closest = has("runclosest") || has("resetclosest");
        let radius = if has("clearall") {
            number(ctx, "radius", 200).clamp(0, 200)
        } else if closest {
            15
        } else {
            200
        };
        let mut found = nearby(game, origin, radius)?;
        if aimed {
            let mut actor = game.players[player].actor();
            // Far enough for every test the search above can find.
            actor.reach = if has("pos") { 10. } else { 250. };
            let ray = Ray::from_actor(&actor);
            if has("pos") {
                let [x, y, z] = ray.point(10.).map(|n| n.floor() as i32);
                let hit = ray
                    .target(&game.world, false)
                    .map_or(BlockPos::new(x, y, z), |t| t.0);
                let selected = found
                    .iter()
                    .find(|(at, b)| interior(*at, b).is_some_and(|space| space.contains(hit)));
                return position(game, source, ctx, player, hit, selected);
            }
            // The editor box can be picked through a wall, even when empty.
            let entry = |(at, b): &Found| {
                let new = || b.size.contains(&0).then(|| Area::new(*at, *at));
                let Area { min, max } = interior(*at, b).or_else(new)?;
                ray.entry(&Aabb {
                    min: [min.x, min.y, min.z].map(f64::from),
                    max: [max.x + 1, max.y + 1, max.z + 1].map(f64::from),
                })
            };
            found.retain(|site| entry(site).is_some());
            found.sort_by(|a, b| entry(a).partial_cmp(&entry(b)).unwrap());
            found.truncate(1);
        }
        if closest {
            found.truncate(1);
        }
        if has("clearall") || has("clearthese") || has("clearthat") {
            return erase(game, source, ctx, found);
        }
        let reset = has("resetthese") || has("resetthat") || has("resetclosest");
        let required = matches!(ctx.get("onlyRequiredTests"), Some(Argument::Bool(true)));
        for (pos, b) in found {
            if has("runfailed") && (b.error.is_none() || b.status != TestStatus::Finished) {
                continue;
            }
            let Some(id) = b.test.as_deref() else {
                continue;
            };
            let Some(test) = glowberry_data::test_info(id) else {
                CommandError::with_args(
                    "commands.test.error.non_existant_test",
                    [id.chars().take(512).collect::<String>().into()],
                    None,
                )
                .send(game, source, "");
                continue;
            };
            if required && !test.required {
                continue;
            }
            selected.push(test);
            request.existing.push((pos, b));
        }
        if selected.is_empty() {
            if reset {
                return Err(CommandError::new(EMPTY));
            }
            source.reply(game, Text::translate("commands.test.no_tests", []));
            ctx.result.set(Some(0));
            return Ok(());
        }
        request.target = if reset {
            Target::Reset
        } else {
            Target::Existing
        };
    }
    if has("run") || has("runmultiple") || request.verify || has("runfailed") {
        let copies = if request.verify {
            COPIES
        } else if has("runfailed") {
            1
        } else {
            number(ctx, "amount", 1).max(0) as usize
        };
        if copies == 0 {
            source.reply(game, Text::translate("commands.test.no_tests", []));
            ctx.result.set(Some(0));
            return Ok(());
        }
        if copies.saturating_mul(selected.len()) > COPIES {
            return Err(CommandError::new("Too many tests in this batch."));
        }
        let columns =
            number(ctx, "testsPerRow", if request.verify { 10 } else { 8 }).max(1) as usize;
        request.target = Target::New {
            first,
            copies,
            columns,
            rotation,
        };
        request.existing.clear();
    }
    let defer = source.conn(game).is_none();
    if defer {
        later::room(game)?;
    }
    let work = request.prepare(game, selected)?;
    if defer {
        // A setup hook can request its own test. Unwind the function stack
        // before starting the next batch, even with a cached template.
        ctx.later.set(Some(Job::Structures(work)));
        Ok(())
    } else {
        later::start(game, source, ctx, Job::Structures(work))
    }
}

type Found = (BlockPos, Instance);

fn interior(pos: BlockPos, block: &Instance) -> Option<Area> {
    let mut size = block.size;
    if block.rotation.swaps_axes() {
        size.swap(0, 2);
    }
    area(pos, size)
}

fn distance(a: BlockPos, b: BlockPos) -> i64 {
    [a.x - b.x, a.y - b.y, a.z - b.z]
        .into_iter()
        .map(|n| i64::from(n).pow(2))
        .sum()
}

fn nearby(game: &Game, origin: BlockPos, radius: i32) -> Result<Vec<Found>, CommandError> {
    let mut found = Vec::new();
    let reach = Area::new(origin.offset([-radius; 3]), origin.offset([radius; 3]));
    for chunk in reach.chunks() {
        let Some(loaded) = game.world.loaded(chunk) else {
            continue;
        };
        for entity in loaded.block_entities() {
            let BlockEntityData::Instance(block) = &entity.data else {
                continue;
            };
            let at = entity.pos.world_pos(chunk);
            if distance(origin, at) <= i64::from(radius).pow(2) {
                if found.len() >= COPIES {
                    return Err(CommandError::new("Too many nearby test instances."));
                }
                found.push((at, block.as_ref().clone()));
            }
        }
    }
    found.sort_by_key(|(pos, _)| distance(origin, *pos));
    Ok(found)
}

fn locate_tests(
    game: &Game,
    source: Sender,
    ctx: &Context<'_>,
    origin: BlockPos,
    tests: &[TestInfo],
) -> Result<(), CommandError> {
    source.reply(game, Text::translate("commands.test.locate.started", []));
    let mut count = 0;
    for (pos, block) in nearby(game, origin, 200)? {
        if !tests
            .iter()
            .any(|test| block.test.as_deref() == Some(test.id))
        {
            continue;
        }
        let BlockPos { x, y, z } = pos;
        let dimension = game.dimension().id();
        let label = dimension.trim_start_matches("minecraft:");
        let coords = Text::translate("chat.coordinates", [x.into(), y.into(), z.into()])
            .append(Text::plain(format!(" ->[{label}]")));
        let mut coords = Text::translate("chat.square_brackets", [coords.into()]).color("green");
        if authorised(game, source).is_some() {
            coords = coords
                .suggest_command(format!(
                    "/execute in {dimension} run tp @s {x} {y} {} 0 0",
                    z - 3
                ))
                .hover_text(Text::translate("chat.coordinates.tooltip", []));
        }
        let away = (distance(origin, pos) as f64).sqrt() as i32;
        source.reply(
            game,
            Text::translate(
                "commands.test.locate.found",
                [coords.into(), away.to_string().into()],
            ),
        );
        count += 1;
    }
    if count == 0 {
        return Err(CommandError::new("commands.test.error.no_test_instances"));
    }
    feedback(
        game,
        source,
        Text::translate("commands.test.locate.done", [count.into()]),
    );
    ctx.result.set(Some(count));
    Ok(())
}

fn position(
    game: &Game,
    source: Sender,
    ctx: &Context<'_>,
    player: usize,
    hit: BlockPos,
    found: Option<&Found>,
) -> Result<(), CommandError> {
    let Some((pos, block)) = found else {
        return Err(CommandError::with_args(
            "commands.test.error.no_test_containing_pos",
            [hit.x.into(), hit.y.into(), hit.z.into()],
            None,
        ));
    };
    let x = hit.x - pos.x;
    let y = hit.y - pos.y - 1;
    let z = hit.z - pos.z - 1;
    let var = name(ctx, "var").unwrap_or("pos");
    if var.len() > 512 {
        return Err(CommandError::new("argument.id.invalid"));
    }
    let mut coords = Text::translate("commands.test.coordinates", [x.into(), y.into(), z.into()])
        .color("green")
        .copy_to_clipboard(format!(
            "final BlockPos {var} = new BlockPos({x}, {y}, {z});"
        ))
        .hover_text(Text::translate("commands.test.coordinates.copy", []))
        .to_nbt();
    coords.as_compound_mut().unwrap().insert("bold", true);
    let id = block
        .test
        .as_deref()
        .unwrap_or_default()
        .chars()
        .take(512)
        .collect::<String>();
    source.reply(
        game,
        Text::translate(
            "commands.test.relative_position",
            [id.into(), Text::from_nbt(coords).into()],
        ),
    );
    game.players[player].send(&TestHighlight {
        absolute: hit,
        relative: BlockPos::new(x, y, z),
    });
    Ok(())
}

fn create(
    game: &mut Game,
    source: Sender,
    ctx: &Context<'_>,
    pos: BlockPos,
) -> Result<(), CommandError> {
    let id = name(ctx, "id")
        .filter(|s| s.len() <= 512)
        .and_then(id)
        .ok_or_else(|| CommandError::new("argument.id.invalid"))?;
    let width = number(ctx, "width", 5);
    let size = [
        width,
        number(ctx, "height", width),
        number(ctx, "depth", width),
    ];
    let space = area(pos, size).ok_or_else(too_large)?;
    check_area(game, space)?;
    let region = Area::new(pos, space.max);
    runner::stop(game);
    let step = when_loaded(game, &[(game.dimension(), region)], move |game, source| {
        if authorised(game, source).is_none() {
            return Ok(ControlFlow::Break(0));
        }
        let mut block = Instance::default();
        block.size = size;
        block.test = Some(id.clone());
        runner::install(game, pos, block);
        game.edit_blocks(|level| {
            for (_, at) in space.cells() {
                let state = if at.y == space.min.y {
                    block::BEDROCK
                } else {
                    block::AIR
                };
                level.set_block(at, state, crate::block::flags::SEND);
            }
            lose_drops(level, space);
        });
        feedback(
            game,
            source,
            Text::translate("commands.test.create.success", [id.to_string().into()]),
        );
        Ok(ControlFlow::Break(1))
    })?;
    start_edit(game, source, ctx, step)
}

fn erase(
    game: &mut Game,
    source: Sender,
    ctx: &Context<'_>,
    found: Vec<Found>,
) -> Result<(), CommandError> {
    if found.is_empty() {
        return Err(CommandError::new(EMPTY));
    }
    let mut areas = Vec::new();
    let mut cells = 0;
    for (pos, block) in &found {
        let own = Area::new(*pos, *pos);
        // A new block has no box yet.
        let whole = match interior(*pos, block) {
            Some(space) => {
                let mut walled = runner::walled(space);
                walled.min.y = walled.min.y.max(game.world.min_y());
                walled.max.y = walled.max.y.min(game.world.max_y());
                own.around(walled)
            }
            None if block.size.contains(&0) => own,
            None => return Err(too_large()),
        };
        check_area(game, whole)?;
        cells += whole.volume();
        if cells > CELLS {
            return Err(too_large());
        }
        areas.push((game.dimension(), whole));
    }
    runner::stop(game);
    let step = when_loaded(game, &areas, move |game, source| {
        if authorised(game, source).is_none()
            || found
                .iter()
                .any(|(pos, b)| game.world.instance(*pos) != Some(b))
        {
            return Ok(ControlFlow::Break(0));
        }
        for (pos, block) in &found {
            if let Some(space) = interior(*pos, block) {
                clear(game, space);
                runner::remove_barriers(game, space);
            }
            game.edit_blocks(|level| {
                level.set_block(*pos, block::AIR, crate::block::flags::STRICT);
            });
        }
        let count = found.len() as i32;
        feedback(
            game,
            source,
            Text::translate("commands.test.clear.success", [count.into()]),
        );
        Ok(ControlFlow::Break(count))
    })?;
    start_edit(game, source, ctx, step)
}

fn start_edit(
    game: &mut Game,
    source: Sender,
    ctx: &Context<'_>,
    step: ControlFlow<i32, Stage>,
) -> Result<(), CommandError> {
    let ControlFlow::Continue(stage) = step else {
        unreachable!("a load stage")
    };
    let mut work = Work::new(stage);
    work.test = Some((game.test_generation, 1200));
    later::start(game, source, ctx, Job::Structures(work))
}
