use std::{collections::BTreeMap, path::Path};

use glowberry_anvil::{RuleValue, gamerules::find_rule};
use glowberry_data::packets::play::clientbound;
use glowberry_protocol::Reader;

use super::*;
use crate::{
    entity::mob::villager::Place,
    game::{
        entity_chunks::tests::{TestWorld, join_probe, load, open_game},
        portals::Travel,
        projectiles::HitSource,
    },
    net::OutboundReceiver,
    rng::Rng,
    world::Dimension,
};

mod raid_life;

const HOME: BlockPos = BlockPos::new(8, -60, 8);
const HERO: [f64; 3] = [10.5, -60., 8.5];

/// A flat world with one villager and its claimed bed.
fn village(radius: i32) -> (TestWorld, Game) {
    let dir =
        TestWorld(std::env::temp_dir().join(format!("glowberry-raid-{}", uuid::Uuid::new_v4())));
    let mut game = open_game(&dir.0);
    for x in -radius..=radius {
        for z in -radius..=radius {
            game.world.chunk(ChunkPos { x, z });
        }
    }
    for x in -radius..=radius {
        for z in -radius..=radius {
            load(&mut game, ChunkPos { x, z });
        }
    }
    game.rng = Rng::seeded(42);
    game.world.set_difficulty(Difficulty::Normal);
    claim(&mut game, HOME);
    (dir, game)
}

fn claim(game: &mut Game, bed: BlockPos) {
    game.world.set_block(bed, block::RED_BED);
    let id = game.next_entity_id;
    game.summon("minecraft:villager", [12.5, -60., 12.5], Default::default())
        .unwrap();
    let slot = game.entities.by_id(id).unwrap();
    let villager = game.entities.mob_mut(slot).villager_mut().unwrap();
    villager.memories.home = Some(Place {
        dimension: 0,
        pos: bed,
    });
}

fn abandon(game: &mut Game) {
    let slots: Vec<_> = game.entities.mob_slots().collect();
    for slot in slots {
        if let Some(villager) = game.entities.mob_mut(slot).villager_mut() {
            villager.memories.home = None;
        }
    }
}

/// Unloads the chunks that pass, and what stands in them. The rest of the
/// village stays, whoever is about.
fn unload(game: &mut Game, gone: impl Fn(ChunkPos) -> bool) {
    let nowhere = View {
        center: ChunkPos { x: 9999, z: 9999 },
        radius: 0,
    };
    let views: Vec<_> = game
        .players
        .iter_mut()
        .map(|player| std::mem::replace(&mut player.view, nowhere))
        .collect();
    let around = -10..=10;
    let around = around
        .clone()
        .flat_map(|x| around.clone().map(move |z| ChunkPos { x, z }));
    let travels = around
        .filter(|&pos| !gone(pos))
        .map(|pos| Travel::holding(game.dimension(), pos))
        .collect();
    let travels = std::mem::replace(&mut game.travels, travels);
    game.unload_chunks();
    game.travels = travels;
    for (player, view) in game.players.iter_mut().zip(views) {
        player.view = view;
    }
}

/// Every chunk a raid at home or one of its raiders could be in.
fn reload(game: &mut Game) {
    for x in -9..=9 {
        for z in -9..=9 {
            game.world.chunk(ChunkPos { x, z });
        }
    }
    for x in -9..=9 {
        for z in -9..=9 {
            load(game, ChunkPos { x, z });
        }
    }
}

fn tick(game: &mut Game, ticks: i32) {
    for _ in 0..ticks {
        game.tick_raids();
    }
}

/// Runs a raid to its next wave.
fn field(game: &mut Game) {
    let wave = game.world.raids.list[0].wave;
    let mut left = 700;
    while game.world.raids.list[0].wave == wave {
        left -= 1;
        assert!(left > 0, "no wave");
        game.tick_raids();
    }
}

fn restart_raids(game: &mut Game) {
    game.tick_raids();
    let saved = game.world.raids.snapshot().unwrap();
    game.world.raids = Raids::decode(&saved);
}

fn raiders(game: &Game) -> Vec<Slot> {
    game.entities
        .mob_slots()
        .filter(|&slot| {
            let mob = game.entities.mob(slot);
            mob.health > 0. && illager::raid(mob).is_some()
        })
        .collect()
}

fn clear_raiders(game: &mut Game) {
    game.entities.remove_where(|entities, slot| {
        slot.is_mob() && illager::raid(entities.mob(slot)).is_some()
    });
}

fn slay(game: &mut Game, slot: Slot, player: Option<usize>) {
    let cause = player.map(|index| (game.players[index].entity_id, game.players[index].position));
    let source = if cause.is_some() {
        "minecraft:player_attack"
    } else {
        "minecraft:generic_kill"
    };
    game.damage_mob_from(slot, 100_000., source, HitSource::melee(cause), 0, true);
    assert!(game.entities.mob(slot).health <= 0.);
}

fn traces(scene: &str, expected: usize) -> Vec<String> {
    fn search(dir: &Path, file: &str, found: &mut Vec<String>) {
        let entries = std::fs::read_dir(dir).unwrap_or_else(|e| {
            crate::checks::incomplete_recording(&format!("unreadable {dir:?}: {e}"))
        });
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                search(&path, file, found);
            } else if path.file_name().is_some_and(|name| name == file) {
                found.push(crate::checks::read_recording(&path));
            }
        }
    }
    let mut found = Vec::new();
    if let Some(dir) = std::env::var_os("GLOWBERRY_RAID_TRACE") {
        search(Path::new(&dir), &format!("{scene}.txt"), &mut found);
        if found.len() != expected {
            crate::checks::incomplete_recording(&format!(
                "expected {expected} {scene}.txt file(s), found {}",
                found.len()
            ));
        }
    }
    found
}

/// A raid as the probe prints it, without its id and its heroes' names.
fn row(raid: Option<&Raid>) -> String {
    let Some(raid) = raid else {
        return "{}".into();
    };
    let nbt = raid.encode();
    let int = |key| nbt.int(key).unwrap();
    format!(
        "active:{}b,center:[I;{},{},{}],cooldown_ticks:{},group_count:{},groups_spawned:{},heroes:{},post_raid_ticks:{},raid_omen_level:{},started:{}b,status:\"{}\",ticks_active:{}L,total_health:{:?}f",
        i32::from(raid.active),
        raid.centre.x,
        raid.centre.y,
        raid.centre.z,
        int("cooldown_ticks"),
        int("group_count"),
        int("groups_spawned"),
        raid.heroes.len(),
        int("post_raid_ticks"),
        int("raid_omen_level"),
        i32::from(raid.started),
        nbt.str("status").unwrap(),
        raid.ticks,
        raid.total_health,
    )
}

