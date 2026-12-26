//! Functions `/schedule` has put off. The level owns one list and saves it as
//! vanilla does.

use std::collections::VecDeque;
use std::sync::Arc;

use glowberry_nbt::{Compound, Tag};

use super::World;

pub(super) const FILE: &str = "data/minecraft/scheduled_events.dat";
const FUNCTION: &str = "minecraft:function";
const TAG: &str = "minecraft:function_tag";

pub(crate) struct Event {
    /// The function's id, or a tag's after a `#`.
    name: Box<str>,
    at: i64,
}

impl Event {
    pub(crate) fn name(&self) -> &str {
        &self.name
    }
}

#[derive(Default)]
pub(super) struct Schedule {
    /// The earliest first, and those due together in the order they were
    /// scheduled.
    events: VecDeque<Event>,
    /// Started, and still held by a function that waits. A save keeps these,
    /// so that they start again if the server stops before they finish.
    started: Vec<Arc<Event>>,
    changed: bool,
    /// The file couldn't be read, so it is left for repair.
    keep_file: bool,
}

impl Schedule {
    pub(super) fn load(data: Result<Option<Compound>, impl std::fmt::Display>) -> Self {
        let data = match data {
            Ok(data) => data,
            Err(error) => {
                tracing::warn!(%error, "cannot read scheduled_events.dat, keeping new schedules in memory");
                return Self {
                    keep_file: true,
                    ..Self::default()
                };
            }
        };
        let mut events = Vec::new();
        for entry in data
            .iter()
            .flat_map(|data| data.list("events").unwrap_or_default())
        {
            let event = entry.as_compound().and_then(|entry| {
                let callback = entry.compound("callback")?;
                let id = callback.str("id")?;
                let name = match callback.str("type")? {
                    FUNCTION => id.into(),
                    TAG => format!("#{id}").into(),
                    _ => return None,
                };
                Some(Event {
                    name,
                    at: entry.long("trigger_time")?,
                })
            });
            match event {
                Some(event) => events.push(event),
                None => tracing::warn!("ignoring a scheduled event that isn't a function"),
            }
        }
        events.sort_by_key(|event| event.at);
        Self {
            events: events.into(),
            ..Self::default()
        }
    }

    /// The file's contents, if they have changed since the last save.
    pub(super) fn unsaved(&mut self) -> Option<Compound> {
        let before = self.started.len();
        self.started.retain(|event| Arc::strong_count(event) > 1);
        self.changed |= self.started.len() != before;
        if self.keep_file || !std::mem::take(&mut self.changed) {
            return None;
        }
        let started = self.started.iter().map(|event| &**event);
        let events = started.chain(&self.events).map(|event| {
            let (id, kind) = match event.name.strip_prefix('#') {
                Some(id) => (id, TAG),
                None => (event.name.as_ref(), FUNCTION),
            };
            Tag::compound(
                Compound::new()
                    .with("id", event.name.as_ref())
                    .with("trigger_time", event.at)
                    .with(
                        "callback",
                        Compound::new().with("type", kind).with("id", id),
                    ),
            )
        });
        Some(Compound::new().with("events", Tag::list(events.collect::<Vec<_>>())))
    }
}

impl World {
    /// Puts a function or `#tag` off until the game time `at`. Asking for the
    /// same one at the same time again changes nothing.
    pub(crate) fn schedule_function(&mut self, name: &str, at: i64, replace: bool) {
        if replace {
            self.unschedule(name);
        }
        let schedule = &mut self.state_mut().schedule;
        let events = &mut schedule.events;
        // Insert after this tick's other events. A replacement has already
        // removed every occurrence of the name.
        let index = if events.back().is_none_or(|event| event.at <= at) {
            events.len()
        } else {
            events.partition_point(|event| event.at <= at)
        };
        if !replace && index > 0 && events[index - 1].at == at {
            let start = events.partition_point(|event| event.at < at);
            if events
                .range(start..index)
                .any(|event| event.name.as_ref() == name)
            {
                return;
            }
        }
        let name = name.into();
        events.insert(index, Event { name, at });
        schedule.changed = true;
    }

    /// Drops every schedule under this name and says how many there were.
    pub(crate) fn unschedule(&mut self, name: &str) -> usize {
        let schedule = &mut self.state_mut().schedule;
        let events = &mut schedule.events;
        let matches = |event: &Event| event.name.as_ref() == name;
        let Some(first) = events.iter().position(matches) else {
            return 0;
        };
        schedule.changed = true;
        // For a single match the deque can move just the shorter side.
        if !events.range(first + 1..).any(matches) {
            events.remove(first);
            return 1;
        }
        let before = events.len();
        events.retain(|event| !matches(event));
        before - events.len()
    }

    /// The next function whose time has come.
    pub(crate) fn next_scheduled(&mut self) -> Option<Arc<Event>> {
        let now = self.game_time();
        let schedule = &mut self.state_mut().schedule;
        schedule.events.front().filter(|event| event.at <= now)?;
        schedule.changed = true;
        schedule
            .started
            .retain(|event| Arc::strong_count(event) > 1);
        let event = Arc::new(schedule.events.pop_front()?);
        schedule.started.push(Arc::clone(&event));
        Some(event)
    }

    pub(crate) fn scheduled(&self) -> impl Iterator<Item = &str> {
        self.state()
            .schedule
            .events
            .iter()
            .map(|event| event.name.as_ref())
    }
}
