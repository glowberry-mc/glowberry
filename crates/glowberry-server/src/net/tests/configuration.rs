//! What clients are offered and asked between login and play, and every way
//! they can answer. The expected replies are vanilla's, from the client
//! configuration recordings in `tools/remote-probe`.
use glowberry_data::packets::configuration::clientbound as ids;

use super::*;
use crate::{config::PackSettings, game::tests::Joinable};

const LOADED: i32 = 0;
const DECLINED: i32 = 1;
const FAILED: i32 = 2;
const ACCEPTED: i32 = 3;

/// A server that asks for a pack, and for the code of conduct if `conduct`.
fn asking(required: bool, conduct: bool) -> Logins {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("en_us.txt"), "Be kind").unwrap();
    let config = Config {
        resource_pack: PackSettings {
            url: "http://127.0.0.1:9/pack.zip".into(),
            required,
            ..Config::default().resource_pack
        },
        bug_report_link: "https://example.com/bugs".into(),
        code_of_conduct: conduct,
        ..Config::default()
    };
    let offers = Offers::load(&config, dir.path()).unwrap();
    Logins {
        asked: Asked::new(offers.as_deref(), 8),
        offers,
        ..Logins::default()
    }
}

/// The translation key of a disconnect reason.
fn translation(mut payload: &[u8]) -> String {
    let limits = glowberry_nbt::Limits::network();
    let reason = glowberry_nbt::read_network_optional_slice(&mut payload, limits);
    let reason = reason.unwrap().unwrap();
    let key = reason.as_compound().and_then(|text| text.str("translate"));
    key.unwrap().to_owned()
}

impl Client {
    /// Logs in offline and acknowledges it.
    async fn log_in(&mut self, intent: i32) {
        self.begin(PROTOCOL_VERSION, intent, "alice").await;
        let threshold = self.compression_threshold().await;
        assert_eq!(self.recv().await.0, clientbound::LOGIN_FINISHED);
        self.acknowledge_login(threshold);
    }

    /// Reads up to the next packet that isn't a registry.
    async fn next(&mut self) -> (i32, Bytes) {
        loop {
            let (id, payload) = self.recv().await;
            if ![ids::REGISTRY_DATA, ids::UPDATE_TAGS].contains(&id) {
                return (id, payload);
            }
        }
    }

    /// Logs in and answers up to the first question.
    async fn question(&mut self) -> i32 {
        self.log_in(2).await;
        self.select_core_pack();
        self.flush().await;
        for expected in [
            ids::CUSTOM_PAYLOAD,
            ids::SERVER_LINKS,
            ids::UPDATE_ENABLED_FEATURES,
            ids::SELECT_KNOWN_PACKS,
        ] {
            assert_eq!(self.next().await.0, expected);
        }
        self.next().await.0
    }

    /// Answers about some other pack, which vanilla counts all the same.
    fn answer_pack(&mut self, answer: i32) {
        self.send(config_ids::RESOURCE_PACK, |out| {
            out.put_uuid(Uuid::nil());
            out.put_varint(answer);
        });
    }

    async fn kicked(&mut self) -> String {
        let (id, payload) = self.next().await;
        assert_eq!(id, ids::DISCONNECT);
        translation(&payload)
    }
}

#[tokio::test]
async fn login_advertises_experimental_redstone() {
    let mut logins = Logins::default();
    logins.features.wires = true;
    let (mut client, server) = start(offline(), logins).await;
    client.log_in(2).await;
    client.select_core_pack();
    client.flush().await;
    assert_eq!(client.next().await.0, ids::CUSTOM_PAYLOAD);
    let (id, body) = client.next().await;
    assert_eq!(id, ids::UPDATE_ENABLED_FEATURES);
    let mut flags = glowberry_protocol::Reader::new(&body);
    assert_eq!(flags.varint().unwrap(), 2);
    assert_eq!(flags.string(64).unwrap(), "minecraft:vanilla");
    assert_eq!(flags.string(64).unwrap(), "minecraft:redstone_experiments");
    assert_eq!(client.next().await.0, ids::SELECT_KNOWN_PACKS);
    assert_eq!(client.next().await.0, ids::FINISH_CONFIGURATION);
    client.send(config_ids::FINISH_CONFIGURATION, |_| {});
    client.flush().await;
    assert!(server.await.unwrap().unwrap().is_some());
}

