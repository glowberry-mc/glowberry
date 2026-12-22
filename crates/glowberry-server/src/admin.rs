//! Vanilla server lists: `ops.json`, `whitelist.json`, `banned-players.json`
//! and `banned-ips.json`.
//!
//! Shared between login checks on network tasks and admin commands on the game
//! thread. Every file is read and written in vanilla's JSON layout so servers
//! can swap between Glowberry and vanilla without converting lists.

#[cfg(not(target_arch = "wasm32"))]
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};
use std::{net::IpAddr, time::UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
#[cfg(not(target_arch = "wasm32"))]
use tracing::warn;
use uuid::Uuid;

use crate::notices::{self, Notices};

/// Vanilla's default ban reason when none is given.
pub const DEFAULT_BAN_REASON: &str = "Banned by an operator.";

const OPS_FILE: &str = "ops.json";
const WHITELIST_FILE: &str = "whitelist.json";
const BANNED_PLAYERS_FILE: &str = "banned-players.json";
const BANNED_IPS_FILE: &str = "banned-ips.json";

mod uuid_str {
    use serde::{Deserialize, Deserializer, Serializer, de};
    use uuid::Uuid;

    pub fn serialize<S: Serializer>(uuid: &Uuid, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&uuid.to_string())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Uuid, D::Error> {
        let text = String::deserialize(deserializer)?;
        Uuid::parse_str(&text).map_err(de::Error::custom)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpEntry {
    #[serde(with = "uuid_str")]
    pub uuid: Uuid,
    pub name: String,
    pub level: u8,
    #[serde(rename = "bypassesPlayerLimit", default)]
    pub bypasses_player_limit: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WhitelistEntry {
    #[serde(with = "uuid_str")]
    pub uuid: Uuid,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayerBanEntry {
    #[serde(with = "uuid_str")]
    pub uuid: Uuid,
    pub name: String,
    #[serde(deserialize_with = "read_ban_date")]
    pub created: String,
    pub source: String,
    #[serde(deserialize_with = "read_ban_date")]
    pub expires: String,
    /// Vanilla leaves this out when none was given.
    #[serde(default = "default_reason")]
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpBanEntry {
    pub ip: String,
    #[serde(deserialize_with = "read_ban_date")]
    pub created: String,
    pub source: String,
    #[serde(deserialize_with = "read_ban_date")]
    pub expires: String,
    /// Vanilla leaves this out when none was given.
    #[serde(default = "default_reason")]
    pub reason: String,
}

fn default_reason() -> String {
    DEFAULT_BAN_REASON.to_owned()
}

impl PlayerBanEntry {
    /// When the ban ends, or `None` if it doesn't.
    pub fn until(&self) -> Option<OffsetDateTime> {
        parse_ban_date(&self.expires)
    }
}

impl IpBanEntry {
    pub fn until(&self) -> Option<OffsetDateTime> {
        parse_ban_date(&self.expires)
    }
}

#[derive(Default)]
pub struct AdminLists {
    pub notices: Notices,
    #[cfg(not(target_arch = "wasm32"))]
    dir: Option<PathBuf>,
    ops: Vec<OpEntry>,
    whitelist: Vec<WhitelistEntry>,
    whitelist_enabled: bool,
    banned_players: Vec<PlayerBanEntry>,
    banned_ips: Vec<IpBanEntry>,
}

impl AdminLists {
    #[cfg(not(target_arch = "wasm32"))]
    fn write_list<T: Serialize>(&self, name: &str, entries: &[T]) {
        if let Some(dir) = &self.dir {
            write_list(&dir.join(name), entries, name);
        }
    }

    // Local lists live only for this session.
    #[cfg(target_arch = "wasm32")]
    fn write_list<T>(&self, _: &str, _: &[T]) {}

    #[cfg(not(target_arch = "wasm32"))]
    pub fn load(dir: impl Into<PathBuf>, whitelist_enabled: bool) -> Self {
        let dir = dir.into();
        let mut ops: Vec<OpEntry> = read_list(&dir.join(OPS_FILE), OPS_FILE);
        for entry in &mut ops {
            entry.level = entry.level.min(4);
        }
        let whitelist = read_list(&dir.join(WHITELIST_FILE), WHITELIST_FILE);
        let banned_players = read_list(&dir.join(BANNED_PLAYERS_FILE), BANNED_PLAYERS_FILE);
        let banned_ips = read_list(&dir.join(BANNED_IPS_FILE), BANNED_IPS_FILE);
        Self {
            notices: Notices::default(),
            dir: Some(dir),
            ops,
            whitelist,
            whitelist_enabled,
            banned_players,
            banned_ips,
        }
    }

    pub fn permission(&self, uuid: Uuid) -> u8 {
        self.ops
            .iter()
            .find(|entry| entry.uuid == uuid)
            .map_or(0, |entry| entry.level)
    }

    pub fn has_operators(&self) -> bool {
        !self.ops.is_empty()
    }

    pub fn is_operator(&self, uuid: Uuid) -> bool {
        self.ops.iter().any(|entry| entry.uuid == uuid)
    }

    pub fn bypasses_player_limit(&self, uuid: Uuid) -> bool {
        self.ops
            .iter()
            .find(|entry| entry.uuid == uuid)
            .is_some_and(|entry| entry.bypasses_player_limit)
    }

    #[cfg(test)]
    pub fn op(&mut self, uuid: Uuid, name: String) -> bool {
        self.grant(uuid, name, 4)
    }

    pub fn grant(&mut self, uuid: Uuid, name: String, level: u8) -> bool {
        if self.is_operator(uuid) {
            return false;
        }
        self.set_operator(OpEntry {
            uuid,
            name,
            level,
            bypasses_player_limit: false,
        });
        true
    }

    /// Adds an operator or replaces their level.
    pub fn set_operator(&mut self, entry: OpEntry) {
        self.ops.retain(|other| other.uuid != entry.uuid);
        self.notices
            .send_with("operators/added", || notices::operator(&entry));
        self.ops.push(entry);
        self.write_list(OPS_FILE, &self.ops);
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn operators(&self) -> &[OpEntry] {
        &self.ops
    }

    pub fn deop(&mut self, uuid: Uuid) -> bool {
        let Some(index) = self.ops.iter().position(|entry| entry.uuid == uuid) else {
            return false;
        };
        let entry = self.ops.remove(index);
        self.notices
            .send_with("operators/removed", || notices::operator(&entry));
        self.write_list(OPS_FILE, &self.ops);
        true
    }

    pub fn op_names(&self) -> Vec<String> {
        self.ops.iter().map(|entry| entry.name.clone()).collect()
    }

    pub fn allowed(&self, uuid: Uuid) -> bool {
        !self.whitelist_enabled || self.whitelist.iter().any(|e| e.uuid == uuid)
    }

    pub fn set_whitelist_enabled(&mut self, enabled: bool) -> bool {
        if self.whitelist_enabled == enabled {
            return false;
        }
        self.whitelist_enabled = enabled;
        true
    }

    pub fn reload_whitelist(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(dir) = &self.dir {
            self.whitelist = read_list(&dir.join(WHITELIST_FILE), WHITELIST_FILE);
        }
    }

    pub fn whitelist_add(&mut self, uuid: Uuid, name: String) -> bool {
        if self.whitelist.iter().any(|entry| entry.uuid == uuid) {
            return false;
        }
        self.notices
            .send_with("allowlist/added", || notices::player(uuid, &name));
        self.whitelist.push(WhitelistEntry { uuid, name });
        self.write_list(WHITELIST_FILE, &self.whitelist);
        true
    }

    pub fn whitelist_remove(&mut self, uuid: Uuid) -> bool {
        let Some(index) = self.whitelist.iter().position(|entry| entry.uuid == uuid) else {
            return false;
        };
        let entry = self.whitelist.remove(index);
        self.notices
            .send_with("allowlist/removed", || notices::player(uuid, &entry.name));
        self.write_list(WHITELIST_FILE, &self.whitelist);
        true
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn whitelist(&self) -> &[WhitelistEntry] {
        &self.whitelist
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn whitelist_enabled(&self) -> bool {
        self.whitelist_enabled
    }

    pub fn whitelist_names(&self) -> Vec<String> {
        self.whitelist
            .iter()
            .map(|entry| entry.name.clone())
            .collect()
    }

    pub fn ban_player(
        &mut self,
        uuid: Uuid,
        name: String,
        source: String,
        reason: Option<String>,
    ) -> Option<PlayerBanEntry> {
        self.prune_expired_players();
        if self.banned_players.iter().any(|entry| entry.uuid == uuid) {
            return None;
        }
        Some(self.set_player_ban(uuid, name, source, reason, None))
    }

    /// Bans a player until a time, or for good. Replaces an earlier ban.
    pub fn set_player_ban(
        &mut self,
        uuid: Uuid,
        name: String,
        source: String,
        reason: Option<String>,
        until: Option<OffsetDateTime>,
    ) -> PlayerBanEntry {
        let entry = PlayerBanEntry {
            uuid,
            name,
            created: format_ban_date(now()),
            source,
            expires: until.map_or_else(|| "forever".to_owned(), format_ban_date),
            reason: reason.unwrap_or_else(|| DEFAULT_BAN_REASON.to_owned()),
        };
        self.banned_players.retain(|other| other.uuid != uuid);
        self.notices
            .send_with("bans/added", || notices::ban(&entry));
        self.banned_players.push(entry.clone());
        self.write_list(BANNED_PLAYERS_FILE, &self.banned_players);
        entry
    }

    pub fn pardon_player(&mut self, uuid: Uuid) -> bool {
        self.prune_expired_players();
        let mut bans = self.banned_players.iter();
        let Some(index) = bans.position(|entry| entry.uuid == uuid) else {
            return false;
        };
        let entry = self.banned_players.remove(index);
        self.notices
            .send_with("bans/removed", || notices::player(uuid, &entry.name));
        self.write_list(BANNED_PLAYERS_FILE, &self.banned_players);
        true
    }

    pub fn ban_ip(
        &mut self,
        ip: String,
        source: String,
        reason: Option<String>,
    ) -> Option<IpBanEntry> {
        self.prune_expired_ips();
        if self.banned_ips.iter().any(|entry| entry.ip == ip) {
            return None;
        }
        Some(self.set_ip_ban(ip, source, reason, None))
    }

    pub fn set_ip_ban(
        &mut self,
        ip: String,
        source: String,
        reason: Option<String>,
        until: Option<OffsetDateTime>,
    ) -> IpBanEntry {
        let entry = IpBanEntry {
            ip,
            created: format_ban_date(now()),
            source,
            expires: until.map_or_else(|| "forever".to_owned(), format_ban_date),
            reason: reason.unwrap_or_else(|| DEFAULT_BAN_REASON.to_owned()),
        };
        self.banned_ips.retain(|other| other.ip != entry.ip);
        self.notices
            .send_with("ip_bans/added", || notices::ip_ban(&entry));
        self.banned_ips.push(entry.clone());
        self.write_list(BANNED_IPS_FILE, &self.banned_ips);
        entry
    }

    pub fn pardon_ip(&mut self, ip: &str) -> bool {
        self.prune_expired_ips();
        let before = self.banned_ips.len();
        self.banned_ips.retain(|entry| entry.ip != ip);
        if self.banned_ips.len() == before {
            return false;
        }
        self.notices.send_with("ip_bans/removed", || ip.into());
        self.write_list(BANNED_IPS_FILE, &self.banned_ips);
        true
    }

    pub fn banned_players(&mut self) -> Vec<PlayerBanEntry> {
        self.prune_expired_players();
        self.banned_players.clone()
    }

    pub fn banned_ips(&mut self) -> Vec<IpBanEntry> {
        self.prune_expired_ips();
        self.banned_ips.clone()
    }

    fn profiles(&self) -> impl Iterator<Item = (Uuid, &str)> {
        self.ops
            .iter()
            .map(|e| (e.uuid, e.name.as_str()))
            .chain(self.whitelist.iter().map(|e| (e.uuid, e.name.as_str())))
            .chain(
                self.banned_players
                    .iter()
                    .map(|e| (e.uuid, e.name.as_str())),
            )
    }

    pub fn profile_by_id(&self, id: Uuid) -> Option<(Uuid, String)> {
        self.profiles()
            .find(|(uuid, _)| *uuid == id)
            .map(|(_, name)| (id, name.to_owned()))
    }

    pub fn find_known_profile(&self, name: &str) -> Option<(Uuid, String)> {
        self.profiles()
            .find(|(_, n)| n.eq_ignore_ascii_case(name))
            .map(|(id, n)| (id, n.to_owned()))
    }

    /// Checks player bans, whitelist and IP bans in vanilla's login order.
    /// Returns a JSON text component for `login_disconnect` if refused.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn check_login(&mut self, uuid: Uuid, ip: IpAddr) -> Result<(), String> {
        self.check_login_as(uuid, ip, self.is_operator(uuid))
    }

    /// Local hosts choose the role for this login. Check it before changing
    /// the operator list so a refused login never grants permissions.
    pub fn check_login_as(&mut self, uuid: Uuid, ip: IpAddr, operator: bool) -> Result<(), String> {
        self.prune_expired_players();
        if let Some(ban) = self.banned_players.iter().find(|entry| entry.uuid == uuid) {
            return Err(ban_disconnect_json(
                "multiplayer.disconnect.banned.reason",
                "multiplayer.disconnect.banned.expiration",
                &ban.reason,
                &ban.expires,
            ));
        }
        if !operator && !self.allowed(uuid) {
            return Err(
                serde_json::json!({ "translate": "multiplayer.disconnect.not_whitelisted" })
                    .to_string(),
            );
        }
        self.prune_expired_ips();
        let ip_str = ip.to_string();
        if let Some(ban) = self.banned_ips.iter().find(|entry| entry.ip == ip_str) {
            return Err(ban_disconnect_json(
                "multiplayer.disconnect.banned_ip.reason",
                "multiplayer.disconnect.banned_ip.expiration",
                &ban.reason,
                &ban.expires,
            ));
        }
        Ok(())
    }

    fn prune_expired_players(&mut self) {
        let now = now();
        let before = self.banned_players.len();
        self.banned_players
            .retain(|entry| !is_expired(&entry.expires, now));
        if self.banned_players.len() != before {
            self.write_list(BANNED_PLAYERS_FILE, &self.banned_players);
        }
    }

    fn prune_expired_ips(&mut self) {
        let now = now();
        let before = self.banned_ips.len();
        self.banned_ips
            .retain(|entry| !is_expired(&entry.expires, now));
        if self.banned_ips.len() != before {
            self.write_list(BANNED_IPS_FILE, &self.banned_ips);
        }
    }
}

fn ban_disconnect_json(
    reason_key: &str,
    expiration_key: &str,
    reason: &str,
    expires: &str,
) -> String {
    let mut base = serde_json::json!({
        "translate": reason_key,
        "with": [reason],
    });
    if let Some(expires) = parse_ban_date(expires).and_then(expiry_message) {
        base["extra"] = serde_json::json!([{
            "translate": expiration_key,
            "with": [expires],
        }]);
    }
    base.to_string()
}

#[cfg(not(target_arch = "wasm32"))]
fn read_list<T: for<'de> Deserialize<'de>>(path: &Path, label: &str) -> Vec<T> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Vec::new(),
        Err(error) => {
            warn!(%error, "could not read {label}");
            return Vec::new();
        }
    };
    match serde_json::from_slice(&bytes) {
        Ok(entries) => entries,
        Err(error) => {
            warn!(%error, "could not parse {label}");
            Vec::new()
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn write_list<T: Serialize>(path: &Path, entries: &[T], label: &str) {
    let Ok(bytes) = serde_json::to_vec_pretty(entries) else {
        warn!("could not encode {label}");
        return;
    };
    let temp = path.with_extension("json.tmp");
    if let Err(error) = fs::write(&temp, &bytes).and_then(|()| fs::rename(&temp, path)) {
        warn!(%error, "could not write {label}");
    }
}

fn now() -> OffsetDateTime {
    crate::host::system_time()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|since| OffsetDateTime::from_unix_timestamp(since.as_secs() as i64).ok())
        .unwrap_or(OffsetDateTime::UNIX_EPOCH)
}

const BAN_DATE: &[time::format_description::BorrowedFormatItem<'static>] = time::macros::format_description!(
    "[year]-[month]-[day] [hour]:[minute]:[second] [offset_hour sign:mandatory][offset_minute]"
);

/// Keeps whatever it can't read as a date, so one bad entry doesn't lose the
/// list. Such a ban never ends.
fn read_ban_date<'de, D: serde::Deserializer<'de>>(input: D) -> Result<String, D::Error> {
    let text = match serde_json::Value::deserialize(input)? {
        serde_json::Value::String(text) => text,
        other => other.to_string(),
    };
    Ok(parse_ban_date(&text).map_or(text, format_ban_date))
}

/// The same instant on the server's clock, or as it is if that falls outside
/// the years a date can hold.
fn local_time(instant: OffsetDateTime) -> OffsetDateTime {
    use time::UtcOffset;
    let offset = UtcOffset::local_offset_at(instant).unwrap_or(UtcOffset::UTC);
    instant.checked_to_offset(offset).unwrap_or(instant)
}

fn format_ban_date(date: OffsetDateTime) -> String {
    let local = local_time(date).format(BAN_DATE);
    local.expect("every date has the parts of a ban date")
}

fn parse_ban_date(text: &str) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(text, BAN_DATE).ok()
}

// Locale.ROOT distinguishes UTC from other zones at zero offset, including London in winter.
fn utc_zone() -> bool {
    let zone = std::env::var_os("TZ")
        .map(std::path::PathBuf::from)
        .or_else(|| std::fs::canonicalize("/etc/localtime").ok());
    zone.as_deref()
        .and_then(std::path::Path::file_name)
        .is_none_or(|name| name == "UTC" || name == ":UTC")
}

fn expiry_message(date: OffsetDateTime) -> Option<String> {
    use time::macros::format_description;
    let local = local_time(date);
    let format = if local.offset().is_utc() {
        if utc_zone() {
            format_description!("[year]-[month]-[day] at [hour]:[minute]:[second] UTC")
        } else {
            format_description!("[year]-[month]-[day] at [hour]:[minute]:[second] GMT")
        }
    } else {
        format_description!(
            "[year]-[month]-[day] at [hour]:[minute]:[second] GMT[offset_hour sign:mandatory]:[offset_minute]"
        )
    };
    local.format(format).ok()
}

fn is_expired(expires: &str, now: OffsetDateTime) -> bool {
    expires != "forever" && parse_ban_date(expires).is_some_and(|until| until <= now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr};

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("glowberry-admin-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn vanilla_json_lists_round_trip() {
        let dir = temp_dir("roundtrip");
        // Seed files in vanilla's exact JSON layout.
        fs::write(
            dir.join(OPS_FILE),
            r#"[
  {
    "uuid": "01234567-89ab-cdef-0123-456789abcdef",
    "name": "Alice",
    "level": 4,
    "bypassesPlayerLimit": true
  }
]"#,
        )
        .unwrap();
        fs::write(
            dir.join(WHITELIST_FILE),
            r#"[
  {
    "uuid": "01234567-89ab-cdef-0123-456789abcdef",
    "name": "Alice"
  }
]"#,
        )
        .unwrap();
        fs::write(
            dir.join(BANNED_PLAYERS_FILE),
            r#"[
  {
    "uuid": "fedcba98-7654-3210-fedc-ba9876543210",
    "name": "Bob",
    "created": "2026-12-06 20:00:00 +0000",
    "source": "Server",
    "expires": "forever",
    "reason": "Griefing"
  }
]"#,
        )
        .unwrap();
        fs::write(
            dir.join(BANNED_IPS_FILE),
            r#"[
  {
    "ip": "192.0.2.5",
    "created": "2026-12-06 20:00:00 +0000",
    "source": "Server",
    "expires": "forever",
    "reason": "Spam"
  }
]"#,
        )
        .unwrap();

        let alice = Uuid::parse_str("01234567-89ab-cdef-0123-456789abcdef").unwrap();
        let bob = Uuid::parse_str("fedcba98-7654-3210-fedc-ba9876543210").unwrap();
        let charlie = Uuid::parse_str("11111111-2222-3333-4444-555555555555").unwrap();

        let mut lists = AdminLists::load(&dir, true);
        assert_eq!(lists.permission(alice), 4);
        assert!(lists.bypasses_player_limit(alice));
        assert!(
            lists
                .check_login(alice, IpAddr::V4(Ipv4Addr::LOCALHOST))
                .is_ok()
        );
        // Bob is banned.
        let bob_err = lists
            .check_login(bob, IpAddr::V4(Ipv4Addr::LOCALHOST))
            .unwrap_err();
        assert!(bob_err.contains("multiplayer.disconnect.banned.reason"));
        assert!(bob_err.contains("Griefing"));
        // Charlie is not whitelisted.
        let charlie_err = lists
            .check_login(charlie, IpAddr::V4(Ipv4Addr::LOCALHOST))
            .unwrap_err();
        assert!(charlie_err.contains("multiplayer.disconnect.not_whitelisted"));
        // IP ban blocks Alice even though she is op and whitelisted.
        let ip_err = lists
            .check_login(alice, IpAddr::V4(Ipv4Addr::new(192, 0, 2, 5)))
            .unwrap_err();
        assert!(ip_err.contains("multiplayer.disconnect.banned_ip.reason"));
        assert!(ip_err.contains("Spam"));

        // Mutations persist back to disk and reload cleanly.
        assert!(lists.whitelist_add(charlie, "Charlie".into()));
        assert!(lists.pardon_player(bob));
        assert!(lists.pardon_ip("192.0.2.5"));
        assert!(lists.op(charlie, "Charlie".into()));
        assert!(lists.deop(alice));

        let reloaded = AdminLists::load(&dir, true);
        assert_eq!(reloaded.permission(alice), 0);
        assert_eq!(reloaded.permission(charlie), 4);
        assert_eq!(reloaded.whitelist_names(), vec!["Alice", "Charlie"]);

        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn expired_bans_are_ignored() {
        let dir = temp_dir("expired");
        let bob = Uuid::parse_str("fedcba98-7654-3210-fedc-ba9876543210").unwrap();
        fs::write(
            dir.join(BANNED_PLAYERS_FILE),
            r#"[
  {
    "uuid": "fedcba98-7654-3210-fedc-ba9876543210",
    "name": "Bob",
    "created": "2020-01-01 00:00:00 +0000",
    "source": "Server",
    "expires": "2020-01-02 00:00:00 +0000",
    "reason": "Old ban"
  }
]"#,
        )
        .unwrap();
        let mut lists = AdminLists::load(&dir, false);
        assert!(
            lists
                .check_login(bob, IpAddr::V4(Ipv4Addr::LOCALHOST))
                .is_ok()
        );
        assert!(lists.banned_players().is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    /// None of these may panic or cost the list its other bans. Vanilla reads
    /// the first four as dates outside the years 0000 to 9999.
    #[test]
    fn a_bad_ban_date_keeps_every_ban() {
        use serde_json::json;
        let dates = [
            json!("9999-12-31 23:59:59 -0100"),
            json!("9999-12-31 23:59:59 -2359"),
            json!("10000-01-01 00:59:59 +0000"),
            json!("99999999999-01-01 00:00:00 +0000"),
            json!("9999-12-31 23:59:59 +0000"),
            json!("soon"),
            json!(""),
            json!(5),
            json!(null),
        ];
        let name = |i: usize| format!("Player{i}");
        let players: Vec<_> = (0..dates.len())
            .map(|i| {
                json!({ "uuid": Uuid::from_u128(i as u128).to_string(), "name": name(i),
                    "created": dates[i], "source": "Server", "expires": dates[i], "reason": "" })
            })
            .collect();
        let ips: Vec<_> = (0..dates.len())
            .map(|i| {
                json!({ "ip": format!("192.0.2.{i}"), "created": dates[i], "source": "Server",
                    "expires": dates[i], "reason": "" })
            })
            .collect();
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(BANNED_PLAYERS_FILE),
            json!(players).to_string(),
        )
        .unwrap();
        fs::write(dir.path().join(BANNED_IPS_FILE), json!(ips).to_string()).unwrap();
        // The second time round reads what the first wrote.
        for _ in 0..2 {
            let mut lists = AdminLists::load(dir.path(), false);
            for i in 0..dates.len() {
                let id = Uuid::from_u128(i as u128);
                let ip = Ipv4Addr::new(192, 0, 2, i as u8).into();
                assert!(lists.check_login(id, Ipv4Addr::LOCALHOST.into()).is_err());
                assert!(lists.check_login(Uuid::max(), ip).is_err());
            }
            for ban in lists.banned_players() {
                notices::ban(&ban);
            }
            for ban in lists.banned_ips() {
                notices::ip_ban(&ban);
            }
            lists.ban_player(Uuid::max(), "Eve".into(), "Server".into(), None);
            lists.pardon_player(Uuid::max());
            lists.ban_ip("192.0.2.99".into(), "Server".into(), None);
            lists.pardon_ip("192.0.2.99");
            assert_eq!(lists.banned_players().len(), dates.len());
            assert_eq!(lists.banned_ips().len(), dates.len());
        }
        // Years before 0000 are over, as in vanilla.
        assert!(is_expired("0000-01-01 00:00:00 +0100", now()));
        assert!(is_expired("-9999-01-01 00:00:00 +0100", now()));
    }

    #[test]
    fn bans_vanilla_saved_without_a_reason_still_count() {
        let id = Uuid::from_u128(1);
        let dir = tempfile::tempdir().unwrap();
        let terms =
            r#""created": "2026-12-06 20:00:00 +0000", "source": "Server", "expires": "forever""#;
        let write = |file, who: String| {
            fs::write(dir.path().join(file), format!("[{{ {who}, {terms} }}]")).unwrap();
        };
        write(
            BANNED_PLAYERS_FILE,
            format!(r#""uuid": "{id}", "name": "Eve""#),
        );
        write(BANNED_IPS_FILE, r#""ip": "192.0.2.1""#.to_owned());
        let mut lists = AdminLists::load(dir.path(), false);
        let ip = Ipv4Addr::new(192, 0, 2, 1).into();
        let local = Ipv4Addr::LOCALHOST.into();
        assert!(lists.check_login(id, local).is_err());
        assert!(lists.check_login(Uuid::max(), ip).is_err());
        assert_eq!(lists.banned_players()[0].reason, DEFAULT_BAN_REASON);
    }

    #[test]
    fn expiring_ban_matches_login_recording() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(BANNED_PLAYERS_FILE),
            include_bytes!("../../../tools/admin-probe/expiry.json"),
        )
        .unwrap();
        let mut lists = AdminLists::load(dir.path(), false);
        for name in ["timed", "snow"] {
            let uuid = crate::net::offline_uuid(name);
            let json = lists
                .check_login(uuid, Ipv4Addr::LOCALHOST.into())
                .unwrap_err();
            let reason: serde_json::Value = serde_json::from_str(&json).unwrap();
            assert_eq!(reason["translate"], "multiplayer.disconnect.banned.reason");
            assert_eq!(reason["with"][0], "testing");
            let extra = &reason["extra"][0];
            assert_eq!(
                extra["translate"],
                "multiplayer.disconnect.banned.expiration"
            );
            let date = extra["with"][0].as_str().unwrap();
            if let Some(dir) = std::env::var_os("GLOWBERRY_ADMIN_PROBE") {
                let trace =
                    fs::read_to_string(Path::new(&dir).join(format!("{name}.log"))).unwrap();
                for field in [
                    reason["translate"].as_str().unwrap(),
                    "testing",
                    extra["translate"].as_str().unwrap(),
                    date,
                ] {
                    assert!(trace.contains(field), "missing {field} in {trace}");
                }
            }
        }
    }

    #[test]
    fn ban_timestamps_round_trip() {
        let date = OffsetDateTime::from_unix_timestamp(1_796_588_514).unwrap();
        assert_eq!(parse_ban_date(&format_ban_date(date)), Some(date));
        assert_eq!(
            parse_ban_date("2026-12-06 21:00:00 +0100"),
            parse_ban_date("2026-12-06 20:00:00 +0000")
        );
    }
}
