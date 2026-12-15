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
#[cfg(not(target_arch = "wasm32"))]
use tracing::warn;
use uuid::Uuid;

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
    pub created: String,
    pub source: String,
    pub expires: String,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpBanEntry {
    pub ip: String,
    pub created: String,
    pub source: String,
    pub expires: String,
    pub reason: String,
}

#[derive(Default)]
pub struct AdminLists {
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
        if self.ops.iter().any(|entry| entry.uuid == uuid) {
            return false;
        }
        self.ops.push(OpEntry {
            uuid,
            name,
            level,
            bypasses_player_limit: false,
        });
        self.write_list(OPS_FILE, &self.ops);
        true
    }

    pub fn deop(&mut self, uuid: Uuid) -> bool {
        let before = self.ops.len();
        self.ops.retain(|entry| entry.uuid != uuid);
        if self.ops.len() == before {
            return false;
        }
        self.write_list(OPS_FILE, &self.ops);
        true
    }

    pub fn op_names(&self) -> Vec<String> {
        self.ops.iter().map(|entry| entry.name.clone()).collect()
    }

    pub fn allowed(&self, uuid: Uuid) -> bool {
        !self.whitelist_enabled
            || self.is_operator(uuid)
            || self.whitelist.iter().any(|e| e.uuid == uuid)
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
        self.whitelist.push(WhitelistEntry { uuid, name });
        self.write_list(WHITELIST_FILE, &self.whitelist);
        true
    }

    pub fn whitelist_remove(&mut self, uuid: Uuid) -> bool {
        let before = self.whitelist.len();
        self.whitelist.retain(|entry| entry.uuid != uuid);
        if self.whitelist.len() == before {
            return false;
        }
        self.write_list(WHITELIST_FILE, &self.whitelist);
        true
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
        let entry = PlayerBanEntry {
            uuid,
            name,
            created: format_utc(now_unix_secs()),
            source,
            expires: "forever".to_owned(),
            reason: reason.unwrap_or_else(|| DEFAULT_BAN_REASON.to_owned()),
        };
        self.banned_players.push(entry.clone());
        self.write_list(BANNED_PLAYERS_FILE, &self.banned_players);
        Some(entry)
    }

    pub fn pardon_player(&mut self, uuid: Uuid) -> bool {
        self.prune_expired_players();
        let before = self.banned_players.len();
        self.banned_players.retain(|entry| entry.uuid != uuid);
        if self.banned_players.len() == before {
            return false;
        }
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
        let entry = IpBanEntry {
            ip,
            created: format_utc(now_unix_secs()),
            source,
            expires: "forever".to_owned(),
            reason: reason.unwrap_or_else(|| DEFAULT_BAN_REASON.to_owned()),
        };
        self.banned_ips.push(entry.clone());
        self.write_list(BANNED_IPS_FILE, &self.banned_ips);
        Some(entry)
    }

    pub fn pardon_ip(&mut self, ip: &str) -> bool {
        self.prune_expired_ips();
        let before = self.banned_ips.len();
        self.banned_ips.retain(|entry| entry.ip != ip);
        if self.banned_ips.len() == before {
            return false;
        }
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
        if self.whitelist_enabled
            && !operator
            && !self.whitelist.iter().any(|entry| entry.uuid == uuid)
        {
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
        let now = now_unix_secs();
        let before = self.banned_players.len();
        self.banned_players
            .retain(|entry| !is_expired(&entry.expires, now));
        if self.banned_players.len() != before {
            self.write_list(BANNED_PLAYERS_FILE, &self.banned_players);
        }
    }

    fn prune_expired_ips(&mut self) {
        let now = now_unix_secs();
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
    if !expires.eq_ignore_ascii_case("forever") {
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

fn now_unix_secs() -> i64 {
    crate::host::system_time()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Formats a Unix timestamp in vanilla's `yyyy-MM-dd HH:mm:ss +0000` layout.
fn format_utc(unix_secs: i64) -> String {
    let days = unix_secs.div_euclid(86_400);
    let secs = unix_secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = secs / 3600;
    let minute = (secs % 3600) / 60;
    let second = secs % 60;
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02} +0000")
}

/// Parses vanilla's `yyyy-MM-dd HH:mm:ss +HHMM` ban expiration timestamp.
fn parse_timestamp(text: &str) -> Option<i64> {
    let mut parts = text.split_whitespace();
    let date = parts.next()?;
    let time = parts.next()?;
    let offset = parts.next()?;
    let mut d = date.split('-');
    let year: i64 = d.next()?.parse().ok()?;
    let month: u32 = d.next()?.parse().ok()?;
    let day: u32 = d.next()?.parse().ok()?;
    let mut t = time.split(':');
    let hour: i64 = t.next()?.parse().ok()?;
    let minute: i64 = t.next()?.parse().ok()?;
    let second: i64 = t.next()?.parse().ok()?;
    if offset.len() != 5 {
        return None;
    }
    let sign = match offset.as_bytes()[0] {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let off_h: i64 = offset[1..3].parse().ok()?;
    let off_m: i64 = offset[3..5].parse().ok()?;
    let days = days_from_civil(year, month, day)?;
    let local_secs = days * 86_400 + hour * 3600 + minute * 60 + second;
    Some(local_secs - sign * (off_h * 3600 + off_m * 60))
}

fn is_expired(expires: &str, now: i64) -> bool {
    if expires.eq_ignore_ascii_case("forever") {
        return false;
    }
    parse_timestamp(expires).is_some_and(|until| until <= now)
}

/// Howard Hinnant's civil-from-days algorithm (UTC proleptic Gregorian).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (y + i64::from(m <= 2), m as u32, d as u32)
}

fn days_from_civil(y: i64, m: u32, d: u32) -> Option<i64> {
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let y = y - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400) as u64;
    let mp = if m > 2 { m - 3 } else { m + 9 } as u64;
    let doy = (153 * mp + 2) / 5 + u64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe as i64 - 719_468)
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

    #[test]
    fn utc_timestamps_round_trip() {
        let ts = 1_796_588_514;
        let formatted = format_utc(ts);
        assert_eq!(parse_timestamp(&formatted), Some(ts));
        assert_eq!(
            parse_timestamp("2026-12-06 21:00:00 +0100"),
            parse_timestamp("2026-12-06 20:00:00 +0000")
        );
    }
}
