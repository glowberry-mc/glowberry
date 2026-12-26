//! The test instance editor, recorded by tools/admin-probe/test_instances.py.
//! File and chunk reads go through the same stages as structure blocks.

use glowberry_data::TestInfo;
use glowberry_protocol::packets::block::{InstanceAction, InstanceEdit, InstanceInfo, TestStatus};
use glowberry_structures::transform::Rotation;

use super::*;
use crate::block_entity::structure::{Instance, LONGEST, id};

const SAVE_FAILED: &str = "test_instance_block.error.unable_to_save";
const NO_STRUCTURE: &str = "test_instance_block.error.no_test_structure";

pub(in crate::game) fn edit(game: &mut Game, index: usize, edit: InstanceEdit) {
    use InstanceAction::*;
    let pos = edit.pos;
    if !game.is_builder(index) || game.world.instance(pos).is_none() {
        return;
    }
    if edit.test.as_ref().is_some_and(|name| name.len() > 512) {
        return;
    }
    let test = edit.test.as_deref().and_then(id);
    let info = test.as_deref().and_then(glowberry_data::test_info);
    let source = chain::Source::new(game, Sender::Player(index));
    let sender = Sender::Player(index);
    if matches!(edit.action, Open | Query) {
        if edit.action == Query
            && let Some(info) = info
        {
            let stage = find(info.structure, move |game, source, found| {
                if let Some(i) = builder(game, source, pos) {
                    describe(game, i, Some(info), found.map(|(model, _)| model.size()));
                }
                Ok(ControlFlow::Break(1))
            });
            later::begin(game, source, Job::Structures(Work::new(stage)));
        } else {
            describe(game, index, info, None);
        }
        return;
    }
    if !edit.size.iter().all(|side| (0..=LONGEST).contains(side))
        || edit
            .error
            .as_ref()
            .is_some_and(|s| !Instance::safe_message(s))
    {
        return;
    }
    let Some(entity) = game.world.block_entity_mut(pos) else {
        return;
    };
    let BlockEntityData::Instance(block) = &mut entity.data else {
        return;
    };
    block.test = test;
    block.size = edit.size;
    block.rotation = Rotation::ALL[usize::from(edit.rotation)];
    block.ignore_entities = edit.ignore_entities;
    block.status = edit.status;
    block.error = edit.error;
    if edit.action == Reset {
        block.status = TestStatus::Cleared;
        block.error = None;
    }
    let block = block.clone();
    game.edit_blocks(|level| level.sync_block_entity(pos));

    let stage = match edit.action {
        Save | Export => {
            let Some(name) = info.map(|i| i.structure).or(block.test.as_deref()) else {
                return error(game, sender, pos, SAVE_FAILED);
            };
            let name: Box<str> = name.into();
            let area = area(pos, block.size);
            let chunks = area.map(|area| (game.dimension(), area));
            let export = edit.action == Export;
            let step = when_loaded(game, chunks.as_slice(), move |game, source| {
                if !current(game, source, pos, &block) {
                    return Ok(ControlFlow::Break(0));
                }
                later::room(game)?;
                let saved = match area {
                    Some(area) => capture(game, area, block.size, !block.ignore_entities, true),
                    // A zero side saves an empty template, even over an existing file.
                    None => Ok(Capture::new([0; 3]).finish()),
                };
                let Ok(saved) = saved else {
                    error(game, source, pos, SAVE_FAILED);
                    return Ok(ControlFlow::Break(0));
                };
                let written = game.world.structures().save(&name, saved, UNKNOWN);
                Ok(ControlFlow::Continue(Stage::SaveTest(pos, written, export)))
            });
            match step {
                Ok(ControlFlow::Continue(stage)) => stage,
                _ => return error(game, sender, pos, SAVE_FAILED),
            }
        }
        Reset => {
            let Some(info) = info else { return };
            find(info.structure, move |game, source, found| {
                if !current(game, source, pos, &block) {
                    return Ok(ControlFlow::Break(0));
                }
                let Some((model, _)) = found else {
                    error(game, source, pos, NO_STRUCTURE);
                    return Ok(ControlFlow::Break(0));
                };
                reset(game, source, pos, block, model)
            })
        }
        Run if info.is_none() => {
            return error(game, sender, pos, "test_instance_block.error.no_test");
        }
        Run => {
            return sender.reply(
                game,
                Text::plain("Running game tests is not supported yet.").color("red"),
            );
        }
        _ => return,
    };
    later::begin(game, source, Job::Structures(Work::new(stage)));
}

fn builder(game: &Game, source: Sender, pos: BlockPos) -> Option<usize> {
    let conn = source.conn(game)?;
    let i = game.players.iter().position(|p| p.conn == conn)?;
    (game.is_builder(i) && game.world.instance(pos).is_some()).then_some(i)
}