fn recorded_row(row: &str) -> String {
    if row == "{}" {
        return row.into();
    }
    let row = &row[1..row.len() - 1];
    let start = row.find("heroes_of_the_village:").unwrap();
    let end = row.find(",id:").unwrap();
    let heroes = row[start..end].matches("[I;").count();
    let rest = &row[end + 4..];
    format!(
        "{}heroes:{heroes}{}",
        &row[..start],
        &rest[rest.find(',').unwrap()..]
    )
}

/// The probe's view of a raid: its saved row whenever more than a clock
/// changes, and each player's bar without its steady climb.
struct Watch {
    game: Game,
    _dir: TestWorld,
    clients: Vec<(String, OutboundReceiver, Option<f32>)>,
    shown: String,
    tick: i64,
    lines: Vec<String>,
}

impl Watch {
    fn new(difficulty: Difficulty, omen: i32) -> Self {
        let (dir, mut game) = village(11);
        game.world.set_difficulty(difficulty);
        let mut watch = Self {
            game,
            _dir: dir,
            clients: Vec::new(),
            shown: String::new(),
            tick: 0,
            lines: Vec::new(),
        };
        watch.join("Hero", HERO);
        watch.game.call_raid(0, omen);
        watch
    }

    fn join(&mut self, name: &str, at: [f64; 3]) {
        let packets = join_probe(&mut self.game, at);
        self.clients.push((name.into(), packets, None));
    }

    fn raid(&self) -> Option<&Raid> {
        self.game.world.raids.list.first()
    }

    fn look(&mut self) {
        let row = row(self.raid());
        let plain = |value: i32| i32::from(value != 0);
        let steady = self.raid().map_or_else(String::new, |raid| {
            format!(
                "{:?}{}{}{}{}{}{}{}{}{}",
                raid.status,
                raid.active,
                raid.started,
                raid.centre.packed(),
                raid.omen,
                raid.wave,
                raid.heroes.len(),
                raid.total_health,
                plain(raid.countdown),
                plain(raid.quiet),
            )
        });
        if steady != self.shown {
            self.lines.push(format!("raid {} {row}", self.tick));
            self.shown = steady;
        }
        for (name, packets, last) in &mut self.clients {
            while let Ok(body) = packets.try_recv() {
                let Some(event) = bar_event(&body) else {
                    continue;
                };
                if let Some(value) = event.strip_prefix("bar=") {
                    let value: f32 = value.parse().unwrap();
                    let steady = last.is_some_and(|last| (value - last - 1. / 300.).abs() < 1e-5);
                    *last = Some(value);
                    if steady {
                        continue;
                    }
                }
                self.lines
                    .push(format!("event {} {name} {event}", self.tick));
            }
        }
    }

    fn run(&mut self, ticks: i32) {
        for _ in 0..ticks {
            self.tick += 1;
            self.game.tick_raids();
            self.look();
        }
    }

    /// Runs to the next wave and swaps its raiders for as many as the
    /// recording had, since each wave draws its own.
    fn wave(&mut self, recorded: &str) {
        let before = self.raid().unwrap().wave;
        let mut left = 400;
        while self.raid().unwrap().wave == before {
            left -= 1;
            assert!(left > 0, "no wave");
            self.run(1);
        }
        let row = self
            .lines
            .iter()
            .rposition(|line| line.starts_with("raid "))
            .unwrap();
        let total: f32 = value(recorded, "total_health:").parse().unwrap();
        let mut kinds = BTreeMap::new();
        kinds.insert(illager::PILLAGER, (total / 24.) as usize);
        self.compose(&kinds);
        self.lines[row] = format!("raid {} {}", self.tick, super::tests::row(self.raid()));
    }

    fn compose(&mut self, kinds: &BTreeMap<&str, usize>) {
        for slot in raiders(&self.game) {
            self.game.entities.remove_where(|_, other| other == slot);
        }
        let mut raid = self.game.world.raids.list.remove(0);
        raid.members.clear();
        raid.total_health = 0.;
        for kind in Kind::ALL {
            for _ in 0..kinds.get(kind.name()).copied().unwrap_or(0) {
                self.game.spawn_raider(&mut raid, kind, HOME).unwrap();
            }
        }
        self.game.world.raids.list.insert(0, raid);
        // Only the totals changed, which the next look must not report.
        let lines = self.lines.len();
        self.look();
        self.lines.truncate(lines);
    }

    fn slay_all(&mut self) {
        for slot in raiders(&self.game) {
            slay(&mut self.game, slot, Some(0));
        }
    }
}

fn value<'a>(row: &'a str, key: &str) -> &'a str {
    let start = row.find(key).unwrap() + key.len();
    row[start..].split([',', '}', 'f']).next().unwrap()
}

fn bar_event(body: &[u8]) -> Option<String> {
    let mut packet = Reader::new(body);
    if packet.varint().unwrap() != clientbound::BOSS_EVENT {
        return None;
    }
    let body = &body[body.len() - packet.remaining()..][16..];
    let title = |rest: &[u8]| {
        [
            (Title::Plain, "event.minecraft.raid"),
            (
                Title::Remaining(1),
                "event.minecraft.raid|'_-_'|event.minecraft.raid.raiders_remaining[1]",
            ),
            (
                Title::Remaining(2),
                "event.minecraft.raid|'_-_'|event.minecraft.raid.raiders_remaining[2]",
            ),
            (Title::Victory, "event.minecraft.raid.victory.full"),
            (Title::Defeat, "event.minecraft.raid.defeat.full"),
        ]
        .into_iter()
        .find_map(|(title, name)| {
            let mut expected = bytes::BytesMut::new();
            title_text(title).to_nbt().write_network(&mut expected);
            rest.strip_prefix(&expected[..])
                .map(|rest| (name, rest.to_vec()))
        })
        .expect("a known title")
    };
    let float = |bytes: &[u8]| f32::from_be_bytes(bytes[..4].try_into().unwrap());
    Some(match body[0] {
        0 => {
            let (name, rest) = title(&body[1..]);
            assert_eq!(rest[4..], [2, 2, 0]);
            format!(
                "bar+{name}:{:?}:RED:NOTCHED_10:falsefalsefalse",
                float(&rest)
            )
        }
        1 => "bar-".into(),
        2 => format!("bar={:?}", float(&body[1..])),
        3 => format!("bar~{}", title(&body[1..]).0),
        action => panic!("bar action {action}"),
    })
}

/// The recording's rows and bar events, in order.
fn expected<'a>(lines: impl Iterator<Item = &'a str>) -> Vec<String> {
    lines
        .filter_map(|line| {
            let fields: Vec<_> = line.splitn(4, ' ').collect();
            match fields[..] {
                ["raid", tick, _] | ["raid", tick, _, _] => Some(format!(
                    "raid {tick} {}",
                    recorded_row(line.splitn(3, ' ').nth(2).unwrap())
                )),
                ["event", _, _, what] if what.starts_with("bar") => Some(line.to_string()),
                _ => None,
            }
        })
        .collect()
}