#[tokio::test]
async fn questions_come_one_at_a_time_before_the_join() {
    let (mut client, server) = start(offline(), asking(true, true)).await;
    assert_eq!(client.question().await, ids::CODE_OF_CONDUCT);
    client.send(config_ids::ACCEPT_CODE_OF_CONDUCT, |_| {});
    // Accepting a pack early is only a progress report.
    client.answer_pack(ACCEPTED);
    client.flush().await;
    assert_eq!(client.next().await.0, ids::RESOURCE_PACK_PUSH);
    client.answer_pack(ACCEPTED);
    client.answer_pack(LOADED);
    client.flush().await;
    assert_eq!(client.next().await.0, ids::FINISH_CONFIGURATION);
    client.send(config_ids::FINISH_CONFIGURATION, |_| {});
    client.flush().await;
    assert!(server.await.unwrap().unwrap().is_some());
}

#[tokio::test]
async fn only_declining_a_required_pack_keeps_a_player_out() {
    for (required, answer, joins) in [
        (true, DECLINED, false),
        (true, FAILED, true),
        (false, DECLINED, true),
    ] {
        let (mut client, server) = start(offline(), asking(required, false)).await;
        assert_eq!(client.question().await, ids::RESOURCE_PACK_PUSH);
        client.answer_pack(answer);
        client.flush().await;
        if joins {
            assert_eq!(client.next().await.0, ids::FINISH_CONFIGURATION);
        } else {
            assert_eq!(client.kicked().await, PACK_DECLINED);
            assert!(server.await.unwrap().is_err());
        }
    }
}

#[tokio::test]
async fn answers_out_of_turn_and_oversized_ones_disconnect() {
    type Answer = fn(&mut Client);
    let cases: [(Answer, &str); 4] = [
        (
            |c| {
                c.answer_pack(LOADED);
                c.answer_pack(LOADED);
            },
            PACKET_ERROR,
        ),
        (
            |c| c.send(config_ids::ACCEPT_CODE_OF_CONDUCT, |_| {}),
            PACKET_ERROR,
        ),
        (
            |c| c.send(config_ids::FINISH_CONFIGURATION, |_| {}),
            PACKET_ERROR,
        ),
        (
            |c| {
                c.send(config_ids::COOKIE_RESPONSE, |out| {
                    out.put_string("a:b");
                    out.put_bool(false);
                });
            },
            UNEXPECTED_COOKIE,
        ),
    ];
    for (answer, reason) in cases {
        let (mut client, server) = start(offline(), asking(false, false)).await;
        client.question().await;
        answer(&mut client);
        client.flush().await;
        let (id, _) = client.next().await;
        if id == ids::FINISH_CONFIGURATION {
            assert_eq!(client.kicked().await, reason);
        } else {
            assert_eq!(id, ids::DISCONNECT);
        }
        let error = server.await.unwrap().err().unwrap();
        assert!(matches!(error, ConnError::Kicked(key) if key == reason));
    }

    let oversized: [Answer; 3] = [
        |c| {
            c.send(config_ids::COOKIE_RESPONSE, |out| {
                out.put_string("a:b");
                out.put_bool(true);
                out.put_varint(5121);
                out.put_slice(&[0; 5121]);
            });
        },
        |c| {
            c.send(config_ids::CUSTOM_CLICK_ACTION, |out| {
                out.put_string("a:b");
                out.put_varint(65_537);
                out.put_slice(&[0; 65_537]);
            });
        },
        |c| c.answer_pack(8),
    ];
    for answer in oversized {
        let (mut client, server) = start(offline(), asking(false, false)).await;
        client.question().await;
        answer(&mut client);
        client.flush().await;
        assert_eq!(client.next().await.0, ids::DISCONNECT);
        assert!(matches!(server.await.unwrap(), Err(ConnError::Decode(_))));
    }
}

#[tokio::test]
async fn a_question_waits_only_for_clients_that_stay_in_touch() {
    let mut logins = asking(false, false);
    logins.question = logins.keep_alive * 6;
    for replies in [false, true] {
        let (mut client, server) = start(offline(), logins.clone()).await;
        client.question().await;
        let mut checks = 0;
        let reason = loop {
            skip(logins.keep_alive).await;
            let (id, payload) = client.next().await;
            if id != ids::KEEP_ALIVE {
                break id;
            }
            checks += 1;
            if replies {
                client.send(config_ids::KEEP_ALIVE, |out| out.put_slice(&payload));
                client.flush().await;
            }
        };
        assert_eq!(reason, ids::DISCONNECT);
        assert!(matches!(
            server.await.unwrap(),
            Err(ConnError::Kicked(TIMED_OUT))
        ));
        if replies {
            // The sixth would go out as the time runs out.
            assert_eq!(checks, 5);
        } else {
            assert_eq!(checks, 1);
        }
    }
}

