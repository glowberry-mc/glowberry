//! Zombie-family door breaking on Hard difficulty.

use glowberry_anvil::Difficulty;
use glowberry_data::{BlockState, block, property, tags};
use glowberry_protocol::{
    encode,
    packets::block::{BlockDestruction, BlockPos},
};

use super::{Game, Mob, Pursuit, Slot, Target, distance_squared};
use crate::{block::flags, entity::mob::DoorBreak};

const BREAK_TICKS: u16 = 240;
const KNOCK_EVENT: i32 = 1019;
const BREAK_EVENT: i32 = 1021;
const DESTROY_PARTICLES_EVENT: i32 = 2001;
const MAX_DISTANCE_SQ: f64 = 4.0;
const CRACK_RANGE_SQ: f64 = 32.0 * 32.0;

fn is_closed_breakable_door(state: BlockState) -> bool {
    tags::block::MOB_INTERACTABLE_DOORS.contains(state.block().0)
        && state.get(property::OPEN) == Some(false)
}

fn door_centre(pos: BlockPos) -> [f64; 3] {
    [
        f64::from(pos.x) + 0.5,
        f64::from(pos.y) + 0.5,
        f64::from(pos.z) + 0.5,
    ]
}

impl Game {
    /// Holds a door-breaking mob beside its closed door if it has no other
    /// walk target, without overriding an active pursuit target or pinning the
    /// mob after the door is removed.
    pub(super) fn door_break_target(&self, mob: &Mob) -> Option<Target> {
        let entry = self.entities.door_breaks.get(&mob.id)?;
        if entry.ticks >= BREAK_TICKS || !is_closed_breakable_door(self.world.block(entry.pos)) {
            return None;
        }
        let centre = door_centre(entry.pos);
        Some(Target {
            feet: centre,
            eyes: Some(centre[1]),
            pursuit: Some(Pursuit::Hold),
        })
    }

    pub(super) fn tick_door_break(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        let id = mob.id;
        if !mob.ty.hooks.breaks_doors || !mob.flags.breaks_doors() {
            if let Some(old) = self.entities.door_breaks.remove(&id) {
                self.send_mob_cracks(id, old.pos, -1);
            }
            return;
        }
        if mob.health <= 0.0 {
            self.entities.door_breaks.remove(&id);
            return;
        }
        if mob.no_ai {
            if let Some(old) = self.entities.door_breaks.remove(&id) {
                self.send_mob_cracks(id, old.pos, -1);
            }
            return;
        }

        let pos = mob.pos;
        let update = mob.goal_update();
        let hard = self.world.difficulty() == Difficulty::Hard;
        let mut entry = if let Some(&active) = self.entities.door_breaks.get(&id) {
            if update
                && (active.ticks > BREAK_TICKS
                    || !hard
                    || self.world.block(active.pos).get(property::OPEN) == Some(true)
                    || distance_squared(pos, door_centre(active.pos)) > MAX_DISTANCE_SQ)
            {
                self.entities.door_breaks.remove(&id);
                self.send_mob_cracks(id, active.pos, -1);
                return;
            }
            active
        } else {
            if !update
                || !mob.horizontal_collision()
                || !hard
                || !self
                    .world
                    .game_rules()
                    .get_bool("minecraft:mob_griefing", true)
            {
                return;
            }
            let Some(door_pos) = self.find_breakable_door(mob) else {
                return;
            };
            DoorBreak {
                pos: door_pos,
                ticks: 0,
                last_progress: -1,
            }
        };

        // The first goal update after the break still sees exactly 240
        // ticks. The following update clears the cracks.
        entry.ticks += 1;
        if entry.ticks > BREAK_TICKS {
            self.entities.door_breaks.insert(id, entry);
            return;
        }
        if self.rng.below(20) == 0 {
            let mut level = blocks!(self);
            level.level_event(None, KNOCK_EVENT, entry.pos, 0);
            let effects = level.effects;
            self.apply_effects(effects);
        }

        let progress = (i32::from(entry.ticks) * 10 / i32::from(BREAK_TICKS)) as i8;
        if progress != entry.last_progress {
            entry.last_progress = progress;
            self.send_mob_cracks(id, entry.pos, progress);
        }

        self.entities.door_breaks.insert(id, entry);
        if entry.ticks == BREAK_TICKS {
            let mut level = blocks!(self);
            level.set_block(entry.pos, block::AIR, flags::DEFAULT);
            let after = level.block(entry.pos);
            level.level_event(None, BREAK_EVENT, entry.pos, 0);
            level.level_event(None, DESTROY_PARTICLES_EVENT, entry.pos, i32::from(after.0));
            let effects = level.effects;
            self.apply_effects(effects);
        }
    }