#[track_caller]
fn compare(name: &str, ours: &[String], vanilla: &[String]) {
    for (index, (ours, vanilla)) in ours.iter().zip(vanilla).enumerate() {
        assert_eq!(ours, vanilla, "{name}, line {index}");
    }
    assert_eq!(
        ours.len(),
        vanilla.len(),
        "{name}: {:?} against {:?}",
        ours.last(),
        vanilla.last()
    );
}

#[test]
fn whole_raids_match_vanilla() {
    for trace in traces("timeline", 3) {
        let first = trace
            .lines()
            .find(|line| line.starts_with("raid "))
            .unwrap_or_else(|| crate::checks::incomplete_recording("no raid row in timeline.txt"));
        let difficulty = match value(first, "group_count:") {
            "3" => Difficulty::Easy,
            "5" => Difficulty::Normal,
            _ => Difficulty::Hard,
        };
        let omen = value(first, "raid_omen_level:").parse().unwrap();
        let mut watch = Watch::new(difficulty, omen);
        for away in [60, 90, 95, 97, 110, 130] {
            watch.join(&format!("At{away}"), [8.5 + f64::from(away), -60., 8.5]);
        }
        let expected = expected(trace.lines());
        watch.look();
        let mut lines = trace.lines().peekable();
        let last: i64 = expected
            .last()
            .and_then(|line| line.split(' ').nth(1))
            .unwrap()
            .parse()
            .unwrap();
        while watch.tick < last {
            watch.run(1);
            while let Some(line) = lines.peek() {
                let fields: Vec<_> = line.splitn(4, ' ').collect();
                let [action @ ("member" | "slay"), tick, kind, ..] = fields[..] else {
                    lines.next();
                    continue;
                };
                if tick.parse::<i64>().unwrap() != watch.tick {
                    break;
                }
                let kind = format!("minecraft:{kind}");
                if action == "slay" {
                    let slot = raiders(&watch.game)
                        .into_iter()
                        .find(|&slot| watch.game.entities.mob(slot).type_id.name() == kind)
                        .unwrap();
                    slay(&mut watch.game, slot, Some(0));
                    lines.next();
                    continue;
                }
                let mut kinds = BTreeMap::new();
                while let Some(line) = lines.next_if(|line| line.starts_with("member ")) {
                    let kind = line.split(' ').nth(2).unwrap();
                    let kind = Kind::ALL
                        .into_iter()
                        .find(|k| k.name().ends_with(kind))
                        .unwrap();
                    *kinds.entry(kind.name()).or_default() += 1;
                }
                let row = watch
                    .lines
                    .iter()
                    .rposition(|line| line.starts_with("raid "))
                    .unwrap();
                watch.compose(&kinds);
                watch.lines[row] =
                    format!("raid {} {}", watch.tick, super::tests::row(watch.raid()));
            }
        }
        compare(&format!("{difficulty:?} {omen}"), &watch.lines, &expected);
        let hero = &watch.game.players[0];
        let effects = trace
            .lines()
            .find(|line| line.starts_with("effects "))
            .unwrap();
        assert!(
            effects.contains(&format!("hero_of_the_village:{}:", omen - 1)),
            "{effects}"
        );
        assert_eq!(
            i32::from(hero.effects.level("minecraft:hero_of_the_village")),
            omen
        );
        assert!(effects.ends_with("win=1 trigger=1"));
    }
}

#[test]
fn raids_end_as_vanillas_do() {
    let peaceful = |watch: &mut Watch| watch.game.world.set_difficulty(Difficulty::Peaceful);
    for trace in traces("endings", 2) {
        let mut checked = 0;
        for plot in trace.split("plot ").skip(1) {
            checked += 1;
            let name = plot.lines().next().unwrap();
            let expected = expected(plot.lines());
            // Each wave's raiders, all of one health in these plots.
            let waves: Vec<_> = expected
                .iter()
                .filter(|line| {
                    line.starts_with("raid ")
                        && !line.contains("groups_spawned:0")
                        && line.contains("ongoing")
                })
                .cloned()
                .collect();
            let mut watch = Watch::new(Difficulty::Normal, 1);
            watch.look();
            match name {
                "early-loss" => {
                    watch.run(50);
                    abandon(&mut watch.game);
                    watch.run(50);
                }
                "loss" => {
                    watch.wave(&waves[0]);
                    watch.run(50);
                    abandon(&mut watch.game);
                    watch.run(700);
                }
                "loss-later" => {
                    watch.wave(&waves[0]);
                    watch.slay_all();
                    watch.run(50);
                    abandon(&mut watch.game);
                    watch.run(700);
                }
                "peaceful" => {
                    watch.wave(&waves[0]);
                    watch.run(30);
                    peaceful(&mut watch);
                    watch.run(50);
                }
                "peaceful-early" => {
                    watch.run(50);
                    peaceful(&mut watch);
                    watch.run(50);
                }
                "rule" => {
                    watch.wave(&waves[0]);
                    watch.run(30);
                    allow_raids(&mut watch.game, false);
                    watch.run(50);
                }
                "names" => {
                    watch.wave(&waves[0]);
                    while raiders(&watch.game).len() > 4 {
                        let last = *raiders(&watch.game).last().unwrap();
                        slay(&mut watch.game, last, Some(0));
                    }
                    for _ in 0..4 {
                        watch.run(45);
                        let last = *raiders(&watch.game).last().unwrap();
                        slay(&mut watch.game, last, Some(0));
                    }
                    watch.run(45);
                }
                "health" => {
                    watch.wave(&waves[0]);
                    watch.run(10);
                    let hurt = raiders(&watch.game)[0];
                    for health in [10., 24.] {
                        watch.game.entities.mob_mut(hurt).health = health;
                        watch.run(45);
                    }
                    let hero = &watch.game.players[0];
                    let source = HitSource::melee(Some((hero.entity_id, hero.position)));
                    watch.game.damage_mob_from(
                        hurt,
                        5.,
                        "minecraft:player_attack",
                        source,
                        0,
                        false,
                    );
                    watch.run(45);
                    watch.game.entities.remove_where(|_, other| other == hurt);
                    watch.run(45);
                    let other = raiders(&watch.game)[0];
                    slay(&mut watch.game, other, None);
                    watch.run(45);
                }
                "unload" | "unload-near" | "unload-wave" | "unload-apart" => {
                    let east = |z| [98.5, -60., z];
                    if name != "unload" {
                        watch.game.players[0].position = east(8.5);
                    }
                    watch.join("Other", east(12.5));
                    if name == "unload-wave" {
                        watch.wave(&waves[0]);
                    }
                    while watch.raid().unwrap().ticks < 40 || watch.raid().unwrap().ticks % 20 != 1
                    {
                        watch.run(1);
                    }
                    if name == "unload" {
                        watch.game.players[0].position = [2000.5, -60., 8.5];
                    }
                    let home = ChunkPos { x: 0, z: 0 };
                    unload(&mut watch.game, |pos| pos == home);
                    watch.run(100);
                    if name == "unload-apart" {
                        watch.game.players[0].position = [2000.5, -60., 8.5];
                        watch.join("Late", east(4.5));
                    }
                    watch.run(100);
                    load(&mut watch.game, home);
                    if name == "unload" {
                        watch.game.players[0].position = HERO;
                    }
                    watch.run(200);
                }
                _ => continue,
            }
            compare(name, &watch.lines, &expected);
        }
        if checked == 0 {
            crate::checks::incomplete_recording("no ending plots in endings.txt");
        }
    }
}