#[tokio::test]
async fn ordinary_steps_share_a_budget_that_stops_for_questions() {
    let mut logins = asking(false, false);
    logins.keep_alive = logins.question;
    let (mut client, server) = start(offline(), logins.clone()).await;
    client.log_in(2).await;
    client.flush().await;
    while client.next().await.0 != ids::SELECT_KNOWN_PACKS {}
    skip(logins.configuration / 2).await;
    client.select_core_pack();
    client.flush().await;
    while client.next().await.0 != ids::RESOURCE_PACK_PUSH {}
    // Longer than the whole budget.
    skip(logins.configuration * 5 / 4).await;
    client.answer_pack(LOADED);
    client.flush().await;
    assert_eq!(client.next().await.0, ids::FINISH_CONFIGURATION);
    // Half of it went before the question.
    let finishing = Instant::now();
    skip(logins.configuration * 3 / 4).await;
    assert_eq!(client.next().await.0, ids::DISCONNECT);
    assert!(finishing.elapsed() < logins.configuration);
    assert!(matches!(server.await.unwrap(), Err(ConnError::TimedOut)));
}

/// Connects from `ip` with a pending slot out of `pending`.
async fn start_pending(ip: IpAddr, pending: &Arc<Semaphore>, logins: &Logins) -> (Client, Server) {
    let slot = PendingConnection {
        _global: pending.clone().try_acquire_owned().unwrap(),
        _address: None,
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap());
    let client = Client {
        conn: Conn::new(stream.await.unwrap(), None),
    };
    let (server, _) = listener.accept().await.unwrap();
    let logins = logins.clone();
    let server = tokio::spawn(async move {
        let mut conn = Conn::new(server, Some(slot));
        before_play(&mut conn, ip, &offline(), &logins).await
    });
    (client, server)
}

impl Asked {
    /// Slots taken from the pool and by one address.
    fn taken(&self, ip: IpAddr) -> (usize, usize) {
        let addresses = self.addresses.lock().unwrap();
        let address = addresses.0.get(&ip);
        (
            MAX_ASKED - self.slots.available_permits(),
            address.map_or(0, |a| MAX_ASKED_PER_IP - a.available_permits()),
        )
    }
}

#[tokio::test]
async fn a_question_frees_the_pending_slot_until_the_client_goes() {
    type Way = fn(&mut Client);
    let ways: [(&str, Way); 4] = [
        ("answers", |c| {
            c.answer_pack(LOADED);
            c.send(config_ids::FINISH_CONFIGURATION, |_| {});
        }),
        ("declines", |c| c.answer_pack(DECLINED)),
        ("breaks the rules", |c| c.answer_pack(8)),
        ("says nothing", |_| {}),
    ];
    let ip = "192.0.2.1".parse().unwrap();
    let mut logins = asking(true, false);
    logins.keep_alive = logins.question;
    let asked = logins.asked.clone().unwrap();
    let pending = Arc::new(Semaphore::new(1));
    for (name, way) in ways {
        let (mut client, server) = start_pending(ip, &pending, &logins).await;
        client.question().await;
        assert_eq!(pending.available_permits(), 1, "{name}");
        assert_eq!(asked.taken(ip), (1, 1), "{name}");
        way(&mut client);
        client.flush().await;
        if name == "says nothing" {
            skip(logins.question).await;
        }
        assert_eq!(server.await.unwrap().is_ok(), name == "answers");
        assert_eq!(asked.taken(ip), (0, 0), "{name}");
    }
    let (mut client, server) = start_pending(ip, &pending, &logins).await;
    client.question().await;
    drop(client);
    assert!(server.await.unwrap().is_err());
    assert_eq!(asked.taken(ip), (0, 0));
}

