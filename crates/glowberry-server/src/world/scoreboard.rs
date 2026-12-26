//! The board travels with level state. Each holder owns its scores, so repeated
//! awards never copy a name. Only customised scores need a compound.
use bytes::Bytes;
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{encode, packets::scoreboard as wire};
use std::collections::{BTreeMap, HashMap};
use uuid::Uuid;

const FILE: &str = "data/minecraft/scoreboard.dat";
const BARS: &str = "data/minecraft/custom_boss_events.dat";
pub const COLOURS: [&str; 16] = [
    "black",
    "dark_blue",
    "dark_green",
    "dark_aqua",
    "dark_red",
    "dark_purple",
    "gold",
    "gray",
    "dark_gray",
    "blue",
    "green",
    "aqua",
    "red",
    "light_purple",
    "yellow",
    "white",
];
pub const VISIBILITY: [&str; 4] = ["always", "never", "hideForOtherTeams", "hideForOwnTeam"];
pub const COLLISION: [&str; 4] = ["always", "never", "pushOtherTeams", "pushOwnTeam"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CollisionRule {
    Always,
    Never,
    PushOtherTeams,
    PushOwnTeam,
}
pub const BAR_COLOURS: [&str; 7] = ["pink", "blue", "red", "green", "yellow", "purple", "white"];
pub const OVERLAYS: [&str; 5] = [
    "progress",
    "notched_6",
    "notched_10",
    "notched_12",
    "notched_20",
];
pub fn index(names: &[&str], value: &str) -> Option<i32> {
    names.iter().position(|&n| n == value).map(|i| i as i32)
}
pub fn slot(name: &str) -> Option<i32> {
    index(&["list", "sidebar", "below_name"], name)
        .or_else(|| index(&COLOURS, name.strip_prefix("sidebar.team.")?).map(|x| x + 3))
}

#[derive(Default)]
pub struct Board {
    pub objectives: Vec<Compound>,
    pub holders: BTreeMap<Box<str>, Vec<Score>>,
    pub slots: Compound,
    pub teams: Vec<Team>,
    pub membership: BTreeMap<Box<str>, usize>,
    pub bars: BTreeMap<Box<str>, Bar>,
    extra: Compound,
    extra_bars: Compound,
    pub changed: bool,
    pub bars_changed: bool,
    unreadable: bool,
    bars_unreadable: bool,
}
pub struct Score {
    pub objective: usize,
    pub value: i32,
    pub enabled: bool,
    pub extra: Option<Box<Compound>>,
}
pub struct Team {
    pub data: Compound,
}
pub struct Bar {
    pub id: Uuid,
    pub data: Compound,
}

impl super::World {
    pub(crate) fn board(&self) -> &Board {
        &self.state().board
    }
    pub(crate) fn board_mut(&mut self) -> &mut Board {
        &mut self.state_mut().board
    }
}

fn records(data: &mut Compound, key: &str) -> impl Iterator<Item = Compound> {
    data.remove(key)
        .and_then(Tag::into_list)
        .unwrap_or_default()
        .into_vec()
        .into_iter()
        .filter_map(Tag::into_compound)
}
fn format(data: &Compound) -> Option<wire::Format<'_>> {
    let f = data.compound("format")?;
    match f.str("type")?.trim_start_matches("minecraft:") {
        "blank" => Some(wire::Format::Blank),
        "fixed" => Some(wire::Format::Fixed(f.get("value")?)),
        "styled" => Some(wire::Format::Styled(f.get("style")?)),
        _ => None,
    }
}
impl Board {
    pub(crate) fn load<E: std::fmt::Display>(
        read: impl Fn(&str) -> Result<Option<Compound>, E>,
    ) -> Self {
        let mut board = Self::default();
        let load = |path, failed: &mut bool| match read(path) {
            Ok(data) => data.unwrap_or_default(),
            Err(error) => {
                tracing::warn!(%error,path,"leaving unreadable file alone");
                *failed = true;
                Compound::new()
            }
        };
        let mut data = load(FILE, &mut board.unreadable);
        board.objectives = records(&mut data, "Objectives").collect();
        board.slots = data
            .remove("DisplaySlots")
            .and_then(Tag::into_compound)
            .unwrap_or_default();
        board.teams = records(&mut data, "Teams")
            .enumerate()
            .map(|(id, mut data)| {
                for name in data
                    .remove("Players")
                    .and_then(Tag::into_list)
                    .unwrap_or_default()
                    .into_vec()
                    .into_iter()
                    .filter_map(Tag::into_str)
                {
                    board.membership.insert(name, id);
                }
                Team { data }
            })
            .collect();
        board.extra = data;
        board.restore_scores(None);
        let bars = load(BARS, &mut board.bars_unreadable);
        for (key, tag) in bars.iter() {
            if let Some(data) = tag.as_compound().filter(|n| n.contains("Name")) {
                board.bars.insert(
                    key.into(),
                    Bar {
                        id: crate::host::uuid(),
                        data: data.clone(),
                    },
                );
            } else {
                board.extra_bars.insert(key, tag.clone());
            }
        }
        board
    }