fn allow_raids(game: &mut Game, on: bool) {
    game.world
        .set_game_rule(find_rule("raids").unwrap(), RuleValue::Bool(on));
}

fn omen(level: u8) -> Effect {
    Effect::new(EffectId::named(BAD_OMEN).unwrap(), 6000, level, true)
}

#[test]
fn raid_omen_counts_down_as_bad_omen_clears() {
    let (_dir, mut game) = village(0);
    let _client = join_probe(&mut game, HERO);
    game.add_effect(Living::Player(0), omen(0));
    for (bad, left) in [(1, 600), (0, 599), (0, 598)] {
        game.tick_player_effects(0);
        let effects = &game.players[0].effects;
        assert_eq!(effects.level(BAD_OMEN), bad);
        assert_eq!(
            effects
                .iter()
                .find(|e| e.id.name() == RAID_OMEN)
                .unwrap()
                .duration,
            left
        );
    }
    // A stronger dose during the countdown replaces it before the same tick ages it.
    game.add_effect(Living::Player(0), omen(2));
    game.tick_player_effects(0);
    let effects = &game.players[0].effects;
    assert_eq!(effects.level(RAID_OMEN), 3);
    assert_eq!(effects.iter().next().unwrap().duration, 599);
}

#[test]
fn omens_match_vanilla() {
    let mut checked = 0;
    for trace in traces("omens", 1) {
        let mut first = None;
        for plot in trace.split("plot ").skip(1) {
            let name = plot.lines().next().unwrap();
            let at = match name {
                "plain" | "amplified" | "unclaimed" | "spectator" | "creative" | "adventure"
                | "peaceful" | "rule" | "milk-raid" | "leave-village" | "peaceful-late"
                | "rule-late" | "spectator-late" | "both" | "lost-village" => HERO,
                "outside" => [104.5, -60., 8.5],
                "edge" => [63.5, -60., 40.5],
                _ => continue,
            };
            let expected: Vec<_> = plot
                .lines()
                .filter_map(|line| {
                    let (what, rest) = line.split_once(' ')?;
                    let (tick, rest) = rest.split_once(' ')?;
                    match what {
                        "effects" => Some(format!("{tick} {rest}")),
                        "raid" => {
                            let raid = rest.strip_prefix('[')?.split(']').next()?;
                            Some(format!(
                                "{tick} [{}] {}",
                                raid.split("[I;").nth(1)?,
                                value(rest, "raid_omen_level:"),
                            ))
                        }
                        _ => None,
                    }
                })
                .collect();

            let (_dir, mut game) = village(8);
            let _client = join_probe(&mut game, at);
            if name == "unclaimed" {
                abandon(&mut game);
            }
            game.players[0].game_mode = match name {
                "spectator" => GameMode::Spectator,
                "creative" => GameMode::Creative,
                "adventure" => GameMode::Adventure,
                _ => GameMode::Survival,
            };
            match name {
                "peaceful" => game.world.set_difficulty(Difficulty::Peaceful),
                "rule" => allow_raids(&mut game, false),
                _ => (),
            }
            let level = if name == "amplified" { 3 } else { 0 };
            game.add_effect(Living::Player(0), omen(level));
            let mut ours = Vec::new();
            let mut shown = String::new();
            for tick in 1..=640 {
                if tick == 100 {
                    match name {
                        "milk-raid" => {
                            game.clear_effects(Living::Player(0), None);
                        }
                        "leave-village" => game.players[0].position = [120.5, -60., 8.5],
                        "peaceful-late" => game.world.set_difficulty(Difficulty::Peaceful),
                        "rule-late" => allow_raids(&mut game, false),
                        "spectator-late" => game.players[0].game_mode = GameMode::Spectator,
                        "both" => {
                            game.add_effect(Living::Player(0), omen(2));
                        }
                        "lost-village" => abandon(&mut game),
                        _ => (),
                    }
                }
                game.tick_raids();
                game.tick_player_effects(0);
                // Vanilla walks effects in hash order, which differs from one run
                // to the next. The tick Bad Omen turns into a countdown, that
                // countdown runs or waits, so go on from the recorded number.
                if tick == 2 || name == "both" && tick == 100 {
                    let mut effects = game.players[0].effects.iter();
                    let omen = effects.find(|omen| omen.id.name() == RAID_OMEN).cloned();
                    drop(effects);
                    if let Some(mut omen) = omen {
                        assert_eq!(omen.duration, 599, "{name} {tick}");
                        let kept = format!("{tick} [raid_omen:{}:600]", omen.amplifier);
                        let waits = expected.contains(&kept);
                        omen.duration += i32::from(waits);
                        game.players[0].effects.add(0, omen);
                        // The order lasts as long as the run.
                        if tick == 2 {
                            assert_eq!(*first.get_or_insert(waits), waits, "{name}");
                        }
                    }
                }
                let mut held: Vec<_> = game.players[0]
                    .effects
                    .iter()
                    .map(|effect| {
                        let name = effect.id.name().strip_prefix("minecraft:").unwrap();
                        (format!("{name}:{}", effect.amplifier), effect.duration)
                    })
                    .collect();
                held.sort();
                let now = format!(
                    "{:?}",
                    held.iter().map(|(name, _)| name).collect::<Vec<_>>()
                );
                if now != shown {
                    let held: Vec<_> = held
                        .iter()
                        .map(|(name, left)| format!("{name}:{left}"))
                        .collect();
                    ours.push(format!("{tick} [{}]", held.join(",")));
                    shown = now;
                }
                if let Some(raid) = game.world.raids.list.first() {
                    let BlockPos { x, y, z } = raid.centre;
                    let row = format!("[{x},{y},{z}] {}", raid.omen);
                    ours.push(format!("{tick} {row}"));
                    ours.push(format!("{} {row}", tick + 1));
                    break;
                }
            }
            compare(name, &ours, &expected);
            checked += 1;
        }
    }
    if std::env::var_os("GLOWBERRY_RAID_TRACE").is_some() && checked == 0 {
        crate::checks::incomplete_recording("no omen plots in recording");
    }
}