#[tokio::test]
async fn one_address_cannot_take_every_question_slot() {
    let [crowded, other] = ["192.0.2.1", "192.0.2.2"].map(|ip| ip.parse().unwrap());
    let logins = asking(false, true);
    let asked = logins.asked.clone().unwrap();
    let mut slots: Vec<_> = std::iter::from_fn(|| asked.slot(crowded)).collect();
    assert_eq!(asked.taken(crowded), (MAX_ASKED_PER_IP, MAX_ASKED_PER_IP));

    // One more from there waits in its pending slot. Others still give theirs up.
    let pending = Arc::new(Semaphore::new(2));
    let (mut client, _server) = start_pending(crowded, &pending, &logins).await;
    client.question().await;
    assert_eq!(pending.available_permits(), 1);
    let (mut elsewhere, _server) = start_pending(other, &pending, &logins).await;
    elsewhere.question().await;
    assert_eq!(pending.available_permits(), 1);
    assert_eq!(asked.taken(other), (MAX_ASKED_PER_IP + 1, 1));

    // Both questions together take one slot, once there is one.
    slots.truncate(MAX_ASKED_PER_IP - 2);
    client.send(config_ids::ACCEPT_CODE_OF_CONDUCT, |_| {});
    client.flush().await;
    assert_eq!(client.next().await.0, ids::RESOURCE_PACK_PUSH);
    assert_eq!(pending.available_permits(), 2);
    assert_eq!(asked.taken(crowded).1, MAX_ASKED_PER_IP - 1);
    elsewhere.send(config_ids::ACCEPT_CODE_OF_CONDUCT, |_| {});
    elsewhere.flush().await;
    assert_eq!(elsewhere.next().await.0, ids::RESOURCE_PACK_PUSH);
    assert_eq!(asked.taken(other).1, 1);

    // The exemptions are the pending limit's.
    let local: Vec<_> = (0..=MAX_ASKED_PER_IP)
        .map_while(|_| asked.slot(std::net::Ipv4Addr::LOCALHOST.into()))
        .collect();
    assert_eq!(local.len(), MAX_ASKED_PER_IP + 1);
    let unlimited = Asked::new(logins.offers.as_deref(), 0).unwrap();
    let all: Vec<_> = std::iter::from_fn(|| unlimited.slot(crowded)).collect();
    assert_eq!(all.len(), MAX_ASKED);
}

#[test]
fn only_a_question_needs_a_pool() {
    assert!(Asked::new(None, 8).is_none());
    let config = Config {
        bug_report_link: "https://example.com/bugs".into(),
        ..Config::default()
    };
    let offers = Offers::load(&config, std::path::Path::new("/nonexistent")).unwrap();
    assert!(offers.is_some());
    assert!(Asked::new(offers.as_deref(), 8).is_none());
}

/// Connects to `game` through the network, up to the question.
async fn ask_to_join(
    id: ConnId,
    intent: i32,
    game: &Joinable,
    events: &Sender<Event>,
    logins: &Logins,
) -> Client {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap());
    let mut client = Client {
        conn: Conn::new(stream.await.unwrap(), None),
    };
    let (server, peer) = listener.accept().await.unwrap();
    let conn = Conn::new(server, None);
    let (shared, events) = (game.shared(), events.clone());
    tokio::spawn(handle(conn, peer.ip(), id, shared, logins.clone(), events));
    client.log_in(intent).await;
    client.select_core_pack();
    client.flush().await;
    if logins.offers.as_ref().is_some_and(|o| o.pack.is_some()) {
        while client.next().await.0 != ids::RESOURCE_PACK_PUSH {}
        client.answer_pack(LOADED);
    } else {
        while client.next().await.0 != ids::SELECT_KNOWN_PACKS {}
    }
    client
}

/// Answers the question and returns the first packet of play.
async fn answer_and_join(
    client: &mut Client,
    game: &mut Joinable,
    inbox: &std::sync::mpsc::Receiver<Event>,
) -> (i32, Bytes) {
    client.send(config_ids::FINISH_CONFIGURATION, |_| {});
    client.flush().await;
    assert_eq!(client.next().await.0, ids::FINISH_CONFIGURATION);
    let answered = async {
        tokio::select! {
            packet = client.recv() => packet,
            () = game.run(inbox) => unreachable!("the network has gone"),
        }
    };
    let answered = tokio::time::timeout(HANG, answered).await;
    answered.expect("the game never answered")
}

