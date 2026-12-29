//! Vanilla server lists: `ops.json`, `whitelist.json`, `banned-players.json`
//! and `banned-ips.json`.
//!
//! Shared between login checks on network tasks and admin commands on the game
//! thread. Every file is read and written in vanilla's JSON layout so servers
//! can swap between Glowberry and vanilla without converting lists.

pub(crate) mod cache;
mod files;

use std::{net::IpAddr, path::PathBuf, time::UNIX_EPOCH};

use files::{List, Listed, read_ban_date, read_ban_text, read_flag, read_level, read_text};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::notices::{self, Notices};

/// Vanilla's default ban reason when none is given.
pub const DEFAULT_BAN_REASON: &str = "Banned by an operator.";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpEntry {
    #[serde(with = "files::uuid_text")]
    pub uuid: Uuid,
    #[serde(deserialize_with = "read_text")]
    pub name: String,
    #[serde(default, deserialize_with = "read_level")]
    pub level: u8,
    #[serde(
        rename = "bypassesPlayerLimit",
        default,
        deserialize_with = "read_flag"
    )]
    pub bypasses_player_limit: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WhitelistEntry {
    #[serde(with = "files::uuid_text")]
    pub uuid: Uuid,
    #[serde(deserialize_with = "read_text")]
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayerBanEntry {
    #[serde(with = "files::uuid_text")]
    pub uuid: Uuid,
    #[serde(deserialize_with = "read_text")]
    pub name: String,
    #[serde(default = "today", deserialize_with = "read_ban_date")]
    pub created: String,
    #[serde(default = "unknown_source", deserialize_with = "read_ban_text")]
    pub source: String,
    #[serde(default = "forever", deserialize_with = "read_ban_date")]
    pub expires: String,
    // The API keeps milliseconds until restart. The list file only holds seconds.
    #[serde(skip)]
    millis: u16,
    /// Vanilla leaves this out when none was given.
    #[serde(default = "default_reason", deserialize_with = "read_ban_text")]
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpBanEntry {
    #[serde(deserialize_with = "read_text")]
    pub ip: String,
    #[serde(default = "today", deserialize_with = "read_ban_date")]
    pub created: String,
    #[serde(default = "unknown_source", deserialize_with = "read_ban_text")]
    pub source: String,
    #[serde(default = "forever", deserialize_with = "read_ban_date")]
    pub expires: String,
    // The API keeps milliseconds until restart. The list file only holds seconds.
    #[serde(skip)]
    millis: u16,
    /// Vanilla leaves this out when none was given.
    #[serde(default = "default_reason", deserialize_with = "read_ban_text")]
    pub reason: String,
}

fn today() -> String {
    format_ban_date(now())
}

fn unknown_source() -> String {
    "(Unknown)".to_owned()
}

fn forever() -> String {
    "forever".to_owned()
}

fn default_reason() -> String {
    DEFAULT_BAN_REASON.to_owned()
}

impl Listed for OpEntry {
    const FILE: &'static str = "ops.json";
    type Key<'a> = Uuid;
    fn key(&self) -> Uuid {
        self.uuid
    }
}

impl Listed for WhitelistEntry {
    const FILE: &'static str = "whitelist.json";
    type Key<'a> = Uuid;
    fn key(&self) -> Uuid {
        self.uuid
    }
}

impl Listed for PlayerBanEntry {
    const FILE: &'static str = "banned-players.json";
    type Key<'a> = Uuid;
    fn key(&self) -> Uuid {
        self.uuid
    }
}

impl Listed for IpBanEntry {
    const FILE: &'static str = "banned-ips.json";
    type Key<'a> = &'a str;
    fn key(&self) -> &str {
        &self.ip
    }
}

impl PlayerBanEntry {
    /// When the ban ends, or `None` if it doesn't.
    pub fn until(&self) -> Option<OffsetDateTime> {
        expiry(&self.expires, self.millis)
    }
}

impl IpBanEntry {
    pub fn until(&self) -> Option<OffsetDateTime> {
        expiry(&self.expires, self.millis)
    }
}

#[derive(Default)]
pub struct AdminLists {
    pub notices: Notices,
    /// Local lists have no folder and live only for this session.
    dir: Option<PathBuf>,
    ops: List<OpEntry>,
    whitelist: List<WhitelistEntry>,
    whitelist_enabled: bool,
    banned_players: List<PlayerBanEntry>,
    banned_ips: List<IpBanEntry>,
}

impl AdminLists {
    /// Keep notices and permission changes in order, but replace each
    /// changed file only once at the end of the management request.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn batch(&mut self, defer: bool) {
        let dir = self.dir.as_deref();
        self.ops.batch(dir, defer);
        self.whitelist.batch(dir, defer);
        self.banned_players.batch(dir, defer);
        self.banned_ips.batch(dir, defer);
    }

    /// Fails if a ban list can't be read, since starting without it would
    /// lift every ban. Without the operators or the whitelist nobody gets in
    /// who shouldn't, so those start empty.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn load(dir: impl Into<PathBuf>, whitelist_enabled: bool) -> Result<Self, String> {
        let dir = dir.into();
        let refuse =
            |error| format!("{error}. Fix the file, or move it away to start without its bans");
        Ok(Self {
            notices: Notices::default(),
            ops: List::read_or_empty(&dir),
            whitelist: List::read_or_empty(&dir),
            whitelist_enabled,
            banned_players: List::read(&dir).map_err(refuse)?,
            banned_ips: List::read(&dir).map_err(refuse)?,
            dir: Some(dir),
        })
    }

    pub fn permission(&self, uuid: Uuid) -> u8 {
        self.ops
            .iter()
            .find(|entry| entry.uuid == uuid)
            .map_or(0, |entry| entry.level)
    }

    /// Counts operators in the file that couldn't be read, so a damaged list
    /// doesn't open the spawn area to everyone.
    pub fn has_operators(&self) -> bool {
        !self.ops.is_empty() || self.ops.incomplete()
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
        self.ops.save(self.dir.as_deref());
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
        self.ops.save(self.dir.as_deref());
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
            self.whitelist.reload(dir);
        }
    }

    pub fn whitelist_add(&mut self, uuid: Uuid, name: String) -> bool {
        if self.whitelist.iter().any(|entry| entry.uuid == uuid) {
            return false;
        }
        self.notices
            .send_with("allowlist/added", || notices::player(uuid, &name));
        self.whitelist.push(WhitelistEntry { uuid, name });
        self.whitelist.save(self.dir.as_deref());
        true
    }

    pub fn whitelist_remove(&mut self, uuid: Uuid) -> bool {
        let Some(index) = self.whitelist.iter().position(|entry| entry.uuid == uuid) else {
            return false;
        };
        let entry = self.whitelist.remove(index);
        self.notices
            .send_with("allowlist/removed", || notices::player(uuid, &entry.name));
        self.whitelist.save(self.dir.as_deref());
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
            millis: until.map_or(0, |date| date.millisecond()),
            reason: reason.unwrap_or_else(|| DEFAULT_BAN_REASON.to_owned()),
        };
        self.banned_players.retain(|other| other.uuid != uuid);
        self.notices
            .send_with("bans/added", || notices::ban(&entry));
        self.banned_players.push(entry.clone());
        self.banned_players.save(self.dir.as_deref());
        entry
    }

    pub fn pardon_player(&mut self, uuid: Uuid) -> bool {
        self.prune_expired_players();
        self.remove_player_ban(uuid)
    }

    pub fn remove_player_ban(&mut self, uuid: Uuid) -> bool {
        let mut bans = self.banned_players.iter();
        let Some(index) = bans.position(|entry| entry.uuid == uuid) else {
            return false;
        };
        let entry = self.banned_players.remove(index);
        self.notices
            .send_with("bans/removed", || notices::player(uuid, &entry.name));
        self.banned_players.save(self.dir.as_deref());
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
            millis: until.map_or(0, |date| date.millisecond()),
            reason: reason.unwrap_or_else(|| DEFAULT_BAN_REASON.to_owned()),
        };
        self.banned_ips.retain(|other| other.ip != entry.ip);
        self.notices
            .send_with("ip_bans/added", || notices::ip_ban(&entry));
        self.banned_ips.push(entry.clone());
        self.banned_ips.save(self.dir.as_deref());
        entry
    }

    pub fn pardon_ip(&mut self, ip: &str) -> bool {
        self.prune_expired_ips();
        self.remove_ip_ban(ip)
    }

    pub fn remove_ip_ban(&mut self, ip: &str) -> bool {
        let before = self.banned_ips.len();
        self.banned_ips.retain(|entry| entry.ip != ip);
        if self.banned_ips.len() == before {
            return false;
        }
        self.notices.send_with("ip_bans/removed", || ip.into());
        self.banned_ips.save(self.dir.as_deref());
        true
    }

    pub fn banned_players(&mut self) -> Vec<PlayerBanEntry> {
        self.prune_expired_players();
        self.listed_player_bans().to_vec()
    }

    /// Management lists even past dates until a login check prunes them.
    pub fn listed_player_bans(&self) -> &[PlayerBanEntry] {
        &self.banned_players
    }

    pub fn banned_ips(&mut self) -> Vec<IpBanEntry> {
        self.prune_expired_ips();
        self.listed_ip_bans().to_vec()
    }

    pub fn listed_ip_bans(&self) -> &[IpBanEntry] {
        &self.banned_ips
    }

    /// Checks player bans, whitelist and IP bans in vanilla's login order.
    /// Returns a JSON text component for `login_disconnect` if refused.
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
            .retain(|entry| entry.until().is_none_or(|until| until > now));
        if self.banned_players.len() != before {
            self.banned_players.save(self.dir.as_deref());
        }
    }

    fn prune_expired_ips(&mut self) {
        let now = now();
        let before = self.banned_ips.len();
        self.banned_ips
            .retain(|entry| entry.until().is_none_or(|until| until > now));
        if self.banned_ips.len() != before {
            self.banned_ips.save(self.dir.as_deref());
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

fn now() -> OffsetDateTime {
    crate::host::system_time()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|since| OffsetDateTime::from_unix_timestamp_nanos(since.as_nanos() as i128).ok())
        .unwrap_or(OffsetDateTime::UNIX_EPOCH)
}

const BAN_DATE: &[time::format_description::BorrowedFormatItem<'static>] = time::macros::format_description!(
    "[year]-[month]-[day] [hour]:[minute]:[second] [offset_hour sign:mandatory][offset_minute]"
);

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

fn expiry(text: &str, millis: u16) -> Option<OffsetDateTime> {
    if text == "forever" {
        return None;
    }
    parse_ban_date(text)?.replace_millisecond(millis).ok()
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        net::{IpAddr, Ipv4Addr},
        path::Path,
    };

    const OPS_FILE: &str = OpEntry::FILE;
    const WHITELIST_FILE: &str = WhitelistEntry::FILE;
    const BANNED_PLAYERS_FILE: &str = PlayerBanEntry::FILE;
    const BANNED_IPS_FILE: &str = IpBanEntry::FILE;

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

        let mut lists = AdminLists::load(&dir, true).unwrap();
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

        let reloaded = AdminLists::load(&dir, true).unwrap();
        assert_eq!(reloaded.permission(alice), 0);
        assert_eq!(reloaded.permission(charlie), 4);
        assert_eq!(reloaded.whitelist_names(), vec!["Alice", "Charlie"]);

        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_batch_writes_once_at_its_end() {
        let dir = temp_dir("batch");
        let mut lists = AdminLists::load(&dir, true).unwrap();
        lists.batch(true);
        for id in 1..=3 {
            assert!(lists.whitelist_add(Uuid::from_u128(id), format!("Player{id}")));
        }
        assert_eq!(lists.whitelist().len(), 3);
        assert!(AdminLists::load(&dir, true).unwrap().whitelist().is_empty());
        lists.batch(false);
        assert_eq!(AdminLists::load(&dir, true).unwrap().whitelist().len(), 3);
        // The next change is written straight away again.
        assert!(lists.whitelist_remove(Uuid::from_u128(1)));
        assert_eq!(AdminLists::load(&dir, true).unwrap().whitelist().len(), 2);
        fs::remove_dir_all(dir).unwrap();
    }

    const PLAYER_FILES: [&str; 3] = [OPS_FILE, WHITELIST_FILE, BANNED_PLAYERS_FILE];
    const FILES: [&str; 4] = [
        OPS_FILE,
        WHITELIST_FILE,
        BANNED_PLAYERS_FILE,
        BANNED_IPS_FILE,
    ];
    const LOCAL: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

    /// A full entry for a player or address known by number.
    fn entry(file: &str, id: u8) -> serde_json::Value {
        let mut entry = serde_json::json!({
            "uuid": Uuid::from_u128(id.into()).to_string(), "name": format!("Player{id}"),
            "ip": format!("192.0.2.{id}"), "level": 3, "bypassesPlayerLimit": true,
            "created": "2026-12-06 20:00:00 +0000", "source": "Server",
            "expires": "forever", "reason": "testing",
        });
        let unused: &[&str] = match file {
            OPS_FILE => &["ip", "created", "source", "expires", "reason"],
            BANNED_PLAYERS_FILE => &["ip", "level", "bypassesPlayerLimit"],
            BANNED_IPS_FILE => &["uuid", "name", "level", "bypassesPlayerLimit"],
            _ => &[
                "ip",
                "level",
                "bypassesPlayerLimit",
                "created",
                "source",
                "expires",
                "reason",
            ],
        };
        for key in unused {
            entry.as_object_mut().unwrap().remove(*key);
        }
        entry
    }

    fn good(file: &str) -> String {
        serde_json::to_string_pretty(&[entry(file, 1), entry(file, 2), entry(file, 3)]).unwrap()
    }

    /// The numbers in effect in one list.
    fn listed(lists: &AdminLists, file: &str) -> Vec<u128> {
        let ids: Vec<Uuid> = match file {
            OPS_FILE => lists.ops.iter().map(|e| e.uuid).collect(),
            WHITELIST_FILE => lists.whitelist.iter().map(|e| e.uuid).collect(),
            BANNED_PLAYERS_FILE => lists.banned_players.iter().map(|e| e.uuid).collect(),
            _ => {
                let last = |e: &IpBanEntry| e.ip.rsplit('.').next().unwrap().parse().unwrap();
                return lists.banned_ips.iter().map(last).collect();
            }
        };
        ids.into_iter().map(|id| id.as_u128()).collect()
    }

    /// Adds number 9 to every list, as a command would.
    fn change(lists: &mut AdminLists) {
        let id = Uuid::from_u128(9);
        lists.grant(id, "Player9".into(), 4);
        lists.whitelist_add(id, "Player9".into());
        lists.ban_player(id, "Player9".into(), "Server".into(), None);
        lists.ban_ip("192.0.2.9".into(), "Server".into(), None);
    }

    #[test]
    fn one_bad_entry_costs_only_itself() {
        use serde_json::{Value, json};
        let with = |file, key: &str, value| {
            let mut entry = entry(file, 2);
            entry[key] = value;
            entry
        };
        let mut cases: Vec<(&str, Value)> = Vec::new();
        for file in FILES {
            for bad in [
                json!({}),
                json!(null),
                json!("Player2"),
                json!(5),
                json!([]),
            ] {
                cases.push((file, bad));
            }
        }
        for file in PLAYER_FILES {
            cases.push((file, json!({ "name": "Player2" })));
            cases.push((file, json!({ "uuid": Uuid::from_u128(2).to_string() })));
            cases.push((file, with(file, "name", json!(null))));
            for uuid in [
                json!("nonsense"),
                json!(""),
                json!(5),
                json!(null),
                json!({}),
                // Java refuses all of these too.
                json!("100000001-0002-0003-0004-000000000005"),
                json!("8000000000000000-2-3-4-5"),
                json!("1-2-3-4-8000000000000000"),
                json!("1--3-4-5"),
                json!("1-2-3-4"),
                json!("1-2-3-4-5-6"),
                json!("00000000000000000000000000000002"),
                json!("{00000000-0000-0000-0000-000000000002}"),
                json!("urn:uuid:00000000-0000-0000-0000-000000000002"),
            ] {
                cases.push((file, with(file, "uuid", uuid)));
            }
        }
        for level in [json!("high"), json!(null), json!(true)] {
            cases.push((OPS_FILE, with(OPS_FILE, "level", level)));
        }
        let bad = with(OPS_FILE, "bypassesPlayerLimit", json!({}));
        cases.push((OPS_FILE, bad));
        cases.push((BANNED_IPS_FILE, with(BANNED_IPS_FILE, "ip", json!(null))));

        for (file, bad) in cases {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join(file);
            fs::write(
                &path,
                json!([entry(file, 1), bad, entry(file, 3)]).to_string(),
            )
            .unwrap();
            // The second time round reads what the first wrote.
            for expected in [&[1, 3][..], &[1, 3, 9]] {
                let mut lists = AdminLists::load(dir.path(), true).unwrap();
                assert_eq!(listed(&lists, file), expected, "{file} with {bad}");
                change(&mut lists);
                let saved: Vec<Value> = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
                assert_eq!(saved[1], bad, "{file} moved or lost it");
                assert_eq!(saved.len(), 4);
            }
            let names = fs::read_dir(dir.path()).unwrap();
            assert_eq!(names.count(), FILES.len(), "no copy is needed");
        }
    }

    #[test]
    fn an_unused_entry_keeps_its_place_and_text() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(OPS_FILE);
        let bad = [
            r#"{ "name": "A",  "name": "B", "level": 18014398509481986.1 }"#,
            r#"["1e999", 1e999]"#,
            "null",
        ];
        let op = |id| entry(OPS_FILE, id).to_string();
        let [a, b, c] = bad;
        let text = format!("[{a}, {}, {}, {b}, {}, {c}]", op(1), op(2), op(3));
        fs::write(&path, text).unwrap();
        // Checks what comes in which order, with a number for each operator.
        let check = |expected: &[&str]| {
            let text = fs::read_to_string(&path).unwrap();
            let saved: Vec<&serde_json::value::RawValue> = serde_json::from_str(&text).unwrap();
            assert_eq!(saved.len(), expected.len(), "{text}");
            for (saved, expected) in saved.iter().zip(expected) {
                match expected.parse::<u128>() {
                    Ok(id) => assert!(saved.get().contains(&Uuid::from_u128(id).to_string())),
                    Err(_) => assert_eq!(saved.get(), *expected),
                }
            }
        };
        let mut lists = AdminLists::load(dir.path(), false).unwrap();
        lists.op(Uuid::from_u128(4), "Player4".into());
        check(&[a, "1", "2", b, "3", c, "4"]);
        let mut lists = AdminLists::load(dir.path(), false).unwrap();
        lists.deop(Uuid::from_u128(1));
        check(&[a, "2", b, "3", c, "4"]);
        let two = lists.operators()[0].clone();
        lists.set_operator(two);
        check(&[a, b, "3", c, "4", "2"]);
        for id in [2, 3, 4] {
            lists.deop(Uuid::from_u128(id));
        }
        check(&bad);
    }

    #[test]
    fn a_level_keeps_its_low_bits() {
        let level = |level: &str| {
            let dir = tempfile::tempdir().unwrap();
            let id = Uuid::from_u128(1);
            let op = format!(r#"[{{ "uuid": "{id}", "name": "Player1", "level": {level} }}]"#);
            fs::write(dir.path().join(OPS_FILE), op).unwrap();
            let lists = AdminLists::load(dir.path(), false).unwrap();
            lists.is_operator(id).then(|| lists.permission(id))
        };
        for number in [
            "2",
            "2.7",
            "18014398509481986.1",
            "-18014398509481982.9",
            "18446744073709551618",
            "-4294967294",
            "42949672980e-1",
            "0.2E+1",
            "[2.7]",
        ] {
            assert_eq!(level(number), Some(2), "{number}");
        }
        for number in ["-0", "-3", "1e31", "1e9999", "2e-9999"] {
            assert_eq!(level(number), Some(0), "{number}");
        }
        for number in ["1e10000", "2e-10000", "1e99999999999", r#""2.7""#, "{}"] {
            assert_eq!(level(number), None, "{number}");
        }
    }

    #[test]
    fn a_ban_after_a_comment_ending_in_a_carriage_return_counts() {
        for start in ["# People\r[", "// People\r[", "[# People\r", "[// People\r"] {
            for file in [BANNED_PLAYERS_FILE, BANNED_IPS_FILE] {
                let dir = tempfile::tempdir().unwrap();
                fs::write(dir.path().join(file), good(file).replacen('[', start, 1)).unwrap();
                // The second time round reads what the first wrote.
                for expected in [&[1, 2, 3][..], &[1, 2, 3, 9]] {
                    let mut lists = AdminLists::load(dir.path(), false).unwrap();
                    assert_eq!(listed(&lists, file), expected, "{start:?}");
                    let (id, ip) = match file {
                        BANNED_IPS_FILE => (Uuid::max(), Ipv4Addr::new(192, 0, 2, 1).into()),
                        _ => (Uuid::from_u128(1), LOCAL),
                    };
                    assert!(lists.check_login(id, ip).is_err());
                    change(&mut lists);
                }
            }
        }
    }

    #[test]
    fn odd_values_read_as_in_vanilla() {
        use serde_json::json;
        let dir = tempfile::tempdir().unwrap();
        let write = |file: &str, entries: serde_json::Value| {
            fs::write(dir.path().join(file), entries.to_string()).unwrap();
        };
        let levels = [
            (json!("2"), 2),
            (json!(2.7), 2),
            (json!(9), 4),
            (json!(-1), 0),
            (json!(4_294_967_298_i64), 2),
        ];
        let mut ops: Vec<_> = (1..)
            .zip(&levels)
            .map(|(id, (level, _))| {
                let mut op = entry(OPS_FILE, id);
                op["level"] = level.clone();
                op
            })
            .collect();
        // Vanilla gives an operator without a level the lowest.
        ops.push(
            json!({ "uuid": "1-2-3-4-5", "name": 7, "bypassesPlayerLimit": "TRUE", "note": 1 }),
        );
        write(OPS_FILE, json!(ops));
        write(
            BANNED_IPS_FILE,
            json!([
                { "ip": "192.0.2.1" },
                { "ip": "192.0.2.2", "source": null, "reason": {}, "created": [], "expires": {} },
            ]),
        );
        let mut lists = AdminLists::load(dir.path(), false).unwrap();
        for (id, (_, level)) in (1..).zip(levels) {
            assert_eq!(lists.permission(Uuid::from_u128(id)), level);
        }
        let short = Uuid::parse_str("00000001-0002-0003-0004-000000000005").unwrap();
        for id in ["100000001-002-0003-0004-000000000005", "+1-2-3-4-5"] {
            let mut op = entry(OPS_FILE, 1);
            op["uuid"] = id.into();
            let dir = tempfile::tempdir().unwrap();
            fs::write(dir.path().join(OPS_FILE), json!([op]).to_string()).unwrap();
            let lists = AdminLists::load(dir.path(), false).unwrap();
            assert!(lists.is_operator(short), "{id}");
        }
        assert!(lists.is_operator(short) && lists.bypasses_player_limit(short));
        assert_eq!(lists.permission(short), 0);
        assert_eq!(
            lists
                .operators()
                .iter()
                .find(|op| op.uuid == short)
                .unwrap()
                .name,
            "7"
        );
        for ip in [[192, 0, 2, 1], [192, 0, 2, 2]] {
            assert!(lists.check_login(Uuid::max(), ip.into()).is_err());
        }
        assert_eq!(lists.banned_ips()[0].source, "(Unknown)");
    }

    #[test]
    fn the_last_of_two_entries_counts() {
        for file in FILES {
            let dir = tempfile::tempdir().unwrap();
            let mut last = entry(file, 1);
            if file == OPS_FILE {
                last["level"] = 1.into();
            }
            let entries = serde_json::json!([entry(file, 1), entry(file, 2), last]);
            fs::write(dir.path().join(file), entries.to_string()).unwrap();
            let mut lists = AdminLists::load(dir.path(), false).unwrap();
            assert_eq!(listed(&lists, file), [2, 1]);
            let id = Uuid::from_u128(1);
            if file == OPS_FILE {
                assert_eq!(lists.permission(id), 1);
            }
            lists.deop(id);
            lists.whitelist_remove(id);
            lists.pardon_player(id);
            lists.pardon_ip("192.0.2.1");
            assert_eq!(listed(&lists, file), [2]);
        }
    }

    #[test]
    fn loose_json_reads_as_in_vanilla() {
        for file in FILES {
            let good = good(file);
            for text in [
                format!("\u{feff}{good}"),
                format!("// People\n# and more\n/* here */{good}"),
                good.replace("\n  },", "\n  } // gone, but not forgotten\n,"),
                good.replace('"', "'"),
                good.replace("\": ", ": ").replace("    \"", "    "),
                good.replace("},", "};"),
                good.replace("\n]", ",\n]"),
                good.replace("\n  }", ",\n  }"),
            ] {
                let dir = tempfile::tempdir().unwrap();
                fs::write(dir.path().join(file), &text).unwrap();
                let lists = AdminLists::load(dir.path(), false).expect(&text);
                assert_eq!(listed(&lists, file), [1, 2, 3], "{text}");
                assert!(!lists.ops.incomplete());
            }
            for text in ["", " \n", "\u{feff}", "[]"] {
                let dir = tempfile::tempdir().unwrap();
                fs::write(dir.path().join(file), text).unwrap();
                let lists = AdminLists::load(dir.path(), false).unwrap();
                assert!(listed(&lists, file).is_empty());
                assert!(!lists.ops.incomplete());
            }
        }
    }

    #[test]
    fn a_file_that_cannot_be_parsed_is_never_lost() {
        for file in FILES {
            let good = good(file);
            for text in [
                &good[..good.len() / 2],
                &good[..good.len() - 2],
                &good[..good.len() - 8],
                "null",
                "{}",
                "\"Player1\"",
                &format!("{good}]"),
                &good.replacen(':', "", 1),
                &good.replacen('{', "{ level: 1 2,", 1),
                &format!("/* {good}"),
            ] {
                let dir = tempfile::tempdir().unwrap();
                let path = dir.path().join(file);
                fs::write(&path, text).unwrap();
                let lists = AdminLists::load(dir.path(), true);
                if [BANNED_PLAYERS_FILE, BANNED_IPS_FILE].contains(&file) {
                    // Nobody gets in while the bans are unknown.
                    assert!(lists.err().unwrap().contains(file), "{text}");
                    assert_eq!(fs::read_to_string(&path).unwrap(), text);
                    continue;
                }
                let mut lists = lists.unwrap();
                assert!(lists.check_login(Uuid::from_u128(1), LOCAL).is_err());
                assert_eq!(lists.has_operators(), file == OPS_FILE);
                // Starting copies nothing.
                AdminLists::load(dir.path(), true).unwrap();
                assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
                let copy = |n| dir.path().join(format!("{file}.unreadable-{n}"));
                fs::write(copy(1), "from an earlier start").unwrap();
                change(&mut lists);
                lists.deop(Uuid::from_u128(9));
                lists.whitelist_remove(Uuid::from_u128(9));
                assert_eq!(
                    fs::read_to_string(copy(1)).unwrap(),
                    "from an earlier start"
                );
                assert_eq!(fs::read_to_string(copy(2)).unwrap(), text);
                assert!(!copy(3).exists());
                assert_eq!(fs::read_to_string(&path).unwrap(), "[]");
                assert!(!lists.has_operators());
            }
        }
    }

    #[test]
    fn a_file_that_cannot_be_opened_is_never_lost() {
        for file in FILES {
            for mode in [None, Some(0o000), Some(0o200)] {
                let dir = tempfile::tempdir().unwrap();
                let path = dir.path().join(file);
                if let Some(_mode) = mode {
                    fs::write(&path, good(file)).unwrap();
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        fs::set_permissions(&path, fs::Permissions::from_mode(_mode)).unwrap();
                    }
                    if fs::read(&path).is_ok() {
                        continue; // Nothing stops root.
                    }
                } else {
                    fs::create_dir(&path).unwrap();
                }
                let lists = AdminLists::load(dir.path(), true);
                if [BANNED_PLAYERS_FILE, BANNED_IPS_FILE].contains(&file) {
                    assert!(lists.err().unwrap().contains(file));
                    continue;
                }
                let mut lists = lists.unwrap();
                assert!(lists.check_login(Uuid::from_u128(1), LOCAL).is_err());
                change(&mut lists);
                let copy = dir.path().join(format!("{file}.unreadable-1"));
                #[cfg(unix)]
                if mode == Some(0) {
                    use std::os::unix::fs::PermissionsExt;
                    assert!(!copy.exists());
                    assert!(path.metadata().unwrap().permissions().readonly());
                    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
                    assert_eq!(fs::read_to_string(path).unwrap(), good(file));
                    continue;
                }
                assert_eq!(copy.is_dir(), mode.is_none());
                assert!(copy.exists());
                assert_eq!(
                    listed(&AdminLists::load(dir.path(), true).unwrap(), file),
                    [9]
                );
            }
        }
    }

    /// Nothing may replace the original until there is a copy of it.
    #[cfg(unix)]
    #[test]
    fn a_failed_copy_puts_off_the_write() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        for file in [OPS_FILE, WHITELIST_FILE] {
            for linked in [true, false] {
                let dir = tempfile::tempdir().unwrap();
                let folder = dir.path().join("lists");
                fs::create_dir(&folder).unwrap();
                let path = folder.join(file);
                let target = dir.path().join("target");
                let mode = |mode| {
                    fs::set_permissions(&folder, fs::Permissions::from_mode(mode)).unwrap();
                };
                if linked {
                    // The link could be replaced, but a folder can't be copied.
                    fs::create_dir(&target).unwrap();
                    symlink(&target, &path).unwrap();
                } else {
                    fs::write(&path, "[{").unwrap();
                    fs::write(path.with_extension("json.tmp"), "").unwrap();
                    mode(0o555);
                    if fs::write(folder.join("probe"), "").is_ok() {
                        continue; // Nothing stops root.
                    }
                }
                let copy = folder.join(format!("{file}.unreadable-1"));
                let mut lists = AdminLists::load(&folder, true).unwrap();
                change(&mut lists);
                assert_eq!(listed(&lists, file), [9]);
                assert!(!copy.exists());
                if linked {
                    assert!(!path.with_extension("json.tmp").exists());
                    assert_eq!(fs::read_link(&path).unwrap(), target);
                    fs::remove_dir(&target).unwrap();
                    fs::write(&target, "[{").unwrap();
                } else {
                    assert_eq!(fs::read_to_string(&path).unwrap(), "[{");
                    mode(0o755);
                }
                let id = Uuid::from_u128(8);
                lists.op(id, "Player8".into());
                lists.whitelist_add(id, "Player8".into());
                assert_eq!(fs::read_to_string(&copy).unwrap(), "[{");
                let lists = AdminLists::load(&folder, true).unwrap();
                assert_eq!(listed(&lists, file), [9, 8]);
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn admin_writes_follow_existing_and_dangling_links() {
        for linked in [false, true] {
            for existing in [false, true] {
                let dir = tempfile::tempdir().unwrap();
                let root = dir.path();
                let target = if linked {
                    root.join("managed")
                } else {
                    root.to_owned()
                };
                fs::create_dir_all(&target).unwrap();
                let files = FILES.into_iter().chain(["usercache.json"]);
                for file in files.clone() {
                    if existing {
                        fs::write(target.join(file), "[]").unwrap();
                    }
                    if linked {
                        std::os::unix::fs::symlink(
                            Path::new("managed").join(file),
                            root.join(file),
                        )
                        .unwrap();
                    }
                }
                change(&mut AdminLists::load(root, true).unwrap());
                let mut cache = cache::Cache::load(root, true);
                cache.add((Uuid::from_u128(9), "Player9".into()));
                drop(cache);
                fs::write(root.join("plain"), "").unwrap();
                let usual = fs::metadata(root.join("plain")).unwrap().permissions();
                for file in files {
                    assert_eq!(root.join(file).is_symlink(), linked, "{file}");
                    let mode = fs::metadata(target.join(file)).unwrap().permissions();
                    assert_eq!(mode, usual, "{file}");
                    let rows: Vec<serde_json::Value> =
                        serde_json::from_slice(&fs::read(target.join(file)).unwrap()).unwrap();
                    assert_eq!(rows.len(), 1, "{file}");
                }
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_copy_of_a_symlinked_list_stays_as_it_was() {
        for file in [OPS_FILE, WHITELIST_FILE] {
            let dir = tempfile::tempdir().unwrap();
            let target = dir.path().join("target");
            fs::write(&target, "[{").unwrap();
            std::os::unix::fs::symlink(&target, dir.path().join(file)).unwrap();
            let mut lists = AdminLists::load(dir.path(), true).unwrap();
            change(&mut lists);
            fs::write(&target, "edited").unwrap();
            let copy = dir.path().join(format!("{file}.unreadable-1"));
            assert_eq!(fs::read_to_string(copy).unwrap(), "[{");
        }
    }

    #[test]
    fn read_only_lists_survive_changes() {
        let dir = tempfile::tempdir().unwrap();
        for file in FILES {
            let path = dir.path().join(file);
            fs::write(&path, "[]").unwrap();
            let mut mode = fs::metadata(&path).unwrap().permissions();
            mode.set_readonly(true);
            fs::set_permissions(&path, mode).unwrap();
        }
        let mut lists = AdminLists::load(dir.path(), true).unwrap();
        change(&mut lists);
        for file in FILES {
            assert_eq!(fs::read(dir.path().join(file)).unwrap(), b"[]", "{file}");
        }
    }

    #[test]
    fn a_failed_reload_keeps_the_whitelist() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(WHITELIST_FILE);
        fs::write(&path, good(WHITELIST_FILE)).unwrap();
        let mut lists = AdminLists::load(dir.path(), true).unwrap();
        fs::remove_file(&path).unwrap();
        lists.reload_whitelist();
        assert_eq!(listed(&lists, WHITELIST_FILE), [1, 2, 3]);
        fs::write(&path, "[{").unwrap();
        lists.reload_whitelist();
        assert_eq!(listed(&lists, WHITELIST_FILE), [1, 2, 3]);
        assert!(lists.check_login(Uuid::from_u128(4), LOCAL).is_err());
        change(&mut lists);
        let copy = dir.path().join("whitelist.json.unreadable-1");
        assert_eq!(fs::read_to_string(copy).unwrap(), "[{");
        lists.reload_whitelist();
        assert_eq!(listed(&lists, WHITELIST_FILE), [1, 2, 3, 9]);
    }

    /// Set `GLOWBERRY_LIST_TRACE` to a recording from `tools/admin-probe/lists.py`.
    #[test]
    fn damaged_lists_match_vanilla() {
        use serde_json::{Value, json};
        let Some(trace) = std::env::var_os("GLOWBERRY_LIST_TRACE") else {
            return;
        };
        let trace = Path::new(&trace);
        let read =
            |path: &Path| -> Value { serde_json::from_slice(&fs::read(path).unwrap()).unwrap() };
        let sorted = |mut entries: Vec<Value>| {
            entries.sort_by_key(Value::to_string);
            entries
        };
        let vanilla = read(&trace.join("vanilla.json"));
        for (case, results) in vanilla.as_object().unwrap() {
            for file in FILES {
                let result = &results[file.strip_suffix(".json").unwrap()];
                let dir = tempfile::tempdir().unwrap();
                let before = trace.join("before").join(case).join(file);
                if before.exists() {
                    fs::copy(before, dir.path().join(file)).unwrap();
                }
                let mut entries = result["entries"].as_array().unwrap().clone();
                for entry in &mut entries {
                    if entry["reason"].is_null() && file.starts_with("banned") {
                        entry["reason"] = DEFAULT_BAN_REASON.into();
                    }
                }
                let Ok(mut lists) = AdminLists::load(dir.path(), true) else {
                    assert!(!result["error"].is_null(), "{case}: refused {file}");
                    continue;
                };
                let ours: Vec<Value> = match file {
                    OPS_FILE => lists.ops.iter().map(|e| json!(e)).collect(),
                    WHITELIST_FILE => lists.whitelist.iter().map(|e| json!(e)).collect(),
                    BANNED_PLAYERS_FILE => lists
                        .banned_players
                        .iter()
                        .map(|e| {
                            json!({ "uuid": e.uuid.to_string(), "name": e.name, "source": e.source,
                            "reason": e.reason, "forever": e.until().is_none() })
                        })
                        .collect(),
                    _ => lists
                        .banned_ips
                        .iter()
                        .map(|e| {
                            json!({ "ip": e.ip, "source": e.source, "reason": e.reason,
                            "forever": e.until().is_none() })
                        })
                        .collect(),
                };
                if result["error"].is_null() {
                    assert_eq!(sorted(ours), sorted(entries), "{case}: {file}");
                } else {
                    for entry in entries {
                        assert!(ours.contains(&entry), "{case}: {file} lost {entry}");
                    }
                }
                // Nothing vanilla would still have on disk may be missing.
                change(&mut lists);
                let after = fs::read_to_string(dir.path().join(file)).unwrap();
                for entry in result["entries"].as_array().unwrap() {
                    // Both drop a ban that has run out.
                    if case != "past expires" {
                        let who = entry.get("uuid").or(entry.get("ip")).unwrap();
                        assert!(
                            after.contains(&who.to_string()),
                            "{case}: {file} lost {entry}"
                        );
                    }
                }
            }
        }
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
        let mut lists = AdminLists::load(&dir, false).unwrap();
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
            let mut lists = AdminLists::load(dir.path(), false).unwrap();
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
        assert!(parse_ban_date("0000-01-01 00:00:00 +0100").unwrap() <= now());
        assert!(parse_ban_date("-9999-01-01 00:00:00 +0100").unwrap() <= now());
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
        let mut lists = AdminLists::load(dir.path(), false).unwrap();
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
        let mut lists = AdminLists::load(dir.path(), false).unwrap();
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