    pub(crate) fn add_objective(&mut self, data: Compound) {
        self.objectives.push(data);
        self.restore_scores(Some(self.objectives.len() - 1));
    }

    /// Restore scores as soon as their objective returns, so a restart
    /// cannot change them or bring back a score reset in the meantime.
    fn restore_scores(&mut self, added: Option<usize>) {
        let Some(Tag::List(scores)) = self.extra.remove("PlayerScores") else {
            return;
        };
        // Match objective() even when the file repeats a name or omits it.
        let mut objectives = HashMap::new();
        if !scores.is_empty() {
            for (id, objective) in self.objectives.iter().enumerate() {
                if let Some(name) = objective.str("Name") {
                    objectives.entry(name).or_insert(id);
                }
            }
        }
        let mut unused = Vec::new();
        for tag in scores.into_vec() {
            let Some(mut entry) = tag.into_compound() else {
                continue;
            };
            if added.is_some_and(|id| entry.str("Objective") != Some(self.name(id))) {
                unused.push(Tag::compound(entry));
                continue;
            }
            let Some(&id) = entry.str("Objective").and_then(|s| objectives.get(s)) else {
                tracing::warn!(holder=?entry.str("Name"), objective=?entry.str("Objective"), "skipping score with missing objective");
                unused.push(Tag::compound(entry));
                continue;
            };
            if entry.str("Name").is_none() {
                tracing::warn!(objective=?entry.str("Objective"), "skipping score with missing holder");
                unused.push(Tag::compound(entry));
                continue;
            }
            let name = entry.remove("Name").and_then(Tag::into_str).unwrap();
            entry.remove("Objective");
            let value = entry
                .remove("Score")
                .and_then(|v| v.as_int())
                .unwrap_or_default();
            let enabled = !entry
                .remove("Locked")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let scores = self
                .holders
                .entry(name)
                .or_insert_with(|| Vec::with_capacity(1));
            // Earlier saves wrote live scores first and appended stale copies.
            if scores.iter().any(|score| score.objective == id) {
                continue;
            }
            scores.push(Score {
                objective: id,
                value,
                enabled,
                extra: (!entry.is_empty()).then(|| Box::new(entry)),
            });
        }
        if !unused.is_empty() {
            self.extra.insert("PlayerScores", unused);
        }
    }

