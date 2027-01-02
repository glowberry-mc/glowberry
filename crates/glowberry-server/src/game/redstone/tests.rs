//! Replays `tools/redstone-probe/layouts.txt` and compares every tick with
//! the trace the probe recorded from vanilla.

pub(crate) mod wires;
use crate::world::wait::Wait;
use std::{collections::BTreeMap, fmt::Write, fs, path::Path};

use glowberry_anvil::{RuleValue, gamerules::find_rule};
use glowberry_data::{BlockId, BlockState, ItemId};
use glowberry_protocol::{item::ItemStack, packets::block::BlockPos};
use uuid::Uuid;

use crate::{
    block::{BlockWorld, flags},
    block_entity::{
        BlockEntityData, StorageBlockEntity, StorageKind,
        command::Orders,
        furnace::{Furnace, FurnaceKind},
    },
    game::{
        Game,
        entity_chunks::tests::{TestWorld, join_probe, load, open_game},
    },
    inventory::{HOTBAR, Inventory},
    rng::Rng,
    world::{Traced, chunk::ChunkPos},
};

const LAYOUTS: &str = include_str!("../../../../../tools/redstone-probe/layouts.txt");

/// The probe keeps this many chunks either side of the origin ticking.
/// Block ticks here also want each chunk's neighbours loaded.
const RADIUS: i32 = 3;

struct Layout<'a> {
    name: &'a str,
    y: i32,
    ticks: i32,
    bottom: i32,
    top: i32,
    bounds: [i32; 4],
    actions: Vec<Action<'a>>,
}

struct Action<'a> {
    tick: i32,
    period: i32,
    kind: Kind<'a>,
}

impl Action<'_> {
    fn due(&self, tick: i32) -> bool {
        if self.period == 0 {
            tick == self.tick
        } else {
            tick % self.period == self.tick
        }
    }
}

