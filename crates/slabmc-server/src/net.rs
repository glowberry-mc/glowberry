//! Connections. Handshake, status, login and configuration run on the
//! connection's own task, since they need nothing from the world. Once a
//! player reaches the play phase the socket splits: a reader decodes packets
//! for the game thread, and a writer drains the queue the game thread fills.

use std::{
    io,
    net::IpAddr,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::Sender,
    },
    time::Duration,
};

use bytes::{Bytes, BytesMut};
use md5::{Digest, Md5};
use slabmc_data::{
    PROTOCOL_VERSION, SYNCED_REGISTRIES, VERSION_NAME, packets::login::serverbound as login_ids,
};
use slabmc_protocol::{
    Clientbound, DecodeError, encode,
    frame::{FrameDecoder, FrameEncoder, FrameError, SharedSecret},
    packets::{
        config::{self, ClientInformation, KnownPack},
        handshake::{Intent, Intention},
        login::{self, ProfileProperty},
        play, status,
    },
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream, tcp::OwnedReadHalf},
    sync::{Semaphore, mpsc},
    time::Instant,
};
use tracing::{debug, error, info, warn};
use uuid::Uuid;

use crate::{
    Shared,
    auth::{self, ServerKey},
    game::{ConnId, Event, Joining},
};

/// Vanilla's 600 tick login timer, from the handshake to the login acknowledgement.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(30);
/// Vanilla drops a connection that sends nothing for this long, in any phase.
const READ_TIMEOUT: Duration = Duration::from_secs(30);
/// Session lookups at once. Vanilla starts a thread per login with no cap; a
/// slow session server would pile them up. Plenty for a server restart's
/// rush of logins, since a lookup normally takes a fraction of a second.
const MAX_SESSION_LOOKUPS: usize = 16;
/// Room made for each socket read. The read buffer grows with what arrives,
/// never with what a frame header claims.
const READ_CHUNK: usize = 2048;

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

/// What every login shares: the session lookup slots and the login timer.
#[derive(Clone)]
struct Logins {
    lookups: Arc<Semaphore>,
    timeout: Duration,
}

impl Default for Logins {
    fn default() -> Self {
        Self {
            lookups: Arc::new(Semaphore::new(MAX_SESSION_LOOKUPS)),
            timeout: LOGIN_TIMEOUT,
        }
    }
}

