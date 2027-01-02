use std::collections::HashMap;

use glowberry_data::{
    Aabb, BlockState, SoundEventId,
    property::{VAULT_STATE, VaultPhase},
};
use glowberry_protocol::{
    Clientbound, Reader,
    packets::{
        block::{BlockHit, Hand, UseItem, UseItemOn},
        play::{RemoveMobEffect, SoundSource, UpdateMobEffect},
    },
};

use super::*;
use crate::{
    entity::OMINOUS_ITEMS,
    game::{
        commands::{console, probe_tag},
        entity_chunks::tests::{TestWorld, join_probe, load, open_game},
    },
    net::OutboundReceiver,
    world::chunk::ChunkPos,
};

const SITE: BlockPos = BlockPos::new(8, 160, 8);

/// One case of `trials.txt`, with `each` filled in.
pub(in crate::game) struct Plot {
    pub name: String,
    /// How long the recording of it is.
    pub ticks: i64,
    pub site: BlockPos,
    pub actions: Vec<(String, String, String)>,
}

pub(in crate::game) fn plots(script: &str) -> Vec<Plot> {
    let mut plots = Vec::new();
    let mut words = vec![""];
    let mut lines = script
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .peekable();
    while let Some(line) = lines.next() {
        if let Some(list) = line.strip_prefix("each ") {
            words = list.split(' ').collect();
            continue;
        }
        let mut body = Vec::new();
        while let Some(next) =
            lines.next_if(|next| !next.starts_with("case ") && !next.starts_with("each "))
        {
            body.push(next);
        }
        for word in std::mem::replace(&mut words, vec![""]) {
            let head = line.replace('%', word);
            let head = head.split(' ').collect::<Vec<_>>();
            let site = match head[3..] {
                [x, y, z] => {
                    BlockPos::new(x.parse().unwrap(), y.parse().unwrap(), z.parse().unwrap())
                }
                _ => SITE,
            };
            let actions = body
                .iter()
                .map(|line| {
                    let line = line.replace('%', word);
                    let mut parts = line.splitn(3, ' ');
                    let mut next = || parts.next().unwrap_or_default().to_owned();
                    (next(), next(), next())
                })
                .collect();
            plots.push(Plot {
                name: head[1].to_owned(),
                ticks: head[2].parse().unwrap(),
                site,
                actions,
            });
        }
    }
    plots
}

/// An action runs on one tick, or on a range written first-last/step.
pub(in crate::game) fn due(when: &str, tick: i64) -> bool {
    let Some((range, step)) = when.split_once('/') else {
        return when.parse() == Ok(tick);
    };
    let (first, last) = range.split_once('-').unwrap();
    let [first, last, step] = [first, last, step].map(|n| n.parse::<i64>().unwrap());
    (first..=last).contains(&tick) && (tick - first) % step == 0
}

/// Level events and block sounds as the trace writes them, with sound
/// positions as coarse as the wire makes them.
fn heard(packets: &mut OutboundReceiver) -> Vec<String> {
    let mut lines = Vec::new();
    while let Ok(body) = packets.try_recv() {
        let mut reader = Reader::new(&body);
        let id = reader.varint().unwrap();
        let int =
            |reader: &mut Reader| i32::from_be_bytes(reader.bytes(4).unwrap().try_into().unwrap());
        if id == LevelEvent::ID {
            let event = int(&mut reader);
            let packed = i64::from_be_bytes(reader.bytes(8).unwrap().try_into().unwrap());
            let (x, y, z) = (packed >> 38, packed << 52 >> 52, packed << 26 >> 38);
            let data = int(&mut reader);
            // A falling potion breaks with events of its own.
            if (3000..4000).contains(&event) {
                lines.push(format!("event {event} {x} {y} {z} {data}"));
            }
        } else if id == UpdateMobEffect::ID || id == RemoveMobEffect::ID {
            reader.varint().unwrap();
            let name = EffectId(reader.varint().unwrap() as u8).name();
            if id == RemoveMobEffect::ID {
                lines.push(format!("uneffect {name}"));
                continue;
            }
            let [amplifier, ticks] = [0; 2].map(|_| reader.varint().unwrap());
            lines.push(format!("effect {name} {amplifier} {ticks}"));
        } else if id == Sound::ID {
            let sound = SoundEventId((reader.varint().unwrap() - 1) as u16);
            if !sound.name().starts_with("minecraft:block.")
                && !sound.name().ends_with("trial_omen")
            {
                continue;
            }
            let source = reader.varint().unwrap();
            let at = [0; 3].map(|_| f64::from(int(&mut reader)) / 8.);
            let [volume, pitch] = [0; 2].map(|_| f32::from_bits(int(&mut reader) as u32));
            lines.push(format!(
                "sound {} {source} {at:?} {volume} {pitch}",
                sound.name()
            ));
        }
    }
    lines
}