#[test]
fn centres_match_vanilla() {
    let numbers = |list: &str| -> Vec<i32> {
        list.trim_matches(|c| "[]I;".contains(c))
            .split(',')
            .map(|n| n.parse().unwrap())
            .collect()
    };
    for trace in traces("centres", 1) {
        let (_dir, mut game) = village(9);
        let _client = join_probe(&mut game, HERO);
        let mut checked = 0;
        for line in trace.lines() {
            abandon(&mut game);
            game.entities.remove_where(|_, _| true);
            game.world.raids = Raids::default();
            let fields: Vec<_> = line.splitn(5, ' ').collect();
            match fields[..] {
                ["centre", _, sites, centre] => {
                    checked += 1;
                    let sites = numbers(sites);
                    for site in sites.chunks(3) {
                        claim(&mut game, BlockPos::new(site[0], site[1], site[2]));
                    }
                    game.players[0].position =
                        [f64::from(sites[0]) + 0.5, -60., f64::from(sites[2]) + 0.5];
                    game.call_raid(0, 1);
                    let at = game.world.raids.list[0].centre;
                    assert_eq!(vec![at.x, at.y, at.z], numbers(centre), "{line}");
                }
                ["move", away, axis, _, trail] => {
                    let away: i32 = away.parse().unwrap();
                    let axis = numbers(axis);
                    claim(&mut game, HOME);
                    game.players[0].position = [8.5, -60., 8.5];
                    game.call_raid(0, 1);
                    abandon(&mut game);
                    claim(
                        &mut game,
                        BlockPos::new(8 + away * axis[0], -60, 8 + away * axis[1]),
                    );
                    let mut ours = Vec::<String>::new();
                    for tick in 0..25 {
                        game.tick_raids();
                        let now = game
                            .world
                            .raids
                            .list
                            .first()
                            .map_or("gonenull".into(), |raid| {
                                let BlockPos { x, y, z } = raid.centre;
                                let nbt = raid.encode();
                                format!("{}[I;{x},{y},{z}]", nbt.str("status").unwrap())
                            });
                        if ours.last().is_none_or(|last| !last.ends_with(&now)) {
                            ours.push(format!("{tick}:{now}"));
                        }
                    }
                    assert_eq!(format!("[{}]", ours.join(",")), trail, "{line}");
                }
                _ => panic!("{line}"),
            }
        }
        if checked == 0 {
            crate::checks::incomplete_recording("no centre rows in centres.txt");
        }
    }
}

/// How often each outcome came up in a number of waves.
#[derive(Default)]
struct Tally {
    waves: f64,
    seen: BTreeMap<String, f64>,
}

impl Tally {
    fn add(&mut self, what: String) {
        *self.seen.entry(what).or_default() += 1.;
    }
}

type Tallies = BTreeMap<(String, i32), Tally>;

fn recorded_waves() -> Tallies {
    let mut tallies = Tallies::new();
    let files = traces("waves", 2);
    for trace in &files {
        for line in trace.lines() {
            let fields: Vec<_> = line.split(' ').collect();
            let [what, setting, wave, ref rest @ ..] = fields[..] else {
                continue;
            };
            // The late settings only change the odds of enchantments the
            // chunk's difficulty adds, which patrols cover.
            if setting.ends_with("late") {
                continue;
            }
            match what {
                "wave" => {
                    let wave = rest[0].split('/').next().unwrap().parse().unwrap();
                    let tally = tallies.entry((setting.into(), wave)).or_default();
                    tally.waves += 1.;
                    for kind in rest[1].trim_matches(['{', '}']).split(',') {
                        tally.add(kind.into());
                    }
                    for rider in rest[2]["riders=[".len()..].trim_end_matches(']').split(',') {
                        if !rider.is_empty() {
                            tally.add(rider.into());
                        }
                    }
                    tally.add(rest[3].into());
                }
                "gear" => {
                    let tally = tallies
                        .entry((setting.into(), wave.parse().unwrap()))
                        .or_default();
                    for raider in rest {
                        if raider.contains('/') {
                            tally.add(raider.replace("/white_banner", ""));
                        }
                    }
                }
                _ => (),
            }
        }
    }
    if !files.is_empty() && tallies.is_empty() {
        crate::checks::incomplete_recording("no wave rows in recording");
    }
    tallies
}

#[test]
fn waves_are_drawn_as_vanillas_are() {
    const SAMPLES: usize = 150;
    let bare = |name: &str| name.strip_prefix("minecraft:").unwrap_or(name).to_string();
    let recorded = recorded_waves();
    if recorded.is_empty() {
        return;
    }
    let (_dir, mut game) = village(1);
    for ((setting, wave), vanilla) in recorded {
        if vanilla.waves < 30. {
            continue;
        }
        let (difficulty, amplifier) = setting.split_once(':').unwrap();
        game.world.set_difficulty(match difficulty {
            "easy" => Difficulty::Easy,
            "normal" => Difficulty::Normal,
            _ => Difficulty::Hard,
        });
        let mut ours = Tally::default();
        for _ in 0..SAMPLES {
            let mut raid = Raid::new(1, HOME, waves(game.world.difficulty()));
            raid.omen = amplifier.parse::<i32>().unwrap() + 1;
            raid.wave = wave - 1;
            assert!(raid.more_waves(), "{setting} {wave}");
            game.spawn_wave(&mut raid, HOME);
            ours.waves += 1.;
            let mut kinds = BTreeMap::<String, usize>::new();
            for slot in raiders(&game) {
                let mob = game.entities.mob(slot);
                let kind = bare(mob.type_id.name());
                if illager::is_captain(mob) {
                    ours.add(format!("leaders=[{kind}]"));
                }
                if let Some(mount) = game.entities.links.vehicle(mob.id) {
                    let mount = game.entities.by_id(mount).unwrap();
                    let mount = bare(game.entities.mob(mount).type_id.name());
                    ours.add(format!("{kind}>{mount}"));
                }
                let held = mob.equipment("mainhand");
                if !held.is_empty() {
                    let mut gear = format!("{kind}/{}", bare(held.item().name()));
                    for enchantment in crate::enchantments::list(&held, false) {
                        let registry = SyncedRegistry::get("minecraft:enchantment").unwrap();
                        let name = registry.entries[enchantment.id as usize];
                        gear += &format!("+{}{}", bare(name), enchantment.level);
                    }
                    ours.add(gear);
                }
                *kinds.entry(kind).or_default() += 1;
            }
            for (kind, count) in kinds {
                ours.add(format!("{kind}={count}"));
            }
            game.entities.remove_where(|_, _| true);
        }
        for what in ours.seen.keys().chain(vanilla.seen.keys()) {
            let a = ours.seen.get(what).copied().unwrap_or(0.) / ours.waves;
            let b = vanilla.seen.get(what).copied().unwrap_or(0.) / vanilla.waves;
            let mean = (a * ours.waves + b * vanilla.waves) / (ours.waves + vanilla.waves);
            // Several of one kind can share a wave, so the mean can pass one.
            let spread = mean.max(mean * (6. - mean).max(0.)) / 1.5;
            let slack = 5. * (spread * (1. / ours.waves + 1. / vanilla.waves)).sqrt();
            assert!(
                (a - b).abs() <= slack,
                "{setting} wave {wave}: {what} {a:.3} a wave, vanilla {b:.3}"
            );
        }
    }
}

