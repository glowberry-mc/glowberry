use super::*;
use crate::player_data::statistics::{Source, Statistics, Tracked};
use glowberry_data::{custom_stat as stat, stat_type as family};

fn source(c: &str) -> Option<Source> {
    Some(match c {
        "totalKillCount" => Source::Stat(family::KILLED, u16::MAX),
        "playerKillCount" => Source::Stat(family::CUSTOM, stat::PLAYER_KILLS),
        "deathCount" => Source::Stat(family::CUSTOM, stat::DEATHS),
        "health" => Source::Health,
        "food" => Source::Food,
        "armor" => Source::Armour,
        "air" => Source::Air,
        "xp" => Source::Xp,
        "level" => Source::Level,
        _ => {
            let (kind, id) = Statistics::criterion(c)?;
            Source::Stat(kind, id)
        }
    })
}

impl Game {
    fn watches(&self) -> Vec<Tracked> {
        self.world
            .board()
            .objectives
            .iter()
            .enumerate()
            .filter_map(|(objective, n)| {
                Some(Tracked {
                    objective,
                    source: source(n.str("CriteriaName")?)?,
                    delta: None,
                    reset: false,
                })
            })
            .collect()
    }
    // Preserve unflushed awards in parked dimensions when an objective changes.
    pub(super) fn watch_added(&mut self, criterion: &str) {
        let Some(source) = source(criterion) else {
            return;
        };
        let objective = self.world.board().objectives.len() - 1;
        for p in self.all_players_mut() {
            p.statistics.scores_changed = true;
            p.statistics.tracked.push(Tracked {
                objective,
                source,
                delta: None,
                reset: false,
            });
        }
    }
    pub(super) fn watch_removed(&mut self, id: usize) {
        for p in self.all_players_mut() {
            p.statistics.tracked.retain_mut(|watch| {
                if watch.objective == id {
                    return false;
                }
                if watch.objective > id {
                    watch.objective -= 1
                }
                true
            })
        }
    }
    pub(super) fn watch_player(&mut self, i: usize) {
        self.players[i].statistics.scores_changed = true;
        self.players[i].statistics.tracked = self.watches()
    }
    pub(super) fn flush_scores(&mut self) {
        if self.world.board().objectives.is_empty() {
            return;
        }
        for i in 0..self.players.len() {
            if !std::mem::take(&mut self.players[i].statistics.scores_changed) {
                continue;
            }
            for w in 0..self.players[i].statistics.tracked.len() {
                let player = &mut self.players[i];
                let watch = &mut player.statistics.tracked[w];
                let id = watch.objective;
                let value = match watch.source {
                    Source::Stat(..) => {
                        let Some(amount) = watch.delta.take() else {
                            continue;
                        };
                        if std::mem::take(&mut watch.reset) {
                            amount
                        } else {
                            self.world
                                .board()
                                .score(&player.name, id)
                                .map_or(0, |s| s.value)
                                .wrapping_add(amount)
                        }
                    }
                    Source::Health => {
                        (player.vitals.health + player.effects.absorption()).ceil() as i32
                    }
                    Source::Food => player.vitals.food,
                    Source::Air => i32::from(player.air),
                    Source::Level => player.experience.level,
                    Source::Xp => player.experience.total,
                    Source::Armour => crate::inventory::ARMOUR
                        .map(|slot| {
                            super::mobs::armour(player.inventory.slot(slot), 12 - slot as i32)[0]
                                as i32
                        })
                        .sum(),
                };
                if !matches!(watch.source, Source::Stat(..))
                    && watch.delta.replace(value) == Some(value)
                {
                    continue;
                }
                let display = self.world.board().objectives[id]
                    .bool("display_auto_update")
                    .unwrap_or(false)
                    .then(|| commands::player_name(self.world.board(), player).to_nbt());
                let score = self.world.board_mut().score_mut(&player.name, id);
                score.value = value;
                if let Some(display) = display {
                    score
                        .extra
                        .get_or_insert_default()
                        .insert("display", display);
                }
                let b = self.world.board();
                if b.visible(id) {
                    let body = b.score_packet(&player.name, b.score(&player.name, id).unwrap());
                    for viewer in self.all_players() {
                        viewer.send_bytes(body.clone())
                    }
                }
            }
        }
    }
    pub(super) fn team_kill(&mut self, killer: usize, victim: &str) {
        let board = self.world.board();
        if board.teams.is_empty() {
            return;
        }
        let name = &self.players[killer].name;
        let colours = [
            ("teamkill.", board.team(victim), name.as_str()),
            ("killedByTeam.", board.team(name), victim),
        ];
        let mut awards = vec![];
        for (prefix, team, holder) in colours {
            if let Some(colour) = team.and_then(|t| t.data.str("TeamColor")) {
                for (id, n) in board.objectives.iter().enumerate() {
                    if n.str("CriteriaName").and_then(|s| s.strip_prefix(prefix)) == Some(colour) {
                        awards.push((holder, id))
                    }
                }
            }
        }
        for (holder, id) in awards {
            let score = self.world.board_mut().score_mut(holder, id);
            score.value = score.value.wrapping_add(1);
            let b = self.world.board();
            if b.visible(id) {
                let body = b.score_packet(holder, b.score(holder, id).unwrap());
                for p in self.all_players() {
                    p.send_bytes(body.clone())
                }
            }
        }
    }
}

