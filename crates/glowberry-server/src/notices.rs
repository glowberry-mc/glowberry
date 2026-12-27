//! News for clients of the management server. Code that changes something the
//! API reports sends a notice here, which costs a branch while nobody listens.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use serde_json::{Value, json};
use time::{OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};
use tokio::sync::broadcast;
use uuid::Uuid;

use crate::{
    admin::{DEFAULT_BAN_REASON, IpBanEntry, OpEntry, PlayerBanEntry},
    host::Instant,
};

/// Notices a client can fall behind by before it is disconnected.
const BACKLOG: usize = 1024;
/// Vanilla reports activity at most this often.
const ACTIVITY_INTERVAL: Duration = Duration::from_secs(30);

/// `None` inside while the management server is off.
#[derive(Clone, Default)]
pub(crate) struct Notices(Option<Arc<Channel>>);

struct Channel {
    #[cfg(not(target_arch = "wasm32"))]
    started: std::sync::atomic::AtomicBool,
    sender: broadcast::Sender<Arc<str>>,
    activity: Mutex<Option<Instant>>,
}

impl Notices {
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub fn new() -> Self {
        Self(Some(Arc::new(Channel {
            sender: broadcast::Sender::new(BACKLOG),
            activity: Mutex::default(),
            #[cfg(not(target_arch = "wasm32"))]
            started: std::sync::atomic::AtomicBool::new(false),
        })))
    }

    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub fn subscribe(&self) -> Option<broadcast::Receiver<Arc<str>>> {
        self.0.as_ref().map(|channel| channel.sender.subscribe())
    }

    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub fn are_heard(&self) -> bool {
        let channel = self.0.as_ref();
        channel.is_some_and(|channel| channel.sender.receiver_count() > 0)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn start(&self) {
        if let Some(channel) = &self.0 {
            channel
                .started
                .store(true, std::sync::atomic::Ordering::Release);
            self.send("server/started");
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn started(&self) -> bool {
        self.0
            .as_ref()
            .is_some_and(|c| c.started.load(std::sync::atomic::Ordering::Acquire))
    }

    pub fn send(&self, notice: &str) {
        self.publish(notice, || None);
    }

    /// Builds the detail only if someone is there to read it.
    pub fn send_with(&self, notice: &str, detail: impl FnOnce() -> Value) {
        self.publish(notice, || Some(detail()));
    }

    fn publish(&self, notice: &str, detail: impl FnOnce() -> Option<Value>) {
        if let Some(channel) = &self.0
            && self.are_heard()
        {
            let mut message = json!({
                "jsonrpc": "2.0",
                "method": format!("minecraft:notification/{notice}"),
            });
            if let Some(detail) = detail() {
                message["params"] = json!([detail]);
            }
            let _ = channel.sender.send(message.to_string().into());
        }
    }

    /// Someone has proved who they are and is about to join. As in vanilla, an
    /// offline login proves nothing and isn't reported.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub fn activity(&self) {
        let Some(channel) = &self.0 else {
            return;
        };
        let now = Instant::now();
        let mut last = channel.activity.lock().expect("activity lock poisoned");
        if last.is_none_or(|last| now - last >= ACTIVITY_INTERVAL) {
            *last = Some(now);
            self.send("server/activity");
        }
    }
}

pub(crate) fn player(id: Uuid, name: &str) -> Value {
    json!({ "id": id.to_string(), "name": name })
}

pub(crate) fn operator(entry: &OpEntry) -> Value {
    json!({
        "player": player(entry.uuid, &entry.name),
        "permissionLevel": entry.level,
        "bypassesPlayerLimit": entry.bypasses_player_limit,
    })
}

pub(crate) fn ban(entry: &PlayerBanEntry) -> Value {
    let mut ban = json!({ "player": player(entry.uuid, &entry.name) });
    add_terms(&mut ban, &entry.reason, &entry.source, entry.until());
    ban
}

pub(crate) fn ip_ban(entry: &IpBanEntry) -> Value {
    let mut ban = json!({ "ip": entry.ip });
    add_terms(&mut ban, &entry.reason, &entry.source, entry.until());
    ban
}

fn add_terms(ban: &mut Value, reason: &str, source: &str, until: Option<OffsetDateTime>) {
    if reason != DEFAULT_BAN_REASON {
        ban["reason"] = reason.into();
    }
    ban["source"] = source.into();
    let until = until.and_then(|until| until.checked_to_offset(UtcOffset::UTC));
    if let Some(until) = until.and_then(|until| {
        if until.millisecond() == 0 {
            return until.format(&Rfc3339).ok();
        }
        // Java prints exactly three fractional digits for non-zero milliseconds.
        until
            .format(time::macros::format_description!(
                "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]Z"
            ))
            .ok()
    }) {
        ban["expires"] = until.into();
    }
}