    pub(crate) fn save(&self, write: impl Fn(&'static str, Compound)) {
        if self.changed && !self.unreadable {
            let mut data = self.extra.clone();
            data.insert(
                "Objectives",
                self.objectives
                    .iter()
                    .cloned()
                    .map(Tag::compound)
                    .collect::<Vec<_>>(),
            );
            data.insert("DisplaySlots", self.slots.clone());
            data.insert(
                "Teams",
                self.teams_with_members(Tag::string)
                    .map(|(team, players)| {
                        Tag::compound(team.data.clone().with("Players", players))
                    })
                    .collect::<Vec<_>>(),
            );
            let mut scores = vec![];
            for (name, entries) in &self.holders {
                for score in entries {
                    let mut entry = score.extra.as_deref().cloned().unwrap_or_default();
                    entry.insert("Name", name.clone());
                    entry.insert("Objective", self.name(score.objective));
                    entry.insert("Score", score.value);
                    entry.insert("Locked", !score.enabled);
                    scores.push(Tag::compound(entry));
                }
            }
            if let Some(Tag::List(unused)) = data.remove("PlayerScores") {
                scores.extend(unused.into_vec());
            }
            data.insert("PlayerScores", scores);
            write(FILE, data)
        }
        if self.bars_changed && !self.bars_unreadable {
            let mut data = self.extra_bars.clone();
            for (key, bar) in &self.bars {
                data.insert(key.clone(), bar.data.clone());
            }
            write(BARS, data)
        }
    }
    pub fn name(&self, id: usize) -> &str {
        self.objectives[id].str("Name").unwrap_or_default()
    }
    pub fn objective(&self, name: &str) -> Option<usize> {
        self.objectives
            .iter()
            .position(|n| n.str("Name") == Some(name))
    }
    pub fn visible(&self, id: usize) -> bool {
        self.slots
            .iter()
            .any(|(_, v)| v.as_str() == Some(self.name(id)))
    }
    pub fn team(&self, holder: &str) -> Option<&Team> {
        self.teams.get(*self.membership.get(holder)?)
    }
    pub fn team_index(&self, holder: &str) -> Option<usize> {
        self.membership.get(holder).copied()
    }
    pub fn entity_team_index(&self, uuid: u128) -> Option<usize> {
        if self.membership.is_empty() {
            return None;
        }
        let mut buf = [0u8; 36];
        let name = Uuid::from_u128(uuid).hyphenated().encode_lower(&mut buf);
        self.team_index(name)
    }
    /// Vanilla's team collision rule: `pushOtherTeams` only collides within the
    /// same team, while `pushOwnTeam` only collides with other teams or unteamed
    /// entities.
    pub fn allows_push(&self, a: Option<usize>, b: Option<usize>) -> bool {
        if self.teams.is_empty() {
            return true;
        }
        let rule_a = a
            .and_then(|i| self.teams.get(i))
            .map_or(CollisionRule::Always, Team::collision_rule);
        let rule_b = b
            .and_then(|i| self.teams.get(i))
            .map_or(CollisionRule::Always, Team::collision_rule);
        if rule_a == CollisionRule::Never || rule_b == CollisionRule::Never {
            return false;
        }
        let same = a.is_some() && a == b;
        if same {
            rule_a != CollisionRule::PushOwnTeam
        } else {
            rule_a != CollisionRule::PushOtherTeams && rule_b != CollisionRule::PushOtherTeams
        }
    }
    /// Visit teams in registration order, keeping the membership map's name order.
    pub(crate) fn teams_with_members<'a, T>(
        &'a self,
        member: impl Fn(&'a str) -> T,
    ) -> impl Iterator<Item = (&'a Team, Vec<T>)> {
        let mut groups: Vec<Vec<T>> = (0..self.teams.len()).map(|_| Vec::new()).collect();
        for (name, &id) in &self.membership {
            if let Some(group) = groups.get_mut(id) {
                group.push(member(name));
            }
        }
        self.teams.iter().zip(groups)
    }

    pub fn members(&self, id: usize) -> impl Iterator<Item = &str> {
        self.membership
            .iter()
            .filter_map(move |(name, &team)| (team == id).then_some(name.as_ref()))
    }
    pub fn in_team(&self, name: &str, team: &Team) -> bool {
        self.team(name).is_some_and(|t| std::ptr::eq(t, team))
    }
    pub fn score(&self, name: &str, id: usize) -> Option<&Score> {
        self.holders.get(name)?.iter().find(|s| s.objective == id)
    }
    pub fn score_mut(&mut self, name: &str, id: usize) -> &mut Score {
        self.changed = true;
        if !self.holders.contains_key(name) {
            self.holders.insert(name.into(), Vec::with_capacity(1));
        }
        let entries = self.holders.get_mut(name).unwrap();
        let i = entries
            .iter()
            .position(|s| s.objective == id)
            .unwrap_or_else(|| {
                entries.push(Score {
                    objective: id,
                    value: 0,
                    enabled: false,
                    extra: None,
                });
                entries.len() - 1
            });
        &mut entries[i]
    }
    pub fn objective_packet(&self, id: usize, update: bool) -> Bytes {
        let data = &self.objectives[id];
        let name = self.name(id);
        encode(&wire::Objective {
            name,
            change: Some(wire::ObjectiveInfo {
                update,
                title: data.get("DisplayName").unwrap_or(&Tag::string(name)),
                hearts: data.str("RenderType") == Some("hearts"),
                format: format(data),
            }),
        })
    }
    pub fn score_packet(&self, name: &str, score: &Score) -> Bytes {
        let extra = score.extra.as_deref();
        encode(&wire::Score {
            holder: name,
            objective: self.name(score.objective),
            value: score.value,
            display: extra.and_then(|n| n.get("display")),
            format: extra.and_then(format),
        })
    }
    pub fn initial(&self, id: usize, mut send: impl FnMut(Bytes)) {
        send(self.objective_packet(id, false));
        for (key, v) in self.slots.iter() {
            if v.as_str() == Some(self.name(id))
                && let Some(slot) = slot(key)
            {
                send(encode(&wire::Display(slot, self.name(id))))
            }
        }
        for (name, scores) in &self.holders {
            for score in scores.iter().filter(|s| s.objective == id) {
                send(self.score_packet(name, score))
            }
        }
    }
}
impl Team {
    pub fn name(&self) -> &str {
        self.data.str("Name").unwrap_or_default()
    }
    pub fn collision_rule(&self) -> CollisionRule {
        match self.data.str("CollisionRule").unwrap_or("always") {
            "never" => CollisionRule::Never,
            "pushOtherTeams" => CollisionRule::PushOtherTeams,
            "pushOwnTeam" => CollisionRule::PushOwnTeam,
            _ => CollisionRule::Always,
        }
    }
    pub fn packet(&self, members: Option<&[&str]>) -> Bytes {
        let data = &self.data;
        let empty = Tag::string("");
        let title = Tag::string(self.name());
        let info = wire::TeamInfo {
            title: data.get("DisplayName").unwrap_or(&title),
            prefix: data.get("MemberNamePrefix").unwrap_or(&empty),
            suffix: data.get("MemberNameSuffix").unwrap_or(&empty),
            visibility: index(
                &VISIBILITY,
                data.str("NameTagVisibility").unwrap_or("always"),
            )
            .unwrap_or_default(),
            collision: index(&COLLISION, data.str("CollisionRule").unwrap_or("always"))
                .unwrap_or_default(),
            colour: index(&COLOURS, data.str("TeamColor").unwrap_or("reset")),
            flags: u8::from(data.bool("AllowFriendlyFire").unwrap_or(true))
                | u8::from(data.bool("SeeFriendlyInvisibles").unwrap_or(true)) << 1,
        };
        if let Some(members) = members {
            encode(&wire::Team(
                self.name(),
                wire::TeamChange::Create(info, members),
            ))
        } else {
            encode(&wire::Team(self.name(), wire::TeamChange::Update(info)))
        }
    }
}
impl Bar {
    pub fn progress(&self) -> f32 {
        (self.data.int("Value").unwrap_or(0) as f32
            / self.data.int("Max").unwrap_or(100).max(1) as f32)
            .clamp(0., 1.)
    }
    pub fn style(&self) -> (i32, i32) {
        (
            index(&BAR_COLOURS, self.data.str("Color").unwrap_or("white")).unwrap_or(6),
            index(&OVERLAYS, self.data.str("Overlay").unwrap_or("progress")).unwrap_or(0),
        )
    }
    pub fn add(&self) -> Bytes {
        let (colour, overlay) = self.style();
        let flags = ["DarkenScreen", "PlayBossMusic", "CreateWorldFog"]
            .iter()
            .enumerate()
            .fold(0, |n, (i, key)| {
                n | (u8::from(self.data.bool(key).unwrap_or(false)) << i)
            });
        encode(&wire::BossEvent(
            self.id,
            wire::BossChange::Add {
                title: self.data.get("Name").unwrap(),
                progress: self.progress(),
                colour,
                overlay,
                flags,
            },
        ))
    }
    pub fn shown(&self, id: Uuid) -> bool {
        self.data.bool("Visible").unwrap_or(false) && self.member(id)
    }
    pub fn member(&self, id: Uuid) -> bool {
        self.data
            .list("Players")
            .unwrap_or_default()
            .iter()
            .any(|v| v.as_int_array() == Some(&uuid_words(id)))
    }
}
pub fn uuid_words(id: Uuid) -> [i32; 4] {
    std::array::from_fn(|i| (id.as_u128() >> (96 - i * 32)) as i32)
}
pub fn colour(name: &str) -> Option<i32> {
    let i = index(&COLOURS, name)?;
    Some(
        [
            0, 0xaa, 0xaa00, 0xaaaa, 0xaa0000, 0xaa00aa, 0xffaa00, 0xaaaaaa, 0x555555, 0x5555ff,
            0x55ff55, 0x55ffff, 0xff5555, 0xff55ff, 0xffff55, 0xffffff,
        ][i as usize],
    )
}