    fn find_breakable_door(&self, mob: &Mob) -> Option<BlockPos> {
        for node in mob.path_door_candidates() {
            for candidate in [BlockPos::new(node.x, node.y + 1, node.z), node] {
                if is_closed_breakable_door(self.world.block(candidate))
                    && distance_squared(mob.pos, door_centre(candidate)) <= MAX_DISTANCE_SQ
                {
                    return Some(candidate);
                }
            }
        }
        None
    }

    fn send_mob_cracks(&self, breaker_id: i32, pos: BlockPos, progress: i8) {
        let body = encode(&BlockDestruction {
            breaker_id,
            pos,
            progress: progress as u8,
        });
        let at = [pos.x, pos.y, pos.z].map(f64::from);
        for player in &self.players {
            if distance_squared(at, player.position) < CRACK_RANGE_SQ {
                player.send_bytes(body.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use glowberry_anvil::{
        Difficulty,
        gamerules::{RuleValue, find_rule},
    };
    use glowberry_data::{
        BlockId, block,
        property::{self, Direction, TallHalf},
    };
    use glowberry_nbt::Compound;
    use glowberry_protocol::packets::{
        block::{BlockDestruction, BlockPos, LevelEvent},
        play::GameMode,
    };
    use uuid::Uuid;

    use super::*;
    use crate::{
        entity::{ITEMS, saved::StoredEntity},
        game::entity_chunks::tests::{TestWorld, join_probe, load, open_game},
        world::chunk::ChunkPos,
    };

    fn setup_room(door: &str, open: bool) -> (TestWorld, Game) {
        let dir =
            TestWorld(std::env::temp_dir().join(format!("glowberry-doors-{}", Uuid::new_v4())));
        let mut game = open_game(&dir.0);
        game.world
            .set_game_rule(find_rule("spawn_mobs").unwrap(), RuleValue::Bool(false));
        game.world.set_difficulty(Difficulty::Hard);
        game.world.set_day_time(18_000);
        game.world.step_time_and_weather();
        load(&mut game, ChunkPos { x: 0, z: 0 });
        for x in 5..=15 {
            for z in 5..=11 {
                game.world.set_block(BlockPos::new(x, 79, z), block::STONE);
                for y in 80..=83 {
                    let wall = (x == 10 && (6..=10).contains(&z))
                        || ((10..=14).contains(&x) && (z == 6 || z == 10))
                        || (x == 14 && (6..=10).contains(&z))
                        || (y == 83 && (10..=14).contains(&x) && (6..=10).contains(&z));
                    game.world.set_block(
                        BlockPos::new(x, y, z),
                        if wall { block::STONE } else { block::AIR },
                    );
                }
            }
        }
        let lower = BlockId::from_name(door)
            .unwrap()
            .default_state()
            .with(property::FACING, Direction::East)
            .unwrap()
            .with(property::OPEN, open)
            .unwrap()
            .with(property::DOUBLE_BLOCK_HALF, TallHalf::Lower)
            .unwrap();
        let upper = lower
            .with(property::DOUBLE_BLOCK_HALF, TallHalf::Upper)
            .unwrap();
        game.world.set_block(BlockPos::new(10, 80, 8), lower);
        game.world.set_block(BlockPos::new(10, 81, 8), upper);
        game.rng = crate::rng::Rng::seeded(42);
        (dir, game)
    }

    #[test]
    fn zombie_breaks_oak_door_on_hard_with_vanilla_stages_and_events() {
        let (_dir, mut game) = setup_room("minecraft:oak_door", false);
        join_probe(&mut game, [8.5, 84.0, 13.5]);
        let (out, mut packets) = crate::net::play_channel();
        game.players[0].out = out;
        game.players[0].game_mode = GameMode::Creative;
        let villager = game
            .summon(
                "minecraft:villager",
                [12.5, 80.0, 8.5],
                Compound::new().with("NoAI", true),
            )
            .unwrap();
        let zombie = game
            .summon(
                "minecraft:zombie",
                [9.2, 80.0, 8.5],
                Compound::new().with("CanBreakDoors", true),
            )
            .unwrap();
        let zombie_id = game.entities.mob(zombie).id;
        game.entities.mob_mut(zombie).goal_target = game.entities.mob(villager).id;
        game.rng = crate::rng::Rng::seeded(42);

        let upper = BlockPos::new(10, 81, 8);
        let lower = BlockPos::new(10, 80, 8);
        let lower_state = game.world.block(lower);
        let mut stages = Vec::new();
        let mut knocks = 0u32;
        let mut broke_at = None;
        let mut break_events = Vec::new();

        for tick in 1..=300 {
            game.world.tick();
            game.tick_entities();
            game.sweep_entities();
            let sent: Vec<_> = std::iter::from_fn(|| packets.try_recv().ok()).collect();
            for stage in 0u8..=10 {
                let expected = encode(&BlockDestruction {
                    breaker_id: zombie_id,
                    pos: upper,
                    progress: stage,
                });
                if sent.contains(&expected) {
                    stages.push((tick, stage));
                }
            }
            let knock = encode(&LevelEvent {
                event: KNOCK_EVENT,
                pos: upper,
                data: 0,
                global: false,
            });
            knocks += sent.iter().filter(|p| **p == knock).count() as u32;
            if game.world.block(lower).data().is_air() {
                broke_at = Some(tick);
                for (name, pkt) in [
                    (
                        "crack10",
                        encode(&BlockDestruction {
                            breaker_id: zombie_id,
                            pos: upper,
                            progress: 10,
                        }),
                    ),
                    (
                        "lower2001",
                        encode(&LevelEvent {
                            event: DESTROY_PARTICLES_EVENT,
                            pos: lower,
                            data: i32::from(lower_state.0),
                            global: false,
                        }),
                    ),
                    (
                        "break1021",
                        encode(&LevelEvent {
                            event: BREAK_EVENT,
                            pos: upper,
                            data: 0,
                            global: false,
                        }),
                    ),
                    (
                        "upper2001",
                        encode(&LevelEvent {
                            event: DESTROY_PARTICLES_EVENT,
                            pos: upper,
                            data: 0,
                            global: false,
                        }),
                    ),
                ] {
                    if let Some(index) = sent.iter().position(|p| *p == pkt) {
                        break_events.push((index, name));
                    }
                }
                break;
            }
        }

        let broke = broke_at.expect("zombie should break the door on Hard");
        assert_eq!(stages.len(), 11, "expected stages 0..=10: {stages:?}");
        assert_eq!(stages[0].1, 0);
        assert_eq!(stages[1].0 - stages[0].0, 23);
        for i in 2..stages.len() {
            assert_eq!(stages[i].1, i as u8);
            assert_eq!(stages[i].0 - stages[i - 1].0, 24);
        }
        assert!(
            (26..=29).contains(&stages[0].0),
            "first crack at {}, expected vanilla 26..=29",
            stages[0].0
        );
        assert_eq!(broke - stages[0].0, 239);
        let clear = encode(&BlockDestruction {
            breaker_id: zombie_id,
            pos: upper,
            progress: u8::MAX,
        });
        for after in 1..=3 {
            game.world.tick();
            game.tick_entities();
            let cleared = std::iter::from_fn(|| packets.try_recv().ok()).any(|p| p == clear);
            assert_eq!(cleared, after == 3);
        }
        assert!(knocks > 0, "expected periodic knock level events (1019)");
        break_events.sort_by_key(|(idx, _)| *idx);
        let ordered: Vec<_> = break_events.into_iter().map(|(_, name)| name).collect();
        assert_eq!(ordered, ["crack10", "lower2001", "break1021", "upper2001"]);
        assert!(game.world.block(upper).data().is_air());
        let door_items = game
            .entities
            .all_slots()
            .filter(|s| {
                s.pool() == ITEMS
                    && !game.entities.item(*s).removed
                    && game.entities.item(*s).stack.item().name() == "minecraft:oak_door"
            })
            .count();
        assert_eq!(door_items, 1, "breaking door should drop one oak door");
        game.world.shutdown();
    }

    #[test]
    fn zombie_doors_match_vanilla_probe() {
        let Ok(path) = std::env::var("GLOWBERRY_ZOMBIE_DOORS_TRACE") else {
            return;
        };
        let trace = std::fs::read_to_string(path).unwrap();
        let mut checked = 0usize;

        for line in trace.lines() {
            let parts: Vec<_> = line.split_whitespace().collect();
            if parts.is_empty() {
                continue;
            }
            let kv = |key: &str| {
                parts
                    .iter()
                    .find_map(|p| p.strip_prefix(key).and_then(|rest| rest.strip_prefix('=')))
                    .unwrap_or_else(|| panic!("missing {key} in {line}"))
            };
            match parts[0] {
                "scenario" => {
                    let name = parts[1];
                    let door = match name {
                        "spruce_door" => "minecraft:spruce_door",
                        "crimson_door" => "minecraft:crimson_door",
                        "bamboo_door" => "minecraft:bamboo_door",
                        "copper_door" => "minecraft:copper_door",
                        "iron_door" => "minecraft:iron_door",
                        _ => "minecraft:oak_door",
                    };
                    let open = name == "already_open";
                    let (_dir, mut game) = setup_room(door, open);
                    join_probe(&mut game, [8.5, 84.0, 13.5]);
                    let (out, mut packets) = crate::net::play_channel();
                    game.players[0].out = out;
                    game.players[0].game_mode = GameMode::Creative;
                    let diff = match name {
                        "easy" => Difficulty::Easy,
                        "normal" => Difficulty::Normal,
                        _ => Difficulty::Hard,
                    };
                    game.world.set_difficulty(diff);
                    let grief_rule = find_rule("mob_griefing").unwrap();
                    game.world
                        .set_game_rule(grief_rule, RuleValue::Bool(name != "no_grief"));
                    let villager = (!name.starts_with("hard_no_target")).then(|| {
                        game.summon(
                            "minecraft:villager",
                            [12.5, 80.0, 8.5],
                            Compound::new().with("NoAI", true),
                        )
                        .unwrap()
                    });
                    let want_id: i32 = kv("id").parse().unwrap();
                    let start_x = if name == "hard_far" { 6.5 } else { 9.2 };
                    if (game.next_entity_id & 1) != (want_id & 1) {
                        game.next_entity_id += 1;
                    }
                    let zombie = game
                        .summon(
                            "minecraft:zombie",
                            [start_x, 80.0, 8.5],
                            Compound::new().with("CanBreakDoors", true),
                        )
                        .unwrap();
                    if let Some(v) = villager {
                        game.entities.mob_mut(zombie).goal_target = game.entities.mob(v).id;
                    }
                    game.rng = crate::rng::Rng::seeded(1);
                    let zombie_id = game.entities.mob(zombie).id;
                    let upper = BlockPos::new(10, 81, 8);
                    let lower = BlockPos::new(10, 80, 8);
                    let mut first_crack = None;
                    let mut last_crack = -99i32;
                    let mut cleared_at = -1;
                    let mut cracked_after_remove = false;
                    let mut broke_at = None;
                    for tick in 1..=320 {
                        if name == "hard_no_target_moveto" && tick % 10 == 1 {
                            let dest = BlockPos::new(12, 80, 8);
                            let world = &game.world;
                            let pathfinder = &mut game.pathfinder;
                            let rng = &mut game.rng;
                            game.entities
                                .mob_mut(zombie)
                                .move_to(world, pathfinder, dest, rng);
                        }
                        if tick == 120 {
                            match name {
                                "grief_off_mid" => {
                                    game.world.set_game_rule(grief_rule, RuleValue::Bool(false));
                                }
                                "open_mid" => {
                                    for pos in [lower, upper] {
                                        let st = game
                                            .world
                                            .block(pos)
                                            .with(property::OPEN, true)
                                            .unwrap();
                                        game.world.set_block(pos, st);
                                    }
                                }
                                "remove_mid" => {
                                    game.world.set_block(lower, block::AIR);
                                    game.world.set_block(upper, block::AIR);
                                }
                                "kill_mid" => {
                                    game.damage_mob(
                                        zombie,
                                        100.0,
                                        "minecraft:generic_kill",
                                        None,
                                        0,
                                        true,
                                    );
                                }
                                "push_far_mid" => {
                                    let before = game.entities.mob(zombie).pos;
                                    game.entities.mob_mut(zombie).pos = [5.5, 80.0, 8.5];
                                    game.entities.refile(zombie, before);
                                }
                                "lower_diff_mid" => {
                                    game.world.set_difficulty(Difficulty::Normal);
                                }
                                _ => {}
                            }
                        }
                        game.world.tick();
                        game.tick_entities();
                        game.sweep_entities();
                        for pkt in std::iter::from_fn(|| packets.try_recv().ok()) {
                            for stage in [0u8, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, u8::MAX] {
                                if pkt
                                    == encode(&BlockDestruction {
                                        breaker_id: zombie_id,
                                        pos: upper,
                                        progress: stage,
                                    })
                                {
                                    let signed = stage as i8 as i32;
                                    if first_crack.is_none() && signed >= 0 {
                                        first_crack = Some(tick);
                                    }
                                    if name == "remove_mid" && tick > 120 && signed >= 0 {
                                        cracked_after_remove = true;
                                    }
                                    last_crack = signed;
                                    if signed == -1 {
                                        cleared_at = tick;
                                    }
                                }
                            }
                        }
                        if game.world.block(lower).data().is_air() && name != "remove_mid" {
                            broke_at.get_or_insert(tick);
                            if cleared_at == tick {
                                break;
                            }
                        }
                    }
                    let want_first: i32 = kv("firstCrack").parse().unwrap();
                    let want_break: i32 = kv("breakTick").parse().unwrap();
                    let got_first = first_crack.unwrap_or(-1);
                    let got_break = broke_at.unwrap_or(-1);
                    assert_eq!(
                        got_first, want_first,
                        "firstCrack {got_first} vs vanilla {want_first}: {line}"
                    );
                    assert_eq!(
                        got_break, want_break,
                        "breakTick {got_break} vs vanilla {want_break}: {line}"
                    );
                    if want_break >= 0 {
                        assert_eq!(got_break - got_first, 239, "{line}");
                        assert_eq!(
                            cleared_at,
                            kv("clearTick").parse::<i32>().unwrap(),
                            "{line}"
                        );
                    }
                    if matches!(name, "open_mid" | "remove_mid" | "lower_diff_mid") {
                        assert_eq!(last_crack, -1, "{line}");
                    }
                    if name == "remove_mid" {
                        assert!(
                            cracked_after_remove,
                            "vanilla keeps sending crack progress after removal until >2 blocks away: {line}"
                        );
                    }
                    if name == "kill_mid" {
                        assert_ne!(last_crack, -1, "vanilla does not send -1 on death: {line}");
                    }
                    let final_door = game
                        .world
                        .block(lower)
                        .block()
                        .name()
                        .strip_prefix("minecraft:")
                        .unwrap();
                    assert_eq!(final_door, kv("finalDoor"), "{line}");
                    game.world.shutdown();
                    checked += 1;
                }
                "variant" => {
                    let kind = format!("minecraft:{}", parts[1]);
                    let baby = kv("baby") == "true";
                    let req = kv("req") == "true";
                    let want_saved = kv("saved") == "true";
                    let want_id: i32 = kv("id").parse().unwrap();
                    let want_first: i32 = kv("firstCrack").parse().unwrap();
                    let want_break: i32 = kv("breakTick").parse().unwrap();
                    let (_dir, mut game) = setup_room("minecraft:oak_door", false);
                    join_probe(&mut game, [12.5, 80.0, 8.5]);
                    let (out, mut packets) = crate::net::play_channel();
                    game.players[0].out = out;
                    game.players[0].game_mode = GameMode::Survival;
                    if (game.next_entity_id & 1) != (want_id & 1) {
                        game.next_entity_id += 1;
                    }
                    let mob = game
                        .summon(
                            &kind,
                            [9.2, 80.0, 8.5],
                            Compound::new()
                                .with("CanBreakDoors", req)
                                .with("IsBaby", baby),
                        )
                        .unwrap();
                    let mob_ref = game.entities.mob(mob);
                    let mob_id = mob_ref.id;
                    assert_eq!(mob_ref.flags.breaks_doors(), want_saved, "{line}");
                    if mob_ref.ty.hooks.breaks_doors {
                        let saved = StoredEntity::Mob(mob_ref.clone()).into_nbt().unwrap();
                        assert_eq!(
                            saved.bool("CanBreakDoors") == Some(true),
                            want_saved,
                            "{line}"
                        );
                    }
                    let player_id = game.players[0].entity_id;
                    let player_uuid = game.players[0].uuid.as_u128();
                    let now = game.world.game_time();
                    let mob_mut = game.entities.mob_mut(mob);
                    mob_mut.goal_target = player_id;
                    if mob_mut.ty.hooks.neutral.is_some() {
                        crate::entity::mob::set_anger(mob_mut, Some(player_uuid), now + 600);
                    }
                    game.rng = crate::rng::Rng::seeded(1);
                    let upper = BlockPos::new(10, 81, 8);
                    let lower = BlockPos::new(10, 80, 8);
                    let mut first_crack = None;
                    let mut broke_at = None;
                    let crack0 = encode(&BlockDestruction {
                        breaker_id: mob_id,
                        pos: upper,
                        progress: 0,
                    });
                    for tick in 1..=280 {
                        game.world.tick();
                        game.tick_entities();
                        game.sweep_entities();
                        for pkt in std::iter::from_fn(|| packets.try_recv().ok()) {
                            if first_crack.is_none() && pkt == crack0 {
                                first_crack = Some(tick);
                            }
                        }
                        if game.world.block(lower).data().is_air() {
                            broke_at = Some(tick);
                            break;
                        }
                    }
                    let got_first = first_crack.unwrap_or(-1);
                    let got_break = broke_at.unwrap_or(-1);
                    assert_eq!(
                        got_first, want_first,
                        "firstCrack {got_first} vs vanilla {want_first}: {line}"
                    );
                    assert_eq!(
                        got_break, want_break,
                        "breakTick {got_break} vs vanilla {want_break}: {line}"
                    );
                    if want_break >= 0 {
                        assert_eq!(got_break - got_first, 239, "{line}");
                    }
                    game.world.shutdown();
                    checked += 1;
                }
                "hold" => {
                    let x: f64 = kv("x").parse().unwrap();
                    let want_id: i32 = kv("id").parse().unwrap();
                    let want_abort = kv("lastProg") == "-1";
                    let (_dir, mut game) = setup_room("minecraft:oak_door", false);
                    join_probe(&mut game, [8.5, 84.0, 13.5]);
                    let (out, mut packets) = crate::net::play_channel();
                    game.players[0].out = out;
                    game.players[0].game_mode = GameMode::Creative;
                    if (game.next_entity_id & 1) != (want_id & 1) {
                        game.next_entity_id += 1;
                    }
                    let zombie = game
                        .summon(
                            "minecraft:zombie",
                            [9.2, 80.0, 8.5],
                            Compound::new().with("CanBreakDoors", true),
                        )
                        .unwrap();
                    game.rng = crate::rng::Rng::seeded(42);
                    let zombie_id = game.entities.mob(zombie).id;
                    let upper = BlockPos::new(10, 81, 8);
                    game.entities.door_breaks.insert(
                        zombie_id,
                        DoorBreak {
                            pos: upper,
                            ticks: 25,
                            last_progress: 1,
                        },
                    );
                    let before = game.entities.mob(zombie).pos;
                    game.entities.mob_mut(zombie).pos = [x, 80.0, 8.5];
                    game.entities.refile(zombie, before);
                    game.tick_door_break(zombie);
                    let cleared = std::iter::from_fn(|| packets.try_recv().ok()).any(|pkt| {
                        pkt == encode(&BlockDestruction {
                            breaker_id: zombie_id,
                            pos: upper,
                            progress: u8::MAX,
                        })
                    });
                    assert_eq!(cleared, want_abort, "{line}");
                    game.world.shutdown();
                    checked += 1;
                }
                _ => {}
            }
        }
        assert!(
            checked >= 40,
            "expected >= 40 door probe checks, ran {checked}"
        );
    }

    #[test]
    fn iron_door_refused_even_when_path_passes_through_it() {
        let (_dir, mut game) = setup_room("minecraft:iron_door", true);
        let zombie = game
            .summon(
                "minecraft:zombie",
                [9.2, 80.0, 8.5],
                Compound::new().with("CanBreakDoors", true),
            )
            .unwrap();
        game.entities.mob_mut(zombie).on_ground = true;
        let planned = {
            let world = &game.world;
            let pathfinder = &mut game.pathfinder;
            let rng = &mut game.rng;
            game.entities
                .mob_mut(zombie)
                .move_to(world, pathfinder, BlockPos::new(12, 80, 8), rng)
        };
        assert!(planned, "zombie should plan through an open iron door");
        // Close the iron door while the planned path still runs through it.
        for y in [80, 81] {
            let pos = BlockPos::new(10, y, 8);
            let closed = game.world.block(pos).with(property::OPEN, false).unwrap();
            game.world.set_block(pos, closed);
        }
        assert_eq!(
            game.find_breakable_door(game.entities.mob(zombie)),
            None,
            "door rule itself must refuse closed iron doors"
        );
        game.entities.mob_mut(zombie).set_horizontal_collision(true);
        game.tick_door_break(zombie);
        let id = game.entities.mob(zombie).id;
        assert!(
            !game.entities.door_breaks.contains_key(&id),
            "closed iron door must not enter door_breaks"
        );
        // Sanity check: swapping to a closed oak door with the same path is accepted.
        let oak_lower = block::OAK_DOOR
            .with(property::FACING, Direction::East)
            .unwrap()
            .with(property::OPEN, false)
            .unwrap()
            .with(property::DOUBLE_BLOCK_HALF, TallHalf::Lower)
            .unwrap();
        let oak_upper = oak_lower
            .with(property::DOUBLE_BLOCK_HALF, TallHalf::Upper)
            .unwrap();
        game.world.set_block(BlockPos::new(10, 80, 8), oak_lower);
        game.world.set_block(BlockPos::new(10, 81, 8), oak_upper);
        assert_eq!(
            game.find_breakable_door(game.entities.mob(zombie)),
            Some(BlockPos::new(10, 81, 8))
        );
        game.world.shutdown();
    }
}