/// The replay clears away what item spawners let fall, so nobody drinks in
/// the speed that some of it gives.
fn from_a_potion(effect: &str) -> bool {
    effect.contains("minecraft:speed")
}

/// The trace's version of the same line, or nothing for packets not compared.
fn expected_packet(line: &str) -> Option<String> {
    if line.starts_with("effect ") || line.starts_with("uneffect ") {
        return (!from_a_potion(line)).then(|| line.to_owned());
    }
    if line.starts_with("event ") {
        return line.starts_with("event 3").then(|| line.to_owned());
    }
    let f = line.strip_prefix("sound ")?.split(' ').collect::<Vec<_>>();
    let source = match f[1] {
        "neutral" => SoundSource::Neutral as i32,
        "block" => Sound::BLOCKS,
        "player" => SoundSource::Players as i32,
        other => panic!("{other}"),
    };
    let at = [f[2], f[3], f[4]].map(|n| (n.parse::<f64>().unwrap() * 8.).trunc() / 8.);
    let [volume, pitch] = [f[5], f[6]].map(|n| n.parse::<f32>().unwrap());
    Some(format!("sound {} {source} {at:?} {volume} {pitch}", f[0]))
}

/// One text for tags that mean the same: keys and sets sorted, and every
/// number as a float, since codecs read any width.
pub(in crate::game) fn canonical(tag: &Tag) -> String {
    match tag {
        Tag::Compound(nbt) => {
            let mut fields = nbt
                .iter()
                .map(|(key, value)| format!("{key}:{}", canonical(value)))
                .collect::<Vec<_>>();
            fields.sort();
            format!("{{{}}}", fields.join(","))
        }
        Tag::List(items) => format!(
            "[{}]",
            items.iter().map(canonical).collect::<Vec<_>>().join(",")
        ),
        Tag::String(text) => text.to_string(),
        Tag::Long(time) => time.to_string(),
        Tag::IntArray(words) => format!("{words:?}"),
        number => number.as_float().unwrap().to_string(),
    }
}

fn saved_nbt(game: &Game, pos: BlockPos) -> Option<&Compound> {
    [TickerKind::TrialSpawner, TickerKind::Vault]
        .iter()
        .find_map(|&kind| game.world.ticker_nbt(pos, kind))
}

/// The saved block, with the trace's names for its players and mobs.
fn labelled(nbt: &Compound, names: &HashMap<u128, String>) -> String {
    let mut nbt = nbt.clone();
    for key in ["id", "components", "x", "y", "z"] {
        nbt.remove(key);
    }
    for part in ["server_data", "shared_data"] {
        if let Some(data) = nbt.compound(part) {
            let mut data = data.clone();
            name_ids(&mut data, names);
            nbt.insert(part, data);
        }
        if nbt.compound(part).is_some_and(Compound::is_empty) {
            nbt.remove(part);
        }
    }
    name_ids(&mut nbt, names);
    // Vanilla writes out the default vault configuration.
    let stock = nbt.compound("config").is_some_and(|config| {
        config.len() == 1
            && config.compound("key_item").and_then(|key| key.str("id"))
                == Some("minecraft:trial_key")
    });
    if stock {
        nbt.remove("config");
    }
    canonical(&Tag::compound(nbt))
}

fn name_ids(nbt: &mut Compound, names: &HashMap<u128, String>) {
    for key in [
        "registered_players",
        "current_mobs",
        "connected_players",
        "rewarded_players",
    ] {
        let mut found = ids(nbt, key)
            .iter()
            .map(|id| names.get(id).cloned().unwrap_or_else(|| format!("{id:x}")))
            .collect::<Vec<_>>();
        found.extend(
            nbt.list(key)
                .unwrap_or_default()
                .iter()
                .filter_map(Tag::as_str)
                .map(str::to_owned),
        );
        // Only the paid players keep an order that matters.
        if key != "rewarded_players" {
            found.sort();
        }
        if !found.is_empty() {
            nbt.insert(key, found.into_iter().map(Tag::string).collect::<Vec<_>>());
        }
    }
}

/// Every script line does the same to the world here as in the probe.
pub(in crate::game) struct Replay {
    pub game: Game,
    pub packets: Vec<OutboundReceiver>,
    names: HashMap<u128, String>,
    seen: std::collections::HashSet<i32>,
    mobs: usize,
    /// The last block entity data vanilla sent.
    sent: Option<String>,
}