pub async fn serve(shared: Arc<Shared>, events: Sender<Event>) -> io::Result<()> {
    let listener = TcpListener::bind(shared.config.bind).await?;
    info!("listening on {}", shared.config.bind);
    let next_conn = AtomicU64::new(0);
    let logins = Logins::default();
    loop {
        let (stream, peer) = listener.accept().await?;
        let conn = next_conn.fetch_add(1, Ordering::Relaxed);
        let (shared, logins, events) = (shared.clone(), logins.clone(), events.clone());
        tokio::spawn(async move {
            match handle(stream, peer.ip(), conn, shared, logins, events).await {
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
}

impl Conn {
    fn new(stream: TcpStream) -> Self {
        Self {
            stream,
            read_buf: BytesMut::new(),
            write_buf: BytesMut::new(),
            decoder: FrameDecoder::default(),
            encoder: FrameEncoder::default(),
        }
    }

    /// Reads the next packet body. Cancel safe.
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
        buf.reserve(READ_CHUNK);
        let read = tokio::time::timeout(READ_TIMEOUT, stream.read_buf(buf)).await;
        if read.map_err(|_| ConnError::TimedOut)?? == 0 {
            return Err(ConnError::Closed);
        }
        decoder.decrypt(&mut buf[start..]);
    }
}

async fn handle(
    stream: TcpStream,
    peer_ip: IpAddr,
    id: ConnId,
    shared: Arc<Shared>,
    logins: Logins,
    events: Sender<Event>,
) -> Result<(), ConnError> {
    stream.set_nodelay(true)?;
    let mut conn = Conn::new(stream);
    match before_play(&mut conn, peer_ip, &shared, &logins).await? {
        Some(profile) => play(conn, peer_ip, id, profile, events).await,
        None => Ok(()),
    }
}

/// Who finished configuration, ready to join the world.
struct Profile {
    uuid: Uuid,
    name: String,
    /// The skin, in online mode.
    properties: Vec<ProfileProperty>,
    client: ClientInformation,
}

/// Runs the phases before play. `None` means the connection was only a
/// server list ping.
async fn before_play(
    conn: &mut Conn,
    peer_ip: IpAddr,
    shared: &Shared,
    logins: &Logins,
) -> Result<Option<Profile>, ConnError> {
    let intention = Intention::decode(&conn.read().await?)?;
    match intention.intent {
        Intent::Status => status(conn, shared).await.map(|()| None),
        Intent::Login => {
            let protocol = intention.protocol_version;
            if protocol != PROTOCOL_VERSION {
                // Vanilla's cut-off for clients too old to understand "incompatible".
                let key = if protocol < 754 {
                    "multiplayer.disconnect.outdated_client"
                } else {
                    "multiplayer.disconnect.incompatible"
                };
                let reason = serde_json::json!({ "translate": key, "with": [VERSION_NAME] });
                refuse_login(conn, &reason.to_string()).await?;
                return Err(ConnError::Refused(format!("protocol {protocol}")));
            }
            // Like vanilla's, the timer ends at the acknowledgement. After
            // that the read timeout drops a client that goes quiet.
            let deadline = Instant::now() + logins.timeout;
            let login =
                tokio::time::timeout_at(deadline, login(conn, peer_ip, shared, logins, deadline));
            let mut profile = match login.await {
                Ok(profile) => profile?,
                Err(_) => {
                    // Best effort: a client this slow may not be reading either.
                    let reason = translated("multiplayer.disconnect.slow_login");
                    let refusal = refuse_login(conn, &reason);
                    let _ = tokio::time::timeout(Duration::from_secs(1), refusal).await;
                    return Err(ConnError::TimedOut);
                }
            };
            profile.client = configure(conn).await?;
            Ok(Some(profile))
        }
        Intent::Transfer => {
            let reason = translated("multiplayer.disconnect.transfers_disabled");
            refuse_login(conn, &reason).await?;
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

/// A translatable text component, as JSON, so the client shows it in its own language.
fn translated(key: &str) -> String {
    serde_json::json!({ "translate": key }).to_string()
}

async fn refuse_login(conn: &mut Conn, reason_json: &str) -> io::Result<()> {
    conn.send(&login::LoginDisconnect { reason_json }).await
}

/// Vanilla's player name check: up to 16 characters from `!` to `~`.
fn is_valid_name(name: &str) -> bool {
    name.len() <= 16 && name.bytes().all(|b| (b'!'..=b'~').contains(&b))
}

/// Logs a player in, in vanilla's order: hello, then in online mode the
/// encryption request, key and session check, then compression and the
/// profile. Everything after the key packet is encrypted.
// 26.4: Port the key exchange, options acknowledgement and compression timing.
async fn login(
    conn: &mut Conn,
    peer_ip: IpAddr,
    shared: &Shared,
    logins: &Logins,
    deadline: Instant,
) -> Result<Profile, ConnError> {
    let name = match login::Serverbound::decode(&conn.read().await?)? {
        login::Serverbound::Hello { name, .. } => name,
        other => return Err(unexpected(conn, other).await),
    };
    if !is_valid_name(&name) {
        return Err(internal_error(conn, ILLEGAL_STATE, "Invalid characters in username").await);
    }

    let (uuid, properties) = match &shared.key {
        Some(key) => {
            let joined = authenticate(conn, shared, logins, key, &name, deadline).await?;
            (joined.uuid, joined.properties)
        }
        None => (offline_uuid(&name), Vec::new()),
    };

    let (access, bypasses_limit) = {
        let mut admin = shared.admin.write().expect("admin lock poisoned");
        (
            admin.check_login(uuid, peer_ip),
            admin.bypasses_player_limit(uuid),
        )
    };
    if let Err(reason_json) = access {
        refuse_login(conn, &reason_json).await?;
        return Err(ConnError::Refused("banned or not whitelisted".into()));
    }

    if !bypasses_limit && shared.online.load(Ordering::Relaxed) >= shared.config.max_players {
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

    // Vanilla takes whatever the session server sends, then fails to encode
    // a profile its own codec can't carry.
    if !login::properties_fit(&properties) {
        error!("{name}'s profile has more or longer properties than vanilla can send");
        let message = "Failed to encode packet 'clientbound/minecraft:login_finished'";
        return Err(internal_error(conn, "io.netty.handler.codec.EncoderException", message).await);
    }
    conn.send(&login::LoginFinished {
        uuid,
        name: &name,
        properties: &properties,
        session_id: shared.session_id,
    })
    .await?;
    match login::Serverbound::decode(&conn.read().await?)? {
        login::Serverbound::LoginAcknowledged => Ok(Profile {
            uuid,
            name,
            properties,
            client: ClientInformation::default(), // configuration fills this in
        }),
        other => Err(unexpected(conn, other).await),
    }
}

/// Online mode: agrees a shared secret with the client, switches encryption
/// on, then asks the session server who the player is.
async fn authenticate(
    conn: &mut Conn,
    shared: &Shared,
    logins: &Logins,
    key: &ServerKey,
    name: &str,
    deadline: Instant,
) -> Result<auth::Joined, ConnError> {
    let verify_token = getrandom::u32().map_err(io::Error::other)?.to_be_bytes();
    conn.send(&login::Hello {
        server_id: "",
        public_key: key.public_der(),
        verify_token: &verify_token,
        should_authenticate: true,
    })
    .await?;

    let (secret, encrypted_token) = match login::Serverbound::decode(&conn.read().await?)? {
        login::Serverbound::Key {
            secret,
            verify_token,
        } => (secret, verify_token),
        other => return Err(unexpected(conn, other).await),
    };
    if key.decrypt(&encrypted_token).as_deref() != Some(&verify_token[..]) {
        return Err(internal_error(conn, ILLEGAL_STATE, "Protocol error").await);
    }
    // Vanilla uses the secret as the IV too, so only a 16 byte AES key works.
    let Some(secret) = key
        .decrypt(&secret)
        .and_then(|secret| SharedSecret::try_from(secret.as_slice()).ok())
    else {
        return Err(internal_error(conn, ILLEGAL_STATE, "Protocol error").await);
    };
    let hash = auth::server_hash("", &secret, key.public_der());
    conn.enable_encryption(&secret);

    let (url, player) = (shared.config.session_server.clone(), name.to_owned());
    let lookups = logins.lookups.clone();
    let lookup = async move {
        let permit = lookups.acquire_owned().await.expect("never closed");
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            auth::has_joined(&url, &player, &hash, deadline.into_std())
        })
        .await
    };
    let result = tokio::select! {
        result = lookup => result,
        // The client sends nothing while it waits, so this is a disconnect
        // or a stray packet. Either way the lookup is dropped, and if it was
        // still queued it never runs.
        body = conn.read() => {
            let packet = login::Serverbound::decode(&body?)?;
            return Err(unexpected(conn, packet).await);
        }
    };
    match result {
        Ok(Ok(Some(joined))) => {
            info!("Authenticated {name} with UUID {}", joined.uuid);
            Ok(joined)
        }
        Ok(Ok(None)) => {
            error!("Login refused for {name}: session verification failed");
            refuse_login(
                conn,
                &translated("multiplayer.disconnect.unverified_username"),
            )
            .await?;
            Err(ConnError::Refused("invalid session".into()))
        }
        Ok(Err(auth::Unavailable)) | Err(_) => {
            // The lookup shares the login deadline. If that is what stopped
            // it, wait for the login timer so the client hears it was too
            // slow, as vanilla says, rather than racing it.
            if Instant::now() >= deadline {
                std::future::pending::<()>().await;
            }
            error!("Session service unavailable during login for {name}");
            refuse_login(conn, &translated("multiplayer.disconnect.authservers_down")).await?;
            Err(ConnError::Refused("session server unavailable".into()))
        }
    }
}

const ILLEGAL_STATE: &str = "java.lang.IllegalStateException";

/// Vanilla throws when a packet breaks the rules, and its connection turns
/// the exception into this disconnect.
async fn internal_error(conn: &mut Conn, exception: &str, message: &str) -> ConnError {
    let reason = serde_json::json!({
        "translate": "disconnect.genericReason",
        "with": [format!("Internal Exception: {exception}: {message}")],
    });
    if let Err(error) = refuse_login(conn, &reason.to_string()).await {
        return error.into();
    }
    ConnError::Refused(message.into())
}

/// Vanilla's answer to a login packet it isn't waiting for.
async fn unexpected(conn: &mut Conn, packet: login::Serverbound) -> ConnError {
    let message = match packet {
        login::Serverbound::Hello { .. } => "Unexpected hello packet",
        login::Serverbound::Key { .. } => "Unexpected key packet",
        login::Serverbound::LoginAcknowledged => "Unexpected login acknowledgement packet",
        login::Serverbound::Other(login_ids::CUSTOM_QUERY_ANSWER | login_ids::COOKIE_RESPONSE) => {
            let reason = translated("multiplayer.disconnect.unexpected_query_response");
            if let Err(error) = refuse_login(conn, &reason).await {
                return error.into();
            }
            return ConnError::Refused("unexpected query response".into());
        }
        login::Serverbound::Other(id) => {
            return ConnError::Refused(format!("unknown login packet {id}"));
        }
    };
    internal_error(conn, ILLEGAL_STATE, message).await
}

/// Vanilla's offline UUID: a version 3 UUID of `OfflinePlayer:<name>`.
pub fn offline_uuid(name: &str) -> Uuid {
    let hash = Md5::digest(format!("OfflinePlayer:{name}"));
    uuid::Builder::from_md5_bytes(hash.into()).into_uuid()
}

/// Offers vanilla's data pack, sends registries (in full if the client lacks
/// the pack) and tags, and returns the client's settings.
async fn configure(conn: &mut Conn) -> Result<ClientInformation, ConnError> {
    let core = KnownPack::vanilla_core();
    conn.queue(&config::Brand("slabmc"));
    conn.queue(&config::UpdateEnabledFeatures(&["minecraft:vanilla"]));
    conn.queue(&config::SelectKnownPacks(std::slice::from_ref(&core)));
    conn.flush().await?;

    let mut client = ClientInformation::default();
    loop {
        match config::Serverbound::decode(&conn.read().await?)? {
            config::Serverbound::ClientInformation(info) => client = info,
            config::Serverbound::SelectKnownPacks(packs) => {
                let with_contents = !packs.contains(&core);
                for registry in SYNCED_REGISTRIES {
                    conn.queue(&config::RegistryData {
                        registry,
                        with_contents,
                    });
                }
                conn.queue(&config::UpdateTags);
                conn.queue(&config::FinishConfiguration);
                conn.flush().await?;
            }
            config::Serverbound::FinishConfiguration => return Ok(client),
            other => debug!("ignoring {other:?} during configuration"),
        }
    }
}

/// Hands the player to the game thread and pumps packets both ways until
/// either side hangs up.
async fn play(
    conn: Conn,
    peer_ip: IpAddr,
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
        ip: peer_ip,
        uuid: profile.uuid,
        name: profile.name,
        properties: profile.properties,
        client: profile.client,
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
    use rsa::{PublicKey, pkcs8::DecodePublicKey, traits::PublicKeyParts};
    use slabmc_data::packets::{
        configuration::serverbound as config_ids,
        handshake::serverbound as handshake_ids,
        login::{clientbound, serverbound},
    };
    use slabmc_protocol::{Reader, WriteExt};

    use super::*;
    use crate::config::Config;

    const NOTCH: Uuid = Uuid::from_u128(0x069a79f4_44e9_4726_a5be_fca90e38aaf5);
    /// Where nothing listens: a login that gets this far fails the test.
    const NOWHERE: &str = "http://127.0.0.1:9";

    /// One key for every test: generating RSA keys is slow in debug builds.
    fn shared(session_server: &str) -> Shared {
        static KEY: OnceLock<ServerKey> = OnceLock::new();
        let key = KEY.get_or_init(ServerKey::generate);
        Shared {
            config: Config {
                session_server: session_server.into(),
                ..Config::default()
            },
            online: AtomicUsize::new(0),
            session_id: Uuid::nil(),
            key: Some(key.clone()),
            admin: std::sync::RwLock::new(crate::admin::AdminLists::load(
                std::env::temp_dir().join("slabmc-net-test-empty"),
                false,
            )),
            shutdown: tokio::sync::Notify::new(),
        }
    }

    fn offline() -> Shared {
        Shared {
            key: None,
            ..shared(NOWHERE)
        }
    }

    fn logins(lookups: usize, timeout: Duration) -> Logins {
        Logins {
            lookups: Arc::new(Semaphore::new(lookups)),
            timeout,
        }
    }

    /// Reads one HTTP request off `stream` and answers it. Returns the request line.
    fn answer(stream: std::net::TcpStream, status: u16, body: &str) -> String {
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
    }

    /// A one-shot HTTP server standing in for Mojang's session server. Hands
    /// back the request line it got.
    fn fake_session_server(status: u16, body: &str) -> (String, thread::JoinHandle<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let body = body.to_owned();
        let handle = thread::spawn(move || answer(listener.accept().unwrap().0, status, &body));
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

        /// Sends the handshake and, to log in, hello.
        async fn begin(&mut self, protocol: i32, intent: i32, name: &str) {
            self.send(handshake_ids::INTENTION, |out| {
                out.put_varint(protocol);
                out.put_string("localhost");
                out.put_u16(25565);
                out.put_varint(intent);
            });
            self.send(serverbound::HELLO, |out| {
                out.put_string(name);
                out.put_uuid(Uuid::nil());
            });
            self.flush().await;
        }

        /// The next packet's id and payload.
        async fn recv(&mut self) -> (i32, Bytes) {
            let body = self.conn.read().await.unwrap();
            let mut reader = Reader::new(&body);
            let id = reader.varint().unwrap();
            let payload = body.slice(body.len() - reader.remaining()..);
            (id, payload)
        }

        /// Expects a login disconnect and returns its reason.
        async fn disconnected(&mut self) -> serde_json::Value {
            let (id, payload) = self.recv().await;
            assert_eq!(id, clientbound::LOGIN_DISCONNECT);
            serde_json::from_str(Reader::new(&payload).string(262_144).unwrap()).unwrap()
        }

        /// Follows the compression packet, as the client does.
        async fn compression(&mut self) {
            let (id, payload) = self.recv().await;
            assert_eq!(id, clientbound::SETUP_COMPRESSION);
            let threshold = Reader::new(&payload).varint().unwrap() as usize;
            self.conn.encoder.enable_compression(threshold);
            self.conn.decoder.enable_compression(threshold);
        }
    }

    type Server = tokio::task::JoinHandle<Result<Option<Profile>, ConnError>>;

    /// Connects a client to a server task running [`before_play`].
    async fn start(shared: Shared, logins: Logins) -> (Client, Server) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (server, peer) = listener.accept().await.unwrap();
        let server = tokio::spawn(async move {
            let mut conn = Conn::new(server);
            before_play(&mut conn, peer.ip(), &shared, &logins).await
        });
        let client = Client {
            conn: Conn::new(client),
        };
        (client, server)
    }

    /// Logs in as alice, checks the encryption request, and answers it the
    /// way the vanilla client does. Returns the shared secret and the
    /// server's key.
    async fn handshake(client: &mut Client, tamper_token: bool) -> (SharedSecret, Vec<u8>) {
        client.begin(PROTOCOL_VERSION, 2, "alice").await;
        let (id, payload) = client.recv().await;
        assert_eq!(id, clientbound::KEY);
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
        // From here the client only understands encrypted bytes, so every
        // packet it decodes proves the server switched encryption on.
        client.conn.enable_encryption(&secret);
        (secret, public_der)
    }

    /// Vanilla's disconnect for an exception thrown while handling a packet.
    fn internal_error(exception: &str, message: &str) -> serde_json::Value {
        serde_json::json!({
            "translate": "disconnect.genericReason",
            "with": [format!("Internal Exception: {exception}: {message}")],
        })
    }

    fn translated(key: &str) -> serde_json::Value {
        serde_json::json!({ "translate": key })
    }

    #[tokio::test]
    async fn online_login_encrypts_and_uses_the_session_profile() {
        let (url, session_server) = fake_session_server(
            200,
            r#"{"id":"069a79f444e94726a5befca90e38aaf5","name":"alice","properties":[{"name":"textures","value":"e30=","signature":"c2ln"}]}"#,
        );
        let (mut client, server) = start(shared(&url), Logins::default()).await;
        let (secret, public_der) = handshake(&mut client, false).await;

        // Vanilla sends compression only after the session check, encrypted.
        client.compression().await;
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
        client.send(config_ids::FINISH_CONFIGURATION, |_| {});
        client.flush().await;
        let profile = server.await.unwrap().unwrap().unwrap();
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
            let (mut client, server) = start(shared(&url), Logins::default()).await;
            handshake(&mut client, false).await;
            assert_eq!(client.disconnected().await, translated(reason));
            assert!(server.await.unwrap().is_err());
            session_server.join().unwrap();
        }
    }

    #[tokio::test]
    async fn wrong_verify_token_is_a_protocol_error() {
        let (mut client, server) = start(shared(NOWHERE), Logins::default()).await;
        handshake(&mut client, true).await;
        // Vanilla rejects the key before switching encryption on.
        client.conn.decoder = FrameDecoder::default();
        let expected = internal_error(ILLEGAL_STATE, "Protocol error");
        assert_eq!(client.disconnected().await, expected);
        assert!(server.await.unwrap().is_err());
    }

    #[tokio::test]
    async fn invalid_names_are_refused_before_encryption() {
        for name in ["al\nice", "a b", "élan"] {
            let (mut client, server) = start(shared(NOWHERE), Logins::default()).await;
            client.begin(PROTOCOL_VERSION, 2, name).await;
            let expected = internal_error(ILLEGAL_STATE, "Invalid characters in username");
            assert_eq!(client.disconnected().await, expected, "{name:?}");
            assert!(server.await.unwrap().is_err());
        }
    }

    #[tokio::test]
    async fn login_packets_after_login_finished_are_refused() {
        type Payload = fn(&mut BytesMut);
        let hello: Payload = |out| {
            out.put_string("alice");
            out.put_uuid(Uuid::nil());
        };
        let key: Payload = |out| out.put_slice(&[1, 0, 1, 0]);
        for (id, payload, message) in [
            (serverbound::HELLO, hello, "Unexpected hello packet"),
            (serverbound::KEY, key, "Unexpected key packet"),
        ] {
            let (mut client, server) = start(offline(), Logins::default()).await;
            client.begin(PROTOCOL_VERSION, 2, "alice").await;
            client.compression().await;
            assert_eq!(client.recv().await.0, clientbound::LOGIN_FINISHED);
            client.send(id, payload);
            client.send(serverbound::LOGIN_ACKNOWLEDGED, |_| {});
            client.flush().await;
            assert_eq!(
                client.disconnected().await,
                internal_error(ILLEGAL_STATE, message)
            );
            assert!(server.await.unwrap().is_err());
        }
    }

    #[tokio::test]
    async fn transfers_and_other_versions_are_refused_like_vanilla() {
        let incompatible =
            |key: &str| serde_json::json!({ "translate": key, "with": [VERSION_NAME] });
        for (protocol, intent, reason) in [
            (
                PROTOCOL_VERSION,
                3,
                translated("multiplayer.disconnect.transfers_disabled"),
            ),
            (
                753,
                2,
                incompatible("multiplayer.disconnect.outdated_client"),
            ),
            (754, 2, incompatible("multiplayer.disconnect.incompatible")),
            (
                PROTOCOL_VERSION + 1,
                2,
                incompatible("multiplayer.disconnect.incompatible"),
            ),
        ] {
            let (mut client, server) = start(shared(NOWHERE), Logins::default()).await;
            client.begin(protocol, intent, "alice").await;
            assert_eq!(client.disconnected().await, reason, "protocol {protocol}");
            assert!(server.await.unwrap().is_err());
        }
    }

    #[tokio::test]
    async fn slow_session_servers_time_the_login_out() {
        // Connections land in the backlog and are never answered.
        let session_server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", session_server.local_addr().unwrap());
        let (mut client, server) = start(shared(&url), logins(1, Duration::from_secs(1))).await;
        handshake(&mut client, false).await;
        let reason = translated("multiplayer.disconnect.slow_login");
        assert_eq!(client.disconnected().await, reason);
        assert!(matches!(server.await.unwrap(), Err(ConnError::TimedOut)));
    }

    #[tokio::test]
    async fn queued_lookups_leave_with_their_client() {
        let session_server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", session_server.local_addr().unwrap());
        let logins = logins(1, Duration::from_secs(10));

        // The first login takes the only lookup and hangs on the session server.
        let (mut first, first_server) = start(shared(&url), logins.clone()).await;
        handshake(&mut first, false).await;
        while logins.lookups.available_permits() > 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // The second queues behind it, then gives up.
        let (mut second, second_server) = start(shared(&url), logins.clone()).await;
        handshake(&mut second, false).await;
        drop(second);
        let left = tokio::time::timeout(Duration::from_secs(5), second_server).await;
        assert!(matches!(left, Ok(Ok(Err(ConnError::Closed)))));

        // Once the first lookup ends, nothing else reaches the session server.
        let (stream, _) = session_server.accept().unwrap();
        thread::spawn(move || answer(stream, 204, ""));
        let reason = translated("multiplayer.disconnect.unverified_username");
        assert_eq!(first.disconnected().await, reason);
        assert!(first_server.await.unwrap().is_err());
        assert_eq!(logins.lookups.available_permits(), 1);
        session_server.set_nonblocking(true).unwrap();
        assert!(session_server.accept().is_err(), "a second lookup ran");
    }

    #[tokio::test]
    async fn the_login_timer_stops_at_the_acknowledgement() {
        let timeout = Duration::from_millis(300);
        let (mut client, server) = start(offline(), logins(1, timeout)).await;
        client.begin(PROTOCOL_VERSION, 2, "alice").await;
        client.compression().await;
        assert_eq!(client.recv().await.0, clientbound::LOGIN_FINISHED);
        client.send(serverbound::LOGIN_ACKNOWLEDGED, |_| {});
        client.flush().await;

        tokio::time::sleep(timeout * 2).await;
        client.send(config_ids::FINISH_CONFIGURATION, |_| {});
        client.flush().await;
        let profile = server.await.unwrap().unwrap().unwrap();
        assert_eq!(profile.uuid, offline_uuid("alice"));
    }

    #[tokio::test]
    async fn profiles_vanilla_cannot_send_are_refused() {
        let property = r#"{"name":"textures","value":"e30="}"#;
        let body = format!(
            r#"{{"id":"069a79f444e94726a5befca90e38aaf5","properties":[{}]}}"#,
            [property; 17].join(",")
        );
        let (url, session_server) = fake_session_server(200, &body);
        let (mut client, server) = start(shared(&url), Logins::default()).await;
        handshake(&mut client, false).await;
        client.compression().await;
        let message = "Failed to encode packet 'clientbound/minecraft:login_finished'";
        let expected = internal_error("io.netty.handler.codec.EncoderException", message);
        assert_eq!(client.disconnected().await, expected);
        assert!(server.await.unwrap().is_err());
        session_server.join().unwrap();
    }

    #[test]
    fn offline_uuid_matches_vanilla() {
        // Java's UUID.nameUUIDFromBytes("OfflinePlayer:Notch").
        assert_eq!(
            offline_uuid("Notch").to_string(),
            "b50ad385-829d-3141-a216-7e7d7539ba7f"
        );
    }

    #[tokio::test]
    async fn bans_and_whitelist_are_enforced_at_login() {
        let dir =
            std::env::temp_dir().join(format!("slabmc-net-admin-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let shared = Shared {
            admin: std::sync::RwLock::new(crate::admin::AdminLists::load(&dir, true)),
            ..offline()
        };
        let (mut client, server) = start(shared, Logins::default()).await;
        client.begin(PROTOCOL_VERSION, 2, "Charlie").await;
        let reason = client.disconnected().await;
        assert_eq!(
            reason["translate"],
            "multiplayer.disconnect.not_whitelisted"
        );
        assert!(server.await.unwrap().is_err());

        let mut lists = crate::admin::AdminLists::load(&dir, false);
        lists.ban_player(
            offline_uuid("Bob"),
            "Bob".into(),
            "Server".into(),
            Some("Rule break".into()),
        );
        let shared = Shared {
            admin: std::sync::RwLock::new(lists),
            ..offline()
        };
        let (mut client, server) = start(shared, Logins::default()).await;
        client.begin(PROTOCOL_VERSION, 2, "Bob").await;
        let reason = client.disconnected().await;
        assert_eq!(reason["translate"], "multiplayer.disconnect.banned.reason");
        assert_eq!(reason["with"][0], "Rule break");
        assert!(server.await.unwrap().is_err());

        let mut lists = crate::admin::AdminLists::load(&dir, false);
        lists.ban_ip("127.0.0.1".into(), "Server".into(), Some("Spam".into()));
        let shared = Shared {
            admin: std::sync::RwLock::new(lists),
            ..offline()
        };
        let (mut client, server) = start(shared, Logins::default()).await;
        client.begin(PROTOCOL_VERSION, 2, "Alice").await;
        let reason = client.disconnected().await;
        assert_eq!(
            reason["translate"],
            "multiplayer.disconnect.banned_ip.reason"
        );
        assert_eq!(reason["with"][0], "Spam");
        assert!(server.await.unwrap().is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
