//! Profile resolution is serialised and bounded. Only the game thread
//! applies the resulting command, after checking its sender's permissions again.
//! A single short-lived worker handles blocking network requests in sequence.
use super::*;
#[cfg(not(target_arch = "wasm32"))]
use crate::admin::cache::{valid_online_name, valid_online_profile};
use crate::net::offline_uuid;
use std::cell::RefCell;
#[cfg(not(target_arch = "wasm32"))]
use std::{collections::VecDeque, time::Duration};

pub(crate) type Profile = (Uuid, String);

#[derive(Default)]
pub(in crate::game) struct Profiles {
    pub(in crate::game) cache: RefCell<crate::admin::cache::Cache>,
    #[cfg(not(target_arch = "wasm32"))]
    pending: VecDeque<Request>,
    #[cfg(not(target_arch = "wasm32"))]
    active: Option<(u64, std::thread::JoinHandle<Option<Profile>>)>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(in crate::game) joins: u64,
}

#[cfg(not(target_arch = "wasm32"))]
impl Profiles {
    pub(in crate::game) fn is_busy(&self) -> bool {
        !self.pending.is_empty() || self.cache.borrow().needs_write()
    }
}

pub(super) fn register(commands: &mut Dispatcher) {
    let arg = Builder::argument;
    let lit = Builder::literal;
    commands.register(
        lit("fetchprofile")
            .requires(2)
            .then(lit("name").then(arg("name", CommandArgument::GreedyString).executes(fetch)))
            .then(lit("id").then(arg("id", CommandArgument::Uuid).executes(fetch)))
            .then(
                lit("entity").then(
                    arg(
                        "entity",
                        CommandArgument::Entity {
                            single: true,
                            players_only: false,
                        },
                    )
                    .suggests(suggest_entities)
                    .executes(fetch),
                ),
            ),
    );
}

pub(super) fn named(game: &Game, name: &str) -> Option<Profile> {
    let cached = game.profiles.cache.borrow_mut().named(name);
    if game.shared.config.online_mode {
        return game
            .all_players()
            .find(|p| p.name.eq_ignore_ascii_case(name))
            .map(|p| (p.uuid, p.name.clone()))
            .or(cached);
    }
    // Offline name resolution goes through the cache even while the
    // player is connected. After expiry the spelling changes the UUID.
    cached.or_else(|| {
        if !crate::net::is_valid_name(name) {
            return None;
        }
        let name = name.to_ascii_lowercase();
        let profile = (offline_uuid(&name), name);
        game.profiles.cache.borrow_mut().add(profile.clone());
        Some(profile)
    })
}

pub(super) fn by_id(game: &Game, id: Uuid) -> Option<Profile> {
    let cached = game.profiles.cache.borrow_mut().by_id(id);
    game.all_players()
        .find(|p| p.uuid == id)
        .map(|p| (id, p.name.clone()))
        .or(cached)
}

// A join may have superseded a lookup while it was in flight.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn remember_lookup(game: &mut Game, joins: u64, profile: Profile) {
    // The player may have left again. Unrelated joins need not invalidate
    // other results in the same management batch.
    if game.profiles.joins != joins
        && game
            .profiles
            .cache
            .get_mut()
            .contains_identity(profile.0, &profile.1)
    {
        return;
    }
    if !game
        .all_players()
        .any(|p| p.uuid == profile.0 || p.name.eq_ignore_ascii_case(&profile.1))
    {
        game.profiles.cache.get_mut().add(profile);
    }
}