enum Kind<'a> {
    Set([i32; 3], [i32; 3], BlockState),
    /// Set, but shaped by the neighbours first, as a builder's block is.
    Place([i32; 3], [i32; 3], BlockState, &'a str),
    Use([i32; 3]),
    Emit([i32; 3], &'a str),
    Touch([i32; 3], &'a str),
    Walk([i32; 3]),
    Stride,
    Stand([i32; 3]),
    Reload([i32; 3]),
    Unload,
    Restart,
    Viewer([i32; 3], bool),
    Book([i32; 3], usize),
    Button([i32; 3], i32),
    Summon(&'a str, [f64; 3], &'a str),
    /// A console command whose `~` counts from the layout's corner.
    Run(&'a str),
    Rule(&'a str),
    Data([i32; 3], &'a str),
    Kill,
    Items([i32; 3], usize, &'a str, i32),
    /// The time of day.
    Time(i64),
    Weather(&'a str),
}

impl Layout<'_> {
    fn inside(&self, pos: BlockPos) -> bool {
        let y = pos.y - self.y;
        let [min_x, min_z, max_x, max_z] = self.bounds;
        (self.bottom..=self.top).contains(&y)
            && (min_x..=max_x).contains(&pos.x)
            && (min_z..=max_z).contains(&pos.z)
    }

    fn at(&self, pos: BlockPos) -> String {
        format!("{},{},{}", pos.x, pos.y - self.y, pos.z)
    }

    fn snapshot(
        &self,
        previous: &mut BTreeMap<BlockPos, u32>,
        state_id: impl Fn(BlockPos) -> u32,
    ) -> String {
        let [min_x, min_z, max_x, max_z] = self.bounds;
        let mut out = String::new();
        for y in self.bottom..=self.top {
            for z in min_z..=max_z {
                for x in min_x..=max_x {
                    let pos = BlockPos::new(x, self.y + y, z);
                    let id = state_id(pos);
                    if previous.insert(pos, id).unwrap_or(0) != id {
                        write!(out, " {x},{y},{z}={id}").unwrap();
                    }
                }
            }
        }
        out
    }
}

pub(crate) fn state(text: &str) -> BlockState {
    let (name, properties) = text.split_once('[').unwrap_or((text, ""));
    let mut state = BlockId::from_name(name)
        .unwrap_or_else(|| panic!("no block {name}"))
        .default_state();
    for property in properties
        .trim_end_matches(']')
        .split(',')
        .filter(|s| !s.is_empty())
    {
        let (name, value) = property.split_once('=').unwrap();
        state = state
            .with_str(name, value)
            .unwrap_or_else(|| panic!("bad property {property} in {text}"));
    }
    state
}

fn parse(layouts: &str) -> Vec<Layout<'_>> {
    let mut parsed: Vec<Layout<'_>> = Vec::new();
    for line in layouts.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split_whitespace().collect();
        let number = |index: usize| fields[index].parse::<i32>().unwrap();
        if fields[0] == "case" {
            let bounds = if fields.len() == 10 {
                [number(6), number(7), number(8), number(9)]
            } else {
                [0, 0, 15, 15]
            };
            parsed.push(Layout {
                name: fields[1],
                y: number(2),
                ticks: number(3),
                bottom: number(4),
                top: number(5),
                bounds,
                actions: Vec::new(),
            });
            continue;
        }
        let (tick, period) = match fields[0].split_once('%') {
            Some((tick, period)) => (tick.parse().unwrap(), period.parse().unwrap()),
            None => (number(0), 0),
        };
        let kind = match fields[1] {
            "open" | "close" => {
                Kind::Viewer([number(2), number(3), number(4)], fields[1] == "open")
            }
            "stride" => Kind::Stride,
            "walk" => Kind::Walk([number(2), number(3), number(4)]),
            "stand" => Kind::Stand([number(2), number(3), number(4)]),
            "unload" => Kind::Unload,
            "restart" => Kind::Restart,
            "reload" => Kind::Reload([number(2), number(3), number(4)]),
            "emit" => Kind::Emit([number(2), number(3), number(4)], fields[5]),
            "touch" => Kind::Touch([number(2), number(3), number(4)], fields[5]),
            "use" => Kind::Use([number(2), number(3), number(4)]),
            "book" => Kind::Book(
                [number(2), number(3), number(4)],
                fields[5].parse().unwrap(),
            ),
            "button" => Kind::Button([number(2), number(3), number(4)], number(5)),
            "items" => Kind::Items(
                [number(2), number(3), number(4)],
                fields[5].parse().unwrap(),
                fields[6],
                number(7),
            ),
            "data" => Kind::Data([number(2), number(3), number(4)], fields[5]),
            "kill" => Kind::Kill,
            "time" => Kind::Time(fields[2].parse().unwrap()),
            "weather" => Kind::Weather(fields[2]),
            "summon" => Kind::Summon(
                fields[2],
                [3, 4, 5].map(|index| fields[index].parse().unwrap()),
                fields
                    .get(6)
                    .map_or("", |nbt| &line[line.find(nbt).unwrap()..]),
            ),
            "run" => Kind::Run(line.split_once(" run ").unwrap().1),
            "rule" => Kind::Rule(line.split_once(" rule ").unwrap().1),
            _ => {
                let first = if fields[1] == "place" { 2 } else { 1 };
                let min = [number(first), number(first + 1), number(first + 2)];
                let max = if fields.len() == first + 7 {
                    [number(first + 3), number(first + 4), number(first + 5)]
                } else {
                    min
                };
                let text = fields[fields.len() - 1];
                if first == 2 {
                    Kind::Place(min, max, state(text), text)
                } else {
                    Kind::Set(min, max, state(text))
                }
            }
        };
        parsed
            .last_mut()
            .expect("a case line first")
            .actions
            .push(Action { tick, period, kind });
    }
    parsed
}

/// One game tick, in the game loop's order, without the player handling.
fn step(game: &mut Game) {
    game.world.tick();
    finish_step(game);
}

fn finish_step(game: &mut Game) {
    game.world.step_time_and_weather();
    game.run_scheduled_ticks();
    game.run_block_events();
    game.tick_entities();
    game.tick_lightning();
    game.step_on_plates();
    game.sweep_entities();
    game.tick_block_entities();
}

fn apply(game: &mut Game, layout: &Layout<'_>, action: &Action<'_>) {
    let mut level = blocks!(game);
    match action.kind {
        Kind::Set(min, max, state) => {
            for z in min[2]..=max[2] {
                for y in min[1]..=max[1] {
                    for x in min[0]..=max[0] {
                        level.set_block(BlockPos::new(x, layout.y + y, z), state, flags::DEFAULT);
                    }
                }
            }
        }
        Kind::Place(min, max, state, _) => {
            for z in min[2]..=max[2] {
                for y in min[1]..=max[1] {
                    for x in min[0]..=max[0] {
                        let pos = BlockPos::new(x, layout.y + y, z);
                        let shaped = level.shaped_by_neighbours(pos, state);
                        level.set_block(pos, shaped, flags::DEFAULT);
                    }
                }
            }
        }
        Kind::Touch(..) => unreachable!("handled with the click trace"),
        Kind::Use([x, y, z]) => {
            let pos = BlockPos::new(x, layout.y + y, z);
            level.use_empty_hand(pos);
        }
        Kind::Emit([x, y, z], text) => {
            let name = text.split(':').next().unwrap();
            let (name, offset) = match name.split_once('@') {
                Some((n, o)) => {
                    let mut coords = o.split(',');
                    (
                        n,
                        Some(std::array::from_fn::<f64, 3, _>(|_| {
                            coords.next().unwrap().parse().unwrap()
                        })),
                    )
                }
                None => (name, None),
            };
            let id = glowberry_data::StaticRegistry::get("minecraft:game_event")
                .unwrap()
                .id_of(&format!("minecraft:{name}"))
                .unwrap();
            let pos = BlockPos::new(x, layout.y + y, z);
            let source = match offset {
                Some(o) => [
                    f64::from(pos.x) + o[0],
                    f64::from(pos.y) + o[1],
                    f64::from(pos.z) + o[2],
                ],
                None => crate::world::vibrations::centre(pos),
            };
            let affected = text.ends_with(":affected").then(|| game.world.block(pos));
            game.world.game_event(
                &game.rules,
                id as u16,
                source,
                text.ends_with(":sneak"),
                affected,
            );
            return;
        }
        Kind::Viewer([x, y, z], opening) => {
            let pos = BlockPos::new(x, layout.y + y, z);
            let kind = StorageKind::menu_for(level.block(pos).block()).unwrap();
            game.change_viewers(kind, pos, None, opening);
            return;
        }
        Kind::Book([x, y, z], pages) => {
            let book = ItemStack::new(ItemId::from_name("writable_book").unwrap(), 1, None);
            let stack = crate::books::edit(
                &book,
                vec!["a".to_string(); pages],
                None,
                "",
                |_| None,
                false,
            );
            assert!(crate::block::lectern::insert(
                &mut level,
                BlockPos::new(x, layout.y + y, z),
                stack
            ));
        }
        Kind::Button([x, y, z], button) => {
            crate::block::lectern::button(&mut level, BlockPos::new(x, layout.y + y, z), button);
        }
        Kind::Walk([x, y, z]) => {
            let at = BlockPos::new(x, layout.y + y, z);
            let height = if game.world.block(at) == glowberry_data::block::AIR {
                0.
            } else {
                0.0625
            };
            let pos = [
                f64::from(x) + 0.5,
                f64::from(at.y) + height,
                f64::from(z) + 0.5,
            ];
            if game.players.is_empty() {
                join_probe(game, pos);
            }
            let p = &mut game.players[0];
            p.position = pos;
            p.on_ground = true;
            p.game_mode = glowberry_protocol::packets::play::GameMode::Survival;
            p.sneaking = false;
            p.flying = false;
            p.step_distance = 0.;
            p.motion.reset_position();
            return;
        }
        Kind::Stride => {
            let from = game.players[0].position;
            game.players[0].position[0] += 0.25;
            game.moved(0, from, true);
            return;
        }
        Kind::Stand([x, y, z]) => {
            let below = game.world.block(BlockPos::new(x, layout.y + y - 1, z));
            let inset = if below == glowberry_data::block::HONEY_BLOCK {
                0.0625
            } else {
                0.
            };
            let pos = [
                f64::from(x) + 0.5,
                f64::from(layout.y + y) - inset,
                f64::from(z) + 0.5,
            ];
            if game.players.is_empty() {
                join_probe(game, pos);
            }
            let player = &mut game.players[0];
            player.position = pos;
            player.on_ground = true;
            player.motion.reset_position();
            return;
        }
        Kind::Unload | Kind::Restart => unreachable!("handled before the tick"),
        Kind::Reload([x, y, z]) => {
            let pos = BlockPos::new(x, layout.y + y, z);
            let world = level.world_mut().unwrap();
            let nbt = world
                .block_entity(pos)
                .unwrap()
                .data
                .save_nbt(pos, world.game_time());
            let old = level.block(pos);
            (level.behaviour(old).gone)(&mut level, pos);
            let world = level.world_mut().unwrap();
            // The probe removes and re-adds the entity, moving its ticker to the end.
            world.remove_inventory_ticker(pos);
            world.set_block_entity(pos, BlockEntityData::from_nbt(Box::new(nbt)));
        }
        Kind::Items([x, y, z], slot, item, count) => {
            let pos = BlockPos::new(x, layout.y + y, z);
            let stack = if item == "air" {
                ItemStack::EMPTY
            } else {
                crate::game::commands::probe_item(item).with_count(count)
            };
            let name = level.block(pos).block().name();
            let world = level.world_mut().unwrap();
            if let Some(kind) = FurnaceKind::from_id(name) {
                if world.block_entity(pos).is_none() {
                    world.set_block_entity(
                        pos,
                        BlockEntityData::Furnace(Box::new(Furnace::new(kind))),
                    );
                }
                let furnace = world.block_entity_mut(pos).unwrap().as_furnace_mut();
                furnace.unwrap().set_slot(slot, stack);
                // Nor a furnace's, unless it is the slot being smelted.
                if slot != 0 {
                    return;
                }
            } else {
                let kind = StorageKind::for_block(world.block(pos).block()).expect("a container");
                if world.block_entity(pos).is_none() {
                    world.set_block_entity(
                        pos,
                        BlockEntityData::Storage(StorageBlockEntity::new(kind)),
                    );
                }
                let storage = world.block_entity_mut(pos).unwrap().as_storage_mut();
                storage.unwrap().set_slot(slot, stack);
            }
            crate::block::display::chest_changed(world, pos);
            // Vanilla's `item replace` doesn't tell a hopper's comparators.
            if !name.ends_with("hopper") {
                crate::block::redstone::notify_comparators(&mut level, pos);
            }
        }
        Kind::Data([x, y, z], nbt) => {
            let data = crate::game::commands::saved_compound(nbt).unwrap();
            let pos = BlockPos::new(x, layout.y + y, z);
            level
                .world_mut()
                .unwrap()
                .set_block_entity(pos, BlockEntityData::from_nbt(Box::new(data)));
            crate::block::redstone::notify_comparators(&mut level, pos);
        }
        Kind::Summon(kind, [x, y, z], nbt) => {
            game.summon_for_trace(kind, [x, f64::from(layout.y) + y, z], nbt);
            return;
        }
        Kind::Run(_) | Kind::Rule(_) => {
            let command = match action.kind {
                Kind::Run(command) => {
                    format!("execute positioned 0.0 {}.0 0.0 run {command}", layout.y)
                }
                Kind::Rule(rule) => format!("gamerule {rule}"),
                _ => unreachable!(),
            };
            crate::game::commands::console(game, &command);
            // Vanilla finishes the template lookup before the next action on this tick.
            let mut wait = Wait::new("the layout's command");
            while !game.later.is_empty() {
                wait.on_world(&game.world);
                game.world.stand_still();
                game.run_later();
            }
            // The probe leaves out what the layout's own commands ask for.
            if let Some(trace) = &mut game.world.trace {
                trace.retain(|t| !matches!(t, Traced::Scheduled(..)));
            }
            return;
        }
        Kind::Kill => {
            if game.entities.has_carts() {
                // Use the real selector so items released by the kill survive.
                if game.players.is_empty() {
                    join_probe(game, [8.5, 100., 8.5]);
                }
                let player = &game.players[0];
                game.shared
                    .admin
                    .write()
                    .unwrap()
                    .op(player.uuid, player.name.clone());
                crate::game::commands::execute(game, 0, "kill @e[type=!player]");
            } else {
                game.discard_entities_for_trace();
            }
            return;
        }
        Kind::Time(ticks) => {
            game.world.set_day_time(ticks);
            return;
        }
        Kind::Weather(weather) => {
            // Long enough that the weather cycle doesn't end it mid-layout.
            let (clear, rain) = if weather == "clear" {
                (100_000, 0)
            } else {
                (0, 100_000)
            };
            game.world
                .set_weather(clear, rain, weather != "clear", weather == "thunder");
            return;
        }
    }
    let effects = level.effects;
    game.apply_effects(effects);
}

fn drain_trace(out: &mut String, prefix: &str, layout: &Layout<'_>, game: &mut Game) {
    for traced in game.world.trace.iter_mut().flat_map(|v| v.drain(..)) {
        match traced {
            Traced::Eject([x, y, z], [vx, vy, vz], item, count)
                if layout.name.starts_with("craft_") =>
            {
                writeln!(
                    out,
                    "{prefix}eject {count} {} {x} {} {z} {vx} {vy} {vz}",
                    item.name(),
                    y - f64::from(layout.y)
                )
                .unwrap();
            }
            Traced::Ticker(pos)
                if layout.name.starts_with("transfer_reload") && layout.inside(pos) =>
            {
                writeln!(out, "{prefix}ticker {}", layout.at(pos)).unwrap();
            }
            Traced::Command([x, y, z], command)
                if layout.inside(BlockPos::new(
                    x.floor() as i32,
                    y.floor() as i32,
                    z.floor() as i32,
                )) =>
            {
                let y = y - f64::from(layout.y);
                writeln!(out, "{prefix}run {x:?} {y:?} {z:?} {command}").unwrap();
            }
            Traced::Scheduled(pos, id, delay, priority)
                if layout.name.starts_with("command_") && layout.inside(pos) =>
            {
                let name = BlockId(id).name();
                let name = name.strip_prefix("minecraft:").unwrap_or(name);
                writeln!(
                    out,
                    "{prefix}t {} {name} {delay} {priority}",
                    layout.at(pos)
                )
                .unwrap();
            }
            Traced::Neighbour(pos, source, frame) if layout.inside(pos) => {
                let value = frame.map_or_else(|| "-".to_string(), |index| index.to_string());
                writeln!(
                    out,
                    "{prefix}n {} {} {value}",
                    layout.at(pos),
                    source.name()
                )
                .unwrap();
            }
            Traced::Orientation(pos, index) if layout.inside(pos) => {
                writeln!(out, "{prefix}orientation {} {index}", layout.at(pos)).unwrap();
            }
            Traced::Set(pos, state) if layout.inside(pos) => {
                writeln!(out, "{prefix}s {}={}", layout.at(pos), state.id()).unwrap();
            }
            Traced::Event(event) if layout.inside(event.pos) => {
                let name = event.block.name();
                writeln!(
                    out,
                    "{prefix}e {} {} {} {}",
                    layout.at(event.pos),
                    name.strip_prefix("minecraft:").unwrap_or(name),
                    event.kind,
                    event.data
                )
                .unwrap();
            }
            Traced::Level(event) if layout.inside(event.pos) => {
                writeln!(
                    out,
                    "{prefix}l {} {} {}",
                    event.event,
                    layout.at(event.pos),
                    event.data
                )
                .unwrap();
            }
            Traced::NamedNote(pos, name) if layout.inside(pos) => {
                let [x, y, z] = [pos.x, pos.y - layout.y, pos.z].map(|v| f64::from(v) + 0.5);
                let name = name.split_once(':').unwrap().1;
                writeln!(out, "{prefix}p {name} {x:?} {y:?} {z:?} 3.0 1.0").unwrap();
            }
            Traced::Sound(sound) => {
                let [x, y, z] = sound.position;
                let at = sound.position.map(|v| v.floor() as i32);
                if layout.inside(BlockPos::new(at[0], at[1], at[2])) {
                    let name = sound.sound.name().trim_start_matches("minecraft:");
                    let y = y - f64::from(layout.y);
                    writeln!(
                        out,
                        "{prefix}p {name} {x:?} {y:?} {z:?} {:?} {:?}",
                        sound.volume, sound.pitch
                    )
                    .unwrap();
                }
            }
            Traced::Explosion([x, y, z], power) => {
                let y = y - f64::from(layout.y);
                writeln!(out, "{prefix}x {x:?} {y:?} {z:?} {power:?}").unwrap();
            }
            _ => {}
        }
    }
}

/// What each command block and cart would save, without the time in its
/// last output, and what the comparators read.
fn command_trace(out: &mut String, prefix: &str, layout: &Layout<'_>, game: &Game) {
    let now = game.world.game_time();
    let mut row = |at: &str, switch: [i8; 3], orders: &Orders| {
        let [auto, powered, met] = switch;
        write!(
            out,
            "{prefix}k {at} {auto} {powered} {met} {} {} {} ",
            u8::from(orders.track),
            u8::from(orders.record),
            orders.successes
        )
        .unwrap();
        match orders.last_run {
            Some(at) => write!(out, "{}", now - at).unwrap(),
            None => out.push_str("never"),
        }
        if let Some(output) = &orders.output {
            let text = crate::game::commands::plain(output);
            let clock = text.starts_with('[') && text.as_bytes().get(9) == Some(&b']');
            write!(
                out,
                " {}{}",
                if clock { "[time]" } else { "" },
                &text[if clock { 10 } else { 0 }..]
            )
            .unwrap();
        }
        out.push('\n');
    };
    let [min_x, min_z, max_x, max_z] = layout.bounds;
    let mut signals = Vec::new();
    for y in layout.bottom..=layout.top {
        for z in min_z..=max_z {
            for x in min_x..=max_x {
                let pos = BlockPos::new(x, layout.y + y, z);
                let at = layout.at(pos);
                if let Some(block) = game.world.command_block(pos) {
                    let switch = [block.auto, block.powered, block.met].map(i8::from);
                    row(&at, switch, &block.orders);
                } else if game.world.block(pos).block() == glowberry_data::block::COMPARATOR.block()
                {
                    // Vanilla's always has a block entity. Ours needs one
                    // only while it puts something out.
                    let signal = match game.world.block_entity(pos).map(|e| &e.data) {
                        Some(&BlockEntityData::Comparator(signal)) => signal,
                        _ => 0,
                    };
                    signals.push((at, signal));
                }
            }
        }
    }
    for slot in game.entities.all_slots() {
        if slot.pool() == crate::entity::CARTS {
            let data = game.entities.cart(slot).data();
            row("cart", [-1; 3], &data.map(Orders::read).unwrap_or_default());
        }
    }
    for (at, signal) in signals {
        writeln!(out, "{prefix}out {at} {signal}").unwrap();
    }
}

fn stand_trace(out: &mut String, prefix: &str, game: &Game, pos: BlockPos, tick: i32) {
    use crate::{block_entity::brewing, container::BlockEntityStore};
    let entry = game.world.block_entity(pos).unwrap();
    let saved = entry.data.save_nbt(pos, game.world.game_time());
    write!(out, "{prefix}b").unwrap();
    for key in ["BrewTime", "total_brew_time", "Fuel", "total_fuel"] {
        write!(out, " {}", saved.int(key).unwrap()).unwrap();
    }
    for (i, stack) in entry.as_storage().unwrap().items.iter().enumerate() {
        if stack.is_empty() {
            continue;
        }
        write!(out, " {i}={}*{}", stack.item().name(), stack.count()).unwrap();
        if let Some(potion) = crate::potion::name(stack) {
            write!(out, "/{potion}").unwrap();
        }
    }
    out.push('\n');
    if tick == 2 {
        for item in ["dirt", "stone", "glass_bottle", "sugar", "blaze_powder"] {
            let stack = ItemStack::new(ItemId::from_name(item).unwrap(), 1, None);
            for slot in 0..5 {
                writeln!(
                    out,
                    "{prefix}slot minecraft:{item} {slot} {}",
                    brewing::accepts(slot, &stack)
                )
                .unwrap();
            }
        }
        for (i, value) in game.world.brewing(pos).unwrap().into_iter().enumerate() {
            if value != 0 {
                writeln!(out, "{prefix}property {i} {value}").unwrap();
            }
        }
    }
}

/// As in the probe, start each click with a fresh stack and known food level.
/// Only the block, its timers, and loose items carry over to the next click.
fn touch(game: &mut Game, pos: BlockPos, action: &str, out: &mut String, prefix: &str) {
    use crate::block::{UseResult, use_item_on};
    use crate::game::effects::Living;
    use glowberry_data::property::{Direction, WATERLOGGED};
    use glowberry_protocol::packets::block::{BlockHit, Hand};

    game.world.block_random = glowberry_terrain::random::Legacy::new(42);
    let player = &mut game.players[0];
    use glowberry_protocol::packets::play::GameMode;
    player.game_mode = if action.contains(":creative") {
        GameMode::Creative
    } else {
        GameMode::Survival
    };
    player.sneaking = action == "sneak" || action.ends_with(":sneak");
    let mut level = BlockWorld::new(&mut game.world, &game.rules, &mut game.changes);
    let state = level.block(pos);
    match action {
        "attack" => (level.behaviour(state).attack)(&mut level, pos, state),
        "arrow" | "flame" => {
            let point = [pos.x, pos.y, pos.z].map(|c| c as f64 + 0.5);
            game.hit_target_block(
                (pos, glowberry_data::property::Direction::North),
                point,
                20,
                action == "flame",
                (
                    crate::block::ProjectileKind::Arrow,
                    crate::entity::arrow::NAME,
                    0,
                ),
            );
            return;
        }
        "stand" | "stand:sneak" => {
            level.behaviour(state).stood_on.unwrap()(&mut level, pos, state, 0.9375);
        }
        "graze" => {
            let feet = [pos.x as f64 + 0.5, pos.y as f64 + 1., pos.z as f64 + 0.5];
            let sheep = game
                .summon("minecraft:sheep", feet, Default::default())
                .unwrap();
            game.entities.mob_mut(sheep).state[1] = 5;
            assert!(game.graze(sheep, false));
            game.entities.remove_where(|_, slot| slot == sheep);
            return;
        }
        "step" | "sneak" | "mobstep" => {
            let feet = [pos.x as f64 + 0.5, pos.y as f64 + 1.0, pos.z as f64 + 0.5];
            if action == "mobstep" {
                use glowberry_anvil::{RuleValue, gamerules::find_rule};
                let zombie = game
                    .summon("minecraft:zombie", feet, Default::default())
                    .unwrap();
                let rule = find_rule("mob_griefing").unwrap();
                game.world.set_game_rule(rule, RuleValue::Bool(false));
                game.step_on_block(feet, Living::Mob(zombie));
                game.world.set_game_rule(rule, RuleValue::Bool(true));
                game.entities.remove_where(|_, slot| slot == zombie);
            } else {
                game.step_on_block(feet, Living::Player(0));
            }
            return;
        }
        "random" => (level.behaviour(state).random_tick)(&mut level, pos, state, &mut game.rng),
        "water" => crate::block::interactions::waterlog(
            &mut level,
            pos,
            state.with(WATERLOGGED, true).unwrap(),
        ),
        "splash" => {
            use crate::{
                entity::projectile::{self, Thrown},
                game::fireballs::Impact,
            };
            let stack = ItemStack::new(
                ItemId::from_name("splash_potion").unwrap(),
                1,
                crate::potion::water_bottle().patch().cloned(),
            );
            let point = [pos.x as f64 + 0.5, pos.y as f64 + 1.0, pos.z as f64 + 0.5];
            let bottle =
                crate::game::potions::tests::launch(game, &projectile::SPLASH, point, stack);
            game.shatter_potion(bottle, Thrown::Splash, Impact::Block(pos, Direction::Up));
            return;
        }
        _ => {
            let mut args = action.split(':');
            let item = ItemStack::new(ItemId::from_name(args.next().unwrap()).unwrap(), 1, None);
            player.inventory = Inventory::new();
            let slot = if action.ends_with(":slot4") { 4 } else { 0 };
            player.inventory.select(slot);
            player
                .inventory
                .set_slot(HOTBAR.start + player.inventory.selected(), item.clone());
            player.vitals.food = if action.ends_with(":full") { 20 } else { 10 };
            player.vitals.saturation = 0.0;
            let hit = BlockHit {
                pos,
                face: match args.next() {
                    Some("east") => Direction::East,
                    Some("north") => Direction::North,
                    Some("down") => Direction::Down,
                    _ => Direction::Up,
                },
                cursor: [
                    if action.contains(":edge") { 0.125 } else { 0.5 },
                    if action.contains(":low") { 0.25 } else { 0.75 },
                    0.5,
                ],
                inside: false,
                world_border: false,
            };
            let result = use_item_on(&mut level, &player.actor(), &item, Hand::Main, hit, &[]);
            let effects = level.effects;
            match result {
                UseResult::Consumed | UseResult::Placed(_) => {
                    player.inventory.consume(false, 1);
                }
                UseResult::WoreTool(cost) | UseResult::BlockWear(cost) => {
                    game.damage_held_item(0, false, cost)
                }
                _ => {}
            }
            game.apply_effects(effects);
            let player = &game.players[0];
            if state.block() == glowberry_data::block::JUKEBOX.block() {
                for slot in game
                    .entities
                    .all_slots()
                    .filter(|s| s.pool() == crate::entity::ITEMS)
                {
                    let item = game.entities.item(slot);
                    if item.ticks == 0 {
                        let [x, y, z] = item.pos.map(|v| v.floor() as i32);
                        writeln!(out, "{prefix}eject {x} {y} {z}").unwrap();
                    }
                }
            }
            let after = player.inventory.main_hand();
            let used = !matches!(result, UseResult::Ignored | UseResult::Refused);
            writeln!(
                out,
                "{prefix}u {used} {} {:?} {} {} {}",
                player.vitals.food,
                player.vitals.saturation,
                after.item().name().trim_start_matches("minecraft:"),
                after
                    .integer_component("minecraft:damage", Some(0))
                    .unwrap(),
                player
                    .inventory
                    .slot(HOTBAR.start)
                    .item()
                    .name()
                    .trim_start_matches("minecraft:")
            )
            .unwrap();
            return;
        }
    }
    let effects = level.effects;
    game.apply_effects(effects);
}

fn campfire_trace(out: &mut String, prefix: &str, game: &Game, pos: BlockPos) {
    if let Some(be) = game.world.block_entity(pos) {
        let data = be.data.save_nbt(pos, game.world.game_time());
        write!(
            out,
            "{prefix}c {:?} {:?}",
            data.int_array("CookingTimes").unwrap(),
            data.int_array("CookingTotalTimes").unwrap()
        )
        .unwrap();
        for entry in data.list("Items").unwrap() {
            let item = entry.as_compound().unwrap();
            write!(
                out,
                " {}={}",
                item.byte("Slot").unwrap(),
                item.str("id").unwrap()
            )
            .unwrap();
        }
        out.push('\n');
    }
}

fn stroke_trace(out: &mut String, prefix: &str, game: &Game, layout: &Layout<'_>) {
    let mut positions: Vec<_> = game
        .world
        .moving_blocks
        .iter()
        .copied()
        .filter(|&p| layout.inside(p))
        .collect();
    positions.sort_by_key(|p| (p.y, p.z, p.x));
    positions.dedup();
    for pos in positions {
        let Some(moving) = game.world.moving_block(pos) else {
            continue;
        };
        let saved = BlockEntityData::Moving(moving).save_nbt(pos, game.world.game_time());
        let origin = [pos.x, pos.y, pos.z].map(f64::from);
        let mut cells = std::collections::BTreeSet::new();
        for b in moving.collision(pos) {
            let range = |i: usize| {
                ((b.min[i] - origin[i]) * 16.) as i32..((b.max[i] - origin[i]) * 16.) as i32
            };
            for x in range(0) {
                for y in range(1) {
                    for z in range(2) {
                        cells.insert(((x + 16) * 48 + y + 16) * 48 + z + 16);
                    }
                }
            }
        }
        let hash = cells
            .into_iter()
            .fold(1_i32, |h, c| h.wrapping_mul(31).wrapping_add(c));
        writeln!(
            out,
            "{prefix}b {} {:?} {hash}",
            layout.at(pos),
            saved.float("progress").unwrap()
        )
        .unwrap();
    }
    let mut rows = Vec::new();
    let mut sample = |kind: &str, [x, y, z]: [f64; 3], [a, b, c]: [f64; 3]| {
        rows.push(format!(
            "{prefix}v {kind} {x} {} {z} {a} {b} {c}",
            y - f64::from(layout.y)
        ));
    };
    for slot in game.entities.all_slots() {
        if slot.is_mob() {
            let mob = game.entities.mob(slot);
            sample(
                mob.type_id.name().trim_start_matches("minecraft:"),
                mob.pos,
                mob.vel,
            );
        } else if slot.pool() == crate::entity::TNT {
            let tnt = game.entities.tnt(slot);
            sample("tnt", tnt.pos, tnt.velocity);
            writeln!(out, "{prefix}f {}", tnt.fuse).unwrap();
        } else if slot.pool() == crate::entity::CLOUDS {
            sample("area_effect_cloud", game.entities.cloud(slot).pos, [0.; 3]);
        } else {
            let item = game.entities.item(slot);
            sample("item", item.pos, item.vel);
        }
    }
    if layout
        .actions
        .iter()
        .any(|a| matches!(a.kind, Kind::Stand(_)))
    {
        let player = &game.players[0];
        sample("player", player.position, player.motion.velocity());
        writeln!(out, "{prefix}g {}", player.on_ground).unwrap();
    }
    rows.sort();
    for row in rows {
        writeln!(out, "{row}").unwrap();
    }
}

fn extraction_trace(out: &mut String, prefix: &str, game: &mut Game, pos: BlockPos) {
    use crate::block_entity::transfer::Container;
    use glowberry_data::property::Direction::{Down, East, North, South, Up, West};
    let block = Container::at(&game.world, &game.rules, pos);
    let vehicle = block.is_none().then(|| game.container_vehicles(pos)[0]);
    for face in [Down, Up, North, South, West, East] {
        write!(out, "{prefix}pull {}", format!("{face:?}").to_lowercase()).unwrap();
        if let Some(source) = block {
            if face == Down
                && let Some(pull) = source.rules.pull_below
            {
                let mut level = blocks!(game);
                // Reject the offer so the real hopper can still take it.
                pull(&mut level, pos, &mut |_, _| {
                    out.push_str(" 0");
                    false
                });
            }
            for &slot in source.slots(face) {
                let stack = source.get(&game.world, slot);
                if !stack.is_empty() && source.can_pull(face, slot, stack) {
                    write!(out, " {slot}").unwrap();
                }
            }
        } else if let Some(slot) = vehicle {
            let cargo = game.entities.cargo(slot);
            for (index, stack) in cargo.items.as_ref().unwrap().iter().enumerate() {
                if !stack.is_empty() {
                    write!(out, " {index}").unwrap();
                }
            }
        }
        out.push('\n');
    }
}

fn transfer_trace(out: &mut String, prefix: &str, layout: &Layout<'_>, game: &Game, tick: i32) {
    let [min_x, min_z, max_x, max_z] = layout.bounds;
    for y in layout.bottom..=layout.top {
        for z in min_z..=max_z {
            for x in min_x..=max_x {
                let pos = BlockPos::new(x, layout.y + y, z);
                let Some(entity) = game.world.block_entity(pos) else {
                    continue;
                };
                let mut row = String::new();
                let items = match &entity.data {
                    BlockEntityData::Storage(storage) => {
                        if tick > 0 && storage.kind == StorageKind::Hopper {
                            write!(
                                row,
                                " delay={}",
                                storage.cooldown_at(game.world.game_time())
                            )
                            .unwrap();
                        }
                        &storage.items[..storage.kind.slots()]
                    }
                    BlockEntityData::Furnace(furnace) => &furnace.items[..],
                    BlockEntityData::Display(display) => display.contents.items(),
                    _ => continue,
                };
                for (slot, item) in items.iter().enumerate() {
                    if !item.is_empty() {
                        write!(row, " {slot}={}x{}", item.item().name(), item.count()).unwrap();
                    }
                }
                if !row.is_empty() {
                    writeln!(out, "{prefix}slots {}{row}", layout.at(pos)).unwrap();
                }
            }
        }
    }
}

fn run(layouts: &[Layout<'_>]) -> String {
    run_with_wires(layouts, None)
}

fn run_with_wires(layouts: &[Layout<'_>], reference: Option<(&str, &str)>) -> String {
    let mut lines = reference.map(|(r, _)| r.lines().peekable());
    let mut starts = reference.map(|(_, r)| r.lines().peekable());
    let dir =
        TestWorld(std::env::temp_dir().join(format!("glowberry-redstone-{}", Uuid::new_v4())));
    let mut game = if reference.is_some() {
        wires::open(&dir.0)
    } else {
        open_game(&dir.0)
    };
    // The probe ticks the level alone. Only a time command moves its day clock.
    game.world
        .set_game_rule(find_rule("advance_time").unwrap(), RuleValue::Bool(false));
    for x in -RADIUS..=RADIUS {
        for z in -RADIUS..=RADIUS {
            load(&mut game, ChunkPos { x, z });
        }
    }
    let mut out = String::new();
    for layout in layouts {
        let [min_x, min_z, max_x, max_z] = layout.bounds;
        for x in (min_x >> 4) - 1..=(max_x >> 4) + 1 {
            for z in (min_z >> 4) - 1..=(max_z >> 4) + 1 {
                // The Java probe forces each plot's chunks. A loaded
                // chunk without a ticket leaves projectiles suspended.
                if x >= min_x >> 4 && x <= max_x >> 4 && z >= min_z >> 4 && z <= max_z >> 4 {
                    game.world.forced.set(ChunkPos { x, z }, true);
                }
                if game.world.loaded(ChunkPos { x, z }).is_none() {
                    load(&mut game, ChunkPos { x, z });
                }
            }
        }
        if layout.name.starts_with("interact_") && game.players.is_empty() {
            join_probe(&mut game, [1809.5, 100.0, 1.5]);
            game.set_game_mode(0, glowberry_protocol::packets::play::GameMode::Survival);
        }
        let mut previous = BTreeMap::new();
        // Whatever counts game time starts each layout on the same beat, as
        // in the probe.
        while game.world.game_time() % 20 != 0 {
            step(&mut game);
        }
        // A pig must get the same draws here as when replaying this layout alone.
        game.rng = Rng::seeded(42);
        let scatter = lines
            .as_ref()
            .and_then(|rows| wires::scatter(layout, rows.clone()));
        for tick in 0..=layout.ticks {
            let prefix = format!("{} {tick} ", layout.name);
            if let (Some(lines), Some(starts)) = (&mut lines, &mut starts) {
                while lines.next_if(|l| l.starts_with(&prefix)).is_some() {}
                wires::begin(std::iter::from_fn(|| {
                    starts.next_if(|l| l.starts_with(&prefix))
                }));
            }
            let mut loaded = false;
            for action in layout.actions.iter().filter(|a| a.due(tick)) {
                let target = ChunkPos {
                    x: min_x >> 4,
                    z: min_z >> 4,
                };
                match action.kind {
                    Kind::Unload => {
                        game.save_and_flush();
                        game.world.unload_unless(|pos| pos != target);
                    }
                    Kind::Restart => {
                        game.save_and_flush();
                        drop(game);
                        game = open_game(&dir.0);
                        game.rng = Rng::seeded(42);
                        previous.clear();
                        for x in target.x - 1..=target.x + 1 {
                            for z in target.z - 1..=target.z + 1 {
                                if (ChunkPos { x, z }) != target {
                                    load(&mut game, ChunkPos { x, z });
                                }
                            }
                        }
                    }
                    _ => continue,
                }
                // Loading delivers the chunk during the first tick. Finish that
                // tick before advancing the clock or we lose a cooldown tick.
                let mut wait = Wait::new("the layout's chunk");
                while game.world.chunk(target).is_none() {
                    wait.on_world(&game.world);
                    game.world.tick();
                    game.install_entities();
                }
                loaded = true;
            }
            // Setup is not part of the comparison, as in the probe.
            if tick != 0 {
                game.world.trace = Some(Vec::new());
            }
            for action in &layout.actions {
                if action.due(tick) && !matches!(action.kind, Kind::Unload | Kind::Restart) {
                    if let Kind::Touch([x, y, z], text) = action.kind {
                        touch(
                            &mut game,
                            BlockPos::new(x, layout.y + y, z),
                            text,
                            &mut out,
                            &prefix,
                        );
                    } else {
                        apply(&mut game, layout, action);
                    }
                    // A menu button can emit a level event before the scheduled
                    // block ticks run. Keep that ordering in the combined trace.
                    drain_trace(&mut out, &prefix, layout, &mut game);
                }
            }
            let packets = (tick != 0
                && layout
                    .actions
                    .iter()
                    .any(|a| matches!(a.kind, Kind::Stand(_))))
            .then(|| {
                let (tx, rx) = crate::net::play_channel();
                game.players[0].out = tx;
                rx
            });
            if tick == 0 && layout.name.starts_with("stroke_") {
                for i in 0..game.entities.len() {
                    let slot = game.entities.at(i);
                    if slot.pool() == crate::entity::ITEMS {
                        let item = game.entities.item_mut(slot);
                        item.ticks = (-item.id & 3) as u32;
                    }
                }
            }
            if loaded {
                finish_step(&mut game);
            } else if tick != 0 {
                step(&mut game);
            }
            if let Some((start, position, velocity)) = scatter
                && tick == start
            {
                for i in 0..game.entities.len() {
                    let slot = game.entities.at(i);
                    if slot.pool() == crate::entity::ITEMS {
                        let item = game.entities.item_mut(slot);
                        assert_eq!(item.ticks, u32::from(tick != 0));
                        item.pos = position;
                        item.vel = velocity;
                    }
                }
            }
            drain_trace(&mut out, &prefix, layout, &mut game);
            if let Some(mut rx) = packets {
                use glowberry_protocol::{
                    Clientbound, Reader,
                    packets::play::{PlayerPosition, SetEntityMotion},
                };
                while let Ok(bytes) = rx.try_recv() {
                    let id = Reader::new(&bytes).varint().unwrap();
                    if matches!(id, PlayerPosition::ID | SetEntityMotion::ID) {
                        writeln!(out, "{prefix}piston_packet {id}").unwrap();
                    }
                }
            }
            if reference.is_some() {
                wires::end(&prefix);
            }
            game.world.trace = None;
            let snapshot = layout.snapshot(&mut previous, |pos| game.world.block(pos).id().into());
            writeln!(out, "{prefix}={snapshot}").unwrap();
            if layout.name.starts_with("command_") {
                command_trace(&mut out, &prefix, layout, &game);
            }
            if layout.name.starts_with("transfer_") {
                if tick == 0 && !layout.name.starts_with("transfer_reload") {
                    extraction_trace(
                        &mut out,
                        &prefix,
                        &mut game,
                        BlockPos::new(max_x - 1, layout.y, 7),
                    );
                }
                transfer_trace(&mut out, &prefix, layout, &game, tick);
            }
            if layout.name == "daylight" && tick > 0 {
                writeln!(out, "{prefix}sky {}", game.world.sky_darken()).unwrap();
            }
            if layout.name == "interact_shelves" {
                for z in 2..=12 {
                    let pos = BlockPos::new(1812, layout.y, z);
                    let Some(entity) = game.world.block_entity(pos) else {
                        continue;
                    };
                    let data = entity.data.save_nbt(pos, game.world.game_time());
                    write!(
                        out,
                        "{prefix}display {z} {} {} {}",
                        data.int("last_interacted_slot").unwrap_or(-1),
                        data.long("ticks_since_song_started").unwrap_or(-1),
                        data.int("playlist_position").unwrap_or(-1)
                    )
                    .unwrap();
                    for item in data
                        .list("Items")
                        .unwrap_or_default()
                        .iter()
                        .filter_map(|tag| tag.as_compound())
                    {
                        write!(
                            out,
                            " {}={}",
                            item.byte("Slot").unwrap(),
                            item.str("id").unwrap()
                        )
                        .unwrap();
                    }
                    if let Some(record) = data.compound("RecordItem") {
                        write!(out, " 0={}", record.str("id").unwrap()).unwrap();
                    }
                    if data.contains("playlist_position")
                        && let Some(chest) = game
                            .world
                            .block_entity(BlockPos::new(pos.x, pos.y + 1, pos.z))
                            .and_then(|e| e.as_storage())
                    {
                        for (slot, stack) in chest
                            .items
                            .iter()
                            .enumerate()
                            .filter(|(_, s)| !s.is_empty())
                        {
                            write!(out, " chest{slot}={}", stack.item().name()).unwrap();
                        }
                    }
                    out.push('\n');
                }
            }
            if layout.name.starts_with("craft_") {
                let pos = BlockPos::new(layout.bounds[0] + 4, layout.y, 4);
                let data = game
                    .world
                    .block_entity(pos)
                    .unwrap()
                    .data
                    .save_nbt(pos, game.world.game_time());
                writeln!(
                    out,
                    "{prefix}craft {} {} {:?}",
                    data.int("crafting_ticks_remaining").unwrap(),
                    data.int("triggered").unwrap(),
                    data.int_array("disabled_slots").unwrap()
                )
                .unwrap();
                for at in [pos, BlockPos::new(pos.x + 1, pos.y, pos.z)] {
                    if StorageKind::for_block(game.world.block(at).block()).is_none() {
                        continue;
                    }
                    write!(out, "{prefix}grid {}", layout.at(at)).unwrap();
                    if let Some(storage) = game.world.block_entity(at).and_then(|e| e.as_storage())
                    {
                        for (i, stack) in storage
                            .items
                            .iter()
                            .enumerate()
                            .filter(|(_, s)| !s.is_empty())
                        {
                            write!(out, " {i}={}x{}", stack.item().name(), stack.count()).unwrap();
                        }
                    }
                    out.push('\n');
                }
            }
            if layout.name.starts_with("dispense_") {
                let mut seen = std::collections::HashSet::new();
                for action in &layout.actions {
                    let Kind::Items([x, y, z], ..) = action.kind else {
                        continue;
                    };
                    let pos = BlockPos::new(x, layout.y + y, z);
                    if !seen.insert(pos) {
                        continue;
                    }
                    let storage = game.world.block_entity(pos).unwrap().as_storage().unwrap();
                    write!(out, "{prefix}d {}", layout.at(pos)).unwrap();
                    for (i, stack) in storage.items[..storage.kind.slots()].iter().enumerate() {
                        if !stack.is_empty() {
                            let damage = stack
                                .integer_component("minecraft:damage", Some(0))
                                .unwrap_or_default();
                            write!(
                                out,
                                " {i}={}x{}/{damage}",
                                stack.item().name().trim_start_matches("minecraft:"),
                                stack.count()
                            )
                            .unwrap();
                        }
                    }
                    out.push('\n');
                }
            }
            if layout.name.starts_with("interact_cook") {
                campfire_trace(&mut out, &prefix, &game, BlockPos::new(1812, layout.y, 4));
            }
            if layout.name.starts_with("brew_") {
                let pos = BlockPos::new(layout.bounds[0] + 3, layout.y, 4);
                stand_trace(&mut out, &prefix, &game, pos, tick);
            }
            for line in game.moving_for_trace(&layout.bounds, layout.y, layout.bottom..=layout.top)
            {
                writeln!(out, "{prefix}{line}").unwrap();
            }
            if layout.name.starts_with("stroke_") {
                stroke_trace(&mut out, &prefix, &game, layout);
                continue;
            }
            if reference.is_some() {
                for bolt in &game.bolts {
                    let [x, y, z] = bolt.position;
                    writeln!(
                        out,
                        "{prefix}n lightning_bolt {x:?} {:?} {z:?}",
                        y - f64::from(layout.y)
                    )
                    .unwrap();
                }
            }
            for line in game.entities_for_trace(layout.y) {
                writeln!(out, "{prefix}{line}").unwrap();
            }
        }
        game.discard_entities_for_trace();
    }
    assert!(starts.is_none_or(|mut s| s.next().is_none()));
    out
}

/// Whether a case drops what containers held, which splits at random but
/// always adds up to the same.
fn spills(case: &str) -> bool {
    let kinds = [
        "cart_",
        "command_setblock_",
        "command_fill_",
        "command_clone_",
    ];
    kinds.iter().any(|kind| case.starts_with(kind))
}

/// What of an entity line can be compared. Where an item lands and how
/// many drop are random. Keep the item name and packed contents. A summoned
/// item on the floor in front of a lid and other deterministic entities keep
/// their place to the nearest thousandth of a block.
fn entity_summary(case: &str, line: &str) -> String {
    let fields: Vec<&str> = line.split(' ').collect();
    if case == "shulker_colours" {
        return fields[4..].join(" ");
    }
    if fields[0] == "item" && matches!(case, "honey" | "dispense_shear" | "dispense_leash") {
        // Keep exact counts for combs, mushrooms and leads. Only the scatter varies.
        return fields[4..].join(" ");
    }
    if fields[0] == "item" && case != "shulker_viewers" {
        if case.starts_with("interact_") || spills(case) {
            return format!("item {}", fields[4]);
        }
        let name = fields[4]
            .rsplit_once('x')
            .map_or(fields[4], |(name, _)| name);
        return format!("item {name} {}", fields[5..].join(" "));
    }
    if (case == "aquatic_buckets" && fields[0] == "cod")
        || (case == "dispense_shear" && fields[0] == "bee")
    {
        // Compare the release block despite random first-tick movement.
        let [x, y, z] = [1, 2, 3].map(|i| fields[i].parse::<f64>().unwrap().floor() as i32);
        return format!("{} {x} {y} {z}", fields[0]);
    }
    if fields[0] == "arrow" || matches!(case, "thrown_dispensers" | "dispense_ammo") {
        // A dispenser's aim is random.
        return fields[0].to_owned();
    }
    if fields[0] == "tnt" {
        // Primed TNT hops off in a random direction; its height and fuse don't vary.
        let height: f64 = fields[2].parse().unwrap();
        return format!("tnt {height:.3} {}", fields[4]);
    }
    let mut out = fields[0].to_owned();
    for field in &fields[1..] {
        match field.parse::<f64>() {
            Ok(number) => write!(out, " {number:.3}").unwrap(),
            Err(_) => write!(out, " {field}").unwrap(),
        }
    }
    out
}

/// Group by case and tick. Container layouts also compare sounds and
/// events in order with the block writes that triggered them.
type Grouped<'a> = BTreeMap<(usize, &'a str, i32), BTreeMap<&'a str, Vec<String>>>;

fn group(trace: &str) -> (Grouped<'_>, Vec<&str>) {
    let mut grouped = Grouped::new();
    let mut cases: Vec<&str> = Vec::new();
    let barrier = glowberry_data::block::BARRIER.0.to_string();
    for line in trace.lines() {
        let mut fields = line.splitn(4, ' ');
        let case = fields.next().unwrap();
        let tick: i32 = fields.next().unwrap().parse().unwrap();
        let kind = fields.next().unwrap();
        let mut rest = fields.next().unwrap_or("").to_owned();
        // Extra flashes keep a bolt alive for a random number of ticks.
        if case == "bulb_rod" && kind == "n" && rest.starts_with("lightning_bolt ") {
            continue;
        }
        // The walking client plays its own footsteps. Compare the sensor's
        // signal and click, which depend on the exact tick of the step.
        if (matches!(case, "sculk_walk" | "sculk_carpet") || case.starts_with("rc_walk_"))
            && kind == "p"
            && rest.contains(".step ")
        {
            continue;
        }
        // Player footsteps need the distance walked before the stroke.
        if case == "stroke_drag" && kind == "p" && rest.starts_with("block.stone.step ") {
            continue;
        }
        // A clone puts a barrier down first, which no client hears about.
        if case.starts_with("command_") && kind == "s" && rest.split('=').nth(1) == Some(&barrier) {
            continue;
        }
        // Vanilla still lists a pig while it falls over.
        if case == "command_comparators" && kind == "n" && tick >= 12 && rest.starts_with("pig ") {
            continue;
        }
        // A blast tears up random blocks and flings what they drop.
        if case == "command_blocks"
            && (kind == "n" && rest.starts_with("item ")
                || tick == 17 && matches!(kind, "s" | "x" | "="))
        {
            continue;
        }
        if !case.starts_with("switch_")
            && kind == "p"
            && (rest.starts_with("entity.arrow.") || rest.starts_with("item.trident.hit_ground "))
        {
            // Those layouts were made for other things and shoot from spread.
            continue;
        }
        if case == "rocket_dispensers"
            && (kind == "n" || rest.starts_with("entity.firework_rocket.launch "))
        {
            // Random spread moves a rocket less than 0.02 blocks in these two ticks.
            let mut parts: Vec<_> = rest.split_whitespace().map(str::to_owned).collect();
            for axis in &mut parts[1..4] {
                let value = axis.parse::<f64>().unwrap();
                *axis = format!("{:.1}", (value * 10.).round() / 10.);
            }
            rest = parts.join(" ");
        }
        if case == "dispense_equipment" && kind == "p" && rest.contains(".ambient ") {
            // Idle chatter can occur independently of the pulse.
            continue;
        }
        if case == "dispense_return" && kind == "d" {
            // All nine stacks start identical. Any one slot can be chosen.
            let mut slots: Vec<_> = rest
                .split_whitespace()
                .skip(1)
                .map(|s| s.split_once('=').unwrap().1)
                .collect();
            slots.sort_unstable();
            rest = slots.join(" ");
        }
        if case == "dispense_eggs" && kind == "p" {
            // Farm animals choose a voice variant at spawn.
            for species in ["cow", "pig"] {
                if rest.starts_with(&format!("entity.{species}_"))
                    && let Some((_, tail)) = rest.split_once(".ambient ")
                {
                    rest = format!("entity.{species}.ambient {tail}");
                }
            }
        }
        if kind == "p" {
            // Pitch is often random: the sound, place and volume have to match.
            let fields: Vec<&str> = rest.split(' ').collect();
            rest = fields[..5].join(" ");
        }
        if kind == "v" {
            rest = rest
                .split_whitespace()
                .map(|field| match field.parse::<f64>() {
                    Ok(n) if n.abs() < 1e-6 => "0".to_owned(),
                    Ok(n) => format!("{n:.5}"),
                    Err(_) => field.to_owned(),
                })
                .collect::<Vec<_>>()
                .join(" ");
        }
        if kind == "eject" {
            let mut parts: Vec<_> = rest.split_whitespace().map(str::to_owned).collect();
            for field in &mut parts[2..] {
                *field = format!("{:.10}", field.parse::<f64>().unwrap());
            }
            rest = parts.join(" ");
        }
        if kind == "n" && case != "rocket_dispensers" {
            rest = entity_summary(case, &rest);
        }
        if kind == "x" {
            // Where primed TNT drifted to is random: its height and power aren't.
            let fields: Vec<&str> = rest.split(' ').collect();
            let height: f64 = fields[1].parse().unwrap();
            rest = format!("{height:.3} {}", fields[3]);
        }
        // Keep container effects in order relative to block writes and events.
        let kind = if (case.starts_with("transfer_")
            && matches!(kind, "s" | "l" | "e" | "p" | "ticker"))
            || (case.starts_with("craft_") && matches!(kind, "s" | "l" | "e" | "p" | "eject"))
            || (case.starts_with("command_") && matches!(kind, "s" | "l" | "t" | "run"))
            || (case.starts_with("lectern_") && matches!(kind, "s" | "l" | "p"))
            || (matches!(
                case,
                "wind_target_button" | "wind_target_lever" | "wind_chorus_candle" | "wind_chorus"
            ) && matches!(kind, "s" | "l" | "e" | "p" | "x"))
            || ((case.starts_with("dispense_")
                || case == "dispensers"
                || case.starts_with("shulker_")
                || case.starts_with("stroke_")
                || case.starts_with("cart_")
                || case.starts_with("bulb_")
                || case.starts_with("brew_")
                || case.starts_with("interact_")
                || case.starts_with("switch_")
                || matches!(
                    case,
                    "trapped_viewers"
                        | "crafter_slots"
                        | "honey"
                        | "aquatic_buckets"
                        | "rocket_dispensers"
                ))
                && matches!(kind, "s" | "l" | "e" | "p"))
        {
            rest = format!("{kind} {rest}");
            "ordered"
        } else {
            kind
        };
        if cases.last() != Some(&case) {
            cases.push(case);
        }
        grouped
            .entry((cases.len() - 1, case, tick))
            .or_default()
            .entry(kind)
            .or_default()
            .push(rest);
    }
    // Random drop offsets change the position ordering of simultaneous
    // items. Slot order is checked separately against the block entity.
    for ((_, name, _), row) in &mut grouped {
        // Vanilla lists carts by the sections they are in.
        if name.starts_with("command_cart")
            && let Some(carts) = row.get_mut("k")
        {
            carts.sort_unstable();
        }
        let Some(items) = row.get_mut("n") else {
            continue;
        };
        if *name == "dispense_animals" {
            // Shearing gives one to three wool. Keep a missing or excess drop visible.
            let wool = items
                .iter()
                .filter(|item| item.starts_with("item white_wool "))
                .count();
            if (1..=3).contains(&wool) {
                items.retain(|item| !item.starts_with("item white_wool "));
                items.push("wool".into());
            }
        }
        if name.starts_with("craft_")
            || *name == "shulker_colours"
            || name.starts_with("interact_")
            || name.starts_with("dispense_")
        {
            items.sort_unstable();
        } else if spills(name) {
            // Container drops split randomly. Compare the total of each item
            // each tick without changing the order of any other entities.
            let mut drops = BTreeMap::new();
            items.retain(|item| {
                let Some(stack) = item.strip_prefix("item ") else {
                    return true;
                };
                let (id, count) = stack.rsplit_once('x').unwrap();
                *drops.entry(id.to_owned()).or_insert(0) += count.parse::<i32>().unwrap();
                false
            });
            items.extend(drops.into_iter().map(|(id, n)| format!("item {id}x{n}")));
        }
    }
    (grouped, cases)
}

fn ticks<'a>(
    trace: &Grouped<'a>,
    index: usize,
    case: &'a str,
) -> Vec<(i32, BTreeMap<&'a str, Vec<String>>)> {
    trace
        .range((index, case, i32::MIN)..=(index, case, i32::MAX))
        .map(|(&(_, _, tick), kinds)| (tick, kinds.clone()))
        .collect()
}

/// The cases that differ from vanilla, each with its first difference.
fn differences(expected: &str, actual: &str) -> Vec<String> {
    let (expected, cases) = group(expected);
    let (actual, _) = group(actual);
    let mut failed = Vec::new();
    for (index, case) in cases.iter().enumerate() {
        let (want, got) = (ticks(&expected, index, case), ticks(&actual, index, case));
        let difference = want
            .iter()
            .zip(&got)
            .find(|(want, got)| want != got)
            .map(|(want, got)| {
                let kind = [
                    "s", "e", "l", "p", "x", "=", "m", "b", "v", "n", "u", "c", "d", "display",
                    "eject", "sky", "ordered", "slots", "pull", "k", "out",
                ]
                .into_iter()
                .find(|kind| want.1.get(kind) != got.1.get(kind))
                .unwrap_or("?");
                let list = |trace: &BTreeMap<&str, Vec<String>>| {
                    trace.get(kind).cloned().unwrap_or_default()
                };
                let (mut vanilla, mut glowberry) = (list(&want.1), list(&got.1));
                if kind == "=" {
                    // One long line of states: show only what differs.
                    let split = |lines: &[String]| -> Vec<String> {
                        lines
                            .iter()
                            .flat_map(|line| line.split(' ').map(str::to_owned))
                            .collect()
                    };
                    let (all_vanilla, all_glowberry) = (split(&vanilla), split(&glowberry));
                    vanilla = all_vanilla
                        .iter()
                        .filter(|entry| !all_glowberry.contains(entry))
                        .cloned()
                        .collect();
                    glowberry = all_glowberry
                        .iter()
                        .filter(|entry| !all_vanilla.contains(entry))
                        .cloned()
                        .collect();
                }
                format!(
                    "{case} tick {} `{kind}`:\n  vanilla  {vanilla:?}\n  glowberry {glowberry:?}",
                    want.0,
                )
            })
            .or_else(|| (want.len() != got.len()).then(|| format!("{case}: tick counts differ")));
        failed.extend(difference);
    }
    failed
}

fn game_at_spawn() -> (TestWorld, Game, BlockPos) {
    let dir = TestWorld(std::env::temp_dir().join(format!("glowberry-touch-{}", Uuid::new_v4())));
    let mut game = open_game(&dir.0);
    let [x, y, z] = game.world.spawn().pos;
    let pos = BlockPos::new(x, y - 1, z);
    load(&mut game, ChunkPos::of_block(pos));
    join_probe(&mut game, [x as f64 + 0.5, y as f64, z as f64 + 0.5]);
    game.set_game_mode(0, glowberry_protocol::packets::play::GameMode::Survival);
    (dir, game, pos)
}

#[test]
fn step_triggers_follow_edits_and_chunk_reloads() {
    use crate::world::vibrations::Cause;
    use glowberry_data::block;

    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    let at = ChunkPos { x: 0, z: 0 };
    load(&mut game, at);
    let feet = BlockPos::new(0, -60, 0);
    let other = BlockPos::new(1, -60, 0);
    let _packets = join_probe(&mut game, [0.5, -60., 0.5]);
    assert!(!game.world.has_step_triggers(&game.rules));
    game.world.blame(game.players[0].cause());
    game.step_on_plates();
    assert_eq!(game.world.blame(Cause::default()), Cause::default());

    game.world.set_block(feet, block::STONE_PRESSURE_PLATE);
    game.step_on_plates();
    assert_eq!(
        game.world.block(feet),
        state("stone_pressure_plate[powered=true]")
    );
    game.world.set_block(other, block::BIG_DRIPLEAF);
    game.world.set_block(feet, block::AIR);
    assert!(game.world.has_step_triggers(&game.rules));
    game.world.set_block(other, block::TRIPWIRE);
    game.save_and_flush();
    game.world.unload_unless(|_| false);
    assert!(!game.world.has_step_triggers(&game.rules));
    load(&mut game, at);
    assert!(game.world.has_step_triggers(&game.rules));
    game.world.set_block(other, block::AIR);
    assert!(!game.world.has_step_triggers(&game.rules));
}

/// An arrow must find a chunk's buttons, but nobody else looks for them.
#[test]
fn only_arrows_look_for_the_buttons_of_a_chunk() {
    use glowberry_data::block;

    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    let at = ChunkPos { x: 0, z: 0 };
    load(&mut game, at);
    let pos = BlockPos::new(8, -60, 8);
    let found = |game: &Game| {
        let has = |x: i32, arrow| {
            let world = &game.world;
            world.has_flight_triggers_in(&game.rules, x..=x, 8..=8, arrow)
        };
        assert!(!has(20, true), "nothing in the next chunk");
        (has(8, true), has(8, false))
    };
    assert_eq!(found(&game), (false, false));
    for (block, expected) in [
        ("oak_button", (true, false)),
        ("oak_button[powered=true]", (true, false)),
        ("stone_button", (false, false)),
        ("stone_pressure_plate", (true, true)),
        ("oak_button", (true, false)),
        ("tripwire", (true, true)),
        ("air", (false, false)),
        ("oak_button", (true, false)),
    ] {
        game.world.set_block(pos, state(block));
        assert_eq!(found(&game), expected, "{block}");
        assert_eq!(game.world.has_step_triggers(&game.rules), expected.1);
    }
    game.save_and_flush();
    game.world.unload_unless(|_| false);
    assert_eq!(found(&game), (false, false));
    load(&mut game, at);
    assert_eq!(found(&game), (true, false));
    // Rules the chunks weren't counted by have to look for themselves.
    game.rules = crate::block::Rules::vanilla().into();
    game.world.set_block(pos, block::AIR);
    let world = &game.world;
    assert!(world.has_flight_triggers_in(&game.rules, 8..=8, 8..=8, false));
}

/// How a button behaves goes with the block, whatever its name.
#[test]
fn a_registered_button_takes_arrows_and_pops_out_by_its_own_rules() {
    use crate::block::{Behaviour, Rules};
    use glowberry_data::block;

    static CUSTOM: Behaviour = Behaviour {
        press_ticks: 5,
        ..Behaviour::BUTTON
    };
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    let mut rules = Rules::vanilla();
    rules.register(block::STONE_BUTTON.block(), &CUSTOM);
    rules.register(block::OAK_BUTTON.block(), &Behaviour::STONE_BUTTON);
    game.rules = rules.into();
    game.world.block_rules = game.rules.clone();
    // A chunk's ticks wait for the chunks around it.
    for x in -1..=1 {
        for z in -1..=1 {
            load(&mut game, ChunkPos { x, z });
        }
    }
    let _packets = join_probe(&mut game, [2.5, -60., 2.5]);
    for (x, name) in [(6, "stone_button"), (10, "oak_button")] {
        let at = BlockPos::new(x, -60, 8);
        game.world
            .set_block(at, state(&format!("{name}[face=floor]")));
        let at = [f64::from(x) + 0.5, -59.9, 8.5];
        let still = glowberry_nbt::Compound::new().with("NoGravity", true);
        game.summon("minecraft:arrow", at, still).unwrap();
    }
    let pressed = |game: &Game, x| {
        game.world
            .block(BlockPos::new(x, -60, 8))
            .get(glowberry_data::property::POWERED)
    };
    game.tick();
    assert_eq!(pressed(&game, 6), Some(true));
    assert_eq!(pressed(&game, 10), Some(false));
    game.entities.remove_where(|_, _| true);
    let held = (1..40).find(|_| {
        game.tick();
        pressed(&game, 6) == Some(false)
    });
    assert_eq!(held, Some(5));
}

/// The target answers first, then the arrow or trident is heard to land.
#[test]
fn a_target_changes_before_the_hit_is_heard() {
    use glowberry_data::block;

    let (_dir, mut game, pos) = game_at_spawn();
    for (x, shot) in ["arrow", "spectral_arrow", "trident"].iter().enumerate() {
        let target = BlockPos::new(pos.x + x as i32, pos.y + 3, pos.z + 3);
        let from = [target.x, target.y, target.z - 1].map(|axis| f64::from(axis) + 0.5);
        game.world.set_block(target, block::TARGET);
        let fly = glowberry_nbt::Compound::new().with("NoGravity", true).with(
            "Motion",
            [0., 0., 1.].map(glowberry_nbt::Tag::Double).to_vec(),
        );
        game.world.trace = Some(Vec::new());
        game.summon(&format!("minecraft:{shot}"), from, fly)
            .unwrap();
        (0..3).for_each(|_| game.tick());
        let trace = game.world.trace.take().unwrap();
        let order = trace.iter().filter_map(|step| match step {
            Traced::Set(at, _) if *at == target => Some("target"),
            Traced::Sound(sound) if sound.sound.name().contains(".hit") => Some("hit"),
            _ => None,
        });
        assert_eq!(order.collect::<Vec<_>>(), ["target", "hit"], "{shot}");
    }
}

/// Whether bodies about the corner of four chunks press exactly the plates
/// their boxes reach, whichever of the chunks hold any.
#[test]
fn plates_press_under_bodies_across_chunk_borders() {
    use glowberry_data::block;

    #[derive(Clone, Copy, Debug)]
    enum Step {
        Set(i32, i32, BlockState),
        Stand(f64, f64),
    }
    const CELLS: std::ops::Range<i32> = -3..3;
    let pressed = state("stone_pressure_plate[powered=true]");
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    for (x, z) in [(-1, -1), (-1, 0), (0, -1), (0, 0)] {
        load(&mut game, ChunkPos { x, z });
    }
    let _packets = join_probe(&mut game, [0.5, -60., 0.5]);
    let cells = || CELLS.flat_map(|x| CELLS.map(move |z| BlockPos::new(x, -60, z)));
    crate::checks::compare(
        0..64,
        |rng| {
            let kinds = [
                block::AIR,
                block::STONE_PRESSURE_PLATE,
                block::STONE_PRESSURE_PLATE,
                block::TRIPWIRE,
            ];
            let cell = |rng: &mut crate::rng::Rng| rng.below(6) as i32 - 3;
            (0..24)
                .map(|_| match rng.below(2) {
                    0 => Step::Set(cell(rng), cell(rng), kinds[rng.below(4) as usize]),
                    _ => Step::Stand(rng.between_f64(-2.5, 2.5), rng.between_f64(-2.5, 2.5)),
                })
                .collect()
        },
        |_| Vec::new(),
        |steps| {
            for pos in cells() {
                game.world.set_block(pos, block::AIR);
            }
            for &step in steps {
                let (x, z) = match step {
                    Step::Set(x, z, state) => {
                        game.world.set_block(BlockPos::new(x, -60, z), state);
                        continue;
                    }
                    Step::Stand(x, z) => (x, z),
                };
                game.players[0].position = [x, -60., z];
                // A plate feels all but the outer sixteenth of its block.
                let covers = |cell: i32, at: f64| (f64::from(cell) + 0.5 - at).abs() < 0.4375 + 0.3;
                let expected: Vec<_> = cells()
                    .map(|pos| match game.world.block(pos) {
                        block::STONE_PRESSURE_PLATE if covers(pos.x, x) && covers(pos.z, z) => {
                            (pos, true)
                        }
                        now => (pos, now == pressed),
                    })
                    .collect();
                game.step_on_plates();
                for (pos, down) in expected {
                    if (game.world.block(pos) == pressed) != down {
                        return Err(format!("{pos:?} should be pressed: {down}"));
                    }
                }
            }
            Ok(())
        },
    );
}

#[test]
fn generated_blocks_run_registered_standing_hooks() {
    use crate::block::{Behaviour, Rules};
    use glowberry_data::block;

    static CUSTOM: Behaviour = Behaviour {
        stood_on: Some(|level, pos, _, _| {
            level.set_block(pos, block::DIRT, flags::DEFAULT);
        }),
        ..Behaviour::DEFAULT
    };
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    let mut rules = Rules::vanilla();
    rules.register(block::GRASS_BLOCK.block(), &CUSTOM);
    game.rules = rules.into();
    game.world.block_rules = game.rules.clone();
    load(&mut game, ChunkPos { x: 0, z: 0 });
    let _packets = join_probe(&mut game, [0.5, -61., 0.5]);
    game.players[0].on_ground = true;
    game.step_on_plates();
    assert_eq!(game.world.block(BlockPos::new(0, -61, 0)), block::DIRT);
}

#[test]
fn campfire_without_a_saved_block_entity_cooks_on_first_use() {
    let (_dir, mut game, pos) = game_at_spawn();
    game.world.set_block(pos, glowberry_data::block::CAMPFIRE);
    assert!(game.world.block_entity(pos).is_none());
    touch(&mut game, pos, "beef", &mut String::new(), "");
    assert!(game.players[0].inventory.main_hand().is_empty());
    for _ in 0..600 {
        game.tick_block_entities();
    }
    assert_eq!(game.entities.len(), 1);
    let drop = game.entities.item(game.entities.at(0));
    assert_eq!(drop.stack.item().name(), "minecraft:cooked_beef");
}

#[test]
fn a_player_at_protected_spawn_lights_ore_but_cannot_crack_ice() {
    let (_dir, mut game, pos) = game_at_spawn();
    game.shared
        .admin
        .write()
        .unwrap()
        .op(Uuid::new_v4(), "operator".into());
    assert!(game.spawn_protects(0, pos));
    game.players[0].on_ground = true;
    game.world
        .set_block(pos, glowberry_data::block::REDSTONE_ORE);
    game.tick_player_footing(0);
    assert_eq!(game.world.block(pos), state("redstone_ore[lit=true]"));
    game.world
        .set_block(pos, glowberry_data::block::BRITTLE_ICE);
    game.tick_player_footing(0);
    assert_eq!(game.world.block(pos), glowberry_data::block::BRITTLE_ICE);
}

fn container_trace(name: &str) -> String {
    let layouts = parse(include_str!(
        "../../../../../tools/redstone-probe/containers.txt"
    ));
    run(&[layouts.into_iter().find(|l| l.name == name).unwrap()])
}

fn comparator_changes(trace: &str) -> Vec<(i32, &str, bool)> {
    trace
        .lines()
        .filter_map(|line| {
            let (_, rest) = line.split_once(' ')?;
            let (tick, change) = rest.split_once(" s ")?;
            let (pos, id) = change.split_once('=')?;
            let state = BlockState(id.parse().unwrap());
            (state.block() == glowberry_data::block::COMPARATOR.block()).then(|| {
                (
                    tick.parse().unwrap(),
                    pos,
                    state.get(glowberry_data::property::POWERED).unwrap(),
                )
            })
        })
        .collect()
}

#[test]
fn blocked_chests_wait_for_a_comparator_update() {
    assert_eq!(
        comparator_changes(&container_trace("chest_lids")),
        [
            (1, "9,0,8", false),
            (1, "9,0,11", false),
            (3, "3,0,2", true),
            (3, "3,0,8", true),
            (3, "3,0,11", true),
            (3, "3,0,14", true),
            (3, "9,0,2", true),
            (3, "9,0,11", true),
            (9, "3,0,2", false),
            (10, "7,0,5", true),
            (11, "10,0,5", true),
            (17, "3,0,2", true),
        ]
    );
}

#[test]
fn shelves_read_only_from_behind_even_through_stone() {
    assert_eq!(
        comparator_changes(&container_trace("shelf_sides")),
        [(2, "4,0,7", true), (2, "13,0,6", true)]
    );
}

#[test]
fn a_gate_opens_away_from_the_player() {
    let trace = run(&parse(
        "case gate 96 1 -1 3
         0 10 0 4 oak_fence_gate[facing=north]
         1 use 10 0 4",
    ));
    let open = state("oak_fence_gate[facing=south,open=true]");
    assert!(trace.contains(&format!("gate 1 s 10,0,4={}\n", open.id())));
    assert!(trace.contains("gate 1 p block.fence_gate.open 10.5 0.5 4.5 "));
}

#[test]
fn a_dispenser_ejecting_an_item_sends_smoke_then_a_click() {
    let trace = run(&parse(
        "case eject 96 5 -1 3
         0 2 0 2 dispenser[facing=east]
         0 items 2 0 2 0 stone 1
         2 1 0 2 redstone_block",
    ));
    let events: Vec<_> = trace
        .lines()
        .filter_map(|line| line.strip_prefix("eject 5 l "))
        .collect();
    assert_eq!(events, ["2000 2,0,2 5", "1000 2,0,2 0"]);
}

#[test]
fn two_dispensers_cannot_shear_the_same_sheep_in_one_tick() {
    let trace = run(&parse(
        "case dispense_pair 96 5 -1 3
         0 0 -1 0 15 -1 15 stone
         0 6 0 8 dispenser[facing=east]
         0 items 6 0 8 4 shears 1
         0 8 0 8 dispenser[facing=west]
         0 items 8 0 8 4 shears 1
         5 summon sheep 7.5 0 8.5 {NoAI:1b,Color:0b}
         2 5 0 8 redstone_block
         2 9 0 8 redstone_block",
    ));
    assert!(trace.contains("dispense_pair 5 d 6,0,8 4=shearsx1/1"));
    assert!(trace.contains("dispense_pair 5 d 8,0,8 4=shearsx1/0"));
}

#[test]
fn player_shearing_a_brown_mooshroom_keeps_its_health_and_drops_five_mushrooms() {
    let (_dir, mut game, pos) = game_at_spawn();
    let feet = game.players[0].position;
    let slot = game
        .summon(
            "minecraft:mooshroom",
            feet,
            glowberry_nbt::Compound::new()
                .with("Type", "brown")
                .with("Health", 6.0_f32),
        )
        .unwrap();
    let id = game.entities.mob(slot).id;
    game.players[0].tracking.insert(id);
    game.players[0]
        .inventory
        .set_slot(HOTBAR.start, crate::loot::farm_stack("shears", 1));
    game.interact_mob(0, id, glowberry_protocol::packets::block::Hand::Main);
    game.sweep_entities();
    let cow = game.entities.mob(game.entities.mob_slots().next().unwrap());
    assert_eq!((cow.type_id.name(), cow.health), ("minecraft:cow", 6.));
    assert_eq!(
        game.players[0]
            .inventory
            .main_hand()
            .integer_component("minecraft:damage", Some(0)),
        Some(1)
    );
    assert_eq!(
        game.entities_for_trace(pos.y)
            .iter()
            .filter(|row| row.ends_with(" brown_mushroomx1"))
            .count(),
        5
    );
}

#[test]
fn dispenser_shear_sound_follows_the_entity_on_the_blocks_channel() {
    use glowberry_protocol::{Clientbound, Reader, packets::block::EntitySound};
    let dir = TestWorld(std::env::temp_dir().join(format!("glowberry-shear-{}", Uuid::new_v4())));
    let mut game = open_game(&dir.0);
    load(&mut game, ChunkPos { x: 0, z: 0 });
    let mut packets = join_probe(&mut game, [8.5, 96., 8.5]);
    let shears = crate::loot::farm_stack("shears", 1);
    for (x, kind, silent) in [
        (3, "sheep", false),
        (6, "mooshroom", false),
        (10, "sheep", true),
    ] {
        let slot = game
            .summon(
                &format!("minecraft:{kind}"),
                [f64::from(x) + 0.5, 96., 8.5],
                glowberry_nbt::Compound::new().with("Silent", silent),
            )
            .unwrap();
        let id = game.entities.mob(slot).id;
        assert!(game.dispenser_target(
            BlockPos::new(x, 96, 8),
            crate::block::dispenser::Target::Shear,
            &shears
        ));
        let mut sounds = std::iter::from_fn(|| packets.try_recv().ok())
            .filter(|bytes| Reader::new(bytes).varint().unwrap() == EntitySound::ID);
        if !silent {
            let bytes = sounds.next().unwrap();
            let mut reader = Reader::new(&bytes);
            assert_eq!(reader.varint().unwrap(), EntitySound::ID);
            let sound =
                glowberry_data::SoundEventId::from_name(&format!("minecraft:entity.{kind}.shear"))
                    .unwrap();
            assert_eq!(reader.varint().unwrap(), i32::from(sound.0) + 1);
            assert_eq!(reader.varint().unwrap(), 4);
            assert_eq!(reader.varint().unwrap(), id);
            assert_eq!(reader.f32().unwrap(), 1.);
            assert_eq!(reader.f32().unwrap(), 1.);
        }
        assert!(sounds.next().is_none());
    }
}

#[test]
fn matches_vanilla_redstone_traces() {
    let Some(reference) = std::env::var_os("GLOWBERRY_REDSTONE_TRACE") else {
        return;
    };
    let reference = fs::read_to_string(reference).unwrap();
    let layouts = match std::env::var_os("GLOWBERRY_REDSTONE_LAYOUTS") {
        Some(path) => fs::read_to_string(path).unwrap(),
        None => LAYOUTS.to_owned(),
    };
    let actual = run(&parse(&layouts));
    if let Some(path) = std::env::var_os("GLOWBERRY_REDSTONE_ACTUAL") {
        fs::write(Path::new(&path), &actual).unwrap();
    }
    let failed = differences(&reference, &actual);
    let total = group(&reference).1.len();
    println!("{} of {total} layouts match vanilla", total - failed.len());
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// Times every tick of the layouts in `GLOWBERRY_REDSTONE_BENCH`, as the
/// probe's `bench` mode does for vanilla, and writes `name tick nanoseconds`
/// lines to `GLOWBERRY_REDSTONE_BENCH_OUT`. `cargo xtask redstone-bench` runs
/// both and compares them.
#[test]
#[ignore = "a benchmark: run it through cargo xtask redstone-bench"]
fn redstone_bench() {
    let layouts = std::env::var_os("GLOWBERRY_REDSTONE_BENCH").expect("a layouts file");
    let layouts = fs::read_to_string(layouts).unwrap();
    let dir =
        TestWorld(std::env::temp_dir().join(format!("glowberry-redstone-{}", Uuid::new_v4())));
    let mut game = open_game(&dir.0);
    for x in -RADIUS..=RADIUS {
        for z in -RADIUS..=RADIUS {
            load(&mut game, ChunkPos { x, z });
        }
    }
    let mut out = String::new();
    for layout in parse(&layouts) {
        for tick in 0..=layout.ticks {
            let start = std::time::Instant::now();
            for action in &layout.actions {
                if action.due(tick) {
                    apply(&mut game, &layout, action);
                }
            }
            if tick != 0 {
                step(&mut game);
                game.send_light_updates();
                game.send_block_changes();
                writeln!(out, "{} {tick} {}", layout.name, start.elapsed().as_nanos()).unwrap();
            }
        }
        game.discard_entities_for_trace();
    }
    let path = std::env::var_os("GLOWBERRY_REDSTONE_BENCH_OUT").expect("an output file");
    fs::write(Path::new(&path), out).unwrap();
}

/// Check the shared wire cache against a fresh scan from each piece of dust.
/// A gap cuts off every source beyond it, even if the line was powered before.
#[test]
fn wire_power_after_source_changes_and_breaks() {
    use glowberry_block_updates::{Pos, Sim};
    use glowberry_data::property::POWER;

    const LEN: usize = 20;
    crate::checks::compare(
        0..16,
        |rng| {
            (0..32)
                .map(|_| (rng.below(LEN as u32) as usize, rng.below(2) == 0))
                .collect()
        },
        |_| Vec::new(),
        |steps| {
            let mut sim = Sim::new(Pos::new(0, 0, 0), Pos::new(21, 3, 2));
            let at = |i: usize, y| Pos::new(i as i32 + 1, y, 1);
            sim.fill(at(0, 0), at(LEN - 1, 0), "stone").unwrap();
            let mut wire = [true; LEN];
            let mut source = [false; LEN];
            for i in 0..LEN {
                sim.place(at(i, 1), "redstone_wire").unwrap();
            }
            for &(i, toggle_source) in steps {
                if toggle_source {
                    source[i] = !source[i];
                    let block = if source[i] { "redstone_block" } else { "air" };
                    sim.set(at(i, 2), block).unwrap();
                } else {
                    wire[i] = !wire[i];
                    if wire[i] {
                        sim.place(at(i, 1), "redstone_wire").unwrap();
                    } else {
                        sim.set(at(i, 1), "air").unwrap();
                    }
                }
                for x in 0..LEN {
                    let expected = wire[x].then(|| {
                        (0..LEN)
                            .filter(|&j| source[j] && wire[x.min(j)..=x.max(j)].iter().all(|&w| w))
                            .map(|j| 15_u8.saturating_sub(x.abs_diff(j) as u8))
                            .max()
                            .unwrap_or(0)
                    });
                    let id = sim.state_id(at(x, 1)).try_into().unwrap();
                    let actual = BlockState(id).get(POWER);
                    if actual != expected {
                        return Err(format!("wire {x}: expected {expected:?}, got {actual:?}"));
                    }
                }
            }
            Ok(())
        },
    );
}

/// Drive only the public API, comparing every write, executed event and
/// end-of-tick state delta with the server and, when available, the probe.
#[test]
fn standalone_matches_redstone_traces() {
    use glowberry_block_updates::{Pos, Sim};

    let layouts: Vec<_> = parse(LAYOUTS)
        .into_iter()
        .filter(|l| {
            l.actions
                .iter()
                .all(|a| matches!(a.kind, Kind::Set(..) | Kind::Place(..) | Kind::Use(..)))
        })
        .collect();
    assert_eq!(
        layouts.iter().map(|layout| layout.name).collect::<Vec<_>>(),
        [
            "lever_lamp",
            "wire_branch",
            "wire_steps",
            "torch_inverter",
            "torch_burnout",
            "repeater_delays",
            "repeater_lock",
            "repeater_clock",
            "comparator_modes",
            "comparator_clock",
            "note_block",
            "openables",
            "piston_push",
            "piston_limits",
            "piston_qc",
            "piston_pulse",
            "slime_engine",
            "observer_chain",
            "tnt",
            "rails",
            "lamp_clock",
            "comparator_cauldron",
            "anchor_charges",
            "interact_sponge",
            "interact_sponge_bud",
            "bulb_edges",
        ]
    );
    let server = run(&layouts);
    let mut references = vec![("server", group(&server))];
    let vanilla =
        std::env::var_os("GLOWBERRY_REDSTONE_TRACE").map(|path| fs::read_to_string(path).unwrap());
    if let Some(trace) = &vanilla {
        references.push(("vanilla", group(trace)));
    }
    for layout in layouts {
        let [x0, z0, x1, z1] = layout.bounds;
        let at = |[x, y, z]: [i32; 3]| Pos::new(x, layout.y + y, z);
        // Give flowing water the same space outside the observation box
        // as the probe. Its slope search can see over the platform edge.
        let mut sim = Sim::new(
            at([x0 - 8, layout.bottom - 8, z0 - 8]),
            at([x1 + 8, layout.top + 8, z1 + 8]),
        );
        let mut previous = BTreeMap::new();
        for tick in 0..=layout.ticks {
            for action in layout.actions.iter().filter(|a| a.due(tick)) {
                match action.kind {
                    Kind::Set(min, max, state) if min == max => {
                        sim.set(at(min), &state.to_string()).unwrap()
                    }
                    Kind::Set(min, max, state) => {
                        sim.fill(at(min), at(max), &state.to_string()).unwrap()
                    }
                    Kind::Place(min, max, _, text) => {
                        for z in min[2]..=max[2] {
                            for y in min[1]..=max[1] {
                                for x in min[0]..=max[0] {
                                    let pos = at([x, y, z]);
                                    match (layout.name, [x, y, z]) {
                                        // The probe shapes unsupported dust to air. A player
                                        // cannot place it, leaving the same air behind.
                                        ("wire_steps", [6, 2, 5]) => {
                                            assert!(matches!(
                                                sim.place(pos, text),
                                                Err(glowberry_block_updates::Error::BadState(_))
                                            ));
                                        }
                                        // The probe starts isolated dust as a dot. Player
                                        // placement would give it four outgoing connections.
                                        ("torch_burnout", _) => sim.set(pos, text).unwrap(),
                                        _ => sim.place(pos, text).unwrap(),
                                    }
                                }
                            }
                        }
                    }
                    Kind::Use(pos) => sim.use_block(at(pos)).unwrap(),
                    _ => panic!("unsupported action in {}", layout.name),
                }
            }
            // The probe groups edits with the following step. Check their
            // timestamps separately before combining the two sets of writes.
            let mut writes = sim.drain_changes();
            assert!(sim.drain_events().is_empty());
            if tick == 0 {
                writes.clear();
            } else {
                for change in &writes {
                    assert_eq!(change.tick, (tick - 1) as u64, "{} {change:?}", layout.name);
                }
                assert_eq!(sim.step(), tick as u64);
                for change in sim.drain_changes() {
                    assert_eq!(change.tick, tick as u64, "{} {change:?}", layout.name);
                    writes.push(change);
                }
            }
            let changes: Vec<_> = writes
                .into_iter()
                .filter(|change| layout.inside(change.pos))
                .map(|change| {
                    let id = change.state.parse::<BlockState>().unwrap().id();
                    format!("{}={id}", layout.at(change.pos))
                })
                .collect();
            let events: Vec<_> = sim
                .drain_events()
                .into_iter()
                .filter(|event| layout.inside(event.pos))
                .map(|event| {
                    assert_eq!(event.tick, tick as u64, "{} {event:?}", layout.name);
                    format!("{} {} {}", layout.at(event.pos), event.kind, event.data)
                })
                .collect();
            let snapshot = layout.snapshot(&mut previous, |pos| sim.state_id(pos));
            for (source, (trace, cases)) in &references {
                let name = layout.name;
                let index = cases.iter().position(|&case| case == name).unwrap();
                let expected = &trace[&(index, name, tick)];
                // Interaction traces interleave writes and events with sounds.
                let lines = |key| {
                    if let Some(ordered) = expected.get("ordered").filter(|_| key != "=") {
                        ordered
                            .iter()
                            .filter_map(|line| {
                                let (kind, rest) = line.split_once(' ')?;
                                (kind == key).then_some(rest)
                            })
                            .collect::<Vec<_>>()
                    } else {
                        expected
                            .get(key)
                            .into_iter()
                            .flatten()
                            .map(String::as_str)
                            .collect()
                    }
                };
                assert_eq!(lines("s"), changes, "{source} {name} tick {tick}");
                // The probe records requests, including duplicate requests
                // and a piston whose power disappears before it can extend.
                let mut queued: Vec<_> = lines("e")
                    .into_iter()
                    .map(|line| {
                        let (pos, rest) = line.split_once(' ').unwrap();
                        format!("{pos} {}", rest.split_once(' ').unwrap().1)
                    })
                    .collect();
                queued.dedup();
                if name == "piston_pulse" && tick == 2 {
                    assert_eq!(queued.remove(0), "2,0,2 0 5");
                }
                assert_eq!(queued, events, "{source} {name} tick {tick}");
                assert_eq!(
                    lines("="),
                    [snapshot.trim_start()],
                    "{source} {name} tick {tick}"
                );
            }
        }
    }
}

#[test]
fn jukebox_listeners_match_storage_probe() {
    use glowberry_protocol::{Clientbound, Reader, packets::block::LevelEvent};
    let Some(path) = std::env::var_os("GLOWBERRY_JUKEBOX_TRACE") else {
        return;
    };
    let reference = fs::read_to_string(path).unwrap();
    let dir = TestWorld(std::env::temp_dir().join(format!("glowberry-songs-{}", Uuid::new_v4())));
    let mut game = open_game(&dir.0);
    load(&mut game, ChunkPos { x: 0, z: 0 });
    let mut listeners = [
        join_probe(&mut game, [0.5, 140., 2.5]),
        join_probe(&mut game, [0.5, 140., 2.5]),
    ];
    game.set_game_mode(0, glowberry_protocol::packets::play::GameMode::Survival);
    let pos = BlockPos::new(0, 140, 0);
    use glowberry_protocol::packets::inventory::{ContainerSetData, OpenScreen};
    let above = BlockPos::new(0, 141, 0);
    for cover in ["air", "barrel", "chest", "copper_chest"] {
        let mut level = blocks!(game);
        level.set_block(above, BlockState::AIR, flags::DEFAULT);
        level.set_block(pos, glowberry_data::block::JUKEBOX, flags::DEFAULT);
        let block = state(cover);
        if cover != "air" {
            level.set_block(above, block, flags::DEFAULT);
            let mut storage =
                StorageBlockEntity::new(StorageKind::for_block(block.block()).unwrap());
            for (slot, disc) in [(2, "music_disc_cat"), (6, "music_disc_13")] {
                storage.items[slot] = crate::game::commands::probe_item(disc);
            }
            level
                .world_mut()
                .unwrap()
                .set_block_entity(above, BlockEntityData::Storage(storage));
        }
        let effects = level.effects;
        game.apply_effects(effects);
        if cover != "air" {
            game.open_storage(0, above, block);
            for _ in 0..3 {
                step(&mut game);
                let player = &mut game.players[0];
                player.open_container.as_mut().unwrap().send_changes(
                    &player.inventory,
                    &game.world,
                    &mut crate::game::Player::sink(&player.out),
                );
            }
            game.close_open_container(0, false);
        }
        for action in ["air", "music_disc_13", "music_disc_cat", "air"] {
            touch(&mut game, pos, action, &mut String::new(), "");
        }
        for (name, rx) in ["listener", "witness"].into_iter().zip(&mut listeners) {
            let expected: Vec<_> = reference
                .lines()
                .skip_while(|line| *line != format!("cover {cover}"))
                .skip(1)
                .take_while(|line| !line.starts_with("cover "))
                .filter(|line| {
                    line.starts_with(name)
                        || (name == "listener"
                            && (line.starts_with("menu\t") || line.starts_with("property ")))
                })
                .collect();
            assert!(!expected.is_empty());
            let mut actual = vec![];
            while let Ok(bytes) = rx.try_recv() {
                let mut reader = Reader::new(&bytes);
                match reader.varint().unwrap() {
                    LevelEvent::ID => {
                        let event =
                            i32::from_be_bytes(reader.bytes(4).unwrap().try_into().unwrap());
                        assert_eq!(reader.i64().unwrap(), pos.packed());
                        let data = i32::from_be_bytes(reader.bytes(4).unwrap().try_into().unwrap());
                        actual.push(format!("{name} {event} {data}"));
                    }
                    OpenScreen::ID => {
                        let payload = reader.bytes(reader.remaining()).unwrap();
                        let mut row = String::from("menu\t");
                        for byte in payload {
                            write!(row, "{byte:02x}").unwrap();
                        }
                        actual.push(row);
                    }
                    ContainerSetData::ID => {
                        reader.varint().unwrap();
                        actual.push(format!(
                            "property {} {}",
                            reader.u16().unwrap(),
                            reader.u16().unwrap() as i16
                        ));
                    }
                    _ => {}
                }
            }
            assert_eq!(actual, expected, "{cover} {name}");
        }
    }
}

#[test]
#[ignore = "time step dispatch with and without nearby listeners"]
fn vibration_dispatch_benchmark() {
    use std::{hint::black_box, time::Instant};
    const MOBS: usize = 1000;
    for (label, sensors) in [
        ("none", vec![]),
        ("one far", vec![BlockPos::new(150, -60, -25)]),
        (
            "16 among",
            (0..16)
                .map(|i| BlockPos::new(8 + (i % 4) * 30, -59, 8 + (i / 4) * 20))
                .collect(),
        ),
    ] {
        let dir = TestWorld(
            std::env::temp_dir().join(format!("glowberry-vibrations-{}", Uuid::new_v4())),
        );
        let mut game = open_game(&dir.0);
        for x in -2..10 {
            for z in -2..7 {
                load(&mut game, ChunkPos { x, z });
            }
        }
        for i in 0..MOBS {
            let pos = [(i % 40 * 3) as f64 + 0.5, -60., (i / 40 * 3) as f64 + 0.5];
            game.summon("minecraft:pig", pos, glowberry_nbt::Compound::new())
                .unwrap();
        }
        for &pos in &sensors {
            game.world
                .set_block(pos, glowberry_data::block::SCULK_SENSOR);
        }
        let positions: Vec<_> = game
            .entities
            .mob_slots()
            .map(|slot| game.entities.mob(slot).pos)
            .collect();
        assert_eq!(positions.len(), MOBS);
        assert_eq!(game.world.listening(), !sensors.is_empty());
        let mut samples = [0u128; 11];
        for sample in &mut samples {
            step(&mut game);
            let start = Instant::now();
            for _ in 0..100 {
                for &pos in &positions {
                    black_box(&mut game.world).game_event(
                        &game.rules,
                        glowberry_data::game_event::STEP,
                        pos,
                        false,
                        None,
                    );
                }
            }
            *sample = start.elapsed().as_nanos();
        }
        samples.sort_unstable();
        eprintln!(
            "{label}: median {:.3} ns per step",
            samples[5] as f64 / 100_000.
        );
    }
}

#[test]
fn animal_gear_matches_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_ANIMAL_GEAR") else {
        return;
    };
    let rows = fs::read_to_string(path).unwrap();
    assert_eq!(rows.lines().count(), 2630);
    animal_gear(&rows);
}

#[test]
fn animal_gear_on_young_mounts() {
    let smoke_then_click = "level:2000, level:1000";
    let pack_flag = "data:19=true";
    let body_slot = "equipment:[(BODY, 1 minecraft:diamond_horse_armor)]";
    animal_gear(&format!(
        "donkey chest 3 box true 1 0 true false 1 | [entity.donkey.chest:BLOCKS, {smoke_then_click}, {pack_flag}]
mule chest 3 hand true 1 0 true false 1
horse saddle 3 box true 0 0 true false 0
horse saddle 3 hand true 0 0 true false 0
horse diamond_horse_armor 3 box true 0 0 true false 0 | [entity.horse.armor:NEUTRAL, equip@animal, {smoke_then_click}, {body_slot}]
horse diamond_horse_armor 3 hand true 1 0 false false 0
llama red_carpet 3 box true 1 0 true false 0
donkey saddle 3 box true 0 1 false false 0
donkey chest 21 box false 1 0 true true 1
zombie_nautilus diamond_nautilus_armor 1 box false 0 0 true false 1",
    ));
}

fn animal_gear(rows: &str) {
    use crate::{
        entity::{mob::vanilla::companions, saved::StoredEntity},
        game::GameMode,
        loot::farm_stack,
    };
    use glowberry_nbt::Compound;
    use glowberry_protocol::packets::block::Hand;
    let dir = TestWorld(std::env::temp_dir().join(format!("gear-{}", Uuid::new_v4())));
    let mut game = open_game(&dir.0);
    load(&mut game, ChunkPos { x: 0, z: 0 });
    let pos = [8.5, 96., 8.5];
    let mut packets = join_probe(&mut game, pos);
    game.players[0].game_mode = GameMode::Survival;
    game.players[0].awaiting_teleport = None;
    game.world.set_day_time(18000);
    let at = BlockPos::new(8, 96, 9);
    let dispenser = state("dispenser[facing=north]");
    game.world.set_block(at, dispenser);
    let mut errors = Vec::new();
    for line in rows.lines() {
        let (scene, evidence) = line.split_once(" | ").unwrap_or((line, ""));
        let fields: Vec<_> = scene.split_whitespace().collect();
        let [
            kind,
            item,
            flags,
            mode,
            baby,
            left,
            loose,
            fitted,
            next,
            death,
        ] = fields[..]
        else {
            panic!("{line}")
        };
        let flags = flags.parse::<u8>().unwrap();
        let stack = farm_stack(item, 1);
        let stack = stack.with_count(i32::from(stack.max_stack_size().min(2)));
        let name = if item == "saddle" { "saddle" } else { "body" };
        let data = Compound::new()
            .with("NoAI", true)
            .with("NoGravity", true)
            .with("Tame", flags & 1 != 0)
            .with("Age", if baby == "true" { -1000 } else { 0 })
            .with("ChestedHorse", item == "chest" && flags & 4 != 0);
        let kind = format!("minecraft:{kind}");
        let slot = game.summon(&kind, pos, data).unwrap();
        let mob = game.entities.mob_mut(slot);
        if flags & 1 != 0 {
            companions::tame(mob, game.players[0].uuid);
        }
        if flags & 4 != 0 && item != "chest" {
            mob.set_equipment(name, &stack.with_count(1), None);
        }
        let id = mob.id;
        game.players[0].tracking.insert(id);
        game.players[0].position = if flags & 32 != 0 {
            pos
        } else {
            [8.5, 96., 6.5]
        };
        if flags & 8 != 0 {
            game.climb_aboard(0, id);
        }
        let second = (flags & 16 != 0).then(|| {
            game.summon(
                &kind,
                pos,
                Compound::new()
                    .with("Tame", true)
                    .with("NoAI", true)
                    .with("NoGravity", true),
            )
            .unwrap()
        });
        step(&mut game);
        game.sync_mob(slot, true);
        while packets.try_recv().is_ok() {}
        game.world.trace = Some(Vec::new());
        let remaining = if mode == "box" {
            let mut storage =
                StorageBlockEntity::new(StorageKind::for_block(dispenser.block()).unwrap());
            storage.set_slot(0, stack.clone());
            game.world
                .set_block_entity(at, BlockEntityData::Storage(storage));
            let mut level = blocks!(game);
            crate::block::dispenser::fire(&mut level, at, dispenser);
            let effects = level.effects;
            game.apply_effects(effects);
            game.world
                .block_entity(at)
                .and_then(|b| b.as_storage())
                .map_or(0, |s| s.items[0].count())
        } else {
            game.players[0]
                .inventory
                .set_slot(HOTBAR.start, stack.clone());
            game.interact_mob(0, id, Hand::Main);
            game.players[0].inventory.main_hand().count()
        };
        step(&mut game);
        game.sync_mob(slot, true);
        let trace = game.world.trace.take().unwrap();
        if !evidence.is_empty() {
            let equips = trace
                .iter()
                .filter(|e| matches!(e, Traced::Heard(glowberry_data::game_event::EQUIP, _)))
                .count();
            assert_eq!(equips, evidence.matches("equip@").count(), "{line}");
            if mode == "box" || equips > 0 || evidence.contains("data:19=true") {
                check_gear_packets(&mut packets, id, evidence, &stack);
            }
        }
        let wears = |slot| {
            let saved = StoredEntity::Mob(game.entities.mob(slot).clone())
                .into_nbt()
                .unwrap();
            if item == "chest" {
                saved.bool("ChestedHorse") == Some(true)
            } else {
                saved
                    .compound("equipment")
                    .and_then(|e| e.compound(name))
                    .and_then(|s| s.str("id"))
                    == Some(stack.item().name())
            }
        };
        let first = wears(slot);
        let other = second.is_some_and(wears);
        let drops = |game: &Game| {
            game.entities
                .slots()
                .map(|s| &game.entities.item(s).stack)
                .filter(|s| s.item() == stack.item())
                .map(ItemStack::count)
                .sum::<i32>()
        };
        let floor = drops(&game);
        if game.players[0].controls.vehicle != 0 {
            game.dismount(0);
        }
        game.damage_mob(slot, 10000., "minecraft:generic_kill", None, 0, true);
        let fallen = drops(&game) - floor;
        let got = format!("{remaining} {floor} {first} {other} {fallen}");
        if got != format!("{left} {loose} {fitted} {next} {death}") {
            errors.push(format!("{scene} got {got}"));
        }
        game.entities.remove_where(|_, _| true);
        game.players[0].tracking.remove(&id);
        while packets.try_recv().is_ok() {}
    }
    game.shutdown();
    assert!(
        errors.is_empty(),
        "{} mismatches\n{}",
        errors.len(),
        errors.join("\n")
    );
}

fn check_gear_packets(
    packets: &mut crate::net::OutboundReceiver,
    id: i32,
    evidence: &str,
    stack: &ItemStack,
) {
    use glowberry_protocol::{
        Clientbound, Reader,
        packets::{
            block::{LevelEvent, Sound},
            play::{SetEntityData, SetEquipment},
        },
    };
    let mut seen = Vec::new();
    while let Ok(packet) = packets.try_recv() {
        let mut r = Reader::new(&packet);
        match r.varint().unwrap() {
            Sound::ID => {
                let sound = glowberry_data::SoundEventId((r.varint().unwrap() - 1) as u16).name();
                if sound.contains(".ambient") {
                    continue;
                }
                let channel = match r.varint().unwrap() {
                    4 => "BLOCKS",
                    6 => "NEUTRAL",
                    _ => "other",
                };
                seen.push(format!(
                    "{}:{channel}",
                    sound.trim_start_matches("minecraft:")
                ));
            }
            LevelEvent::ID => seen.push(format!(
                "level:{}",
                i32::from_be_bytes(r.bytes(4).unwrap().try_into().unwrap())
            )),
            SetEquipment::ID if r.varint().unwrap() == id => {
                let name = match r.bytes(1).unwrap()[0] {
                    6 => "BODY",
                    7 => "SADDLE",
                    _ => panic!("{evidence}"),
                };
                assert_eq!(r.varint().unwrap(), 1);
                assert_eq!(r.varint().unwrap(), i32::from(stack.item().0));
                seen.push(format!("equipment:[({name}, 1 {})]", stack.item().name()));
            }
            SetEntityData::ID
                if r.varint().unwrap() == id
                    && evidence.contains("data:19=true")
                    && crate::game::mobs::shown(&mut r).any(|field| field == "19=true") =>
            {
                seen.push("data:19=true".into());
            }
            _ => {}
        }
    }
    let events = evidence.split(" | ").next().unwrap();
    let expected = events[1..events.len() - 1]
        .split(", ")
        .filter(|e| !e.contains(".ambient") && !e.contains('@') && !e.starts_with("progress:"))
        .collect::<Vec<_>>()
        .join(", ");
    assert_eq!(seen.join(", "), expected, "{evidence}");
}

#[test]
fn a_vanished_body_releases_a_plate_and_cannot_press_it_again() {
    use glowberry_data::block;
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    load(&mut game, ChunkPos { x: 0, z: 0 });
    let feet = BlockPos::new(8, -60, 8);
    let _packets = join_probe(&mut game, [8.5, -60., 8.5]);
    let _observer = join_probe(&mut game, [4.5, -60., 4.5]);
    game.acknowledge_spawn(0);
    game.finish_dimension_tick();
    game.world.set_block(feet, block::STONE_PRESSURE_PLATE);
    game.step_on_plates();
    game.kill(0);
    for _ in 0..19 {
        game.tick_player_effects(0);
        step(&mut game);
    }
    assert_eq!(
        game.world.block(feet),
        state("stone_pressure_plate[powered=true]")
    );
    game.tick_player_effects(0);
    for _ in 0..21 {
        step(&mut game);
    }
    assert_eq!(game.world.block(feet), block::STONE_PRESSURE_PLATE);
    game.shutdown();
}