#[tokio::test]
async fn admission_is_checked_again_after_the_questions() {
    use glowberry_data::packets::play::clientbound as play_ids;

    let mut game = Joinable::new();
    let shared = game.shared();
    shared.config.accepts_transfers.set(true);
    let alice = offline_uuid("alice");
    let lists = || shared.admin.write().unwrap();
    lists().whitelist_add(alice, "alice".into());
    lists().set_whitelist_enabled(true);
    let logins = asking(true, false);
    let (events, inbox) = std::sync::mpsc::channel();

    let mut first = ask_to_join(1, 2, &game, &events, &logins).await;
    let (id, _) = answer_and_join(&mut first, &mut game, &inbox).await;
    assert_eq!(id, play_ids::LOGIN);

    // Each change lands on the lists alone, so only the join can notice it.
    type Change = fn(&mut crate::admin::AdminLists, Uuid);
    let cases: [(i32, Change, Change, &str); 3] = [
        (
            2,
            |lists, id| {
                lists.ban_player(id, "alice".into(), "Server".into(), None);
            },
            |lists, id| assert!(lists.pardon_player(id)),
            "multiplayer.disconnect.banned.reason",
        ),
        (
            3,
            |lists, _| {
                lists.ban_ip("127.0.0.1".into(), "Server".into(), None);
            },
            |lists, _| assert!(lists.pardon_ip("127.0.0.1")),
            "multiplayer.disconnect.banned_ip.reason",
        ),
        (
            2,
            |lists, id| assert!(lists.whitelist_remove(id)),
            |lists, id| assert!(lists.whitelist_add(id, "alice".into())),
            "multiplayer.disconnect.not_whitelisted",
        ),
    ];
    for (conn, (intent, change, undo, reason)) in (2..).zip(cases) {
        let mut client = ask_to_join(conn, intent, &game, &events, &logins).await;
        change(&mut lists(), alice);
        let (id, payload) = answer_and_join(&mut client, &mut game, &inbox).await;
        assert_eq!(id, play_ids::DISCONNECT, "{reason}");
        assert_eq!(translation(&payload), reason);
        assert_eq!(game.conns(), [1], "{reason}");
        undo(&mut lists(), alice);
    }

    let mut last = ask_to_join(9, 3, &game, &events, &logins).await;
    let (id, _) = answer_and_join(&mut last, &mut game, &inbox).await;
    assert_eq!(id, play_ids::LOGIN);
    assert_eq!(game.conns(), [9]);
    let asked = logins.asked.unwrap();
    assert_eq!(asked.slots.available_permits(), MAX_ASKED);
    game.shutdown();
}

#[tokio::test]
async fn transferred_players_log_in_when_the_server_takes_them() {
    let shared = Shared {
        config: Config {
            online_mode: false,
            accepts_transfers: true.into(),
            ..Config::default()
        },
        ..shared(NOWHERE)
    };
    let (mut client, server) = start(shared, Logins::default()).await;
    client.log_in(3).await;
    client.select_core_pack();
    client.send(config_ids::FINISH_CONFIGURATION, |_| {});
    client.flush().await;
    assert!(server.await.unwrap().unwrap().is_some());
}

#[tokio::test]
async fn a_required_extension_pack_uses_the_question_pool_and_refusal_never_rejoins() {
    use glowberry_data::packets::play::serverbound as input;
    use glowberry_mod_api::{ClientAction, ClientEvent};
    let mut world = Joinable::new();
    let refusal = Arc::new(tokio::sync::Notify::new());
    let observed = refusal.clone();
    world.on_client(Box::new(move |_, event, send| {
        if let ClientEvent::Pack { result, .. } = event {
            assert_eq!(result, glowberry_mod_api::PackResult::Declined);
            assert!(!send(ClientAction::Reconfigure));
            observed.notify_one();
        }
        if matches!(event, ClientEvent::Joined) {
            assert!(send(ClientAction::Reconfigure));
            assert!(send(ClientAction::PushPack {
                id: [0; 16],
                url: "https://example.org/a".into(),
                hash: String::new(),
                required: true,
                prompt: None
            }));
        }
    }));
    let logins = Logins::default();
    assert!(logins.asked.is_none() && logins.extension_questions.get().is_none());
    let (mut client, inbox, _events) = start_visit(&mut world, &logins).await;
    client.send(input::ACCEPT_TELEPORTATION, |out| {
        out.put_varint(1);
        out.extend_from_slice(&[0; 32]);
    });
    client.send(input::CONFIGURATION_ACKNOWLEDGED, |_| {});
    client.select_core_pack();
    client.flush().await;
    while client.next().await.0 != ids::RESOURCE_PACK_PUSH {}
    let pool = logins.extension_questions.get().unwrap();
    assert_eq!(pool.slots.available_permits(), MAX_ASKED - 1);
    assert_eq!(
        logins.pending.slots.available_permits(),
        MAX_PENDING_CONNECTIONS
    );
    client.answer_pack(DECLINED);
    client.flush().await;
    assert_eq!(client.kicked().await, PACK_DECLINED);
    tokio::select! {
        result = tokio::time::timeout(HANG, refusal.notified()) => result.expect("missing refusal"),
        () = world.run(&inbox) => unreachable!(),
    }
    assert_eq!(pool.slots.available_permits(), MAX_ASKED);
    assert!(world.conns().is_empty());
    world.shutdown();
}