fn fetch(game: &mut Game, source: Sender, c: &Context<'_>) -> Result<(), CommandError> {
    let (kind, label, profile) = if let Some(Argument::String(name)) = c.get("name") {
        ("name", Text::plain(name.to_string()), named(game, name))
    } else if let Some(Argument::Uuid(id)) = c.get("id") {
        ("id", Text::plain(id.to_string()), by_id(game, *id))
    } else {
        let Some(Argument::Entity(selector, _)) = c.get("entity") else {
            unreachable!()
        };
        let target = selector
            .select_entities(game, source.origin(game))
            .into_iter()
            .next()
            .ok_or_else(|| CommandError::new("argument.entity.notfound.entity"))?;
        let label = target_name(game, target).unwrap();
        let arguments::Target::Player(conn) = target else {
            return Err(CommandError::with_args(
                "commands.fetchprofile.no_profile",
                [label.into()],
                None,
            ));
        };
        let profile = game
            .all_players()
            .find(|p| p.conn == conn)
            .map(|p| (p.uuid, p.name.clone()));
        ("entity", label, profile)
    };
    let Some((uuid, name)) = profile else {
        return Err(CommandError::with_args(
            if kind == "name" {
                "commands.fetchprofile.name.failure"
            } else {
                "commands.fetchprofile.id.failure"
            },
            [label.into()],
            None,
        ));
    };
    let component = format!(
        "{{name:{},id:\"{uuid}\"}}",
        serde_json::to_string(&name).unwrap()
    );
    let head = format!("minecraft:player_head[minecraft:profile={component}]");
    let action = |key| {
        Text::translate("chat.square_brackets", [Text::translate(key, []).into()]).color("green")
    };
    let buttons = action("commands.fetchprofile.copy_component")
        .copy_to_clipboard(component.clone())
        .append(Text::plain(" "))
        .append(
            action("commands.fetchprofile.give_item").suggest_command(format!("/give @s {head}")),
        )
        .append(Text::plain(" "))
        .append(
            action("commands.fetchprofile.summon_mannequin").suggest_command(format!(
                "/summon minecraft:mannequin ~ ~ ~ {{profile:{component}}}"
            )),
        )
        .append(Text::plain(" "))
        .append(
            Text::translate(
                "chat.square_brackets",
                [Text::translate(
                    "commands.fetchprofile.copy_text",
                    [format!("[{name} head]").into()],
                )
                .into()],
            )
            .copy_to_clipboard(head),
        );
    source.reply(
        game,
        Text::translate(
            format!("commands.fetchprofile.{kind}.success"),
            [label.into(), buttons.into()],
        ),
    );
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
struct Request {
    sender: Option<ConnId>,
    input: String,
    query: Query,
    capture: Option<remote::Capture>,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
pub(crate) enum Query {
    Name(String),
    Id(Uuid),
}

#[cfg(not(target_arch = "wasm32"))]
impl Query {
    fn cached(&self, game: &Game) -> bool {
        match self {
            Self::Name(n) => named(game, n),
            Self::Id(id) => by_id(game, *id),
        }
        .is_some()
    }

    /// The player a management client means, by id if there is one.
    pub(super) fn from_json(player: &serde_json::Value) -> Option<Self> {
        if let Some(id) = player["id"].as_str() {
            return Uuid::parse_str(id).ok().map(Self::Id);
        }
        let name = player["name"]
            .as_str()
            .filter(|name| valid_online_name(name))?;
        Some(Self::Name(name.to_owned()))
    }

    pub(crate) fn lookup(&self, server: &str) -> Option<Profile> {
        let url = match self {
            Self::Name(name) => {
                let base = if server == "https://sessionserver.mojang.com" {
                    "https://api.mojang.com"
                } else {
                    server
                };
                format!("{base}/users/profiles/minecraft/{name}")
            }
            Self::Id(id) => format!("{server}/session/minecraft/profile/{}", id.simple()),
        };
        let mut response = crate::auth::agent(&url, Duration::from_secs(5))
            .get(&url)
            .call()
            .ok()?;
        if !response.status().is_success() {
            return None;
        }
        let body = response
            .body_mut()
            .with_config()
            .limit(65536)
            .read_to_string()
            .ok()?;
        let data: serde_json::Value = serde_json::from_str(&body).ok()?;
        let name = data["name"].as_str()?;
        let uuid = Uuid::parse_str(data["id"].as_str()?).ok()?;
        if !valid_online_profile(uuid, name)
            || !match self {
                Self::Name(n) => name.eq_ignore_ascii_case(n),
                Self::Id(id) => *id == uuid,
            }
        {
            return None;
        }
        Some((uuid, name.to_owned()))
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn defer(game: &mut Game, source: Sender, input: &str, c: &Context<'_>) -> bool {
    if !game.shared.config.online_mode {
        return false;
    }
    let mut c = c;
    while let Some(next) = c.next.as_deref() {
        c = next;
    }
    let query = if let Some(Argument::GameProfile(GameProfileTarget::Name(n))) = c.get("targets") {
        Query::Name(n.clone())
    } else if c.has_literal("fetchprofile") {
        match (c.get("name"), c.get("id")) {
            (Some(Argument::String(name)), _) => Query::Name(name.to_string()),
            (_, Some(Argument::Uuid(id))) => Query::Id(*id),
            _ => return false,
        }
    } else {
        return false;
    };
    if matches!(&query,Query::Name(name) if !valid_online_name(name)) || query.cached(game) {
        return false;
    }
    if game.profiles.pending.len() >= 16 {
        source.reply(
            game,
            Text::plain("Too many profile lookups. Try again shortly."),
        );
        return true;
    }
    game.profiles.pending.push_back(Request {
        sender: source.conn(game),
        input: input.to_owned(),
        query,
        capture: game.capture.take(),
    });
    true
}

#[cfg(not(target_arch = "wasm32"))]
pub(in crate::game) fn poll(game: &mut Game) {
    game.profiles.cache.get_mut().poll();
    let Some(request) = game.profiles.pending.front() else {
        return;
    };
    if let Some((_, job)) = &game.profiles.active {
        if !job.is_finished() {
            return;
        }
        let (joins, job) = game.profiles.active.take().unwrap();
        if let Ok(Some(profile)) = job.join() {
            remember_lookup(game, joins, profile);
        }
    } else if !request.query.cached(game) {
        let server = game.shared.config.session_server.clone();
        let query = request.query.clone();
        game.profiles.active = Some((
            game.profiles.joins,
            std::thread::spawn(move || query.lookup(&server)),
        ));
        return;
    }
    let request = game.profiles.pending.pop_front().unwrap();
    let (source, level) = if let Some(conn) = request.sender {
        let Some(i) = game.locate(conn) else {
            return;
        };
        (
            Sender::Player(i),
            game.commands.permission(&game.shared, game.players[i].uuid),
        )
    } else {
        game.enter(Dimension::Overworld);
        (Sender::Console, 4)
    };
    *game.capture.get_mut() = request.capture;
    // Reparse at the current level. Run the handler directly so a miss
    // reports an unknown profile instead of scheduling the same request again.
    let parsed = game.commands.dispatcher.parse(&request.input, 0, level);
    if let Some(Execute::Native(run)) = parsed.execute
        && parsed.cursor == request.input.len()
    {
        if parsed.context.next.is_some() {
            run::line(
                game,
                source,
                &request.input,
                &parsed.context,
                Execute::Native(run),
                |_| {},
            );
        } else if let Err(e) = run(game, source, &parsed.context) {
            e.send(game, source, &request.input);
        }
    }
    remote::finish(game);
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::game::entity_chunks::tests::open_game;
    use crate::world::wait::Wait;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        sync::Arc,
    };

    #[test]
    fn offline_profile_commands_cache_the_login_uuid() {
        let dir = tempfile::tempdir().unwrap();
        let mut game = open_game(dir.path());
        let alice = offline_uuid("alice");
        console(&mut game, "fetchprofile name alice");
        assert_eq!(by_id(&game, alice), Some((alice, "alice".into())));
        console(&mut game, &format!("fetchprofile id {alice}"));
        console(&mut game, "op alice");
        assert!(game.shared.admin.read().unwrap().is_operator(alice));
        assert!(game.profiles.pending.is_empty());
        game.shutdown();
    }

    #[test]
    fn offline_removals_do_not_resolve_names_from_the_lists() {
        let dir = tempfile::tempdir().unwrap();
        let mut game = open_game(dir.path());
        let mixed = offline_uuid("Plum");
        {
            let mut lists = game.shared.admin.write().unwrap();
            for name in ["Plum", "pear"] {
                let id = offline_uuid(name);
                lists.op(id, name.into());
                lists.whitelist_add(id, name.into());
                lists.ban_player(id, name.into(), "Server".into(), None);
            }
        }
        for command in ["deop", "whitelist remove", "pardon"] {
            for arg in ["Plum", "pear", &mixed.to_string()] {
                console(&mut game, &format!("{command} {arg}"));
            }
        }
        assert_eq!(
            named(&game, "Plum"),
            Some((offline_uuid("plum"), "plum".into()))
        );
        let lists = game.shared.admin.read().unwrap();
        assert_eq!(lists.op_names(), ["Plum"]);
        assert_eq!(lists.whitelist_names(), ["Plum"]);
        assert_eq!(lists.listed_player_bans().len(), 1);
        assert_eq!(lists.listed_player_bans()[0].uuid, mixed);
        drop(lists);
        game.shutdown();
    }

    #[test]
    fn restarted_commands_use_the_latest_owner_without_a_lookup() {
        let dir = tempfile::tempdir().unwrap();
        let old = Uuid::from_u128(1);
        let new = Uuid::from_u128(2);
        {
            let mut cache = crate::admin::cache::Cache::load(dir.path(), true);
            cache.add((old, "Plum".into()));
            cache.add((old, "Pear".into()));
            cache.poll();
            cache.add((new, "Pear".into()));
        }
        let mut game = open_game(dir.path());
        let config = &mut Arc::get_mut(&mut game.shared).unwrap().config;
        config.online_mode = true;
        config.session_server = "http://127.0.0.1:1".into();
        game.profiles
            .cache
            .replace(crate::admin::cache::Cache::load(dir.path(), true));
        game.shared
            .admin
            .write()
            .unwrap()
            .whitelist_add(old, "Plum".into());
        assert!(named(&game, "Plum").is_none());
        console(&mut game, "op pEAR");
        assert!(game.profiles.pending.is_empty());
        let lists = game.shared.admin.read().unwrap();
        assert!(lists.is_operator(new));
        assert!(!lists.is_operator(old));
        drop(lists);
        game.shutdown();
    }

    #[test]
    fn a_join_then_logout_wins_over_a_late_command_lookup() {
        let dir = tempfile::tempdir().unwrap();
        let mut game = open_game(dir.path());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let config = &mut Arc::get_mut(&mut game.shared).unwrap().config;
        config.online_mode = true;
        config.session_server = format!("http://{}", listener.local_addr().unwrap());
        console(&mut game, "op Pear");
        poll(&mut game);
        let _reader = crate::game::tests::join_reader(&mut game, 3, "Pear");
        game.leave(3, None);
        let (mut stream, _) = listener.accept().unwrap();
        let mut lines = BufReader::new(&stream).lines();
        while !lines.next().unwrap().unwrap().is_empty() {}
        let body = r#"{"name":"Pear","id":"00000000000000000000000000000004"}"#;
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let wait = Wait::new("the late profile");
        while !game.profiles.pending.is_empty() {
            wait.on_thread();
            poll(&mut game);
        }
        assert!(
            game.shared
                .admin
                .read()
                .unwrap()
                .is_operator(Uuid::from_u128(3))
        );
        assert!(by_id(&game, Uuid::from_u128(4)).is_none());
        game.shutdown();
    }

    #[test]
    fn profile_service_is_shared_by_admin_commands_and_never_guesses_online_ids() {
        let dir = tempfile::tempdir().unwrap();
        let mut game = open_game(dir.path());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let config = &mut Arc::get_mut(&mut game.shared).unwrap().config;
        config.online_mode = true;
        config.session_server = format!("http://{}", listener.local_addr().unwrap());
        let alice = Uuid::from_u128(1);
        let bob = Uuid::from_u128(2);
        let fixture = std::thread::spawn(move || {
            for (path, body) in [
                (
                    "/users/profiles/minecraft/alice".to_owned(),
                    format!(r#"{{"name":"Alice","id":"{}"}}"#, alice.simple()),
                ),
                (
                    format!("/session/minecraft/profile/{}", bob.simple()),
                    format!(r#"{{"name":"Bob","id":"{}"}}"#, bob.simple()),
                ),
                ("/users/profiles/minecraft/unknown".into(), String::new()),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut lines = BufReader::new(&stream).lines();
                assert!(
                    lines
                        .next()
                        .unwrap()
                        .unwrap()
                        .starts_with(&format!("GET {path} "))
                );
                while !lines.next().unwrap().unwrap().is_empty() {}
                let status = if body.is_empty() {
                    "404 Not Found"
                } else {
                    "200 OK"
                };
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        for command in [
            "fetchprofile name alice",
            "execute run op Alice",
            &format!("fetchprofile id {bob}"),
            "execute run whitelist add Bob",
            "execute run op unknown",
        ] {
            console(&mut game, command);
        }
        assert!(!game.shared.admin.read().unwrap().has_operators());
        let wait = Wait::new("the profiles");
        while !game.profiles.pending.is_empty() {
            wait.on_thread();
            poll(&mut game);
        }
        let admin = game.shared.admin.read().unwrap();
        assert_eq!(admin.op_names(), ["Alice"]);
        assert_eq!(admin.permission(alice), 4);
        assert_eq!(admin.whitelist()[0].uuid, bob);
        assert_eq!(admin.whitelist_names(), ["Bob"]);
        drop(admin);
        fixture.join().unwrap();
        game.shutdown();
    }
}
