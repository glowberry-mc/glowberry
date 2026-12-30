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

fn automatic_value(player: &Player, source: Source) -> Option<i32> {
    Some(match source {
        Source::Stat(..) => return None,
        Source::Health => (player.vitals.health + player.effects.absorption()).ceil() as i32,
        Source::Food => player.vitals.food,
        Source::Air => i32::from(player.air),
        Source::Level => player.experience.level,
        Source::Xp => player.experience.total,
        Source::Armour => crate::inventory::ARMOUR
            .map(|slot| {
                super::mobs::armour(player.inventory.slot(slot), 12 - slot as i32)[0] as i32
            })
            .sum(),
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
            // A new objective starts watching now. Only a later change creates a score.
            let delta = automatic_value(p, source);
            p.statistics.scores_changed = true;
            p.statistics.tracked.push(Tracked {
                objective,
                source,
                delta,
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
                let current = automatic_value(player, player.statistics.tracked[w].source);
                let watch = &mut player.statistics.tracked[w];
                let id = watch.objective;
                let value = if let Some(value) = current {
                    if watch.delta.replace(value) == Some(value) {
                        continue;
                    }
                    value
                } else {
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
                };
                let display = self.world.board().objectives[id]
                    .bool("display_auto_update")
                    .unwrap_or(false)
                    .then(|| {
                        commands::scoreboard::automatic_name(commands::display_name(
                            self.world.board(),
                            player,
                        ))
                    });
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
    pub(super) ranges: Option<[f64; 2]>,
    last: Option<([f64; 3], f64)>,
    receive: f64,
    view: i32,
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
            TRANSMIT
        } else {
            "minecraft:waypoint_receive_range"
        };
        let usual = || {
            range(
                self.attributes.as_deref(),
                key,
                60_000_000.,
                self.equipment(),
            )
        };
        if self.effects.gear_removed(key, None) {
            self.combat_attribute(key, usual)
        } else {
            usual()
        }
    }
}

const TRANSMIT: &str = "minecraft:waypoint_transmit_range";

pub(crate) fn mob_range(nbt: Option<&glowberry_nbt::Compound>) -> f64 {
    range(nbt, TRANSMIT, 0., [])
}

fn range(
    nbt: Option<&glowberry_nbt::Compound>,
    key: &str,
    default: f64,
    equipment: impl IntoIterator<Item = (u8, ItemStack)>,
) -> f64 {
    let mut modifiers = super::mobs::AttributeModifiers::default();
    for (slot, stack) in equipment {
        if stack.is_empty() {
            continue;
        }
        let group = if slot < 2 {
            [0, i32::from(slot) + 1, 3]
        } else {
            [0, i32::from(slot) + 2, 8]
        };
        if modifiers.collect_patch(&stack, key, &group) {
            continue;
        }
        // Only headwear has default locator modifiers.
        if slot == 5
            && let Some(list) = stack
                .item()
                .default_component("minecraft:attribute_modifiers")
            && let Some(entries) = list.as_array()
        {
            for m in entries {
                if m["type"] == key
                    && m["slot"] == "head"
                    && let (Some(op), Some(amount)) =
                        (m["operation"].as_str(), m["amount"].as_f64())
                {
                    modifiers.add_named(op, amount);
                }
            }
        }
    }
    let Some(attribute) = nbt
        .and_then(|data| data.list("attributes"))
        .unwrap_or_default()
        .iter()
        .filter_map(Tag::as_compound)
        .find(|a| a.str("id") == Some(key))
    else {
        return modifiers.apply(default, 60_000_000.);
    };
    let base = attribute.double("base").unwrap_or(default);
    for m in attribute
        .list("modifiers")
        .unwrap_or_default()
        .iter()
        .filter_map(Tag::as_compound)
    {
        if let (Some(op), Some(amount)) = (m.str("operation"), m.double("amount")) {
            modifiers.add_named(op, amount);
        }
    }
    modifiers.apply(base, 60_000_000.)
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
        // Saved attributes are fixed for the session. sync_hands invalidates
        // both ranges when an equipment slot changes.
        let mut moved = smallvec::SmallVec::<[usize; 8]>::new();
        for (index, p) in self.players.iter_mut().enumerate() {
            let ranges = p
                .beacon
                .ranges
                .unwrap_or_else(|| [p.waypoint_range(true), p.waypoint_range(false)]);
            p.beacon.ranges = Some(ranges);
            let receive = if enabled && !p.vitals.is_dead() {
                ranges[1]
            } else {
                0.
            };
            if p.beacon.view != p.view.radius
                || p.beacon.receive != receive
                || p.beacon.last.is_none_or(|(old, _)| old != p.position)
            {
                moved.push(index);
            }
            p.beacon.receive = receive;
            p.beacon.view = p.view.radius;
        }
        for index in 0..self.players.len() {
            let (before, rest) = self.players.split_at_mut(index);
            let (p, after) = rest.split_first_mut().unwrap();
            let range = if enabled
                && !p.sneaking
                && !p.vitals.is_dead()
                && p.game_mode != GameMode::Spectator
                && p.effects.shared_flags() & 32 == 0
            {
                p.beacon.ranges.unwrap()[0]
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
            let all = p.beacon.changed(p.position, range, style, colour);
            if all {
                p.beacon.update(
                    p.uuid,
                    p.position,
                    range,
                    style,
                    colour,
                    before.iter().chain(after.iter()),
                );
            } else if !moved.is_empty() {
                let viewers = moved.iter().filter_map(|&i| match i.cmp(&index) {
                    std::cmp::Ordering::Less => Some(&before[i]),
                    std::cmp::Ordering::Greater => Some(&after[i - index - 1]),
                    std::cmp::Ordering::Equal => None,
                });
                p.beacon
                    .update(p.uuid, p.position, range, style, colour, viewers);
            }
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
                range(nbt, TRANSMIT, 0., [(5, mob.equipment("head"))])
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
            if marker.changed(mob.pos, range, style, colour) {
                marker.update(uuid, mob.pos, range, style, colour, self.players.iter());
            } else if !moved.is_empty() {
                marker.update(
                    uuid,
                    mob.pos,
                    range,
                    style,
                    colour,
                    moved.iter().map(|&i| &self.players[i]),
                );
            }
            true
        });
        self.entities.waypoints = waypoints;
    }
}
impl Beacon {
    fn changed(&self, position: [f64; 3], range: f64, style: &str, colour: Option<i32>) -> bool {
        self.last != Some((position, range))
            || self.colour != colour
            || self.style.as_deref().unwrap_or(DEFAULT) != style
    }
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
        self.last = Some((position, range));
        let old = self;
        let changed = colour != old.colour || style != old.style.as_deref().unwrap_or(DEFAULT);
        let mut bodies: [Option<Bytes>; 4] = Default::default();
        let mut remove = None;
        for viewer in viewers {
            let limit = range.min(viewer.beacon.receive);
            let [dx, dy, dz] = std::array::from_fn(|axis| position[axis] - viewer.position[axis]);
            let distance = dx * dx + dy * dy + dz * dz;
            let visible = limit > 0. && distance <= limit * limit;
            if (!visible || changed) && old.viewers.remove(&viewer.conn).is_some() {
                viewer.send_bytes(remove.get_or_insert_with(|| untrack(uuid)).clone());
            }
            if !visible {
                continue;
            }
            // Adjacent steps keep a marker's precision, even across a
            // view boundary. A jump starts a fresh marker, even if the
            // new precision happens to be the same.
            let chunk = ChunkPos {
                x: pos[0] >> 4,
                z: pos[2] >> 4,
            };
            let near = viewer.view.contains(chunk);
            let distant = distance > 332. * 332.;
            let previous = old.viewers.get(&viewer.conn).copied();
            let update = match previous {
                Some(Point::Block(last)) => {
                    last.into_iter()
                        .zip(pos)
                        .map(|(a, b)| a.abs_diff(b))
                        .sum::<u32>()
                        <= 1
                }
                Some(Point::Chunk(x, z)) => x.abs_diff(chunk.x).max(z.abs_diff(chunk.z)) <= 1,
                Some(Point::Azimuth(_)) => distant && !near,
                None => false,
            };
            let point = match (update, previous) {
                (true, Some(Point::Block(_))) => Point::Block(pos),
                (true, Some(Point::Chunk(..))) => Point::Chunk(chunk.x, chunk.z),
                _ if distant => {
                    let angle = crate::entity::mob::polar_angle(dz, -dx) as f32;
                    if update
                        && let Some(Point::Azimuth(last)) = previous
                        && (last - angle).abs() < 0.5_f32.to_radians()
                    {
                        continue;
                    }
                    Point::Azimuth(angle)
                }
                _ if near => Point::Block(pos),
                _ => Point::Chunk(chunk.x, chunk.z),
            };
            if update && previous == Some(point) {
                continue;
            }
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