#[test]
fn a_saved_raid_keeps_its_raiders_over_a_restart() {
    let (dir, mut game) = village(9);
    let _client = join_probe(&mut game, HERO);
    game.call_raid(0, 2);
    while game.world.raids.list[0].wave == 0 {
        game.tick_raids();
    }
    let count = raiders(&game).len();
    let fallen = raiders(&game)[0];
    slay(&mut game, fallen, Some(0));
    game.tick_raids();
    let before = game.world.raids.list[0].encode();
    let saved = game.world.raids.snapshot().unwrap();

    // The file on its own, as a start finds it before the raiders are in.
    let raids = Raids::decode(&saved);
    assert_eq!(raids.list[0].encode(), before);
    game.world.raids = raids;
    let landed = raiders(&game)[0];
    let [x, _, z] = game.entities.mob(landed).pos;
    unload(&mut game, |pos| pos == ChunkPos::containing(x, z));
    assert!(raiders(&game).is_empty());
    tick(&mut game, 100);
    let raid = &game.world.raids.list[0];
    assert_eq!(
        (raid.wave, raid.status),
        (1, Status::Ongoing),
        "it waits for its raiders"
    );
    reload(&mut game);
    tick(&mut game, 60);
    let raid = &game.world.raids.list[0];
    assert_eq!(raid.members.len(), count - 1);
    assert_eq!((raid.wave, raid.quiet), (1, 0));
    let standing = (count - 1) as f32 / count as f32;
    assert!(
        (raid.bar.progress - standing).abs() < 1e-5,
        "the bar picks up where it was"
    );
    assert_eq!(raiders(&game).len(), count - 1);
    for slot in raiders(&game) {
        slay(&mut game, slot, Some(0));
    }
    for _ in 0..20 {
        game.tick_raids();
    }
    assert!(
        game.world.raids.list[0].countdown > 0,
        "the next wave is on its way"
    );
    drop(dir);
}

#[test]
fn a_raid_between_waves_waits_for_its_villagers_after_a_restart() {
    let (_dir, mut game) = village(1);
    let _client = join_probe(&mut game, HERO);
    game.call_raid(0, 1);
    for _ in 0..50 {
        game.tick_raids();
    }
    let saved = game.world.raids.snapshot().unwrap();
    game.world.raids = Raids::decode(&saved);
    abandon(&mut game);
    for _ in 0..100 {
        game.tick_raids();
    }
    let raid = &game.world.raids.list[0];
    assert_eq!((raid.status, raid.countdown), (Status::Ongoing, 250));
    claim(&mut game, HOME);
    game.tick_raids();
    assert_eq!(game.world.raids.list[0].countdown, 249);
    // One that nobody comes back for is still lost in the end.
    game.world.raids = Raids::decode(&saved);
    abandon(&mut game);
    for _ in 0..=COUNTDOWN {
        game.tick_raids();
    }
    assert!(game.world.raids.list.is_empty());
}

#[test]
fn waves_land_on_dry_ground_outside_the_village() {
    let (_dir, mut game) = village(9);
    let _client = join_probe(&mut game, HERO);
    // Water everywhere but a strip to the east.
    for x in -120..60 {
        for z in -120..136 {
            game.world.set_block(BlockPos::new(x, -61, z), block::WATER);
        }
    }
    for _ in 0..20 {
        game.world.raids = Raids::default();
        game.call_raid(0, 1);
        while game.world.raids.list[0].wave == 0 {
            game.tick_raids();
        }
        let raid = &game.world.raids.list[0];
        let sites = &raid.sites;
        for member in &raid.members {
            let slot = game.entities.by_id(member.id).unwrap();
            let at = block_at(game.entities.mob(slot).pos);
            assert!(at.x >= 60, "{at:?}");
            assert!(!in_village(sites, section(at)));
        }
        clear_raiders(&mut game);
    }
}

#[test]
fn a_world_without_a_raid_holds_nothing_for_one() {
    let (_dir, mut game) = village(1);
    let _client = join_probe(&mut game, HERO);
    game.tick_raids();
    game.tick_player_effects(0);
    assert_eq!(game.world.raids.list.capacity(), 0);
    game.call_raid(0, 1);
    game.tick_raids();
    allow_raids(&mut game, false);
    game.tick_raids();
    assert_eq!(game.world.raids.list.capacity(), 0);
}

#[test]
fn a_restart_holds_the_win_until_every_raider_is_back() {
    const FAR: ChunkPos = ChunkPos { x: 4, z: 4 };
    for back in [true, false] {
        let (_dir, mut game) = village(9);
        let _client = join_probe(&mut game, HERO);
        game.call_raid(0, 1);
        game.world.raids.list[0].waves = 1;
        field(&mut game);
        let fielded = raiders(&game);
        for (index, &slot) in fielded.iter().enumerate() {
            let at = if index == 0 { 20.5 } else { 72.5 };
            game.entities.put(slot, [at, -60., at]);
        }
        restart_raids(&mut game);
        unload(&mut game, |pos| pos == FAR);
        tick(&mut game, 40);

        // One is back, so the fight goes on with its bar up.
        let raid = &game.world.raids.list[0];
        assert_eq!((raid.members.len(), raid.bar.viewers.len()), (1, 1));
        let first = raiders(&game)[0];
        slay(&mut game, first, Some(0));
        tick(&mut game, 45);
        let raid = &game.world.raids.list[0];
        assert_eq!(raid.status, Status::Ongoing, "the others are still away");
        if back {
            load(&mut game, FAR);
            tick(&mut game, 45);
            let raid = &game.world.raids.list[0];
            assert_eq!(raid.status, Status::Ongoing);
            assert_eq!(raid.members.len(), fielded.len() - 1);
            for slot in raiders(&game) {
                slay(&mut game, slot, Some(0));
            }
            tick(&mut game, 45);
        } else {
            tick(&mut game, COUNTDOWN);
        }
        assert_eq!(game.world.raids.list[0].status, Status::Victory);
    }
}