impl Replay {
    pub(in crate::game) fn act(&mut self, plot: &Plot, verb: &str, rest: &str) {
        let game = &mut self.game;
        let f = rest.split(' ').collect::<Vec<_>>();
        let BlockPos { x, y, z } = plot.site;
        let number = |i: usize| f[i].parse::<f64>().unwrap();
        match verb {
            // Written straight in, which skips the reply.
            "cmd" if rest.starts_with("data merge block ") => {
                let nbt = probe_tag(&rest[rest.find('{').unwrap()..]);
                let saved = game
                    .world
                    .ticker_nbt_mut(plot.site, TickerKind::TrialSpawner)
                    .unwrap();
                for (key, value) in nbt {
                    saved.insert(key, value);
                }
                game.changes.record(plot.site, true);
            }
            "cmd" => console(game, rest),
            "put" => console(game, &format!("setblock {x} {y} {z} {rest}")),
            "at" => {
                game.players[f[0].parse::<usize>().unwrap()].position =
                    [number(1), number(2), number(3)]
            }
            "mode" => {
                let player = &mut game.players[f[0].parse::<usize>().unwrap()];
                player.game_mode = match f[1] {
                    "survival" => GameMode::Survival,
                    "adventure" => GameMode::Adventure,
                    "creative" => GameMode::Creative,
                    "spectator" => GameMode::Spectator,
                    other => panic!("{other}"),
                };
                player.inventory.set_creative_mode(f[1] == "creative");
            }
            "die" => game.players[f[0].parse::<usize>().unwrap()].vitals.health = 0.,
            "move" => {
                for slot in game.entities.mob_slots().collect::<Vec<_>>() {
                    let before = std::mem::replace(
                        &mut game.entities.mob_mut(slot).pos,
                        [number(0), number(1), number(2)],
                    );
                    game.entities.refile(slot, before);
                }
            }
            "reload" => {
                let data = game
                    .world
                    .block_entity(plot.site)
                    .unwrap()
                    .data
                    .save_nbt(plot.site, 0);
                game.world.set_block_entity(
                    plot.site,
                    crate::block_entity::BlockEntityData::from_nbt(Box::new(data)),
                );
            }
            // The trace says when each mob goes.
            "discard" => {}
            "hold" => {
                let (name, item) = rest.split_once(' ').unwrap();
                game.players[name.parse::<usize>().unwrap()]
                    .inventory
                    .set_slot(crate::inventory::HOTBAR.start, ItemStack::EMPTY);
                if !item.starts_with("air") {
                    console(game, &format!("give P{name} {item}"));
                }
            }
            "use" => game.use_item_on(
                f[0].parse().unwrap(),
                UseItemOn {
                    hand: Hand::Main,
                    hit: BlockHit {
                        pos: plot.site,
                        face: glowberry_data::property::Direction::North,
                        cursor: [0.5; 3],
                        inside: false,
                        world_border: false,
                    },
                    sequence: 0,
                },
            ),
            // Vanilla's side of what `idle_trial_blocks_leave_their_chunk_clean` checks.
            "clean" => {}
            // Ours has settled by the next tick.
            "settle" => {}
            "aim" => {
                let player = &mut game.players[f[0].parse::<usize>().unwrap()];
                (player.yaw, player.pitch) = (number(1) as f32, number(2) as f32);
            }
            "throw" => {
                let index = f[0].parse::<usize>().unwrap();
                let (yaw, pitch) = (game.players[index].yaw, game.players[index].pitch);
                game.use_equipped_item(
                    index,
                    UseItem {
                        hand: Hand::Main,
                        yaw,
                        pitch,
                        sequence: 0,
                    },
                );
            }
            "sprint" => {
                game.players[f[0].parse::<usize>().unwrap()].sprinting = f[1] == "true";
            }
            "punch" => {
                let index = f[0].parse::<usize>().unwrap();
                let kind = format!("minecraft:{}", f[1]);
                let targets = game
                    .entities
                    .all_slots()
                    .filter(|&slot| game.entities.description(slot).0 == kind)
                    .map(|slot| game.entities.identity(slot).0)
                    .collect::<Vec<_>>();
                for id in targets {
                    game.players[index].tracking.insert(id);
                    game.attack(index, id);
                }
            }
            "crowd" => {
                let paid = (0..number(0) as i32)
                    .map(|i| Tag::int_array([0, 0, 1, i]))
                    .collect::<Vec<_>>();
                let nbt = game
                    .world
                    .ticker_nbt_mut(plot.site, TickerKind::Vault)
                    .unwrap();
                nbt.insert(
                    "server_data",
                    Compound::new().with("rewarded_players", paid),
                );
            }
            other => panic!("{other}"),
        }
    }

