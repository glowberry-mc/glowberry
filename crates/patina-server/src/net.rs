//! Connections. Handshake, status, login and configuration run on the
//! connection's own task, since they need nothing from the world. Once a
//! player reaches the play phase the socket splits: a reader decodes packets
//! for the game thread, and a writer drains the queue the game thread fills.

use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::Sender,
    },
    time::Duration,
};

use bytes::{Bytes, BytesMut};
use md5::{Digest, Md5};
use patina_data::{PROTOCOL_VERSION, SYNCED_REGISTRIES, TAGS, VERSION_NAME};
use patina_protocol::{
    Clientbound, DecodeError, encode,
    frame::{FrameDecoder, FrameEncoder, FrameError, SharedSecret},
    packets::{
        config::{self, KnownPack},
        handshake::{Intent, Intention},
        login::{self, ProfileProperty},
        play, status,
    },
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream, tcp::OwnedReadHalf},
    sync::mpsc,
};
use tracing::{debug, error, info, warn};
use uuid::Uuid;

use crate::{
    Shared,
    auth::{self, ServerKey},
    game::{ConnId, Event, Joining},
};

/// Vanilla gives a connection this long (600 ticks) to log in.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(30);
/// What vanilla's client shows when the server rejects its key packet: the
/// text of the exception vanilla throws.
const PROTOCOL_ERROR: &str = "Internal Exception: java.lang.IllegalStateException: Protocol error";