#[test]
fn a_wave_never_lands_in_a_chunk_that_has_gone() {
    for left in [251, 2] {
        let (_dir, mut game) = village(9);
        let _client = join_probe(&mut game, HERO);
        game.call_raid(0, 1);
        while game.world.raids.list[0].countdown > left {
            game.tick_raids();
        }
        let gone = ChunkPos::of_block(game.world.raids.list[0].landing.unwrap());
        unload(&mut game, |pos| pos == gone);
        field(&mut game);
        assert!(!raiders(&game).is_empty());
        for slot in raiders(&game) {
            let mob = game.entities.mob(slot);
            assert_ne!(ChunkPos::containing(mob.pos[0], mob.pos[2]), gone);
            // One lost early is replaced on the usual ring, out of the village.
            let away = block_distance(block_at(mob.pos), HOME);
            assert!(left < 100 || away > 60 * 60, "{away}");
        }
    }
}

#[test]
fn waves_land_inside_the_world_border() {
    let (_dir, mut game) = village(9);
    let _client = join_probe(&mut game, HERO);
    let mut border = game.world.border();
    border.packet.center = [-181.5, 8.5];
    border.packet.size = 500.;
    border.packet.target = 500.;
    game.world.set_border(border);
    for _ in 0..40 {
        game.world.raids = Raids::default();
        game.call_raid(0, 1);
        field(&mut game);
        for slot in raiders(&game) {
            let at = game.entities.mob(slot).pos;
            assert!(at[0] < 69., "{at:?} is out of the world");
        }
        clear_raiders(&mut game);
    }
}

#[test]
fn a_village_that_unloads_takes_its_bar_along() {
    let mut watch = Watch::new(Difficulty::Normal, 1);
    let events = |watch: &Watch| -> Vec<String> {
        let events = watch.lines.iter().filter(|line| line.starts_with("event"));
        events.cloned().collect()
    };
    watch.run(41);
    watch.lines.clear();
    // Two villagers whose beds are a chunk either way of the centre.
    abandon(&mut watch.game);
    for (bed, x) in [(20, 20.5), (-12, -11.5)] {
        claim(&mut watch.game, BlockPos::new(bed, -60, 8));
        let villager = watch.game.entities.mob_slots().last().unwrap();
        watch.game.entities.put(villager, [x, -60., 8.5]);
    }
    watch.run(2);
    unload(&mut watch.game, |pos| pos.x.abs() <= 1 && pos.z == 0);
    watch.run(50);
    assert_eq!(events(&watch), ["event 44 Hero bar-"]);

    // The centre is back before the villagers are, which isn't a defeat.
    load(&mut watch.game, ChunkPos { x: 0, z: 0 });
    watch.run(1);
    assert!(events(&watch)[1].starts_with("event 94 Hero bar+event.minecraft.raid:0.14"));
    watch.run(30);
    assert_eq!(watch.raid().unwrap().status, Status::Ongoing);
    let left = watch.raid().unwrap().countdown;
    reload(&mut watch.game);
    watch.run(10);
    assert_eq!(watch.raid().unwrap().countdown, left - 10);
}

#[test]
fn a_raid_wakes_with_the_raiders_it_had() {
    let mut watch = Watch::new(Difficulty::Normal, 1);
    field(&mut watch.game);
    watch.compose(&BTreeMap::from([(illager::PILLAGER, 4)]));
    watch.run(21);
    let away = raiders(&watch.game)[0];
    watch.game.entities.put(away, [40.5, -60., 8.5]);
    let home = ChunkPos { x: 0, z: 0 };
    unload(&mut watch.game, |pos| pos == home);
    watch.run(50);
    watch.lines.clear();

    // Nobody has a bar to change until the village is back.
    slay(&mut watch.game, away, None);
    watch.run(50);
    assert_eq!(watch.lines, [""; 0]);
    load(&mut watch.game, home);
    watch.run(60);
    let events: Vec<_> = watch
        .lines
        .iter()
        .filter(|line| line.starts_with("event"))
        .collect();
    assert_eq!(events.len(), 1, "{events:?}");
    assert!(
        events[0].contains("bar+event.minecraft.raid:0.75"),
        "{events:?}"
    );
    let raid = watch.raid().unwrap();
    assert_eq!((raid.members.len(), raid.total_health), (3, 96.));
}

#[test]
fn a_raider_that_comes_and_goes_counts_once() {
    const FAR: ChunkPos = ChunkPos { x: 4, z: 4 };
    let (_dir, mut game) = village(9);
    let _client = join_probe(&mut game, HERO);
    game.call_raid(0, 1);
    field(&mut game);
    let fielded = raiders(&game);
    game.entities.put(fielded[0], [72.5, -60., 72.5]);
    let health = game.world.raids.list[0].total_health;
    for _ in 0..3 {
        unload(&mut game, |pos| pos == FAR);
        tick(&mut game, 25);
        let raid = &game.world.raids.list[0];
        assert_eq!(raid.members.len(), fielded.len() - 1);
        assert!(raid.total_health < health);
        load(&mut game, FAR);
        tick(&mut game, 25);
        let raid = &game.world.raids.list[0];
        assert_eq!(raid.members.len(), fielded.len());
        assert_eq!(raid.total_health, health);
    }
    let back = raiders(&game)
        .into_iter()
        .find(|&slot| game.entities.mob(slot).pos[0] > 64.)
        .unwrap();
    slay(&mut game, back, None);
    game.sweep_entities();
    tick(&mut game, 25);
    let raid = &game.world.raids.list[0];
    assert_eq!(raid.members.len(), fielded.len() - 1);
    assert_eq!(raid.total_health, health);
}

#[test]
fn unloading_the_village_over_and_over_only_delays_the_win() {
    let (_dir, mut game) = village(9);
    let _client = join_probe(&mut game, HERO);
    game.call_raid(0, 1);
    game.world.raids.list[0].waves = 1;
    field(&mut game);
    for slot in raiders(&game) {
        slay(&mut game, slot, Some(0));
    }
    // A chunk a raider could be in stays away throughout.
    unload(&mut game, |pos| pos == ChunkPos { x: 4, z: 4 });
    let home = ChunkPos { x: 0, z: 0 };
    let mut rounds = 0;
    while game.world.raids.list[0].status == Status::Ongoing {
        rounds += 1;
        assert!(rounds < 10, "still waiting");
        unload(&mut game, |pos| pos == home);
        tick(&mut game, 1);
        load(&mut game, home);
        tick(&mut game, 200);
    }
    assert_eq!(game.world.raids.list[0].status, Status::Victory);
    assert!(rounds > 1);
}