async fn start_visit(
    world: &mut Joinable,
    logins: &Logins,
) -> (Client, std::sync::mpsc::Receiver<Event>, Sender<Event>) {
    use glowberry_data::packets::play::clientbound as game;
    let (events, inbox) = std::sync::mpsc::channel();
    let mut client = ask_to_join(100, 2, world, &events, logins).await;
    assert_eq!(
        answer_and_join(&mut client, world, &inbox).await.0,
        game::LOGIN
    );
    let start = async {
        loop {
            if client.recv().await.0 == game::START_CONFIGURATION {
                break;
            }
        }
    };
    tokio::select! {
        result = tokio::time::timeout(HANG,start) => result.expect("no switch"),
        () = world.run(&inbox) => unreachable!(),
    }
    assert!(world.conns().is_empty());
    (client, inbox, events)
}

#[tokio::test]
async fn stock_pack_refusals_follow_the_offer_across_a_visit() {
    use glowberry_data::packets::play::{clientbound as game, serverbound as input};
    use glowberry_mod_api::{ClientAction, ClientEvent};
    enum Case {
        BeforeAck,
        DuringQuestion,
        AfterQuestion,
        Unsolicited,
        Removed,
    }
    for case in [
        Case::BeforeAck,
        Case::DuringQuestion,
        Case::AfterQuestion,
        Case::Unsolicited,
        Case::Removed,
    ] {
        let mut world = Joinable::new();
        let logins = asking(true, false);
        let stock = logins.offers.as_ref().unwrap().pack.as_ref().unwrap().id;
        let removed = matches!(case, Case::Removed);
        world.on_client(Box::new(move |_, event, send| {
            if matches!(event, ClientEvent::Joined) {
                assert!(send(ClientAction::Reconfigure));
            }
        }));
        world.on_client(Box::new(move |_, event, send| {
            if matches!(event, ClientEvent::Joined) {
                if removed {
                    assert!(send(ClientAction::RemovePack(None)));
                }
                assert!(send(ClientAction::RequestCookie("test:key".into())));
            }
        }));
        let (mut client, inbox, _events) = start_visit(&mut world, &logins).await;
        let refuse = |out: &mut BytesMut| {
            out.put_uuid(stock);
            out.put_varint(DECLINED);
        };
        if matches!(case, Case::BeforeAck) {
            client.send(input::RESOURCE_PACK, refuse);
            client.flush().await;
            let (id, payload) = client.recv().await;
            assert_eq!(id, game::DISCONNECT);
            assert_eq!(translation(&payload), PACK_DECLINED);
        } else {
            client.send(input::CONFIGURATION_ACKNOWLEDGED, |_| {});
            client.select_core_pack();
            client.flush().await;
            while client.next().await.0 != ids::COOKIE_REQUEST {}
            if matches!(case, Case::AfterQuestion | Case::Removed) {
                client.send(config_ids::COOKIE_RESPONSE, |out| {
                    out.put_string("test:key");
                    out.put_bool(false);
                });
                client.flush().await;
                assert_eq!(client.next().await.0, ids::FINISH_CONFIGURATION);
            }
            if matches!(case, Case::Unsolicited) {
                client.answer_pack(LOADED);
                client.flush().await;
                assert_eq!(client.kicked().await, PACKET_ERROR);
            } else {
                client.send(config_ids::RESOURCE_PACK, refuse);
                if removed {
                    client.send(config_ids::FINISH_CONFIGURATION, |_| {});
                    client.send(input::RESOURCE_PACK, refuse);
                    client.flush().await;
                    tokio::select! {
                        packet = tokio::time::timeout(HANG,client.recv()) => assert_eq!(packet.unwrap().0, game::LOGIN),
                        () = world.run(&inbox) => unreachable!(),
                    }
                } else {
                    client.flush().await;
                    assert_eq!(client.kicked().await, PACK_DECLINED);
                }
            }
        }
        world.shutdown();
    }
}
