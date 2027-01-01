//! The management server's methods. One table names each method, the shapes it
//! takes and returns, and the function behind it. The network side checks a
//! call against its shapes, so these functions only see values that fit.
use super::*;
use crate::{
    admin::OpEntry,
    config::{Live, parse_game_mode},
    notices,
    remote::schema::{Object, Shape, int, optional, required, time},
};
use glowberry_anvil::{RuleDef, RuleKind, RuleValue, VANILLA_RULES, gamerules::find_rule};
use serde_json::{Value, json};
use std::{fmt::Display, net::IpAddr};
use time::OffsetDateTime;

pub(crate) use profiles::{Profile, Query};

pub(crate) struct Method {
    pub name: &'static str,
    pub param: Option<(&'static str, Shape)>,
    pub result: Option<(&'static str, Shape)>,
    pub action: Action,
}

pub(crate) enum Action {
    /// Runs between ticks.
    Call(Handler),
    /// As `Call`, once the players it names have been looked up.
    CallWithProfiles(Handler),
    /// Sent to clients, never called by them.
    Notice,
}

#[derive(Debug, PartialEq)]
pub(crate) enum CallError {
    InvalidParams(String),
    Internal,
}

impl From<String> for CallError {
    fn from(message: String) -> Self {
        Self::InvalidParams(message)
    }
}

type Handler = fn(&mut Game, &Value) -> Result<Value, CallError>;

const PLAYER: Shape = Shape::Object(&Object {
    name: "player",
    fields: &[optional("id", Shape::Id), optional("name", Shape::Text)],
});
const OPERATOR: Shape = Shape::Object(&Object {
    name: "operator",
    fields: &[
        required("player", PLAYER),
        optional("permissionLevel", Shape::Int),
        optional("bypassesPlayerLimit", Shape::Bool),
    ],
});
const BAN: Shape = Shape::Object(&Object {
    name: "user_ban",
    fields: &[
        required("player", PLAYER),
        optional("reason", Shape::Text),
        optional("source", Shape::Text),
        optional("expires", Shape::Time),
    ],
});
const IP_BAN: Shape = Shape::Object(&Object {
    name: "ip_ban",
    fields: &[
        required("ip", Shape::Text),
        optional("reason", Shape::Text),
        optional("source", Shape::Text),
        optional("expires", Shape::Time),
    ],
});
const NEW_IP_BAN: Shape = Shape::Object(&Object {
    name: "incoming_ip_ban",
    fields: &[
        optional("player", PLAYER),
        optional("ip", Shape::Text),
        optional("reason", Shape::Text),
        optional("source", Shape::Text),
        optional("expires", Shape::Time),
    ],
});
const MESSAGE: Shape = Shape::Object(&Object {
    name: "message",
    fields: &[
        optional("literal", Shape::Text),
        optional("translatable", Shape::Text),
        optional("translatableParams", Shape::List(&Shape::Text)),
    ],
});
const KICK: Shape = Shape::Object(&Object {
    name: "kick_player",
    fields: &[required("player", PLAYER), optional("message", MESSAGE)],
});
const SYSTEM_MESSAGE: Shape = Shape::Object(&Object {
    name: "system_message",
    fields: &[
        required("message", MESSAGE),
        required("overlay", Shape::Bool),
        optional("receivingPlayers", Shape::List(&PLAYER)),
    ],
});
const STATE: Shape = Shape::Object(&Object {
    name: "server_state",
    fields: &[
        required("started", Shape::Bool),
        optional("players", Shape::List(&PLAYER)),
        required("version", VERSION),
    ],
});
const VERSION: Shape = Shape::Object(&Object {
    name: "version",
    fields: &[
        required("name", Shape::Text),
        required("protocol", Shape::Int),
    ],
});
const RULE: Shape = Shape::Object(&Object {
    name: "typed_game_rule",
    fields: &[
        required("type", Shape::Name(None, &["integer", "boolean"])),
        required("key", Shape::Text),
        required("value", Shape::RuleValue),
    ],
});
const NEW_RULE: Shape = Shape::Object(&Object {
    name: "untyped_game_rule",
    fields: &[
        required("key", Shape::Text),
        required("value", Shape::RuleValue),
    ],
});
const DIFFICULTY: Shape = Shape::Name(Some("difficulty"), &["peaceful", "easy", "normal", "hard"]);
const GAME_MODE: Shape = Shape::Name(
    Some("game_type"),
    &["survival", "creative", "adventure", "spectator"],
);
const PLAYERS: Shape = Shape::List(&PLAYER);
const OPERATORS: Shape = Shape::List(&OPERATOR);
const BANS: Shape = Shape::List(&BAN);
const IP_BANS: Shape = Shape::List(&IP_BAN);

const fn get(name: &'static str, result: (&'static str, Shape), handler: Handler) -> Method {
    Method {
        name,
        param: None,
        result: Some(result),
        action: Action::Call(handler),
    }
}

const fn call(
    name: &'static str,
    param: (&'static str, Shape),
    result: (&'static str, Shape),
    handler: Handler,
) -> Method {
    Method {
        name,
        param: Some(param),
        result: Some(result),
        action: Action::Call(handler),
    }
}

const fn call_with_profiles(
    name: &'static str,
    param: (&'static str, Shape),
    result: (&'static str, Shape),
    handler: Handler,
) -> Method {
    Method {
        name,
        param: Some(param),
        result: Some(result),
        action: Action::CallWithProfiles(handler),
    }
}

const fn notice(name: &'static str, param: Option<(&'static str, Shape)>) -> Method {
    Method {
        name,
        param,
        result: None,
        action: Action::Notice,
    }
}

/// Every method in vanilla's `reports/json-rpc-api-schema.json`, in its order.
/// All of them are in the `minecraft` namespace.
pub(crate) static METHODS: &[Method] = {
    use Shape::{Bool, Int, List, Number, Text};
    &[
        get("allowlist", ("allowlist", PLAYERS), allowlist),
        call_with_profiles(
            "allowlist/set",
            ("players", PLAYERS),
            ("allowlist", PLAYERS),
            |game, value| {
                let players = resolve_all(game, value);
                let gone: Vec<_> = lists(game, |lists| {
                    let listed = lists.whitelist().iter().map(|entry| entry.uuid);
                    listed
                        .filter(|id| !players.iter().any(|p| p.0 == *id))
                        .collect()
                });
                disallow(game, &gone);
                lists(game, |lists| {
                    for (id, name) in players {
                        lists.whitelist_add(id, name);
                    }
                });
                allowlist(game, value)
            },
        ),
        call_with_profiles(
            "allowlist/add",
            ("add", PLAYERS),
            ("allowlist", PLAYERS),
            |game, value| {
                let players = resolve_all(game, value);
                lists(game, |lists| {
                    for (id, name) in players {
                        // Vanilla announces even those already listed.
                        if !lists.whitelist_add(id, name.clone()) {
                            lists
                                .notices
                                .send_with("allowlist/added", || notices::player(id, &name));
                        }
                    }
                });
                allowlist(game, value)
            },
        ),
        call_with_profiles(
            "allowlist/remove",
            ("remove", PLAYERS),
            ("allowlist", PLAYERS),
            |game, value| {
                let ids: Vec<_> = resolve_all(game, value).iter().map(|p| p.0).collect();
                disallow(game, &ids);
                allowlist(game, value)
            },
        ),
        get("allowlist/clear", ("allowlist", PLAYERS), |game, value| {
            let ids: Vec<_> = lists(game, |lists| {
                lists.whitelist().iter().map(|entry| entry.uuid).collect()
            });
            disallow(game, &ids);
            allowlist(game, value)
        }),
        get("bans", ("banlist", BANS), bans),
        call_with_profiles(
            "bans/set",
            ("bans", BANS),
            ("banlist", BANS),
            |game, value| {
                let wanted = new_bans(game, value);
                // A ban whose terms change is lifted and made again.
                lists(game, |lists| {
                    for old in lists.listed_player_bans().to_vec() {
                        if !wanted.iter().any(|new| new.matches(&old)) {
                            lists.remove_player_ban(old.uuid);
                        }
                    }
                });
                ban_all(game, wanted);
                bans(game, value)
            },
        ),
        call_with_profiles(
            "bans/add",
            ("add", BANS),
            ("banlist", BANS),
            |game, value| {
                let wanted = new_bans(game, value);
                ban_all(game, wanted);
                bans(game, value)
            },
        ),
        call_with_profiles(
            "bans/remove",
            ("remove", PLAYERS),
            ("banlist", BANS),
            |game, value| {
                for (id, _) in resolve_all(game, value) {
                    lists(game, |lists| lists.remove_player_ban(id));
                }
                bans(game, value)
            },
        ),
        get("bans/clear", ("banlist", BANS), |game, value| {
            lists(game, |lists| {
                for ban in lists.listed_player_bans().to_vec() {
                    lists.remove_player_ban(ban.uuid);
                }
            });
            bans(game, value)
        }),
        get("ip_bans", ("banlist", IP_BANS), ip_bans),
        call(
            "ip_bans/set",
            ("banlist", IP_BANS),
            ("banlist", IP_BANS),
            |game, value| {
                let wanted = new_ip_bans(game, value);
                lists(game, |lists| {
                    for old in lists.listed_ip_bans().to_vec() {
                        let same = |(ip, terms): &(String, Terms)| {
                            *ip == old.ip && terms.matches(&old.reason, &old.source, old.until())
                        };
                        if !wanted.iter().any(same) {
                            lists.remove_ip_ban(&old.ip);
                        }
                    }
                });
                ban_ips(game, wanted);
                ip_bans(game, value)
            },
        ),
        call(
            "ip_bans/add",
            ("add", List(&NEW_IP_BAN)),
            ("banlist", IP_BANS),
            |game, value| {
                let wanted = new_ip_bans(game, value);
                ban_ips(game, wanted);
                ip_bans(game, value)
            },
        ),
        call(
            "ip_bans/remove",
            ("ip", List(&Text)),
            ("banlist", IP_BANS),
            |game, value| {
                for ip in items(value).iter().filter_map(address) {
                    lists(game, |lists| lists.remove_ip_ban(&ip));
                }
                ip_bans(game, value)
            },
        ),
        get("ip_bans/clear", ("banlist", IP_BANS), |game, value| {
            lists(game, |lists| {
                for ban in lists.listed_ip_bans().to_vec() {
                    lists.remove_ip_ban(&ban.ip);
                }
            });
            ip_bans(game, value)
        }),
        get("players", ("players", PLAYERS), |game, _| Ok(online(game))),
        call(
            "players/kick",
            ("kick", List(&KICK)),
            ("kicked", PLAYERS),
            |game, value| {
                let mut kicked = Vec::new();
                for kick in items(value) {
                    let Some(conn) = find_online(game, &kick["player"]) else {
                        continue;
                    };
                    let reason = message(&kick["message"]).unwrap_or_else(|| {
                        super::Text::translate("multiplayer.disconnect.kicked", [])
                    });
                    admin::disconnect_player(game, conn, &reason);
                    kicked.push(named(&kick["player"]));
                }
                Ok(kicked.into())
            },
        ),
        get("operators", ("operators", OPERATORS), operators),
        call_with_profiles(
            "operators/set",
            ("operators", OPERATORS),
            ("operators", OPERATORS),
            |game, value| {
                let mut wanted = new_operators(game, value, false);
                let gone: Vec<_> = lists(game, |lists| {
                    let gone = lists.operators().iter().filter(|old| !wanted.contains(old));
                    let gone = gone.map(|entry| entry.uuid).collect();
                    wanted.retain(|entry| !lists.operators().contains(entry));
                    gone
                });
                demote(game, &gone);
                promote(game, wanted);
                operators(game, value)
            },
        ),
        call_with_profiles(
            "operators/add",
            ("add", OPERATORS),
            ("operators", OPERATORS),
            |game, value| {
                let wanted = new_operators(game, value, true);
                promote(game, wanted);
                operators(game, value)
            },
        ),
        call_with_profiles(
            "operators/remove",
            ("remove", PLAYERS),
            ("operators", OPERATORS),
            |game, value| {
                let ids: Vec<_> = resolve_all(game, value).iter().map(|p| p.0).collect();
                demote(game, &ids);
                operators(game, value)
            },
        ),
        get(
            "operators/clear",
            ("operators", OPERATORS),
            |game, value| {
                let ids: Vec<_> = lists(game, |lists| {
                    lists.operators().iter().map(|entry| entry.uuid).collect()
                });
                demote(game, &ids);
                operators(game, value)
            },
        ),
        get("server/status", ("status", STATE), |game, _| {
            Ok(status(game))
        }),
        call(
            "server/save",
            ("flush", Bool),
            ("saving", Bool),
            |game, flush| {
                if *flush == true {
                    if !game.save_and_flush() {
                        return Err(CallError::Internal);
                    }
                } else {
                    game.save();
                }
                Ok(true.into())
            },
        ),
        get("server/stop", ("stopping", Bool), |game, _| {
            admin::stop_server(game);
            Ok(true.into())
        }),
        call(
            "server/system_message",
            ("message", SYSTEM_MESSAGE),
            ("sent", Bool),
            system_message,
        ),
        get("serversettings/autosave", ("enabled", Bool), |game, _| {
            Ok(game.autosave.into())
        }),
        call(
            "serversettings/autosave/set",
            ("enable", Bool),
            ("enabled", Bool),
            |game, enable| {
                game.autosave = *enable == true;
                Ok(enable.clone())
            },
        ),
        get(
            "serversettings/difficulty",
            ("difficulty", DIFFICULTY),
            |game, _| Ok(game.world.difficulty().as_str().into()),
        ),
        call(
            "serversettings/difficulty/set",
            ("difficulty", DIFFICULTY),
            ("difficulty", DIFFICULTY),
            |game, name| {
                let difficulty = glowberry_anvil::Difficulty::parse(text(name));
                game.change_difficulty(difficulty.expect("a checked name"));
                save(game, "difficulty", text(name));
                Ok(name.clone())
            },
        ),
        get(
            "serversettings/enforce_allowlist",
            ("enforced", Bool),
            |game, _| Ok(game.shared.config.enforce_whitelist.get().into()),
        ),
        call(
            "serversettings/enforce_allowlist/set",
            ("enforce", Bool),
            ("enforced", Bool),
            |game, enforce| {
                let value = *enforce == true;
                set(game, "enforce-whitelist", |c| &c.enforce_whitelist, value);
                admin::enforce_whitelist(game);
                Ok(enforce.clone())
            },
        ),
        get("serversettings/use_allowlist", ("used", Bool), |game, _| {
            Ok(lists(game, |lists| lists.whitelist_enabled()).into())
        }),
        call(
            "serversettings/use_allowlist/set",
            ("use", Bool),
            ("used", Bool),
            |game, used| {
                let value = *used == true;
                lists(game, |lists| lists.set_whitelist_enabled(value));
                save(game, "white-list", value);
                admin::enforce_whitelist(game);
                Ok(used.clone())
            },
        ),
        get("serversettings/max_players", ("max", Int), |game, _| {
            Ok(game.shared.config.max_players.get().into())
        }),
        call(
            "serversettings/max_players/set",
            ("max", Int),
            ("max", Int),
            |game, value| {
                let max = usize::try_from(within(value, 0..=i32::MAX)?).unwrap();
                set(game, "max-players", |c| &c.max_players, max);
                Ok(max.into())
            },
        ),
        get(
            "serversettings/pause_when_empty_seconds",
            ("seconds", Int),
            |game, _| Ok(game.shared.config.pause_when_empty_seconds.get().into()),
        ),
        call(
            "serversettings/pause_when_empty_seconds/set",
            ("seconds", Int),
            ("seconds", Int),
            |game, value| {
                set(
                    game,
                    "pause-when-empty-seconds",
                    |c| &c.pause_when_empty_seconds,
                    int(value),
                );
                Ok(value.clone())
            },
        ),
        get(
            "serversettings/player_idle_timeout",
            ("seconds", Int),
            |game, _| Ok(game.shared.config.player_idle_timeout.get().into()),
        ),
        call(
            "serversettings/player_idle_timeout/set",
            ("seconds", Int),
            ("seconds", Int),
            |game, value| {
                set(
                    game,
                    "player-idle-timeout",
                    |c| &c.player_idle_timeout,
                    int(value),
                );
                Ok(value.clone())
            },
        ),
        get(
            "serversettings/allow_flight",
            ("allowed", Bool),
            |game, _| Ok(game.shared.config.allow_flight.get().into()),
        ),
        call(
            "serversettings/allow_flight/set",
            ("allow", Bool),
            ("allowed", Bool),
            |game, allow| {
                set(game, "allow-flight", |c| &c.allow_flight, *allow == true);
                Ok(allow.clone())
            },
        ),
        get("serversettings/motd", ("message", Text), |game, _| {
            Ok(game.shared.config.motd.get().into())
        }),
        call(
            "serversettings/motd/set",
            ("message", Text),
            ("message", Text),
            |game, message| {
                set(game, "motd", |c| &c.motd, text(message).to_owned());
                game.refresh_server_data();
                Ok(message.clone())
            },
        ),
        get(
            "serversettings/spawn_protection_radius",
            ("radius", Int),
            |game, _| Ok(game.shared.config.spawn_protection.get().into()),
        ),
        call(
            "serversettings/spawn_protection_radius/set",
            ("radius", Int),
            ("radius", Int),
            |game, value| {
                let radius = within(value, 0..=i32::MAX)?.cast_unsigned();
                set(game, "spawn-protection", |c| &c.spawn_protection, radius);
                Ok(radius.into())
            },
        ),
        get(
            "serversettings/force_game_mode",
            ("forced", Bool),
            |game, _| Ok(game.shared.config.force_game_mode.get().into()),
        ),
        call(
            "serversettings/force_game_mode/set",
            ("force", Bool),
            ("forced", Bool),
            |game, force| {
                let value = *force == true;
                set(game, "force-gamemode", |c| &c.force_game_mode, value);
                vanilla::apply_forced_mode(game);
                Ok(force.clone())
            },
        ),
        get(
            "serversettings/game_mode",
            ("mode", GAME_MODE),
            |game, _| Ok(game.world.default_game_mode().name().into()),
        ),
        call(
            "serversettings/game_mode/set",
            ("mode", GAME_MODE),
            ("mode", GAME_MODE),
            |game, mode| {
                game.world
                    .set_default_game_mode(parse_game_mode(text(mode)));
                save(game, "gamemode", text(mode));
                vanilla::apply_forced_mode(game);
                Ok(mode.clone())
            },
        ),
        get(
            "serversettings/view_distance",
            ("distance", Int),
            |game, _| Ok(game.shared.config.view_distance.get().into()),
        ),
        call(
            "serversettings/view_distance/set",
            ("distance", Int),
            ("distance", Int),
            |game, value| {
                let distance = within(value, 2..=32)? as u8;
                set(game, "view-distance", |c| &c.view_distance, distance);
                game.view_distance_changed();
                Ok(distance.into())
            },
        ),
        get(
            "serversettings/simulation_distance",
            ("distance", Int),
            |game, _| Ok(game.shared.config.simulation_distance.get().into()),
        ),
        call(
            "serversettings/simulation_distance/set",
            ("distance", Int),
            ("distance", Int),
            |game, value| {
                let distance = within(value, 2..=32)? as u8;
                set(
                    game,
                    "simulation-distance",
                    |c| &c.simulation_distance,
                    distance,
                );
                game.refresh_player_areas();
                game.broadcast(&play::SetSimulationDistance(distance.into()));
                Ok(distance.into())
            },
        ),
        get(
            "serversettings/accept_transfers",
            ("accepted", Bool),
            |game, _| Ok(game.shared.config.accepts_transfers.get().into()),
        ),
        call(
            "serversettings/accept_transfers/set",
            ("accept", Bool),
            ("accepted", Bool),
            |game, accept| {
                let value = *accept == true;
                set(game, "accepts-transfers", |c| &c.accepts_transfers, value);
                Ok(accept.clone())
            },
        ),
        get(
            "serversettings/status_heartbeat_interval",
            ("seconds", Int),
            |game, _| Ok(game.shared.config.status_heartbeat_interval.get().into()),
        ),
        call(
            "serversettings/status_heartbeat_interval/set",
            ("seconds", Int),
            ("seconds", Int),
            |game, value| {
                let seconds = within(value, 0..=i32::MAX)?.cast_unsigned();
                let key = "status-heartbeat-interval";
                set(game, key, |c| &c.status_heartbeat_interval, seconds);
                Ok(seconds.into())
            },
        ),
        get(
            "serversettings/operator_user_permission_level",
            ("level", Int),
            |game, _| Ok(game.shared.config.op_permission_level.get().into()),
        ),
        call(
            "serversettings/operator_user_permission_level/set",
            ("level", Int),
            ("level", Int),
            |game, value| {
                let level = int(value).clamp(0, 4) as u8;
                set(
                    game,
                    "op-permission-level",
                    |c| &c.op_permission_level,
                    level,
                );
                Ok(level.into())
            },
        ),
        get(
            "serversettings/hide_online_players",
            ("hidden", Bool),
            |game, _| Ok(game.shared.config.hide_online_players.get().into()),
        ),
        call(
            "serversettings/hide_online_players/set",
            ("hide", Bool),
            ("hidden", Bool),
            |game, hide| {
                set(
                    game,
                    "hide-online-players",
                    |c| &c.hide_online_players,
                    *hide == true,
                );
                Ok(hide.clone())
            },
        ),
        get(
            "serversettings/status_replies",
            ("enabled", Bool),
            |game, _| Ok(game.shared.config.status_replies.get().into()),
        ),
        call(
            "serversettings/status_replies/set",
            ("enable", Bool),
            ("enabled", Bool),
            |game, enable| {
                set(
                    game,
                    "enable-status",
                    |c| &c.status_replies,
                    *enable == true,
                );
                Ok(enable.clone())
            },
        ),
        get(
            "serversettings/entity_broadcast_range",
            ("percentage_points", Int),
            |game, _| Ok(game.shared.config.entity_broadcast_range.get().into()),
        ),
        call(
            "serversettings/entity_broadcast_range/set",
            ("percentage_points", Int),
            ("percentage_points", Int),
            |game, value| {
                let range = crate::config::broadcast_range(int(value));
                let key = "entity-broadcast-range-percentage";
                set(game, key, |c| &c.entity_broadcast_range, range);
                Ok(range.into())
            },
        ),
        get("gamerules", ("gamerules", List(&RULE)), |game, _| {
            let rules = game.world.game_rules();
            let rules = VANILLA_RULES
                .iter()
                .filter(|rule| rule.enabled(|feature| game.world.has_feature(feature)))
                .map(|rule| game_rule(rule, rules.get(rule)));
            Ok(rules.collect())
        }),
        call(
            "gamerules/update",
            ("gamerule", NEW_RULE),
            ("gamerule", RULE),
            update_game_rule,
        ),
        notice("notification/server/started", None),
        notice("notification/server/stopping", None),
        notice("notification/server/saving", None),
        notice("notification/server/saved", None),
        notice("notification/server/activity", None),
        notice("notification/world/upgrade_started", None),
        notice(
            "notification/world/upgrade_progress",
            Some(("progress", Number)),
        ),
        notice("notification/world/upgrade_finished", None),
        notice("notification/world/upgrade_failed", Some(("reason", Text))),
        notice("notification/players/joined", Some(("player", PLAYER))),
        notice("notification/players/left", Some(("player", PLAYER))),
        notice("notification/operators/added", Some(("player", OPERATOR))),
        notice("notification/operators/removed", Some(("player", OPERATOR))),
        notice("notification/allowlist/added", Some(("player", PLAYER))),
        notice("notification/allowlist/removed", Some(("player", PLAYER))),
        notice("notification/ip_bans/added", Some(("player", IP_BAN))),
        notice("notification/ip_bans/removed", Some(("player", Text))),
        notice("notification/bans/added", Some(("player", BAN))),
        notice("notification/bans/removed", Some(("player", PLAYER))),
        notice("notification/gamerules/updated", Some(("gamerule", RULE))),
        notice("notification/server/status", Some(("status", STATE))),
    ]
};

fn items(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn within(value: &Value, range: std::ops::RangeInclusive<i32>) -> Result<i32, String> {
    let value = int(value);
    if range.contains(&value) {
        Ok(value)
    } else {
        let (low, high) = (range.start(), range.end());
        Err(format!(
            "Value must be within range [{low}..{high}]: {value}"
        ))
    }
}

pub(super) fn lists<T>(game: &Game, run: impl FnOnce(&mut crate::admin::AdminLists) -> T) -> T {
    run(&mut game.shared.admin.write().expect("admin lock poisoned"))
}

fn save(game: &Game, key: &str, value: impl Display) {
    if let Err(error) = game.shared.config.save_property(key, &value.to_string()) {
        tracing::warn!("{error}");
    }
}

/// Changes a setting now and for later runs.
pub(super) fn set<T: Clone + Display>(
    game: &Game,
    key: &str,
    setting: fn(&crate::config::Config) -> &Live<T>,
    value: T,
) {
    save(game, key, &value);
    setting(&game.shared.config).set(value);
}

/// The players among those asked for that a call needs looked up first.
pub(crate) fn unknown_profiles(game: &Game, method: &Method, param: &Value) -> Vec<Query> {
    if !matches!(method.action, Action::CallWithProfiles(_)) || !game.shared.config.online_mode {
        return Vec::new();
    }
    items(param)
        .iter()
        .map(|item| item.get("player").unwrap_or(item))
        .filter(|player| resolve(game, player).is_none())
        .filter_map(Query::from_json)
        .collect()
}

/// An id wins over a name, as in vanilla.
fn resolve(game: &Game, player: &Value) -> Option<(Uuid, String)> {
    let Some(id) = player["id"].as_str() else {
        return profiles::named(game, player["name"].as_str()?);
    };
    let id = Uuid::parse_str(id).ok()?;
    profiles::by_id(game, id)
}

/// Vanilla skips players it can't identify.
fn resolve_all(game: &Game, players: &Value) -> Vec<(Uuid, String)> {
    let players = items(players).iter();
    players.filter_map(|player| resolve(game, player)).collect()
}

fn find_online(game: &Game, player: &Value) -> Option<ConnId> {
    let (id, name) = (player["id"].as_str(), player["name"].as_str());
    let id = id.map(|id| Uuid::parse_str(id).unwrap_or_default());
    game.all_players()
        .find(|p| match (id, name) {
            (Some(id), _) => p.uuid == id,
            (None, Some(name)) => p.name.eq_ignore_ascii_case(name),
            (None, None) => false,
        })
        .map(|p| p.conn)
}

/// A player as the client named them, without what the API doesn't know.
fn named(player: &Value) -> Value {
    let id = player["id"]
        .as_str()
        .and_then(|id| Uuid::parse_str(id).ok());
    let id = id.map(|id| ("id", id.to_string()));
    let name = player["name"].as_str().map(|name| ("name", name.into()));
    id.into_iter().chain(name).collect()
}

fn online(game: &Game) -> Value {
    let players = game.all_players();
    players.map(|p| notices::player(p.uuid, &p.name)).collect()
}

fn allowlist(game: &mut Game, _: &Value) -> Result<Value, CallError> {
    let player = |entry: &crate::admin::WhitelistEntry| notices::player(entry.uuid, &entry.name);
    Ok(lists(game, |lists| {
        lists.whitelist().iter().map(player).collect()
    }))
}

fn disallow(game: &mut Game, players: &[Uuid]) {
    lists(game, |lists| {
        for id in players {
            lists.whitelist_remove(*id);
        }
    });
    admin::enforce_whitelist(game);
}

fn operators(game: &mut Game, _: &Value) -> Result<Value, CallError> {
    Ok(lists(game, |lists| {
        lists.operators().iter().map(notices::operator).collect()
    }))
}

/// `keep` leaves an operator's bypass as it is when the call says nothing of it.
fn new_operators(game: &Game, value: &Value, keep: bool) -> Vec<OpEntry> {
    let default = game.shared.config.op_permission_level.get();
    let entry = |item: &Value| {
        let (uuid, name) = resolve(game, &item["player"])?;
        let old = lists(game, |lists| {
            lists
                .operators()
                .iter()
                .find(|entry| entry.uuid == uuid)
                .cloned()
        });
        let level = item.get("permissionLevel");
        let bypass = item["bypassesPlayerLimit"].as_bool();
        Some(OpEntry {
            uuid,
            name,
            level: level.map_or(default, |level| int(level).clamp(0, 4) as u8),
            bypasses_player_limit: bypass
                .unwrap_or_else(|| keep && old.is_some_and(|old| old.bypasses_player_limit)),
        })
    };
    items(value).iter().filter_map(entry).collect()
}

fn promote(game: &mut Game, wanted: Vec<OpEntry>) {
    for entry in wanted {
        let id = entry.uuid;
        lists(game, |lists| lists.set_operator(entry));
        admin::permissions_changed(game, id);
    }
}

fn demote(game: &mut Game, players: &[Uuid]) {
    for id in players {
        lists(game, |lists| lists.deop(*id));
        admin::permissions_changed(game, *id);
    }
    admin::enforce_whitelist(game);
}

/// What a ban says besides whom it is for.
struct Terms {
    reason: Option<String>,
    source: String,
    until: Option<OffsetDateTime>,
}

impl Terms {
    fn new(ban: &Value) -> Self {
        Self {
            reason: ban["reason"].as_str().map(str::to_owned),
            source: ban["source"]
                .as_str()
                .unwrap_or("Management server")
                .to_owned(),
            until: ban.get("expires").and_then(time),
        }
    }

    fn matches(&self, reason: &str, source: &str, until: Option<OffsetDateTime>) -> bool {
        self.reason
            .as_deref()
            .unwrap_or(crate::admin::DEFAULT_BAN_REASON)
            == reason
            && self.source == source
            && self.until == until
    }
}

struct NewBan {
    id: Uuid,
    name: String,
    terms: Terms,
}

impl NewBan {
    fn matches(&self, old: &crate::admin::PlayerBanEntry) -> bool {
        self.id == old.uuid && self.terms.matches(&old.reason, &old.source, old.until())
    }
}

fn bans(game: &mut Game, _: &Value) -> Result<Value, CallError> {
    Ok(lists(game, |lists| {
        lists
            .listed_player_bans()
            .iter()
            .map(notices::ban)
            .collect()
    }))
}

fn new_bans(game: &Game, value: &Value) -> Vec<NewBan> {
    let new = |item: &Value| {
        let (id, name) = resolve(game, &item["player"])?;
        let terms = Terms::new(item);
        Some(NewBan { id, name, terms })
    };
    items(value).iter().filter_map(new).collect()
}

fn ban_all(game: &mut Game, wanted: Vec<NewBan>) {
    let banned = super::Text::translate("multiplayer.disconnect.banned", []);
    for new in wanted {
        let kept = lists(game, |lists| {
            lists
                .listed_player_bans()
                .iter()
                .any(|old| new.matches(old))
        });
        if kept {
            continue;
        }
        let NewBan { id, name, terms } = new;
        lists(game, |lists| {
            lists.set_player_ban(id, name, terms.source, terms.reason, terms.until)
        });
        let conn = game.all_players().find(|p| p.uuid == id).map(|p| p.conn);
        if let Some(conn) = conn {
            admin::disconnect_player(game, conn, &banned);
        }
    }
}

fn ip_bans(game: &mut Game, _: &Value) -> Result<Value, CallError> {
    Ok(lists(game, |lists| {
        lists.listed_ip_bans().iter().map(notices::ip_ban).collect()
    }))
}

/// The one spelling of an address, or `None` for anything else.
fn address(value: &Value) -> Option<String> {
    let address: IpAddr = text(value).parse().ok()?;
    Some(address.to_string())
}

fn new_ip_bans(game: &Game, value: &Value) -> Vec<(String, Terms)> {
    let ip = |item: &Value| {
        address(&item["ip"]).or_else(|| {
            let conn = find_online(game, &item["player"])?;
            let player = game.all_players().find(|p| p.conn == conn)?;
            Some(player.ip.to_string())
        })
    };
    let new = |item| Some((ip(item)?, Terms::new(item)));
    items(value).iter().filter_map(new).collect()
}

fn ban_ips(game: &mut Game, wanted: Vec<(String, Terms)>) {
    let banned = super::Text::translate("multiplayer.disconnect.ip_banned", []);
    for (ip, terms) in wanted {
        let kept = |old: &crate::admin::IpBanEntry| {
            old.ip == ip && terms.matches(&old.reason, &old.source, old.until())
        };
        if lists(game, |lists| lists.listed_ip_bans().iter().any(kept)) {
            continue;
        }
        lists(game, |lists| {
            lists.set_ip_ban(ip.clone(), terms.source, terms.reason, terms.until)
        });
        let players = game.all_players().filter(|p| p.ip.to_string() == ip);
        for conn in players.map(|p| p.conn).collect::<Vec<_>>() {
            admin::disconnect_player(game, conn, &banned);
        }
    }
}

/// `None` for a message that says nothing.
fn message(value: &Value) -> Option<Text> {
    if let Some(key) = value["translatable"].as_str() {
        let args = items(&value["translatableParams"]).iter();
        let args = args.map(|arg| text(arg).to_owned().into());
        return Some(super::Text::translate(
            key.to_owned(),
            args.collect::<Vec<_>>(),
        ));
    }
    Some(Text::plain(value["literal"].as_str()?.to_owned()))
}

fn system_message(game: &mut Game, value: &Value) -> Result<Value, CallError> {
    let Some(message) = message(&value["message"]) else {
        return Ok(false.into());
    };
    let packet = encode(&play::SystemChat {
        text: &message,
        overlay: value["overlay"] == true,
    });
    // Vanilla reports an empty list as not sent, but not a list of strangers.
    if value["receivingPlayers"] == json!([]) {
        return Ok(false.into());
    }
    let receivers = value.get("receivingPlayers").map(|receivers| {
        let receivers = items(receivers).iter();
        receivers
            .filter_map(|p| find_online(game, p))
            .collect::<Vec<_>>()
    });
    for player in game.all_players() {
        if receivers
            .as_ref()
            .is_none_or(|some| some.contains(&player.conn))
        {
            player.send_bytes(packet.clone());
        }
    }
    Ok(true.into())
}

pub(crate) fn game_rule(rule: &RuleDef, value: RuleValue) -> Value {
    let (kind, value) = match value {
        RuleValue::Bool(value) => ("boolean", Value::from(value)),
        RuleValue::Int(value) => ("integer", value.into()),
    };
    json!({ "type": kind, "key": rule.id, "value": value })
}

fn update_game_rule(game: &mut Game, update: &Value) -> Result<Value, CallError> {
    let key = text(&update["key"]);
    let value = &update["value"];
    let rule = find_rule(key)
        .filter(|rule| rule.enabled(|feature| game.world.has_feature(feature)))
        .ok_or_else(|| format!("Unknown game rule: {key}"))?;
    let new = match rule.kind {
        RuleKind::Bool(_) => {
            Shape::Bool.check(value)?;
            RuleValue::Bool(*value == true)
        }
        RuleKind::Int { min, max, .. } => {
            Shape::Int.check(value)?;
            RuleValue::Int(within(value, min..=max.unwrap_or(i32::MAX))?)
        }
    };
    game.apply_game_rule(rule, new);
    Ok(game_rule(rule, new))
}

/// The server's state, as `server/status` and the heartbeat report it.
pub(crate) fn status(game: &Game) -> Value {
    let mut status = json!({
        "started": true,
        "version": {
            "name": glowberry_data::VERSION_NAME,
            "protocol": glowberry_data::PROTOCOL_VERSION,
        },
    });
    if game.online() > 0 {
        status["players"] = online(game);
    }
    status
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_null_id_leaves_the_player_name_to_resolve() {
        let (_dir, game, _reader) = crate::game::tests::joined_game();
        let player = json!({"id": null, "name": "alice"});
        PLAYER.check(&player).unwrap();
        assert_eq!(
            resolve(&game, &player),
            resolve(&game, &json!({"name": "alice"}))
        );
        assert!(resolve(&game, &player).is_some());
        assert!(PLAYER.check(&json!({"id": "invalid"})).is_err());
    }

    #[test]
    fn management_lists_past_bans_and_keeps_milliseconds_until_restart() {
        let (_dir, mut game, _reader) = crate::game::tests::joined_game();
        let input = json!([{"ip": "192.0.2.7", "expires": "2001-02-03T04:05:06.100987Z"}]);
        let bans = new_ip_bans(&game, &input);
        ban_ips(&mut game, bans);
        let listed = ip_bans(&mut game, &Value::Null).unwrap();
        assert_eq!(listed[0]["expires"], "2001-02-03T04:05:06.100Z");
        lists(&game, |lists| {
            let saved = serde_json::to_vec(&lists.listed_ip_bans()[0]).unwrap();
            let loaded: crate::admin::IpBanEntry = serde_json::from_slice(&saved).unwrap();
            assert_eq!(notices::ip_ban(&loaded)["expires"], "2001-02-03T04:05:06Z");
            assert!(
                lists
                    .check_login(Uuid::nil(), "192.0.2.7".parse().unwrap())
                    .is_ok()
            );
            assert!(lists.listed_ip_bans().is_empty());
        });
    }

    #[test]
    fn settings_read_back_live_changes() {
        let (_dir, mut game, _reader) = crate::game::tests::joined_game();
        let mut call = |name: &str, value: Value| {
            let method = METHODS.iter().find(|m| m.name == name).unwrap();
            let Action::Call(run) = method.action else {
                panic!("expected a setting method: {name}");
            };
            run(&mut game, &value).unwrap()
        };
        for (name, changed) in [
            ("accept_transfers", json!(true)),
            ("entity_broadcast_range", json!(75)),
            ("hide_online_players", json!(true)),
            ("pause_when_empty_seconds", json!(30)),
            ("player_idle_timeout", json!(5)),
            ("status_replies", json!(false)),
        ] {
            let get = format!("serversettings/{name}");
            assert_ne!(call(&get, Value::Null), changed);
            assert_eq!(call(&format!("{get}/set"), changed.clone()), changed);
            assert_eq!(call(&get, Value::Null), changed);
        }
    }
}