use glowberry_nbt::Tag;
use glowberry_protocol::packets::scoreboard::{Location, Point, Waypoint};
const DEFAULT: &str = "minecraft:default";
#[derive(Default)]
pub(crate) struct Beacon {
    viewers: std::collections::BTreeMap<ConnId, Point>,
    colour: Option<i32>,
    style: Option<Box<str>>,
}
fn untrack(uuid: Uuid) -> Bytes {
    encode(&Waypoint {
        id: uuid,
        style: DEFAULT,
        colour: None,
        change: Location::Remove,
    })
}
impl Player {
    pub(super) fn sync_experience(&mut self) {
        self.statistics.scores_changed = true;
        self.send(&self.experience.packet());
    }

    pub(super) fn waypoint_range(&self, transmit: bool) -> f64 {
        let key = if transmit {
            "minecraft:waypoint_transmit_range"
        } else {
            "minecraft:waypoint_receive_range"
        };
        range(self.data.as_ref().map(|data| &data.data), key, 60_000_000.)
    }
}
pub(crate) fn mob_range(nbt: Option<&glowberry_nbt::Compound>) -> f64 {
    range(nbt, "minecraft:waypoint_transmit_range", 0.)
}
fn range(nbt: Option<&glowberry_nbt::Compound>, key: &str, default: f64) -> f64 {
    let Some(attribute) = nbt
        .and_then(|data| data.list("attributes"))
        .unwrap_or_default()
        .iter()
        .filter_map(Tag::as_compound)
        .find(|a| a.str("id") == Some(key))
    else {
        return default;
    };
    let mut base = attribute.double("base").unwrap_or(default);
    let mut relative = 1.;
    let mut total = 1.;
    for m in attribute
        .list("modifiers")
        .unwrap_or_default()
        .iter()
        .filter_map(Tag::as_compound)
    {
        let amount = m.double("amount").unwrap_or(0.);
        match m.str("operation") {
            Some("add_value") => base += amount,
            Some("add_multiplied_base") => relative += amount,
            Some("add_multiplied_total") => total *= 1. + amount,
            _ => (),
        }
    }
    (base * relative * total).clamp(0., 60_000_000.)
}
impl Game {
    pub(super) fn forget_waypoints(&mut self, index: usize) {
        let (before, rest) = self.players.split_at_mut(index);
        let (p, after) = rest.split_first_mut().unwrap();
        let mut remove = None;
        for other in before.iter_mut().chain(after) {
            if p.beacon.viewers.contains_key(&other.conn) {
                other.send_bytes(remove.get_or_insert_with(|| untrack(p.uuid)).clone())
            }
            if other.beacon.viewers.remove(&p.conn).is_some() {
                p.send_bytes(untrack(other.uuid))
            }
        }
        for (_, uuid, marker) in &mut self.entities.waypoints {
            if marker.viewers.remove(&p.conn).is_some() {
                p.send_bytes(untrack(Uuid::from_u128(*uuid)))
            }
        }
        p.beacon = Beacon::default();
    }
    pub(super) fn track_waypoints(&mut self) {
        if self.players.len() < 2 && self.entities.waypoints.is_empty() {
            return;
        }
        let enabled = self
            .world
            .game_rules()
            .get_bool("minecraft:locator_bar", true);
        for index in 0..self.players.len() {
            let (before, rest) = self.players.split_at_mut(index);
            let (p, after) = rest.split_first_mut().unwrap();
            let range = if enabled
                && !p.sneaking
                && !p.vitals.is_dead()
                && p.game_mode != GameMode::Spectator
                && p.effects.shared_flags() & 32 == 0
            {
                p.waypoint_range(true)
            } else {
                0.
            };
            let icon = p
                .data
                .as_ref()
                .and_then(|p| p.data.compound("locator_bar_icon"));
            let style = icon.and_then(|n| n.str("style")).unwrap_or(DEFAULT);
            let colour = icon.and_then(|n| n.int("color")).or_else(|| {
                self.world
                    .board()
                    .team(&p.name)
                    .and_then(|t| t.data.str("TeamColor"))
                    .and_then(crate::world::scoreboard::colour)
            });
            p.beacon.update(
                p.uuid,
                p.position,
                range,
                style,
                colour,
                before.iter().chain(after.iter()),
            );
        }
        // Only mobs with a positive transmit range join this list.
        let mut waypoints = std::mem::take(&mut self.entities.waypoints);
        waypoints.retain_mut(|(id, uuid, marker)| {
            let uuid = Uuid::from_u128(*uuid);
            let Some(slot) = self
                .entities
                .by_id(*id)
                .filter(|slot| slot.is_mob() && self.entities.identity(*slot).1 == uuid.as_u128())
            else {
                if !marker.viewers.is_empty() {
                    let body = untrack(uuid);
                    for viewer in self
                        .players
                        .iter()
                        .filter(|p| marker.viewers.contains_key(&p.conn))
                    {
                        viewer.send_bytes(body.clone())
                    }
                }
                return false;
            };
            let mob = self.entities.mob(slot);
            let nbt = mob.extra.as_deref();
            let range = if enabled && mob.health > 0. && mob.effects.shared_flags() & 32 == 0 {
                mob_range(nbt)
            } else {
                0.
            };
            let icon = nbt.and_then(|n| n.compound("locator_bar_icon"));
            let style = icon.and_then(|n| n.str("style")).unwrap_or(DEFAULT);
            let colour = icon.and_then(|n| n.int("color")).or_else(|| {
                self.world
                    .board()
                    .team(uuid.hyphenated().encode_lower(&mut [0; 36]))
                    .and_then(|team| team.data.str("TeamColor"))
                    .and_then(crate::world::scoreboard::colour)
            });
            marker.update(uuid, mob.pos, range, style, colour, self.players.iter());
            true
        });
        self.entities.waypoints = waypoints;
    }
}
impl Beacon {
    fn update<'a>(
        &mut self,
        uuid: Uuid,
        position: [f64; 3],
        range: f64,
        style: &str,
        colour: Option<i32>,
        viewers: impl Iterator<Item = &'a Player>,
    ) {
        let pos = position.map(|v| v.floor() as i32);
        let old = self;
        let changed = colour != old.colour || style != old.style.as_deref().unwrap_or(DEFAULT);
        let mut bodies: [Option<Bytes>; 4] = Default::default();
        let mut remove = None;
        for viewer in viewers {
            let limit = range.min(viewer.waypoint_range(false));
            let [dx, dy, dz] = std::array::from_fn(|axis| position[axis] - viewer.position[axis]);
            let distance = dx * dx + dy * dy + dz * dz;
            let visible = limit > 0. && distance <= limit * limit;
            if (!visible || changed) && old.viewers.remove(&viewer.conn).is_some() {
                viewer.send_bytes(remove.get_or_insert_with(|| untrack(uuid)).clone());
            }
            if !visible {
                continue;
            }
            let point = if distance < 48. * 48. {
                Point::Block(pos)
            } else if distance < 320. * 320. {
                Point::Chunk(pos[0] >> 4, pos[2] >> 4)
            } else {
                Point::Azimuth((-dx).atan2(dz) as f32)
            };
            let previous = old.viewers.get(&viewer.conn);
            if previous == Some(&point) {
                continue;
            }
            let update = previous
                .is_some_and(|last| std::mem::discriminant(last) == std::mem::discriminant(&point));
            old.viewers.insert(viewer.conn, point);
            let packet = || {
                encode(&Waypoint {
                    id: uuid,
                    style,
                    colour,
                    change: if update {
                        Location::Move(point)
                    } else {
                        Location::Add(point)
                    },
                })
            };
            // Distant viewers get their own angle. Block and chunk packets are shared.
            let body = if matches!(point, Point::Azimuth(_)) {
                packet()
            } else {
                let group =
                    usize::from(update) * 2 + usize::from(matches!(point, Point::Chunk(..)));
                bodies[group].get_or_insert_with(packet).clone()
            };
            viewer.send_bytes(body)
        }
        if changed {
            old.style = (style != DEFAULT).then(|| style.into());
            old.colour = colour
        }
    }
}