#[derive(Debug, thiserror::Error)]
enum ConnError {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Frame(#[from] FrameError),
    #[error(transparent)]
    Decode(#[from] DecodeError),
    #[error("connection closed")]
    Closed,
    #[error("timed out")]
    TimedOut,
    #[error("{0}")]
    Refused(String),
}

pub async fn serve(shared: Arc<Shared>, events: Sender<Event>) -> io::Result<()> {
    let listener = TcpListener::bind(shared.config.bind).await?;
    info!("listening on {}", shared.config.bind);
    let next_conn = AtomicU64::new(0);
    loop {
        let (stream, peer) = listener.accept().await?;
        let conn = next_conn.fetch_add(1, Ordering::Relaxed);
        let (shared, events) = (shared.clone(), events.clone());
        tokio::spawn(async move {
            match handle(stream, conn, shared, events).await {
                Ok(()) | Err(ConnError::Closed) => debug!(%peer, "disconnected"),
                Err(error) => debug!(%peer, "disconnected: {error}"),
            }
        });
    }
}

/// A connection before the play phase, read and written from one task.
struct Conn {
    stream: TcpStream,
    read_buf: BytesMut,
    write_buf: BytesMut,
    decoder: FrameDecoder,
    encoder: FrameEncoder,
    /// In the login phase, where running out of time gets a disconnect message.
    logging_in: bool,
}

impl Conn {
    fn new(stream: TcpStream) -> Self {
        Self {
            stream,
            read_buf: BytesMut::with_capacity(512),
            write_buf: BytesMut::new(),
            decoder: FrameDecoder::default(),
            encoder: FrameEncoder::default(),
            logging_in: false,
        }
    }

    async fn read(&mut self) -> Result<Bytes, ConnError> {
        read_body(&mut self.stream, &mut self.read_buf, &mut self.decoder).await
    }

    /// Encrypts everything from here on, both ways.
    fn enable_encryption(&mut self, secret: &SharedSecret) {
        self.encoder.enable_encryption(secret);
        self.decoder.enable_encryption(secret);
        // Anything the client sent after its key packet is already encrypted.
        self.decoder.decrypt(&mut self.read_buf);
    }

    fn queue<P: Clientbound>(&mut self, packet: &P) {
        self.encoder.encode(&encode(packet), &mut self.write_buf);
    }

    async fn flush(&mut self) -> io::Result<()> {
        self.stream.write_all_buf(&mut self.write_buf).await
    }

    async fn send<P: Clientbound>(&mut self, packet: &P) -> io::Result<()> {
        self.queue(packet);
        self.flush().await
    }
}

async fn read_body(
    stream: &mut (impl AsyncReadExt + Unpin),
    buf: &mut BytesMut,
    decoder: &mut FrameDecoder,
) -> Result<Bytes, ConnError> {
    loop {
        if let Some(body) = decoder.decode(buf)? {
            return Ok(body);
        }
        let start = buf.len();
        if stream.read_buf(buf).await? == 0 {
            return Err(ConnError::Closed);
        }
        decoder.decrypt(&mut buf[start..]);
    }
}

async fn handle(
    stream: TcpStream,
    id: ConnId,
    shared: Arc<Shared>,
    events: Sender<Event>,
) -> Result<(), ConnError> {
    stream.set_nodelay(true)?;
    let mut conn = Conn::new(stream);
    let player = match tokio::time::timeout(LOGIN_TIMEOUT, before_play(&mut conn, &shared)).await {
        Ok(Ok(Some(player))) => player,
        Ok(Ok(None)) => return Ok(()),
        Ok(Err(error)) => return Err(error),
        Err(_) => {
            if conn.logging_in {
                // Best effort: a client this slow may not be reading either.
                let reason = translated("multiplayer.disconnect.slow_login");
                let _ =
                    tokio::time::timeout(Duration::from_secs(1), refuse_login(&mut conn, &reason))
                        .await;
            }
            return Err(ConnError::TimedOut);
        }
    };
    play(conn, id, player, events).await
}

/// Who finished configuration, ready to join the world.
struct Profile {
    uuid: Uuid,
    name: String,
    /// The skin, in online mode.
    properties: Vec<ProfileProperty>,
    view_distance: u8,
}

/// Runs the phases before play. `None` means the connection was only a
/// server list ping.
async fn before_play(conn: &mut Conn, shared: &Shared) -> Result<Option<Profile>, ConnError> {
    let intention = Intention::decode(&conn.read().await?)?;
    match intention.intent {
        Intent::Status => status(conn, shared).await.map(|()| None),
        Intent::Login => {
            conn.logging_in = true;
            let mut profile = login(conn, shared, intention.protocol_version).await?;
            conn.logging_in = false;
            profile.view_distance = configure(conn).await?;
            Ok(Some(profile))
        }
        Intent::Transfer => {
            refuse_login(conn, "This server does not accept transfers").await?;
            Err(ConnError::Refused("transfer".into()))
        }
    }
}

async fn status(conn: &mut Conn, shared: &Shared) -> Result<(), ConnError> {
    loop {
        match status::Serverbound::decode(&conn.read().await?)? {
            status::Serverbound::StatusRequest => {
                let json = serde_json::json!({
                    "version": { "name": VERSION_NAME, "protocol": PROTOCOL_VERSION },
                    "players": {
                        "max": shared.config.max_players,
                        "online": shared.online.load(Ordering::Relaxed),
                        "sample": [],
                    },
                    "description": { "text": shared.config.motd },
                    "enforcesSecureChat": false,
                });
                conn.send(&status::StatusResponse(&json.to_string()))
                    .await?;
            }
            status::Serverbound::PingRequest(payload) => {
                conn.send(&status::PongResponse(payload)).await?;
                return Ok(());
            }
        }
    }
}

/// A text component of plain text, as JSON.
fn literal(text: &str) -> String {
    serde_json::json!({ "text": text }).to_string()
}

/// A translatable text component, as JSON, so the client shows it in its own language.
fn translated(key: &str) -> String {
    serde_json::json!({ "translate": key }).to_string()
}

async fn refuse_login(conn: &mut Conn, reason_json: &str) -> io::Result<()> {
    conn.send(&login::LoginDisconnect { reason_json }).await
}

/// Logs a player in, in vanilla's order: hello, then in online mode the
/// encryption request, key and session check, then compression and the
/// profile. Everything after the key packet is encrypted.
async fn login(conn: &mut Conn, shared: &Shared, protocol: i32) -> Result<Profile, ConnError> {
    let login::Serverbound::Hello { name, .. } = login::Serverbound::decode(&conn.read().await?)?
    else {
        return Err(ConnError::Refused("expected hello".into()));
    };
    if protocol != PROTOCOL_VERSION {
        let reason = literal(&format!("This server runs Minecraft {VERSION_NAME}"));
        refuse_login(conn, &reason).await?;
        return Err(ConnError::Refused(format!(
            "{name} uses protocol {protocol}"
        )));
    }

    let (uuid, properties) = match &shared.key {
        Some(key) => {
            let joined = authenticate(conn, shared, key, &name).await?;
            (joined.uuid, joined.properties)
        }
        None => (offline_uuid(&name), Vec::new()),
    };

    if shared.online.load(Ordering::Relaxed) >= shared.config.max_players {
        refuse_login(conn, &translated("multiplayer.disconnect.server_full")).await?;
        return Err(ConnError::Refused("server full".into()));
    }

    let threshold = shared.config.compression_threshold;
    conn.send(&login::LoginCompression {
        threshold: threshold as i32,
    })
    .await?;
    conn.encoder.enable_compression(threshold);
    conn.decoder.enable_compression(threshold);

    conn.send(&login::LoginFinished {
        uuid,
        name: &name,
        properties: &properties,
        session_id: shared.session_id,
    })
    .await?;
    loop {
        match login::Serverbound::decode(&conn.read().await?)? {
            login::Serverbound::LoginAcknowledged => {
                return Ok(Profile {
                    uuid,
                    name,
                    properties,
                    view_distance: 2, // configuration fills this in
                });
            }
            other => debug!("ignoring {other:?} during login"),
        }
    }
}

/// Online mode: agrees a shared secret with the client, switches encryption
/// on, then asks the session server who the player is.
async fn authenticate(
    conn: &mut Conn,
    shared: &Shared,
    key: &ServerKey,
    name: &str,
) -> Result<auth::Joined, ConnError> {
    let verify_token = getrandom::u32().map_err(io::Error::other)?.to_be_bytes();
    conn.send(&login::Hello {
        server_id: "",
        public_key: key.public_der(),
        verify_token: &verify_token,
        should_authenticate: true,
    })
    .await?;

    let login::Serverbound::Key {
        secret,
        verify_token: encrypted_token,
    } = login::Serverbound::decode(&conn.read().await?)?
    else {
        return Err(protocol_error(conn).await);
    };
    if key.decrypt(&encrypted_token).as_deref() != Some(&verify_token[..]) {
        return Err(protocol_error(conn).await);
    }
    // Vanilla uses the secret as the IV too, so only a 16 byte AES key works.
    let Some(secret) = key
        .decrypt(&secret)
        .and_then(|secret| SharedSecret::try_from(secret.as_slice()).ok())
    else {
        return Err(protocol_error(conn).await);
    };
    let hash = auth::server_hash("", &secret, key.public_der());
    conn.enable_encryption(&secret);

    let (url, player) = (shared.config.session_server.clone(), name.to_owned());
    let result = tokio::task::spawn_blocking(move || auth::has_joined(&url, &player, &hash)).await;
    match result {
        Ok(Ok(Some(joined))) => {
            Ok(joined)
        }
        Ok(Ok(None)) => {
            refuse_login(
                conn,
                &translated("multiplayer.disconnect.unverified_username"),
            )
            .await?;
            Err(ConnError::Refused("invalid session".into()))
        }
        Ok(Err(auth::Unavailable)) | Err(_) => {
            refuse_login(conn, &translated("multiplayer.disconnect.authservers_down")).await?;
            Err(ConnError::Refused("session server unavailable".into()))
        }
    }
}

/// Vanilla throws on a bad key packet, and its connection turns the exception
/// into this disconnect.
async fn protocol_error(conn: &mut Conn) -> ConnError {
    let reason = serde_json::json!({
        "translate": "disconnect.genericReason",
        "with": [PROTOCOL_ERROR],
    });
    if let Err(error) = refuse_login(conn, &reason.to_string()).await {
        return error.into();
    }
    ConnError::Refused("bad key packet".into())
}

/// Vanilla's offline UUID: a version 3 UUID of `OfflinePlayer:<name>`.
fn offline_uuid(name: &str) -> Uuid {
    let hash = Md5::digest(format!("OfflinePlayer:{name}"));
    uuid::Builder::from_md5_bytes(hash.into()).into_uuid()
}

/// Offers vanilla's data pack, sends registries (in full if the client lacks
/// the pack) and tags, and returns the client's view distance.
async fn configure(conn: &mut Conn) -> Result<u8, ConnError> {
    let core = KnownPack::vanilla_core();
    conn.queue(&config::Brand("patina"));
    conn.queue(&config::UpdateEnabledFeatures(&["minecraft:vanilla"]));
    conn.queue(&config::SelectKnownPacks(std::slice::from_ref(&core)));
    conn.flush().await?;

    let mut view_distance = 2;
    loop {
        match config::Serverbound::decode(&conn.read().await?)? {
            config::Serverbound::ClientInformation(info) => view_distance = info.view_distance,
            config::Serverbound::SelectKnownPacks(packs) => {
                let with_contents = !packs.contains(&core);
                for registry in SYNCED_REGISTRIES {
                    conn.queue(&config::RegistryData {
                        registry,
                        with_contents,
                    });
                }
                conn.queue(&config::UpdateTags(TAGS));
                conn.queue(&config::FinishConfiguration);
                conn.flush().await?;
            }
            config::Serverbound::FinishConfiguration => return Ok(view_distance),
            other => debug!("ignoring {other:?} during configuration"),
        }
    }
}

/// Hands the player to the game thread and pumps packets both ways until
/// either side hangs up.
async fn play(
    conn: Conn,
    id: ConnId,
    profile: Profile,
    events: Sender<Event>,
) -> Result<(), ConnError> {
    let Conn {
        stream,
        mut read_buf,
        write_buf,
        mut decoder,
        mut encoder,
        logging_in: _,
    } = conn;
    let (mut reader, mut writer) = stream.into_split();
    let (out, mut queue) = mpsc::unbounded_channel::<Bytes>();

    // Packets the game thread queues. Dropping the sender (a kick, or the
    // player leaving) ends the task and closes our side of the socket.
    tokio::spawn(async move {
        let mut buf = write_buf;
        while let Some(body) = queue.recv().await {
            encoder.encode(&body, &mut buf);
            // Batch whatever else is already queued into the same write.
            while buf.len() < 64 * 1024 {
                let Ok(body) = queue.try_recv() else { break };
                encoder.encode(&body, &mut buf);
            }
            if writer.write_all_buf(&mut buf).await.is_err() {
                break;
            }
        }
        let _ = writer.shutdown().await;
    });

    info!(name = %profile.name, uuid = %profile.uuid, "joined");
    let joining = Joining {
        conn: id,
        uuid: profile.uuid,
        name: profile.name,
        properties: profile.properties,
        view_distance: profile.view_distance,
        out,
    };
    if events.send(Event::Join(joining)).is_err() {
        return Ok(()); // the game thread has stopped
    }
    let result = read_play(&mut reader, &mut read_buf, &mut decoder, id, &events).await;
    let _ = events.send(Event::Leave { conn: id });
    result
}

async fn read_play(
    reader: &mut OwnedReadHalf,
    buf: &mut BytesMut,
    decoder: &mut FrameDecoder,
    id: ConnId,
    events: &Sender<Event>,
) -> Result<(), ConnError> {
    loop {
        let body = read_body(reader, buf, decoder).await?;
        match play::Serverbound::decode(&body) {
            Ok(packet) => {
                if events.send(Event::Packet { conn: id, packet }).is_err() {
                    return Ok(());
                }
            }
            Err(error) => {
                warn!(conn = id, "bad packet: {error}");
                return Err(error.into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::{BufRead, BufReader, Write},
        sync::{OnceLock, atomic::AtomicUsize},
        thread,
    };

    use bytes::BufMut;
    use patina_data::packets::login::{clientbound, serverbound};
    use patina_protocol::{Reader, WriteExt};
    use rsa::{PublicKey, pkcs8::DecodePublicKey, traits::PublicKeyParts};

    use super::*;
    use crate::config::Config;

    const NOTCH: Uuid = Uuid::from_u128(0x069a79f4_44e9_4726_a5be_fca90e38aaf5);

    /// One key for every test: generating RSA keys is slow in debug builds.
    fn shared(session_server: String) -> Shared {
        static KEY: OnceLock<ServerKey> = OnceLock::new();
        let key = KEY.get_or_init(ServerKey::generate);
        Shared {
            config: Config {
                session_server,
                ..Config::default()
            },
            online: AtomicUsize::new(0),
            session_id: Uuid::nil(),
            key: Some(key.clone()),
        }
    }

    /// A one-shot HTTP server standing in for Mojang's session server. Hands
    /// back the request line it got.
    fn fake_session_server(
        status: u16,
        body: &'static str,
    ) -> (String, thread::JoinHandle<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let handle = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream);
            let mut request_line = String::new();
            reader.read_line(&mut request_line).unwrap();
            let mut header = String::new();
            while header != "\r\n" {
                header.clear();
                reader.read_line(&mut header).unwrap();
            }
            write!(
                reader.get_mut(),
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            request_line.trim_end().to_owned()
        });
        (url, handle)
    }

    /// The client half of a connection, using the same codec as the server.
    struct Client {
        conn: Conn,
    }

    impl Client {
        fn send(&mut self, id: i32, payload: impl FnOnce(&mut BytesMut)) {
            let mut body = BytesMut::new();
            body.put_varint(id);
            payload(&mut body);
            self.conn.encoder.encode(&body, &mut self.conn.write_buf);
        }

        async fn flush(&mut self) {
            self.conn.flush().await.unwrap();
        }

        /// The next packet's id and payload.
        async fn recv(&mut self) -> (i32, Bytes) {
            let body = self.conn.read().await.unwrap();
            let mut reader = Reader::new(&body);
            let id = reader.varint().unwrap();
            let payload = body.slice(body.len() - reader.remaining()..);
            (id, payload)
        }
    }

    /// Connects a client to a server task running [`login`] in online mode.
    async fn start(
        shared: Shared,
    ) -> (Client, tokio::task::JoinHandle<Result<Profile, ConnError>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (server, _) = listener.accept().await.unwrap();
        let server = tokio::spawn(async move {
            let mut conn = Conn::new(server);
            login(&mut conn, &shared, PROTOCOL_VERSION).await
        });
        (
            Client {
                conn: Conn::new(client),
            },
            server,
        )
    }

    /// Sends hello, checks the encryption request, and answers it the way the
    /// vanilla client does. Returns the shared secret and the server's key.
    async fn handshake(client: &mut Client, tamper_token: bool) -> (SharedSecret, Vec<u8>) {
        client.send(serverbound::HELLO, |out| {
            out.put_string("alice");
            out.put_uuid(Uuid::nil());
        });
        client.flush().await;

        let (id, payload) = client.recv().await;
        assert_eq!(id, clientbound::HELLO);
        let mut r = Reader::new(&payload);
        assert_eq!(r.string(20).unwrap(), "");
        let mut array = || {
            let len = r.varint().unwrap() as usize;
            r.bytes(len).unwrap().to_vec()
        };
        let (public_der, mut token) = (array(), array());
        assert_eq!(token.len(), 4);
        assert!(r.bool().unwrap(), "should_authenticate");
        assert_eq!(r.remaining(), 0);

        let public = PublicKey::from_public_key_der(&public_der).unwrap();
        assert_eq!(public.size(), 128, "vanilla uses 1024 bit RSA");
        let secret: SharedSecret = *b"fedcba9876543210";
        if tamper_token {
            token[0] ^= 1;
        }
        let encrypted_secret = public.pkcs1v15_encrypt(&secret).unwrap();
        let encrypted_token = public.pkcs1v15_encrypt(&token).unwrap();
        client.send(serverbound::KEY, |out| {
            out.put_varint(encrypted_secret.len() as i32);
            out.put_slice(&encrypted_secret);
            out.put_varint(encrypted_token.len() as i32);
            out.put_slice(&encrypted_token);
        });
        client.flush().await;
        (secret, public_der)
    }

    #[tokio::test]
    async fn online_login_encrypts_and_uses_the_session_profile() {
        let (url, session_server) = fake_session_server(
            200,
            r#"{"id":"069a79f444e94726a5befca90e38aaf5","name":"alice","properties":[{"name":"textures","value":"e30=","signature":"c2ln"}]}"#,
        );
        let (mut client, server) = start(shared(url)).await;
        let (secret, public_der) = handshake(&mut client, false).await;
        // From here the client only understands encrypted bytes, so every
        // packet decoding below proves the server switched encryption on.
        client.conn.enable_encryption(&secret);

        // Vanilla sends compression only after the session check, encrypted.
        let (id, payload) = client.recv().await;
        assert_eq!(id, clientbound::LOGIN_COMPRESSION);
        let threshold = Reader::new(&payload).varint().unwrap() as usize;
        client.conn.encoder.enable_compression(threshold);
        client.conn.decoder.enable_compression(threshold);

        let (id, payload) = client.recv().await;
        assert_eq!(id, clientbound::LOGIN_FINISHED);
        let mut r = Reader::new(&payload);
        assert_eq!(r.uuid().unwrap(), NOTCH);
        // Vanilla keeps the name the client asked for, not the session server's.
        assert_eq!(r.string(16).unwrap(), "alice");
        assert_eq!(r.varint().unwrap(), 1);
        assert_eq!(r.string(64).unwrap(), "textures");
        assert_eq!(r.string(32767).unwrap(), "e30=");
        assert!(r.bool().unwrap());
        assert_eq!(r.string(1024).unwrap(), "c2ln");

        client.send(serverbound::LOGIN_ACKNOWLEDGED, |_| {});
        client.flush().await;
        let profile = server.await.unwrap().unwrap();
        assert_eq!((profile.uuid, profile.name.as_str()), (NOTCH, "alice"));
        assert_eq!(profile.properties[0].signature.as_deref(), Some("c2ln"));

        let hash = auth::server_hash("", &secret, &public_der);
        assert_eq!(
            session_server.join().unwrap(),
            format!("GET /session/minecraft/hasJoined?username=alice&serverId={hash} HTTP/1.1")
        );
    }

    #[tokio::test]
    async fn failed_session_checks_disconnect_like_vanilla() {
        for (status, reason) in [
            (204, "multiplayer.disconnect.unverified_username"),
            (403, "multiplayer.disconnect.unverified_username"),
            (503, "multiplayer.disconnect.authservers_down"),
        ] {
            let (url, session_server) = fake_session_server(status, "");
            let (mut client, server) = start(shared(url)).await;
            let (secret, _) = handshake(&mut client, false).await;
            client.conn.enable_encryption(&secret);

            let (id, payload) = client.recv().await;
            assert_eq!(id, clientbound::LOGIN_DISCONNECT);
            let json = Reader::new(&payload).string(262_144).unwrap().to_owned();
            assert_eq!(json, format!(r#"{{"translate":"{reason}"}}"#));
            assert!(server.await.unwrap().is_err());
            session_server.join().unwrap();
        }
    }

    #[tokio::test]
    async fn wrong_verify_token_is_a_protocol_error() {
        // Nothing listens here: the server must not get as far as the session check.
        let (mut client, server) = start(shared("http://127.0.0.1:9".into())).await;
        handshake(&mut client, true).await;

        // Still unencrypted: vanilla rejects the key before switching.
        let (id, payload) = client.recv().await;
        assert_eq!(id, clientbound::LOGIN_DISCONNECT);
        let json: serde_json::Value =
            serde_json::from_str(Reader::new(&payload).string(262_144).unwrap()).unwrap();
        assert_eq!(json["translate"], "disconnect.genericReason");
        assert_eq!(json["with"][0], PROTOCOL_ERROR);
        assert!(server.await.unwrap().is_err());
    }

    #[test]
    fn offline_uuid_matches_vanilla() {
        // Java's UUID.nameUUIDFromBytes("OfflinePlayer:Notch").
        assert_eq!(
            offline_uuid("Notch").to_string(),
            "b50ad385-829d-3141-a216-7e7d7539ba7f"
        );
    }
}