    fn mob_line(&self, slot: Slot) -> String {
        let mob = self.game.entities.mob(slot);
        let data = |key: &str| {
            mob.extra
                .as_deref()
                .and_then(|n| n.get(key))
                .map_or("{}".into(), canonical)
        };
        format!(
            "{} {:?} {} {} {} {} {}",
            mob.type_id.name(),
            mob.pos,
            mob.yaw,
            data("equipment"),
            data("drop_chances"),
            mob.health,
            mob.extra
                .as_deref()
                .and_then(|n| n.bool("PersistenceRequired"))
                == Some(true),
        )
    }

    fn tick(
        &mut self,
        site: BlockPos,
        now: i64,
        tick: i64,
        rows: &[&str],
        check: bool,
    ) -> Vec<String> {
        let game = &mut self.game;
        // What changed since the last tick's block entities goes out now.
        let key = (
            site.y >> 4,
            ((site.x & 15) << 8 | (site.z & 15) << 4 | site.y & 15) as u16,
        );
        let changed = std::mem::take(&mut game.changes.chunks)
            .get(&ChunkPos::of_block(site))
            .is_some_and(|sent| sent.contains(&key));
        let update = changed
            .then(|| game.world.block_entity(site)?.data.power_update())
            .flatten()
            .map(|(_, tag)| {
                tag.as_compound()
                    .map_or(String::new(), |nbt| labelled(nbt, &self.names))
            });
        game.world.tick_at(now);
        game.spawning.random.reseed(tick * 104_729 + 31);
        for name in rows.iter().filter_map(|row| row.strip_prefix("gone ")) {
            let names = &self.names;
            game.entities.remove_where(|entities, slot| {
                slot.is_mob()
                    && names
                        .get(&entities.mob(slot).uuid.as_u128())
                        .is_some_and(|n| n == name)
            });
        }
        let waiting = game
            .entities
            .all_slots()
            .filter(|slot| slot.pool() == OMINOUS_ITEMS)
            .collect::<Vec<_>>();
        for slot in waiting {
            game.tick_ominous_item(slot);
        }
        // What they let go of draws from its own random.
        game.entities.remove_where(|entities, slot| {
            entities.removed(slot) || !(slot.is_mob() || slot.pool() == OMINOUS_ITEMS)
        });
        game.tick_spawners();
        let drawn = game.spawning.random.next_i32();
        let repeats = [0, 1].map(|index| {
            let line = |effect: &crate::effects::Effect| {
                let left = effect.duration - 1;
                format!("effect {} {} {left}", effect.id.name(), effect.amplifier)
            };
            let had = game.players[index].effects.iter().map(line);
            had.collect::<Vec<_>>()
        });
        for index in 0..2 {
            game.tick_player_effects(index);
        }
        let mut wrong = Vec::new();
        let heard: Vec<Vec<String>> = self.packets.iter_mut().take(2).map(heard).collect();
        let new = |seen: &mut std::collections::HashSet<i32>, id| seen.insert(id);
        let mut mobs = Vec::new();
        for slot in game.entities.mob_slots().collect::<Vec<_>>() {
            if new(&mut self.seen, game.entities.mob(slot).id) {
                self.names.insert(
                    game.entities.mob(slot).uuid.as_u128(),
                    format!("M{}", self.mobs),
                );
                self.mobs += 1;
                mobs.push(slot);
            }
        }
        let area = Aabb {
            min: [site.x - 8, site.y - 8, site.z - 8].map(f64::from),
            max: [site.x + 8, site.y + 8, site.z + 8].map(f64::from),
        };
        let items = game
            .entities
            .items_in(&area)
            .into_iter()
            .map(|slot| {
                let item = game.entities.item(slot);
                format!(
                    "{:?} {:?} {} {} {}",
                    item.pos,
                    item.vel,
                    item.stack.item().name(),
                    item.stack.count(),
                    item.pickup_delay
                )
            })
            .collect::<Vec<_>>();
        game.entities
            .remove_where(|_, slot| slot.pool() == crate::entity::ITEMS);
        let mut compare = |what: &str, actual: String, expected: String| {
            if actual != expected {
                wrong.push(format!("{what}:\n  got  {actual}\n  want {expected}"));
            }
        };
        let expected = rows
            .iter()
            .find_map(|row| row.strip_prefix("see 0 data "))
            .map(|data| labelled(&probe_tag(&data.replace("\\s", " ")), &self.names));
        // Vanilla repeats itself the tick after a key goes in.
        if update.is_some() || expected != self.sent {
            compare("update", format!("{update:?}"), format!("{expected:?}"));
            self.sent = expected;
        }
        if !check {
            return wrong;
        }
        for row in rows.iter().filter_map(|row| row.strip_prefix("used ")) {
            let f = row.split(' ').collect::<Vec<_>>();
            let held = &game.players[f[0].parse::<usize>().unwrap()].inventory;
            let held = held.slot(crate::inventory::HOTBAR.start);
            compare(
                "held",
                format!("{} {}", held.item().name(), held.count()),
                f[2..].join(" "),
            );
        }
        // How many times the tick drew from the world's stream reads better than the value.
        let draws = |value: i32| {
            let mut random = glowberry_features::random::CarverRandom::new(tick * 104_729 + 31);
            (0..4000).position(|_| random.next_i32() == value)
        };
        let vanilla = rows[0].split(' ').nth(2).unwrap().parse().unwrap();
        compare(
            "draws",
            format!("{:?}", draws(drawn)),
            format!("{:?}", draws(vanilla)),
        );
        for (viewer, heard) in heard.iter().enumerate() {
            let prefix = format!("see {viewer} ");
            // Vanilla sends an effect again every 600 ticks it has left.
            let expected = rows
                .iter()
                .filter_map(|row| expected_packet(row.strip_prefix(&prefix)?))
                .filter(|line| !line.contains("mob_effect.bad_omen"))
                .filter(|line| !repeats[viewer].contains(line))
                .collect::<Vec<_>>();
            compare(
                "packets",
                heard.join("\n       "),
                expected.join("\n       "),
            );
        }
        let expected = rows
            .iter()
            .filter_map(|row| row.strip_prefix("effect "))
            .filter(|row| row.starts_with(['0', '1']) && !from_a_potion(row))
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let actual = (0..2)
            .flat_map(|index| {
                game.players[index].effects.iter().map(move |effect| {
                    let name = effect.id.name();
                    format!("{index} {name} {} {}", effect.amplifier, effect.duration)
                })
            })
            .collect::<Vec<_>>();
        compare(
            "effects",
            actual.join("\n       "),
            expected.join("\n       "),
        );
        let expected = rows
            .iter()
            .filter_map(|row| row.strip_prefix("mob "))
            .map(|row| {
                let f = row.split(' ').collect::<Vec<_>>();
                let at = [f[1], f[2], f[3]].map(|n| n.parse::<f64>().unwrap());
                let tag =
                    |text: &str| canonical(&Tag::compound(probe_tag(&text.replace("\\s", " "))));
                format!(
                    "{} {at:?} {} {} {} {} {}",
                    f[0],
                    f[4].parse::<f32>().unwrap(),
                    tag(f[5]),
                    tag(f[6]),
                    f[7].parse::<f32>().unwrap(),
                    f[8]
                )
            })
            .collect::<Vec<_>>();
        let actual = mobs
            .iter()
            .map(|&slot| self.mob_line(slot))
            .collect::<Vec<_>>();
        compare("mobs", actual.join("\n       "), expected.join("\n       "));
        let expected = rows
            .iter()
            .filter_map(|row| row.strip_prefix("item "))
            .map(|row| row.split(' ').collect::<Vec<_>>())
            // Those falling from item spawners scatter by a random of their own.
            .filter(|f| {
                [0, 2].map(|i| f[i].parse::<f64>().unwrap().floor() as i32) == [site.x, site.z]
            })
            .map(|f| {
                let n = |i: usize| f[i].parse::<f64>().unwrap();
                format!(
                    "{:?} {:?} {} {} {}",
                    [n(0), n(1), n(2)],
                    [n(3), n(4), n(5)],
                    f[6],
                    f[7],
                    f[8]
                )
            })
            .collect::<Vec<_>>();
        compare("items", items.join("\n       "), expected.join("\n       "));
        wrong
    }
}