#[test]
fn a_wave_lands_inside_a_border_that_has_shrunk() {
    let (_dir, mut game) = village(9);
    let _client = join_probe(&mut game, HERO);
    game.call_raid(0, 1);
    while game.world.raids.list[0].landing.is_none() {
        game.tick_raids();
    }
    let mut border = game.world.border();
    border.packet.center = [8.5, 8.5];
    border.packet.size = 64.;
    border.packet.target = 64.;
    game.world.set_border(border);
    field(&mut game);
    let landed = raiders(&game);
    assert!(!landed.is_empty());
    for slot in landed {
        let at = game.entities.mob(slot).pos;
        assert!(at[0].abs() < 41. && at[2].abs() < 41., "{at:?}");
    }
}

#[test]
fn raiders_tour_the_beds_around_them() {
    let (_dir, mut game) = village(9);
    let _client = join_probe(&mut game, HERO);
    game.call_raid(0, 1);
    field(&mut game);
    // The second is out of reach from home.
    claim(&mut game, BlockPos::new(48, -60, 8));
    claim(&mut game, BlockPos::new(8 + 80, -60, 8));
    tick(&mut game, 21);
    let raider = raiders(&game)[0];
    game.entities.put(raider, [8.5, -60., 11.5]);
    let mut beds = std::collections::BTreeSet::new();
    for _ in 0..100 {
        let bed = game.raid_goal(raider).unwrap().feet;
        beds.insert(bed[0] as i32);
    }
    assert_eq!(beds.into_iter().collect::<Vec<_>>(), [8, 48]);
}

#[test]
fn tours_match_vanilla() {
    for trace in traces("tour", 2) {
        let spots = |key: &str| -> Vec<[i32; 2]> {
            trace
                .lines()
                .filter_map(|line| line.strip_prefix(key)?.split([' ', '@']).nth(1))
                .map(|spot| {
                    let (x, z) = spot.split_once(',').unwrap();
                    [x.parse().unwrap(), z.parse().unwrap()]
                })
                .collect()
        };
        let mut vanilla = spots("pick");
        if vanilla.is_empty() {
            crate::checks::incomplete_recording("no pick rows in tour.txt");
        }
        vanilla.sort();
        let (_dir, mut game) = village(9);
        let _client = join_probe(&mut game, HERO);
        game.call_raid(0, 1);
        field(&mut game);
        for [x, z] in spots("bed") {
            claim(&mut game, BlockPos::new(8 + x, -60, 8 + z));
        }
        tick(&mut game, 21);
        let [x, z] = spots("stand")[0];
        let raider = raiders(&game)[0];
        let mut ours = std::collections::BTreeSet::new();
        for _ in 0..200 {
            let at = [8.5 + f64::from(x), -60., 11.5 + f64::from(z)];
            game.entities.put(raider, at);
            let bed = game.raid_goal(raider).unwrap().feet;
            ours.insert([bed[0].floor() as i32 - 8, bed[2].floor() as i32 - 8]);
        }
        assert_eq!(ours.into_iter().collect::<Vec<_>>(), vanilla);
    }
}

#[test]
fn a_raid_only_looks_at_claims_when_it_matters() {
    let (_dir, mut game) = village(9);
    let _client = join_probe(&mut game, HERO);
    game.call_raid(0, 1);
    claim(&mut game, BlockPos::new(8, -60, 400));
    tick(&mut game, 2);
    assert_eq!(game.world.raids.list[0].sites, [HOME]);
    // The countdown has its landing spot, so a new claim can wait.
    claim(&mut game, BlockPos::new(20, -60, 8));
    tick(&mut game, 100);
    assert_eq!(game.world.raids.list[0].sites, [HOME]);
    field(&mut game);
    tick(&mut game, 20);
    assert_eq!(game.world.raids.list[0].sites.len(), 2);
}

#[test]
fn a_corrupt_raid_file_stays_within_bounds() {
    let (_dir, mut game) = village(9);
    let _client = join_probe(&mut game, HERO);
    for wild in [i32::MAX, i32::MIN] {
        let mut raid = Raid::new(2, HOME, 5).encode();
        for key in [
            "group_count",
            "groups_spawned",
            "raid_omen_level",
            "cooldown_ticks",
            "post_raid_ticks",
        ] {
            raid.insert(key, wild);
        }
        raid.insert("ticks_active", i64::from(wild) * i64::from(i32::MAX));
        raid.insert("total_health", f32::NAN);
        let mut lost = raid.clone();
        lost.insert("center", Tag::int_array([wild, wild, wild]));
        let data = glowberry_nbt::Compound::new()
            .with("next_id", wild)
            .with("tick", wild)
            .with("raids", vec![Tag::compound(raid), Tag::compound(lost)]);
        game.world.raids = Raids::decode(&data);
        for raid in &game.world.raids.list {
            assert!((0..=EXPIRY).contains(&raid.ticks));
            assert!((0..=COUNTDOWN).contains(&raid.countdown));
            assert!((0..=QUIET).contains(&raid.quiet));
            assert!((0..=MAX_OMEN).contains(&raid.omen));
            assert!((0..=7).contains(&raid.waves) && (0..=8).contains(&raid.wave));
            assert!(raid.total_health.is_finite());
        }
        assert_eq!(game.world.raids.near(HOME, RANGE), Some(0));
        assert!(game.world.raids.next_id() > 1);
        tick(&mut game, 400);
        clear_raiders(&mut game);
    }
}

#[test]
fn a_raider_is_free_to_go_once_its_raid_is_over() {
    let (_dir, mut game) = village(9);
    let _client = join_probe(&mut game, HERO);
    game.call_raid(0, 1);
    field(&mut game);
    game.players[0].position = [900.5, -60., 8.5];
    let slot = raiders(&game)[0];
    // One without its mind never gets as far as looking for its raid.
    game.entities.mob_mut(slot).no_ai = true;
    assert!(!game.check_despawn(slot, 0), "the raid holds it");
    allow_raids(&mut game, false);
    game.tick_raids();
    assert!(game.check_despawn(slot, 0));
    assert!(raiders(&game).iter().all(|&other| other != slot));
}

#[test]
fn a_raider_leaves_its_raid_with_its_dimension() {
    let (_dir, mut game) = village(9);
    let _client = join_probe(&mut game, HERO);
    game.call_raid(0, 1);
    field(&mut game);
    let slot = raiders(&game)[0];
    let id = game.entities.mob(slot).id;
    game.move_entity(id, Dimension::Nether, [8.5, 100., 8.5]);
    game.enter(Dimension::Nether);
    let slot = game.entities.by_id(id).unwrap();
    assert_eq!(illager::raid(game.entities.mob(slot)), None);
}