fn current(game: &Game, source: Sender, pos: BlockPos, expected: &Instance) -> bool {
    builder(game, source, pos).is_some() && game.world.instance(pos) == Some(expected)
}

fn area(pos: BlockPos, size: [i32; 3]) -> Option<Area> {
    if !size.iter().all(|n| (1..=LONGEST).contains(n)) {
        return None;
    }
    let start = pos.offset([0, 1, 1]);
    Some(Area::new(start, start.offset(size.map(|side| side - 1))))
}

fn reset(
    game: &mut Game,
    source: Sender,
    pos: BlockPos,
    block: Box<Instance>,
    model: Model,
) -> Step {
    let rotation = block.rotation;
    let mut size = block.size;
    if rotation.swaps_axes() {
        size.swap(0, 2);
    }
    let invalid = || {
        error(game, source, pos, NO_STRUCTURE);
        Ok(ControlFlow::Break(0))
    };
    let Some(space) = area(pos, size) else {
        return invalid();
    };
    if area(pos, model.size()).is_none() {
        return invalid();
    }
    // Keep the same north-west corner when the template turns.
    let [x, z] = rotation.turn([model.size()[0] - 1, model.size()[2] - 1], [0; 2]);
    let turned = Turned {
        origin: space.min.offset([-x.min(0), 0, -z.min(0)]),
        mirror: Default::default(),
        rotation,
        integrity: 1.0,
        seed: 0,
        strict: false,
        entities: !block.ignore_entities,
    };
    let laying = turned.laying();
    let outside = |area: Area| !space.contains(area.min) || !space.contains(area.max);
    let mut areas = vec![(game.dimension(), space)];
    if let Some(actual) = model
        .area(&laying, turned.entities)
        .filter(|&area| outside(area))
    {
        // A captured hitbox can straddle the edge. Load its centre's chunk
        // too, but never let a file write blocks outside the reset box.
        if !turned.entities || model.area(&laying, false).is_some_and(outside) {
            return invalid();
        }
        areas.push((game.dimension(), actual));
    }
    when_loaded(game, &areas, move |game, source| {
        if !current(game, source, pos, &block) {
            return Ok(ControlFlow::Break(0));
        }
        let bounds = entity_bounds(space);
        let gone = game
            .entities
            .remove_where(|entities, slot| intersects(&entities.volume(slot), &bounds));
        game.untrack_entities(&gone);
        game.edit_blocks(|level| {
            for y in space.min.y..=space.max.y {
                for x in space.min.x..=space.max.x {
                    for z in space.min.z..=space.max.z {
                        level.set_block(
                            BlockPos::new(x, y, z),
                            block::AIR,
                            crate::block::flags::STRICT,
                        );
                    }
                }
            }
        });
        turned.put(game, &model);
        let name = block.test.expect("a registered test");
        source.reply(
            game,
            Text::translate(
                "test_instance_block.reset_success",
                [name.to_string().into()],
            )
            .color("green"),
        );
        Ok(ControlFlow::Break(1))
    })
}

fn error(game: &Game, source: Sender, pos: BlockPos, key: &'static str) {
    source.reply(
        game,
        Text::translate(key, [pos.x.into(), pos.y.into(), pos.z.into()]).color("red"),
    );
}

pub(super) fn saved(game: &Game, source: Sender, pos: BlockPos, written: bool, export: bool) {
    if !written {
        error(game, source, pos, SAVE_FAILED);
    } else if export {
        source.reply(
            game,
            Text::plain("Test structure exporting is disabled").color("red"),
        );
    }
}

fn describe(game: &Game, index: usize, info: Option<TestInfo>, size: Option<[i32; 3]>) {
    let line = |key: &'static str, value: Text| Text::translate(key, [value.color("blue").into()]);
    let description = if let Some(info) = info {
        let kind = if info.function.is_some() {
            "test_instance.type.function"
        } else {
            "test_instance.type.block_based"
        };
        let mut description = line("test_instance.description.type", Text::translate(kind, []))
            .append(Text::plain("\n"));
        if let Some(function) = info.function {
            description = description.append(
                line("test_instance.description.function", Text::plain(function))
                    .append(Text::plain("\n")),
            );
        }
        description.append(
            line(
                "test_instance.description.structure",
                Text::plain(info.structure),
            )
            .append(Text::plain("\n"))
            .append(
                line(
                    "test_instance.description.batch",
                    Text::plain(info.environment),
                )
                .append(Text::plain("\n")),
            )
            .append(
                line(
                    "test_instance.description.dimension",
                    Text::plain(info.dimension),
                )
                .append(Text::plain("\n")),
            ),
        )
    } else {
        Text::translate("test_instance.description.no_test", []).color("red")
    };
    game.players[index].send(&InstanceInfo { description, size });
}