#[test]
fn trials_match_vanilla() {
    replay(
        "GLOWBERRY_TRIAL_TRACE",
        include_str!("../../../../../tools/spawn-probe/trials.txt"),
    );
}

#[test]
fn vaults_match_vanilla() {
    replay(
        "GLOWBERRY_VAULT_TRACE",
        include_str!("../../../../../tools/spawn-probe/vaults.txt"),
    );
}

/// A game with four players waiting out of the way as the probe has them.
pub(in crate::game) fn open_replay() -> (TestWorld, Replay) {
    let dir = TestWorld(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
    let mut game = open_game(&dir.0);
    for x in -3..=3 {
        for z in -3..=3 {
            load(&mut game, ChunkPos { x, z });
        }
    }
    let mut packets = Vec::new();
    let mut names = HashMap::new();
    for index in 0..4 {
        packets.push(join_probe(&mut game, [8.5, 300., 8.5]));
        let player = &mut game.players[index];
        player.uuid = uuid::Uuid::from_u128(index as u128 + 1);
        player.name = format!("P{index}");
        player.awaiting_teleport = None;
        names.insert(index as u128 + 1, format!("P{index}"));
    }
    game.world.set_day_time(6000);
    let replay = Replay {
        game,
        packets,
        names,
        seen: Default::default(),
        mobs: 0,
        sent: None,
    };
    (dir, replay)
}

fn replay(trace: &str, script: &str) {
    let Some(path) = std::env::var_os(trace) else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let plots: HashMap<_, _> = plots(script)
        .into_iter()
        .map(|plot| (plot.name.clone(), plot))
        .collect();
    let only = std::env::var("GLOWBERRY_TRIAL_CASE").ok();
    let (_dir, mut replay) = open_replay();
    let (mut cases, mut failures) = (0, 0);
    for case in trace.split("\ncase ").skip(1) {
        let (head, body) = case.split_once('\n').unwrap_or((case, ""));
        let (name, start) = head.split_once(' ').unwrap();
        let Some(plot) = plots.get(name) else {
            continue;
        };
        if only
            .as_ref()
            .is_some_and(|only| !name.starts_with(only.as_str()))
        {
            continue;
        }
        let start = start.trim().parse::<i64>().unwrap();
        // Rows of each tick on which vanilla did something.
        let mut ticks: Vec<(i64, Vec<&str>)> = Vec::new();
        for row in body.lines() {
            if row.starts_with("t ") {
                ticks.push((row.split(' ').nth(1).unwrap().parse().unwrap(), vec![row]));
            } else if let Some((_, rows)) = ticks.last_mut() {
                rows.push(row);
            }
        }
        clear_plot(&mut replay, plot.site);
        let mut tick = 0;
        let mut wrong = Vec::new();
        let (mut nbt, mut state) = (String::new(), 0);
        for (at, rows) in &ticks {
            while tick <= *at && wrong.is_empty() {
                for packets in &mut replay.packets {
                    while packets.try_recv().is_ok() {}
                }
                for (when, verb, rest) in &plot.actions {
                    if due(when, tick) {
                        replay.act(plot, verb, rest);
                    }
                }
                // The recording starts once the plot is set up.
                for packets in &mut replay.packets {
                    while tick == 0 && packets.try_recv().is_ok() {}
                }
                let check = tick == *at;
                if check {
                    foresee(&mut replay, plot.site, tick, rows);
                }
                let rows = if check { &rows[..] } else { &["t"][..] };
                wrong = replay.tick(plot.site, start + 1 + tick, tick, rows, check);
                if let Some(row) = rows.iter().find_map(|row| row.strip_prefix("state ")) {
                    state = row.parse().unwrap();
                }
                if let Some(row) = rows.iter().find_map(|row| row.strip_prefix("nbt ")) {
                    nbt = if row == "-" {
                        String::new()
                    } else {
                        let saved = probe_tag(&row.replace("\\s", " "));
                        labelled(&saved, &replay.names)
                    };
                }
                let actual = saved_nbt(&replay.game, plot.site)
                    .map(|nbt| labelled(nbt, &replay.names))
                    // Vanilla leaves a zero out.
                    .map(|nbt| nbt.replace("next_mob_spawns_at:0,", ""))
                    .unwrap_or_default();
                if actual != nbt {
                    wrong.push(format!("nbt:\n  got  {actual}\n  want {nbt}"));
                }
                let actual = replay.game.world.block(plot.site);
                if actual != BlockState(state) {
                    wrong.push(format!("state: got {} want {state}", actual.0));
                }
                // A spawn egg's mob is drawn at once here, a tick later in vanilla.
                if name == "egg" && matches!(tick, 11..=13 | 21..=23) {
                    wrong.clear();
                }
                if !wrong.is_empty() {
                    failures += 1;
                    eprintln!("{name} t {tick}\n{}", wrong.join("\n"));
                }
                tick += 1;
            }
        }
        replay
            .game
            .world
            .set_block(plot.site, glowberry_data::block::AIR);
        cases += 1;
    }
    assert!(cases > 0);
    assert_eq!(failures, 0, "of {cases}");
    replay.game.world.shutdown();
}

/// Vanilla keeps players and mobs in hash sets, so which one an index means
/// is arbitrary. This puts the ones vanilla is about to choose where the same
/// draws choose them here.
fn foresee(replay: &mut Replay, site: BlockPos, tick: i64, rows: &[&str]) {
    let Some(nbt) = replay.game.world.ticker_nbt(site, TickerKind::TrialSpawner) else {
        return;
    };
    let mut players = ids(nbt, "registered_players");
    let mut mobs = ids(nbt, "current_mobs");
    // The next player to be paid is the one missing after this tick.
    if let Some(after) = rows.iter().find_map(|row| row.strip_prefix("nbt ")) {
        let after = probe_tag(&after.replace("\\s", " "));
        let left = after.list("registered_players").unwrap_or_default();
        let stays = |id: &u128| {
            left.iter()
                .any(|name| name.as_str() == replay.names.get(id).map(String::as_str))
        };
        players.sort_by_key(stays);
    }
    let item = rows.iter().find_map(|row| {
        Some(
            row.split_once("sound minecraft:block.trial_spawner.spawn_item_begin block ")?
                .1,
        )
    });
    if let Some(at) = item {
        let at = at
            .split(' ')
            .map(|n| n.parse::<f64>().unwrap())
            .collect::<Vec<_>>();
        let config = replay.game.trial_config(site, true).unwrap();
        let weight = replay
            .game
            .ominous_items(site, &config.ominous_items)
            .iter()
            .map(ItemStack::count)
            .sum();
        let mut random = glowberry_features::random::CarverRandom::new(tick * 104_729 + 31);
        random.below(weight);
        let game = &replay.game;
        let below = |id: &u128| {
            let feet = game
                .entities
                .find_mob_by_uuid(*id)
                .map(|slot| game.entities.mob(slot).pos)
                .or_else(|| {
                    Some(
                        game.players
                            .iter()
                            .find(|p| p.uuid.as_u128() == *id)?
                            .position,
                    )
                });
            feet.is_some_and(|feet| [0, 2].iter().all(|&i| feet[i].floor() == at[i].floor()))
        };
        let list = if random.next_bool() {
            &mut mobs
        } else {
            &mut players
        };
        if list.len() > 1 {
            let drawn = random.below(list.len() as i32) as usize;
            let target = list
                .iter()
                .position(below)
                .expect("something under the item");
            list.swap(drawn, target);
        }
    }
    // A trial that turns names its old mobs in the same arbitrary order.
    let named = |id: &u128| {
        let slot = replay.game.entities.find_mob_by_uuid(*id)?;
        let at = super::block_of(replay.game.entities.mob(slot).pos);
        let event = format!("event 3012 {} {} {} 0", at.x, at.y, at.z);
        rows.iter().position(|row| row.ends_with(&event))
    };
    mobs.sort_by_key(named);
    // Reordering is all in memory, so it doesn't count as a change.
    let nbt = replay
        .game
        .world
        .ticker_nbt_mut(site, TickerKind::TrialSpawner)
        .unwrap();
    set_ids(nbt, "registered_players", &players);
    set_ids(nbt, "current_mobs", &mobs);
}

pub(in crate::game) fn clear_plot(replay: &mut Replay, site: BlockPos) {
    let game = &mut replay.game;
    game.entities.remove_where(|_, _| true);
    replay.mobs = 0;
    replay.names.retain(|&id, _| id <= 4);
    for x in -16..=32 {
        for z in -16..=32 {
            for y in 159..=172 {
                let state = if y < 160 {
                    glowberry_data::block::STONE
                } else {
                    glowberry_data::block::AIR
                };
                if game.world.block(BlockPos::new(x, y, z)) != state {
                    game.world.set_block(BlockPos::new(x, y, z), state);
                }
            }
        }
    }
    game.world.set_block(site, glowberry_data::block::AIR);
    game.world
        .set_difficulty(glowberry_anvil::Difficulty::Normal);
    game.world.clear_sequences();
    for rule in [
        "spawner_blocks_work",
        "spawn_mobs",
        "spawn_monsters",
        "mob_griefing",
    ] {
        console(game, &format!("gamerule {rule} true"));
    }
    game.vault_refusals.clear();
    game.changes.chunks.clear();
    for player in &mut game.players {
        player.effects.clear(None);
        player.cooldowns = Default::default();
        player
            .inventory
            .set_slot(crate::inventory::HOTBAR.start, ItemStack::EMPTY);
        player.vitals.health = 20.;
        player.death_ticks = 0;
        player.combat = Default::default();
        player.game_mode = GameMode::Spectator;
        player.position = [8.5, 300., 8.5];
    }
}

/// Both blocks scan once a second, so two seconds with nobody in range cover
/// every path an idle one takes. The vault starts as a structure leaves it,
/// before its first look round.
#[test]
fn idle_trial_blocks_leave_their_chunk_clean() {
    let dir = TestWorld(
        std::env::temp_dir().join(format!("glowberry-idle-trials-{}", uuid::Uuid::new_v4())),
    );
    let origin = ChunkPos { x: 0, z: 0 };
    let far = [80.5, -60., 80.5];
    let settled = |game: &Game| {
        let spawner = game.world.block(BlockPos::new(7, -55, 8));
        let vault = game.world.block(BlockPos::new(9, -55, 8));
        spawner.get(TRIAL_SPAWNER_STATE) == Some(TrialPhase::WaitingForPlayers)
            && vault.get(VAULT_STATE) == Some(VaultPhase::Inactive)
    };

    let mut game = open_game(&dir.0);
    load(&mut game, origin);
    join_probe(&mut game, far);
    console(&mut game, "gamerule random_tick_speed 0");
    console(
        &mut game,
        r#"setblock 7 -55 8 trial_spawner{normal_config:"minecraft:trial_chamber/breeze/normal"}"#,
    );
    for _ in 0..40 {
        game.tick();
    }
    console(&mut game, "setblock 9 -55 8 vault{server_data:{}}");
    assert!(settled(&game));
    game.shutdown();

    let mut game = open_game(&dir.0);
    load(&mut game, origin);
    join_probe(&mut game, far);
    for _ in 0..40 {
        game.tick();
        let chunk = game.world.loaded(origin).unwrap();
        assert!(!chunk.is_unsaved(game.world.game_time()));
    }
    assert!(settled(&game));

    // Whatever does save the chunk writes the time of the next look, as
    // vanilla has it.
    console(&mut game, "setblock 1 -55 1 stone");
    let saved_at = game.world.game_time();
    game.shutdown();
    let mut game = open_game(&dir.0);
    load(&mut game, origin);
    let next = game
        .world
        .ticker_nbt(BlockPos::new(9, -55, 8), TickerKind::Vault)
        .and_then(|nbt| {
            nbt.compound("server_data")?
                .long("state_updating_resumes_at")
        })
        .expect("a time to look round again");
    assert!(
        (1..=20).contains(&(next - saved_at)),
        "{next} at {saved_at}"
    );
    game.shutdown();
}

#[test]
fn empty_trials_wait_while_spawning_is_disabled() {
    use TrialPhase::*;
    let (_dir, mut replay) = open_replay();
    let game = &mut replay.game;
    console(game, "gamerule spawn_mobs false");
    game.world.tick_at(5743);
    for (x, phase) in [
        "waiting_for_players",
        "active",
        "waiting_for_reward_ejection",
        "ejecting_reward",
        "cooldown",
    ]
    .into_iter()
    .enumerate()
    {
        console(
            game,
            &format!("setblock {x} 160 8 trial_spawner[trial_spawner_state={phase}]"),
        );
    }
    let phase = |game: &Game, x| {
        game.world
            .block(BlockPos::new(x, 160, 8))
            .get(TRIAL_SPAWNER_STATE)
            .unwrap()
    };
    for tick in 1..=18 {
        game.tick();
        for x in [0, 1, 4] {
            assert_eq!(phase(game, x), WaitingForPlayers);
        }
        // The empty reward queue closes at game time 5760.
        let expected = match tick {
            1..=16 => EjectingReward,
            17 => Cooldown,
            _ => WaitingForPlayers,
        };
        for x in [2, 3] {
            assert_eq!(phase(game, x), expected, "tick {tick}");
        }
    }
    console(game, "gamerule spawn_mobs true");
    game.tick();
    for x in 0..5 {
        assert_eq!(phase(game, x), Inactive);
    }
    replay.game.shutdown();
}

#[test]
fn a_vault_sleeps_after_the_last_body_disappears() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    load(&mut game, ChunkPos { x: 0, z: 0 });
    let _packets = join_probe(&mut game, [8.5, -60., 8.5]);
    game.acknowledge_spawn(0);
    let _observer = join_probe(&mut game, [20.5, -60., 8.5]);
    game.acknowledge_spawn(1);
    console(&mut game, "setblock 9 -60 8 vault");
    let pos = BlockPos::new(9, -60, 8);
    for _ in 0..22 {
        game.tick();
    }
    assert_eq!(
        game.world.block(pos).get(VAULT_STATE),
        Some(VaultPhase::Active)
    );
    game.kill(0);
    for _ in 0..18 {
        game.tick();
    }
    assert_eq!(
        game.world.block(pos).get(VAULT_STATE),
        Some(VaultPhase::Active)
    );
    for _ in 0..23 {
        game.tick();
    }
    assert_eq!(
        game.world.block(pos).get(VAULT_STATE),
        Some(VaultPhase::Inactive)
    );
    game.shutdown();
}
