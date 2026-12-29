//! Connections. Handshake, status, login and configuration run on the
//! connection's own task, since they need nothing from the world. Once a
//! player reaches the play phase the connection task reads packets for the
//! game thread and concurrently writes the packets it sends back.

mod offers;
mod queue;
mod revisit;
use revisit::revisit;
mod status;

pub(crate) use offers::{CONDUCT_DIR, Offers, is_web_link};
pub(crate) use queue::{InboundPermit, Outbound, is_valid_name, offline_uuid};
#[cfg(any(test, feature = "embedded"))]
pub(crate) use queue::{OutboundReceiver, play_channel};
pub(crate) use status::{Listed, icon};

use std::{
    collections::HashMap,
    io,
    net::IpAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc::Sender,
    },
    time::Duration,
};

use bytes::{Bytes, BytesMut};
use glowberry_data::{
    PROTOCOL_VERSION, SyncedRegistry, VERSION_NAME, packets::login::serverbound as login_ids,
};
use glowberry_protocol::{
    Clientbound, DecodeError, Text, encode,
    frame::{
        Frame, FrameDecoder, FrameEncoder, FrameError, MAX_FRAME_LEN, MAX_UNCOMPRESSED_LEN,
        StreamKey,
    },
    packets::{
        common::{PackAnswer, StartConfiguration},
        config::{self, ClientInformation, KnownPack},
        handshake::{Intent, Intention},
        login::{self, ProfileProperty},
        play,
    },
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{OwnedSemaphorePermit, Semaphore, TryAcquireError},
    time::Instant,
};
use tracing::{debug, error, info, warn};
use uuid::Uuid;

use crate::{
    Shared,
    auth::{
        self,
        exchange::{Exchange, SERVER_ID, Transcript},
    },
    game::{
        ConnId, Event, Joining,
        client::{Reply, Requests, Visit},
    },
};

/// Vanilla's 600 tick login timer, from the handshake to the login acknowledgement.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(30);
static NEXT_CONN: AtomicU64 = AtomicU64::new(0);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const STATUS_TIMEOUT: Duration = Duration::from_secs(10);
/// All of configuration but the time spent on questions.
const CONFIG_TIMEOUT: Duration = Duration::from_secs(30);
/// How long someone has to answer a question or download a pack. Vanilla has
/// no limit.
const QUESTION_TIMEOUT: Duration = Duration::from_secs(600);
const KEEP_ALIVE_INTERVAL: Duration = Duration::from_secs(15);
const WRITE_TIMEOUT: Duration = Duration::from_secs(15);
pub(crate) const DISCONNECT_TIMEOUT: Duration = Duration::from_secs(1);
const MAX_PENDING_CONNECTIONS: usize = 64;
const MAX_PENDING_PER_IP: usize = 4;
/// Clients with a question in front of them. They give up their pending slot,
/// so people reading or downloading don't keep others from logging in.
const MAX_ASKED: usize = 256;
const MAX_ASKED_PER_IP: usize = 16;
/// The biggest frame from such a client: a click's 64 KiB and its header.
const ASKED_FRAME: usize = 66 * 1024;
const MAX_TRACKED_IPS: usize = 4096;
const IP_REFILL: Duration = Duration::from_secs(2);
const PACKET_COST: Duration = Duration::from_micros(6_250);
const PACKET_BURST: u32 = 256;
const PLAY_RATE_GRACE: Duration = Duration::from_secs(5);

const COMPLETION_COST: Duration = Duration::from_millis(50);
const COMPLETION_BURST: Duration = Duration::from_secs(2);
// Either query can copy a whole inventory, including nested containers.
const QUERY_COST: Duration = Duration::from_millis(100);
const QUERY_BURST: Duration = Duration::from_secs(2);
const BYTE_COST_NS: u64 = 477; // about 2 MiB per second
const MAX_CONFIG_PACKETS: usize = 64;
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
    #[error("Client acknowledged config, but none was requested")]
    UnexpectedConfiguration,
    #[error("too many packets")]
    RateLimited,
    #[error("client is not reading packets fast enough")]
    OutboundFull,
    #[error("timed out")]
    TimedOut,
    #[error("{0}")]
    Refused(String),
    /// Something vanilla has a message for, by its translation key.
    #[error("{0}")]
    Kicked(&'static str),
}

const TIMED_OUT: &str = "disconnect.timeout";
const PACKET_ERROR: &str = "disconnect.packetError";
pub(crate) const PACK_DECLINED: &str = "multiplayer.requiredTexturePrompt.disconnect";
const EXCEEDED_RATE: &str = "disconnect.exceeded_packet_rate";
pub(crate) const UNEXPECTED_COOKIE: &str = "multiplayer.disconnect.unexpected_query_response";

impl ConnError {
    /// What to tell the client, unless it has already gone.
    fn reason(&self) -> Option<Text> {
        match self {
            Self::Closed | Self::Io(_) => None,
            Self::Kicked(key) => Some(Text::translate(*key, [])),
            Self::UnexpectedConfiguration => {
                use glowberry_nbt::{Compound, Tag};
                let message = format!("Internal Exception: {ILLEGAL_STATE}: {self}");
                Some(Text::from_nbt(Tag::compound(
                    Compound::new()
                        .with("with", Tag::list([Tag::string(message)]))
                        .with("translate", "disconnect.genericReason"),
                )))
            }
            error => Some(Text::plain(error.to_string())),
        }
    }
}

/// Stores the time at which the burst allowance will have fully refilled.
pub(crate) fn charge(next: &mut Instant, now: Instant, cost: Duration, burst: Duration) -> bool {
    let deadline = (*next).max(now) + cost;
    if deadline - now > burst {
        return false;
    }
    *next = deadline;
    true
}

struct Throttle {
    ips: HashMap<IpAddr, Instant>,
    next_cleanup: Instant,
    burst: u32,
}

fn limited_address(ip: IpAddr, connection_burst: u32) -> Option<IpAddr> {
    (connection_burst != 0 && !ip.is_loopback()).then_some(ip)
}

impl Throttle {
    fn allow(&mut self, ip: IpAddr, now: Instant) -> bool {
        let Some(ip) = limited_address(ip, self.burst) else {
            return true;
        };
        if now >= self.next_cleanup {
            self.ips.retain(|_, refill| *refill > now);
            self.next_cleanup = now + IP_REFILL;
        }
        if self.ips.len() == MAX_TRACKED_IPS && !self.ips.contains_key(&ip) {
            return false;
        }
        charge(
            self.ips.entry(ip).or_insert(now),
            now,
            IP_REFILL,
            IP_REFILL * self.burst,
        )
    }
}

/// Pending slots stay occupied through player load.
pub(super) struct PendingConnection {
    _global: OwnedSemaphorePermit,
    _address: Option<OwnedSemaphorePermit>,
}

/// Counts up to `EACH` connections per address. `ALL` is the most there can be
/// at once from every address together.
#[derive(Default)]
struct Addresses<const EACH: usize, const ALL: usize>(HashMap<IpAddr, Arc<Semaphore>>);

#[cfg(test)]
type PendingAddresses = Addresses<MAX_PENDING_PER_IP, MAX_PENDING_CONNECTIONS>;

impl<const EACH: usize, const ALL: usize> Addresses<EACH, ALL> {
    fn acquire(
        &mut self,
        ip: IpAddr,
        connection_burst: u32,
    ) -> Result<Option<OwnedSemaphorePermit>, TryAcquireError> {
        let Some(ip) = limited_address(ip, connection_burst) else {
            return Ok(None);
        };
        if self.0.len() >= ALL && !self.0.contains_key(&ip) {
            self.0.retain(|_, slots| slots.available_permits() < EACH);
        }
        self.0
            .entry(ip)
            .or_insert_with(|| Arc::new(Semaphore::new(EACH)))
            .clone()
            .try_acquire_owned()
            .map(Some)
    }
}

/// Slots for clients with a question in front of them.
type Asked = Pool<MAX_ASKED_PER_IP, MAX_ASKED>;
type PendingPool = Pool<MAX_PENDING_PER_IP, MAX_PENDING_CONNECTIONS>;

struct Pool<const EACH: usize, const ALL: usize> {
    slots: Arc<Semaphore>,
    addresses: Mutex<Addresses<EACH, ALL>>,
    connection_burst: u32,
}

impl Asked {
    /// `None` if there is nothing to ask.
    fn new(offers: Option<&Offers>, connection_burst: u32) -> Option<Arc<Self>> {
        offers?.asks().then(|| Self::shared(connection_burst))
    }
}

impl<const EACH: usize, const ALL: usize> Pool<EACH, ALL> {
    fn shared(connection_burst: u32) -> Arc<Self> {
        Arc::new(Self {
            slots: Arc::new(Semaphore::new(ALL)),
            addresses: Mutex::default(),
            connection_burst,
        })
    }

    /// A slot to hold instead of a pending one, unless the address or everyone
    /// together has too many.
    fn slot(&self, ip: IpAddr) -> Option<PendingConnection> {
        let global = self.slots.clone().try_acquire_owned().ok()?;
        let mut addresses = self.addresses.lock().expect("asked addresses poisoned");
        let address = addresses.acquire(ip, self.connection_burst).ok()?;
        Some(PendingConnection {
            _global: global,
            _address: address,
        })
    }
}

/// Session lookup slots, timeouts and play packet settings shared by all connections.
#[derive(Clone)]
struct Logins {
    failure: tokio::sync::watch::Receiver<bool>,
    improved_carts: bool,
    custom_transformers: bool,
    guest_payloads: bool,
    lookups: Arc<Semaphore>,
    keys: Option<Arc<RotatingKey>>,
    pending: Arc<PendingPool>,
    /// When no stock offer needs the question pool, create it on the first extension question.
    extension_questions: Arc<std::sync::OnceLock<Arc<Asked>>>,
    asked: Option<Arc<Asked>>,
    offers: Option<Arc<Offers>>,
    timeout: Duration,
    configuration: Duration,
    question: Duration,
    keep_alive: Duration,
}

struct RotatingKey {
    period: Duration,
    current: Mutex<Option<(Instant, Exchange)>>,
}

impl RotatingKey {
    fn new(seconds: u32) -> Option<Arc<Self>> {
        (seconds != 0).then(|| {
            Arc::new(Self {
                period: Duration::from_secs(seconds.into()),
                current: Mutex::default(),
            })
        })
    }

    fn acquire(&self) -> Result<Exchange, ring::error::Unspecified> {
        let mut slot = self.current.lock().expect("login key lock poisoned");
        if let Some((since, key)) = &*slot
            && since.elapsed() < self.period
        {
            return Ok(key.clone());
        }
        let key = Exchange::generate()?;
        *slot = Some((Instant::now(), key.clone()));
        Ok(key)
    }
}

#[cfg(test)]
impl Default for Logins {
    fn default() -> Self {
        Self {
            failure: tokio::sync::watch::channel(false).1,
            improved_carts: false,
            custom_transformers: false,
            guest_payloads: false,
            lookups: Arc::new(Semaphore::new(MAX_SESSION_LOOKUPS)),
            keys: None,
            pending: PendingPool::shared(8),
            extension_questions: Default::default(),
            asked: None,
            offers: None,
            timeout: LOGIN_TIMEOUT,
            configuration: CONFIG_TIMEOUT,
            question: QUESTION_TIMEOUT,
            keep_alive: KEEP_ALIVE_INTERVAL,
        }
    }
}

pub async fn serve(
    shared: Arc<Shared>,
    events: Sender<Event>,
    offers: Option<Arc<Offers>>,
    guest_payloads: bool,
    improved_carts: bool,
    custom_transformers: bool,
    failure: tokio::sync::watch::Receiver<bool>,
) -> io::Result<()> {
    let listener = TcpListener::bind(shared.config.bind).await?;
    info!("listening on {}", listener.local_addr()?);
    if shared.config.management.is_some() {
        shared
            .admin
            .read()
            .expect("admin lock poisoned")
            .notices
            .start();
    }

    let logins = Logins {
        failure,
        improved_carts,
        custom_transformers,
        guest_payloads,
        lookups: Arc::new(Semaphore::new(MAX_SESSION_LOOKUPS)),
        keys: if shared.config.online_mode {
            RotatingKey::new(shared.config.key_rotation_period_seconds)
        } else {
            None
        },
        pending: PendingPool::shared(shared.config.connection_burst),
        extension_questions: Default::default(),
        asked: Asked::new(offers.as_deref(), shared.config.connection_burst),
        offers,
        timeout: LOGIN_TIMEOUT,
        configuration: CONFIG_TIMEOUT,
        question: QUESTION_TIMEOUT,
        keep_alive: KEEP_ALIVE_INTERVAL,
    };

    let mut throttle = Throttle {
        ips: HashMap::new(),
        next_cleanup: Instant::now(),
        burst: shared.config.connection_burst,
    };
    loop {
        let (stream, peer) = match listener.accept().await {
            Ok(connection) => connection,
            Err(error) if error.kind() == io::ErrorKind::ConnectionAborted => continue,
            Err(error) => {
                warn!(%error, "could not accept a connection");
                tokio::time::sleep(Duration::from_millis(250)).await;
                continue;
            }
        };
        let ip = peer.ip().to_canonical();
        let Some(pending) = logins.pending.slot(ip) else {
            continue;
        };
        if !throttle.allow(ip, Instant::now()) {
            continue;
        }
        let id = NEXT_CONN.fetch_add(1, Ordering::Relaxed);
        let (shared, logins, events) = (shared.clone(), logins.clone(), events.clone());
        tokio::spawn(async move {
            let conn = Conn::new(stream, Some(pending));
            let peer = if shared.config.log_ips {
                peer.to_string()
            } else {
                "hidden".into()
            };
            match handle(conn, ip, id, shared, logins, events).await {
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
    max_frame: usize,
    /// Held until the player has loaded.
    pending: Option<PendingConnection>,
}

impl Conn {
    fn new(stream: TcpStream, pending: Option<PendingConnection>) -> Self {
        Self {
            stream,
            read_buf: BytesMut::new(),
            write_buf: BytesMut::new(),
            decoder: FrameDecoder::default(),
            encoder: FrameEncoder::default(),
            max_frame: MAX_FRAME_LEN,
            pending,
        }
    }

    /// What the client opened with, left in place for `read`.
    async fn first_bytes(&mut self) -> Result<&[u8], ConnError> {
        if self.read_buf.is_empty() && self.stream.read_buf(&mut self.read_buf).await? == 0 {
            return Err(ConnError::Closed);
        }
        Ok(&self.read_buf)
    }

    /// Reads the next packet body. Cancel safe.
    async fn read(&mut self) -> Result<Bytes, ConnError> {
        Ok(self.read_frame().await?.decode()?)
    }

    async fn read_frame(&mut self) -> Result<Frame, ConnError> {
        read_frame(
            &mut self.stream,
            &mut self.read_buf,
            &mut self.decoder,
            self.max_frame,
        )
        .await
    }

    /// Encrypts everything from here on, both ways.
    fn enable_encryption(&mut self, outbound: &StreamKey, inbound: &StreamKey) {
        self.encoder.enable_encryption(outbound);
        self.decoder.enable_encryption(inbound);
        // Bytes after the acknowledgement may already be in this read.
        self.decoder.decrypt(&mut self.read_buf);
    }

    fn queue<P: Clientbound>(&mut self, packet: &P) {
        self.queue_encoded(&encode(packet));
    }

    fn queue_encoded(&mut self, packet: &Bytes) {
        self.encoder.encode(packet, &mut self.write_buf);
    }

    async fn flush(&mut self) -> io::Result<()> {
        self.stream.write_all_buf(&mut self.write_buf).await
    }

    async fn send<P: Clientbound>(&mut self, packet: &P) -> io::Result<()> {
        self.queue(packet);
        self.flush().await
    }
}

async fn read_frame(
    stream: &mut (impl AsyncReadExt + Unpin),
    buf: &mut BytesMut,
    decoder: &mut FrameDecoder,
    max_frame: usize,
) -> Result<Frame, ConnError> {
    loop {
        if let Some(frame) = decoder.take_frame(buf, max_frame)? {
            if buf.len() < READ_CHUNK && frame.body_len() > 64 * 1024 {
                *buf = BytesMut::from(&buf[..]);
            }
            return Ok(frame);
        }
        let start = buf.len();
        buf.reserve(READ_CHUNK);
        let read = (&mut *stream).take(READ_CHUNK as u64).read_buf(buf).await?;
        if read == 0 {
            return if buf.is_empty() {
                Err(ConnError::Closed)
            } else {
                Err(DecodeError::UnexpectedEnd.into())
            };
        }
        decoder.decrypt(&mut buf[start..]);
    }
}

async fn handle(
    mut conn: Conn,
    peer_ip: IpAddr,
    id: ConnId,
    shared: Arc<Shared>,
    logins: Logins,
    events: Sender<Event>,
) -> Result<(), ConnError> {
    conn.stream.set_nodelay(true)?;
    match before_play(&mut conn, peer_ip, &shared, &logins).await? {
        Some(profile) => play(conn, peer_ip, id, profile, events, logins, &shared).await,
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
    /// The reload the client's tags came from.
    tables: u32,
}

/// The last _id in the hostname query wins. An invalid escape anywhere
/// invalidates the query, even in a field the server does not otherwise use.
fn allows_connection(allowed: &str, host: &str) -> bool {
    if allowed.is_empty() {
        return true;
    }
    let Some((_, query)) = host.split_once('?') else {
        return false;
    };
    if query.split('%').skip(1).any(|part| {
        !part
            .as_bytes()
            .first_chunk::<2>()
            .is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit))
    }) {
        return false;
    }
    form_urlencoded::parse(query.as_bytes())
        .filter_map(|(key, value)| (key == "_id").then_some(value))
        .last()
        .is_some_and(|id| !id.is_empty() && allowed.split(',').any(|entry| entry.trim() == id))
}

/// Runs the phases before play. `None` means the connection was only a
/// server list ping.
async fn before_play(
    conn: &mut Conn,
    peer_ip: IpAddr,
    shared: &Shared,
    logins: &Logins,
) -> Result<Option<Profile>, ConnError> {
    // A 1,024-unit hostname can take three bytes per unit, plus the other fields.
    conn.max_frame = 3_100;
    let opening = async {
        // Left unanswered as in vanilla, an old ping waits for its timeout.
        if shared.config.legacy_status
            && shared.config.status_replies.get()
            && let Some(detailed) = status::old_ping(conn.first_bytes().await?)
        {
            if shared.config.allowed_connection_ids.is_empty() {
                conn.stream
                    .write_all(&status::old_reply(detailed, shared))
                    .await?;
            }
            return Ok(None);
        }
        conn.read().await.map(Some)
    };
    let opening = tokio::time::timeout(HANDSHAKE_TIMEOUT, opening).await;
    let Some(body) = opening.map_err(|_| ConnError::TimedOut)?? else {
        return Ok(None);
    };
    let intention = Intention::decode(&body)?;
    if !allows_connection(&shared.config.allowed_connection_ids, &intention.host) {
        return Ok(None);
    }
    // Leave room for a 5,120-byte cookie and its identifier even when
    // refusing an unsolicited response before login acknowledgement.
    conn.max_frame = 6 * 1024;
    match intention.intent {
        Intent::Status if !shared.config.status_replies.get() => Ok(None),
        Intent::Status => {
            conn.max_frame = 16;
            tokio::time::timeout(STATUS_TIMEOUT, status::reply(conn, shared))
                .await
                .map_err(|_| ConnError::TimedOut)?
                .map(|()| None)
        }
        Intent::Transfer if !shared.config.accepts_transfers.get() => {
            let reason = translated("multiplayer.disconnect.transfers_disabled");
            let _ = tokio::time::timeout(DISCONNECT_TIMEOUT, refuse_login(conn, &reason)).await;
            Err(ConnError::Refused("transfer".into()))
        }
        // A player sent here by another server logs in like any other.
        Intent::Login | Intent::Transfer => {
            let protocol = intention.protocol_version;
            if protocol != PROTOCOL_VERSION {
                // Vanilla's cut-off for clients too old to understand "incompatible".
                let key = if protocol < 754 {
                    "multiplayer.disconnect.outdated_client"
                } else {
                    "multiplayer.disconnect.incompatible"
                };
                let reason = serde_json::json!({ "translate": key, "with": [VERSION_NAME] });
                let reason = reason.to_string();
                let _ = tokio::time::timeout(DISCONNECT_TIMEOUT, refuse_login(conn, &reason)).await;
                return Err(ConnError::Refused(format!("protocol {protocol}")));
            }
            // The login timer includes the session lookup and the acknowledgement.
            let deadline = Instant::now() + logins.timeout;
            let login =
                tokio::time::timeout_at(deadline, login(conn, peer_ip, shared, logins, deadline));
            let mut profile = match login.await {
                Ok(Ok(profile)) => profile,
                Ok(Err(error)) => {
                    if let ConnError::Decode(_) | ConnError::Frame(_) = error {
                        let reason = serde_json::json!({ "text": error.to_string() }).to_string();
                        let _ =
                            tokio::time::timeout(DISCONNECT_TIMEOUT, refuse_login(conn, &reason))
                                .await;
                    }
                    return Err(error);
                }
                Err(_) => {
                    let reason = translated("multiplayer.disconnect.slow_login");
                    let _ =
                        tokio::time::timeout(DISCONNECT_TIMEOUT, refuse_login(conn, &reason)).await;
                    return Err(ConnError::TimedOut);
                }
            };
            conn.max_frame = MAX_FRAME_LEN;
            profile.client = match configure(conn, peer_ip, logins, &profile.name).await {
                Ok((settings, tables)) => {
                    profile.tables = tables;
                    settings
                }
                Err(error) => {
                    if let Some(reason) = error.reason() {
                        let _ = tokio::time::timeout(
                            DISCONNECT_TIMEOUT,
                            conn.send(&config::Disconnect(&reason)),
                        )
                        .await;
                    }
                    return Err(error);
                }
            };
            Ok(Some(profile))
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

    let (uuid, properties) = if shared.config.online_mode {
        let joined = authenticate(conn, peer_ip, shared, logins, &name, deadline).await?;
        (joined.uuid, joined.properties)
    } else {
        (offline_uuid(&name), Vec::new())
    };

    // The game asks again when the player joins, which can be minutes later.
    let online = shared.online.load(Ordering::Relaxed);
    if let Err(reason_json) = shared.admit(uuid, peer_ip, online) {
        refuse_login(conn, &reason_json).await?;
        return Err(ConnError::Refused("not admitted".into()));
    }

    let threshold = shared.config.compression_threshold;
    let mut options = 0;
    if let Some(threshold) = threshold {
        conn.send(&login::SetupCompression {
            threshold: threshold as i32,
        })
        .await?;
        options |= login::ENABLE_COMPRESSION;
    }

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
        options,
    })
    .await?;
    match login::Serverbound::decode(&conn.read().await?)? {
        login::Serverbound::LoginAcknowledged => {
            if let Some(threshold) = threshold {
                conn.encoder.enable_compression(threshold);
                conn.decoder.enable_compression(threshold);
            }
            Ok(Profile {
                uuid,
                name,
                properties,
                // Configuration fills these in.
                client: ClientInformation::default(),
                tables: 0,
            })
        }
        other => Err(unexpected(conn, other).await),
    }
}

/// Verifies the key exchange and session before asking the client to encrypt.
async fn authenticate(
    conn: &mut Conn,
    peer_ip: IpAddr,
    shared: &Shared,
    logins: &Logins,
    name: &str,
    deadline: Instant,
) -> Result<auth::Joined, ConnError> {
    let exchange = logins
        .keys
        .as_deref()
        .map_or_else(Exchange::generate, RotatingKey::acquire)
        .map_err(|_| io::Error::other("generating X25519 key"))?;
    let salt = getrandom::u64().map_err(io::Error::other)? as i64;
    let server_key = exchange.public;
    conn.send(&login::KeyRequest {
        salt,
        server_id: SERVER_ID,
        public_key: &server_key,
        should_authenticate: true,
    })
    .await?;

    let (client_key, integrity) = match login::Serverbound::decode(&conn.read().await?)? {
        login::Serverbound::Key {
            public_key,
            integrity,
        } => (public_key, integrity),
        other => return Err(unexpected(conn, other).await),
    };
    let transcript = Transcript {
        salt,
        client_name: name,
        server_key: &server_key,
        client_key: &client_key,
    };
    let Ok(keys) = exchange.agree(&client_key, &transcript).and_then(|keys| {
        transcript.verify(&keys, &integrity)?;
        Ok(keys)
    }) else {
        return Err(internal_error(conn, ILLEGAL_STATE, "Protocol error").await);
    };
    let (outbound, inbound) = keys.streams(&integrity);
    let digest = keys.auth_digest;

    let (url, player) = (shared.config.session_server.clone(), name.to_owned());
    let address = shared.config.prevent_proxy_connections.then_some(peer_ip);
    let lookups = logins.lookups.clone();
    let lookup = async move {
        let permit = lookups.acquire_owned().await.expect("never closed");
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            auth::has_joined(&url, &player, &digest, address, deadline.into_std())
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
            conn.send(&login::ApplyOptions(login::ENABLE_ENCRYPTION))
                .await?;
            match login::Serverbound::decode(&conn.read().await?)? {
                login::Serverbound::OptionsApplied => conn.enable_encryption(&outbound, &inbound),
                other => return Err(unexpected(conn, other).await),
            }
            info!("Authenticated {name} with UUID {}", joined.uuid);
            let admin = shared.admin.read();
            admin.expect("admin lock poisoned").notices.activity();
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
        login::Serverbound::OptionsApplied => "Unexpected acknowledgement packet",
        login::Serverbound::LoginAcknowledged => "Unexpected login acknowledgement packet",
        login::Serverbound::Other(login_ids::CUSTOM_QUERY_ANSWER | login_ids::COOKIE_RESPONSE) => {
            let reason = translated("multiplayer.disconnect.unexpected_query_response");
            if let Err(error) = refuse_login(conn, &reason).await {
                return error.into();
            }
            return ConnError::Refused("unexpected query response".into());
        }
        login::Serverbound::Other(id) => {
            return internal_error(conn, ILLEGAL_STATE, &format!("unknown login packet {id}"))
                .await;
        }
    };
    internal_error(conn, ILLEGAL_STATE, message).await
}

/// Offers vanilla's data pack, sends registries (in full if the client lacks
/// the pack) and tags, and asks what the operator wants asked. Returns the
/// client's settings and which reload the tags came from.
async fn configure(
    conn: &mut Conn,
    ip: IpAddr,
    logins: &Logins,
    name: &str,
) -> Result<(ClientInformation, u32), ConnError> {
    let offers = logins.offers.as_deref();
    let mut client = Configuring::new(conn, ip, logins);
    within(client.deadline, client.sync_registries(logins)).await?;
    if let Some(offers) = offers {
        if let Some(conduct) = client.conduct {
            client.ask(conduct, Step::CodeOfConduct, logins).await?;
        }
        if let Some(pack) = &offers.pack {
            let answered = client.ask(&pack.packet, Step::ResourcePack, logins).await;
            if let Err(ConnError::Kicked(PACK_DECLINED)) = answered {
                info!("{name} declined the required resource pack");
            }
            answered?;
        }
    }
    within(client.deadline, async {
        client.conn.send(&config::FinishConfiguration).await?;
        client.wait(Step::Finish).await
    })
    .await?;
    Ok((client.settings, client.tables))
}

async fn within<T>(
    deadline: Instant,
    work: impl Future<Output = Result<T, ConnError>>,
) -> Result<T, ConnError> {
    let result = tokio::time::timeout_at(deadline, work).await;
    result.unwrap_or(Err(ConnError::TimedOut))
}

/// What the server is waiting for the client to acknowledge or answer.
#[derive(Clone, Copy)]
enum Step {
    Extensions,
    KnownPacks,
    CodeOfConduct,
    ResourcePack,
    Finish,
}

/// Vanilla accepts an answer with any id on initial login. During a
/// visit, a different id may belong to an extension's own question.
enum StockPack {
    Login,
    Visit(Option<Uuid>),
}

/// A client on its way from login to play, with what is left of its budget.
struct Configuring<'a> {
    conn: &'a mut Conn,
    requests: Option<&'a mut Requests>,
    stock: StockPack,
    ip: IpAddr,
    offers: Option<&'a Offers>,
    settings: ClientInformation,
    /// The code of conduct in the client's language, if there is one to accept.
    conduct: Option<&'a Bytes>,
    knows_core_pack: bool,
    /// The reload the client's tags came from.
    tables: u32,
    /// When the time for everything but questions runs out.
    deadline: Instant,
    /// Whether it holds one of the slots for clients with a question.
    asked: bool,
    packets_left: usize,
    bytes_left: usize,
    keep_alive: Option<i64>,
}

impl<'a> Configuring<'a> {
    fn new(conn: &'a mut Conn, ip: IpAddr, logins: &'a Logins) -> Self {
        let offers = logins.offers.as_deref();
        Self {
            conn,
            requests: None,
            stock: StockPack::Login,
            ip,
            offers,
            settings: ClientInformation::default(),
            conduct: offers.and_then(|offers| offers.conduct("")),
            knows_core_pack: false,
            tables: 0,
            deadline: Instant::now() + logins.configuration,
            asked: false,
            packets_left: MAX_CONFIG_PACKETS,
            bytes_left: MAX_UNCOMPRESSED_LEN,
            keep_alive: None,
        }
    }

    /// Leaves the registries queued for whatever comes next to flush.
    async fn sync_registries(&mut self, logins: &Logins) -> Result<(), ConnError> {
        let core = KnownPack::vanilla_core();
        self.conn.queue(&config::Brand("glowberry"));
        if let Some(links) = self.offers.and_then(|offers| offers.links.as_ref()) {
            self.conn.queue_encoded(links);
        }
        self.conn
            .queue(&config::UpdateEnabledFeatures(if logins.improved_carts {
                &["minecraft:vanilla", "minecraft:minecart_improvements"]
            } else {
                &["minecraft:vanilla"]
            }));
        self.conn
            .queue(&config::SelectKnownPacks(std::slice::from_ref(&core)));
        self.conn.flush().await?;

        self.wait(Step::KnownPacks).await?;
        for registry in SyncedRegistry::all() {
            self.conn.queue(&config::RegistryData {
                registry,
                with_contents: !self.knows_core_pack
                    || (logins.custom_transformers
                        && registry.name == glowberry_data::transform::KEY),
            });
        }
        // Counted first, so a reload in between is noticed.
        self.tables = glowberry_data::swaps();
        self.conn.queue(&config::UpdateTags);
        Ok(())
    }

    /// Puts a question to whoever is at the other end and waits for the answer.
    /// The client has to stay in touch meanwhile, as in play.
    async fn ask(
        &mut self,
        question: &Bytes,
        step: Step,
        logins: &Logins,
    ) -> Result<(), ConnError> {
        let pool = logins.asked.as_ref().unwrap_or_else(|| {
            logins
                .extension_questions
                .get_or_init(|| Asked::shared(logins.pending.connection_burst))
        });
        if !self.asked
            && let Some(slot) = pool.slot(self.ip)
        {
            self.conn.pending = Some(slot);
            self.asked = true;
        }
        self.conn.max_frame = ASKED_FRAME;
        self.conn.queue_encoded(question);
        within(self.deadline, async { Ok(self.conn.flush().await?) }).await?;
        // The registries went through here. Don't hold on to that much.
        self.conn.write_buf = BytesMut::new();

        let asked = Instant::now();
        let give_up = asked + logins.question;
        for id in 0.. {
            let next_check = give_up.min(Instant::now() + logins.keep_alive);
            if let Ok(answer) = tokio::time::timeout_at(next_check, self.wait(step)).await {
                answer?;
                break;
            }
            if self.keep_alive.is_some() || next_check == give_up {
                return Err(ConnError::Kicked(TIMED_OUT));
            }
            self.keep_alive = Some(id);
            let check = config::KeepAlive(id);
            let sent = async { Ok(self.conn.send(&check).await?) };
            within(give_up.min(Instant::now() + WRITE_TIMEOUT), sent).await?;
        }
        self.deadline += asked.elapsed();
        Ok(())
    }

    /// Reads until the client completes `step`. Completing any other is an
    /// error, as is declining a required pack at any time. Cancel safe.
    async fn wait(&mut self, step: Step) -> Result<(), ConnError> {
        use config::Serverbound as Packet;
        loop {
            let frame = self.conn.read_frame().await?;
            self.packets_left = (self.packets_left.checked_sub(1)).ok_or(ConnError::RateLimited)?;
            self.bytes_left =
                (self.bytes_left.checked_sub(frame.body_len())).ok_or(ConnError::RateLimited)?;
            let body = frame.decode()?;
            match (step, Packet::decode(&body)?) {
                (_, Packet::ResourcePack(PackAnswer { id, status: 1 }))
                    if match self.stock {
                        StockPack::Login => self.offers.is_some_and(Offers::pack_required),
                        StockPack::Visit(required) => required == Some(id),
                    } =>
                {
                    return Err(ConnError::Kicked(PACK_DECLINED));
                }
                // A late refusal of the removed stock pack is harmless.
                // A new offer with the same id still needs its answer.
                (_, Packet::ResourcePack(PackAnswer { id, status: 1 }))
                    if matches!(self.stock, StockPack::Visit(None))
                        && self
                            .offers
                            .and_then(|o| o.pack.as_ref())
                            .is_some_and(|p| p.required && p.id == id)
                        && !self.requests.as_ref().is_some_and(|r| r.expects_pack(id)) => {}
                (Step::KnownPacks, Packet::SelectKnownPacks(packs)) => {
                    self.knows_core_pack = packs.contains(&KnownPack::vanilla_core());
                    return Ok(());
                }
                (Step::CodeOfConduct, Packet::AcceptCodeOfConduct)
                | (Step::Finish, Packet::FinishConfiguration) => return Ok(()),
                (Step::ResourcePack, Packet::ResourcePack(answer)) if answer.finished() => {
                    return Ok(());
                }
                (
                    Step::Extensions,
                    packet @ (Packet::ResourcePack(_) | Packet::CookieResponse(_)),
                ) => {
                    let requests = self.requests.as_mut().expect("extension questions");
                    let reply = match packet {
                        Packet::ResourcePack(answer) => {
                            if answer.finished() && !requests.expects_pack(answer.id) {
                                return Err(ConnError::Kicked(PACKET_ERROR));
                            }
                            Reply::Pack(answer)
                        }
                        Packet::CookieResponse(cookie) => Reply::Cookie(cookie),
                        _ => unreachable!(),
                    };
                    requests.answer(reply).map_err(ConnError::Kicked)?;
                    if !requests.waiting() {
                        return Ok(());
                    }
                }
                (
                    _,
                    Packet::ResourcePack(PackAnswer { status: 3 | 4, .. })
                    | Packet::ModList
                    | Packet::Other(_),
                ) => {}
                (_, Packet::CookieResponse(_)) => return Err(ConnError::Kicked(UNEXPECTED_COOKIE)),
                (_, Packet::KeepAlive(id)) => {
                    if self.keep_alive.take_if(|sent| *sent == id).is_none() {
                        return Err(ConnError::Kicked(TIMED_OUT));
                    }
                    self.packets_left += 1;
                }
                (_, Packet::ClientInformation(settings, language)) => {
                    self.settings = settings;
                    self.conduct = self.offers.and_then(|offers| offers.conduct(language));
                }
                _ => return Err(ConnError::Kicked(PACKET_ERROR)),
            }
        }
    }
}

/// Hands the player to the game thread and pumps packets both ways until
/// either side hangs up.
async fn play(
    mut conn: Conn,
    peer_ip: IpAddr,
    mut id: ConnId,
    mut profile: Profile,
    events: Sender<Event>,
    mut logins: Logins,
    shared: &Shared,
) -> Result<(), ConnError> {
    let mut returning = None;
    loop {
        let (mut reader, mut writer) = conn.stream.split();
        let (mut out, queue) = queue::play_channel();
        out.pending = conn.pending.take();
        out.returning = returning.take();
        if let Some(visit) = &out.returning {
            out.required_pack = visit.required_pack;
            out.enable_replies();
        } else {
            out.required_pack = logins
                .offers
                .as_ref()
                .and_then(|o| o.pack.as_ref())
                .filter(|pack| pack.required)
                .map(|pack| pack.id);
        }
        let pack_required = out.required_pack.is_some();
        out.tables = profile.tables;

        let ip = if shared.config.log_ips {
            peer_ip.to_string()
        } else {
            "hidden".into()
        };
        info!(name = %profile.name, uuid = %profile.uuid, ip, "joined");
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
            return Ok(());
        }

        let handling = PlayHandling {
            guest_payloads: logins.guest_payloads,
            pack_required,
            rate_limit: shared.config.rate_limit,
        };
        let compressed = shared.config.compression_threshold.is_some();
        let (result, drained) = tokio::select! {
            Ok(()) = logins.failure.changed() => (Ok(()), false),
            result = read_play(&mut reader, &mut conn.read_buf, &mut conn.decoder, id, &events, &queue, handling) => (result, false),
            result = write_play(&mut writer, &mut conn.write_buf, &mut conn.encoder, &queue, compressed) => (result, true),
        };
        // Only a fully drained writer can yield a visit. Never switch phases
        // after a partial write or a failed connection.
        if drained
            && result.is_ok()
            && !*logins.failure.borrow()
            && let Some(mut visit) = queue.visit()
        {
            drop(queue);
            let mut failure = logins.failure.clone();
            let settings = tokio::select! {
                Ok(()) = failure.changed() => return Ok(()),
                result = Box::pin(revisit(&mut conn, peer_ip, &logins, &mut visit)) => match result {
                    Ok(settings) => settings,
                    Err(error) => {
                        let _ = events.send(Event::ConfigurationFailed {uuid: profile.uuid,visit});
                        return Err(error);
                    }
                },
            };
            profile.client = settings.0;
            profile.tables = settings.1;
            profile.name = std::mem::take(&mut visit.name);
            profile.properties = std::mem::take(&mut visit.properties);
            returning = Some(visit);
            id = NEXT_CONN.fetch_add(1, Ordering::Relaxed);
            continue;
        }
        drop(queue);
        let _ = events.send(Event::Leave { conn: id });
        let reason = if *logins.failure.borrow() {
            Some(Text::plain("Internal server error"))
        } else {
            result.as_ref().err().and_then(ConnError::reason)
        };
        if let Some(reason) = reason {
            // A cancelled write may have put a prefix on the wire. Finish it
            // before sending the reason, or close if the socket stays blocked.
            conn.encoder
                .encode(&encode(&play::Disconnect(&reason)), &mut conn.write_buf);
            let _ = tokio::time::timeout(
                DISCONNECT_TIMEOUT,
                writer.write_all_buf(&mut conn.write_buf),
            )
            .await;
        }
        // Closing with unread movement packets resets TCP and can discard the
        // disconnect reason. Send FIN first and briefly drain in-flight input.
        if result.is_ok() && writer.shutdown().await.is_ok() {
            let _ = tokio::time::timeout(DISCONNECT_TIMEOUT, async {
                let mut buf = [0; 1024];
                while let Ok(1..) = reader.read(&mut buf).await {}
            })
            .await;
        }
        return result;
    }
}

async fn write_play(
    writer: &mut (impl AsyncWriteExt + Unpin),
    buf: &mut BytesMut,
    encoder: &mut FrameEncoder,
    queue: &queue::OutboundReceiver,
    compressed: bool,
) -> Result<(), ConnError> {
    let mut next = tokio::time::timeout(CONFIG_TIMEOUT, queue.recv())
        .await
        .map_err(|_| ConnError::TimedOut)??;
    let mut release = false;
    while let Some(body) = next {
        body.encode(encoder, buf);
        // Batch whatever else is already queued into the same write.
        while buf.len() < 64 * 1024 {
            let Some(body) = queue.pop_packet()? else {
                break;
            };
            body.encode(encoder, buf);
        }
        // write_buf hides consumed capacity. Remember a large allocation
        // even when the next batch fits in its small remaining tail.
        release |= compressed && buf.capacity() > 128;
        while !buf.is_empty() {
            let written = tokio::time::timeout(WRITE_TIMEOUT, writer.write_buf(buf))
                .await
                .map_err(|_| ConnError::TimedOut)??;
            if written == 0 {
                return Err(io::Error::from(io::ErrorKind::WriteZero).into());
            }
            queue.wrote()?;
        }
        if release {
            next = queue.pop_packet()?;
            if next.is_some() {
                continue;
            }
        }
        // Uncompressed chunks benefit from reusing storage across bursts.
        if release || buf.capacity() > 64 * 1024 {
            *buf = BytesMut::new();
            release = false;
        }
        next = queue.recv().await?;
    }
    Ok(())
}

/// Counts packets for `rate-limit`. As in vanilla a second's count moves the
/// average by a quarter, so a short burst can go over the limit.
struct RateLimit {
    limit: u32,
    second_ends: Instant,
    count: u32,
    average: f32,
}

impl RateLimit {
    const SECOND: Duration = Duration::from_secs(1);

    /// `None` without a limit.
    fn new(limit: u32, now: Instant) -> Option<Self> {
        (limit > 0).then(|| Self {
            limit,
            second_ends: now + Self::SECOND,
            count: 0,
            average: 0.,
        })
    }

    /// Counts a packet. The average is the error once it is over the limit.
    fn count(&mut self, now: Instant) -> Result<(), f32> {
        while now >= self.second_ends {
            self.average = self.average * 0.75 + self.count as f32 * 0.25;
            self.count = 0;
            if self.average > self.limit as f32 {
                return Err(self.average);
            }
            if self.average < 0.01 {
                // Nothing left of what was sent before a silence.
                self.average = 0.;
                self.second_ends = now;
            }
            self.second_ends += Self::SECOND;
        }
        self.count += 1;
        Ok(())
    }
}

/// What the connection task does with packets the game may not need.
#[derive(Clone, Copy)]
struct PlayHandling {
    guest_payloads: bool,
    pack_required: bool,
    rate_limit: u32,
}

async fn read_play(
    reader: &mut (impl AsyncReadExt + Unpin),
    buf: &mut BytesMut,
    decoder: &mut FrameDecoder,
    id: ConnId,
    events: &Sender<Event>,
    queue: &queue::OutboundReceiver,
    handling: PlayHandling,
) -> Result<(), ConnError> {
    let mut packets = Instant::now();
    let mut bytes = packets;
    let mut completions = packets;
    let mut queries = packets;
    let mut overloaded_since = None;
    let mut limit = RateLimit::new(handling.rate_limit, packets);
    let packet_burst = PACKET_COST * PACKET_BURST;
    let byte_burst = Duration::from_nanos(BYTE_COST_NS * MAX_UNCOMPRESSED_LEN as u64);
    loop {
        let frame = read_frame(reader, buf, decoder, MAX_FRAME_LEN).await?;
        let now = Instant::now();
        if let Some(Err(rate)) = limit.as_mut().map(|limit| limit.count(now)) {
            warn!("a player went over rate-limit with {rate} packets a second");
            return Err(ConnError::Kicked(EXCEEDED_RATE));
        }
        let body_len = frame.body_len();
        let byte_cost = Duration::from_nanos(BYTE_COST_NS * body_len as u64);
        let packet_debt = packets.saturating_duration_since(now);
        let byte_debt = bytes.saturating_duration_since(now);
        if packet_debt <= packet_burst / 2 && byte_debt <= byte_burst / 2 {
            overloaded_since = None;
        }
        let wait = (packet_debt + PACKET_COST)
            .saturating_sub(packet_burst)
            .max((byte_debt + byte_cost).saturating_sub(byte_burst));
        if !wait.is_zero() {
            if now - *overloaded_since.get_or_insert(now) >= PLAY_RATE_GRACE {
                return Err(ConnError::RateLimited);
            }
            // Leave the rest of the burst in the socket while the writer
            // continues independently.
            tokio::time::sleep(wait).await;
        }
        let now = Instant::now();
        packets = packets.max(now) + PACKET_COST;
        bytes = bytes.max(now) + byte_cost;

        let permit = queue.admit_packet(body_len).await;
        let packet = play::Serverbound::decode_play(&frame.decode()?, handling.guest_payloads)?;
        match packet {
            play::Serverbound::ResourcePack(PackAnswer { status: 1, .. })
                if handling.pack_required && !queue.replies() =>
            {
                return Err(ConnError::Kicked(PACK_DECLINED));
            }
            play::Serverbound::CookieResponse(_) if !queue.replies() => {
                return Err(ConnError::Kicked(UNEXPECTED_COOKIE));
            }
            play::Serverbound::Other(
                glowberry_data::packets::play::serverbound::CONFIGURATION_ACKNOWLEDGED,
            ) => {
                return Err(ConnError::UnexpectedConfiguration);
            }
            play::Serverbound::ResourcePack(_) if !queue.replies() => continue,
            play::Serverbound::Other(_) | play::Serverbound::ModList => continue,
            _ => {}
        }
        let allowed = match &packet {
            play::Serverbound::TagQuery { .. } => {
                charge(&mut queries, now, QUERY_COST, QUERY_BURST)
            }
            play::Serverbound::CommandSuggestion { .. } => {
                charge(&mut completions, now, COMPLETION_COST, COMPLETION_BURST)
            }
            _ => true,
        };
        if !allowed {
            return Err(ConnError::RateLimited);
        }

        if events
            .send(Event::Packet {
                conn: id,
                packet,
                permit,
            })
            .is_err()
        {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    mod configuration;
    mod panic;
    mod status;
    use crate::world::wait::{HANG, skip};
    use std::{
        io::{BufRead, BufReader, Write},
        sync::atomic::AtomicUsize,
        thread,
    };

    use bytes::BufMut;
    use glowberry_data::packets::{
        configuration::serverbound as config_ids,
        handshake::serverbound as handshake_ids,
        login::{clientbound, serverbound},
    };
    use glowberry_protocol::{Reader, WriteExt};

    use super::*;
    use crate::config::Config;

    const NOTCH: Uuid = Uuid::from_u128(0x069a79f4_44e9_4726_a5be_fca90e38aaf5);
    /// Where nothing listens: a login that gets this far fails the test.
    const NOWHERE: &str = "http://127.0.0.1:9";

    fn shared(session_server: &str) -> Shared {
        Shared {
            config: Config {
                session_server: session_server.into(),
                ..Config::default()
            },
            online: AtomicUsize::new(0),
            listed: Default::default(),
            icon: None,
            session_id: Uuid::nil(),
            admin: std::sync::RwLock::new(
                crate::admin::AdminLists::load(
                    std::env::temp_dir().join("glowberry-net-test-empty"),
                    false,
                )
                .unwrap(),
            ),
            shutdown: tokio::sync::Notify::new(),
        }
    }

    fn offline() -> Shared {
        Shared {
            config: Config {
                online_mode: false,
                ..Config::default()
            },
            ..shared(NOWHERE)
        }
    }

    fn logins(lookups: usize, timeout: Duration) -> Logins {
        Logins {
            lookups: Arc::new(Semaphore::new(lookups)),
            timeout,
            ..Logins::default()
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

    #[test]
    fn service_authorities_only_accept_player_certificate_keys() {
        let (url, server) = fake_session_server(
            200,
            r#"{"profilePropertyKeys":[{"publicKey":"Ag=="}],"playerCertificateKeys":[{"publicKey":"AQ=="}]}"#,
        );
        assert_eq!(crate::auth::certificate_keys(&url), Some(vec![vec![1]]));
        assert_eq!(server.join().unwrap(), "GET / HTTP/1.1");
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

        async fn compression_threshold(&mut self) -> usize {
            let (id, payload) = self.recv().await;
            assert_eq!(id, clientbound::SETUP_COMPRESSION);
            Reader::new(&payload).varint().unwrap() as usize
        }

        fn select_core_pack(&mut self) {
            let core = KnownPack::vanilla_core();
            self.send(config_ids::SELECT_KNOWN_PACKS, |out| {
                out.put_varint(1);
                out.put_string(&core.namespace);
                out.put_string(&core.id);
                out.put_string(&core.version);
            });
        }

        /// The acknowledgement and the first compressed packet can share a single write.
        fn acknowledge_login(&mut self, threshold: usize) {
            self.send(serverbound::LOGIN_ACKNOWLEDGED, |_| {});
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
            let mut conn = Conn::new(server, None);
            before_play(&mut conn, peer.ip(), &shared, &logins).await
        });
        let client = Client {
            conn: Conn::new(client, None),
        };
        (client, server)
    }

    /// Answers the key request but leaves the stream clear until the server asks to encrypt.
    async fn handshake(client: &mut Client, tamper: bool) -> (StreamKey, StreamKey, String) {
        client.begin(PROTOCOL_VERSION, 2, "alice").await;
        let (id, payload) = client.recv().await;
        assert_eq!(id, clientbound::KEY);
        let mut r = Reader::new(&payload);
        let salt = r.i64().unwrap();
        assert_eq!(r.string(20).unwrap(), "server");
        let len = r.varint().unwrap() as usize;
        let server_key = r.bytes(len).unwrap().try_into().unwrap();
        assert!(r.bool().unwrap(), "should authenticate");
        assert_eq!(r.remaining(), 0);

        let exchange = Exchange::generate().unwrap();
        let client_key = exchange.public;
        let transcript = Transcript {
            salt,
            client_name: "alice",
            server_key: &server_key,
            client_key: &client_key,
        };
        let keys = exchange.agree(&server_key, &transcript).unwrap();
        let mut signature = transcript.sign(&keys);
        let (inbound, outbound) = keys.streams(&signature);
        if tamper {
            signature[0] ^= 1;
        }
        client.send(serverbound::KEY, |out| {
            out.put_varint(client_key.len() as i32);
            out.put_slice(&client_key);
            out.put_slice(&signature);
        });
        client.flush().await;
        (outbound, inbound, keys.auth_digest)
    }

    async fn accept_encryption(client: &mut Client, outbound: &StreamKey, inbound: &StreamKey) {
        let (id, options) = client.recv().await;
        assert_eq!(id, clientbound::APPLY_OPTIONS);
        assert_eq!(options[..], [1]);
        client.send(serverbound::OPTIONS_APPLIED, |_| {});
        client.flush().await;
        client.conn.enable_encryption(outbound, inbound);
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

    #[test]
    fn connection_ids_are_case_sensitive_and_optional_only_without_a_list() {
        assert!(allows_connection("", "host?_id=demo&x=%"));
        for host in ["host", "host?id=demo", "host?_id=Demo", "host?_id="] {
            assert!(!allows_connection("demo", host), "{host}");
        }
    }

    #[test]
    fn connection_ids_use_the_last_decoded_value_and_check_the_whole_query() {
        let allowed = "demo, a b,abc:123";
        for query in ["_id=a+b", "_id=abc%3A123", "%5fid=demo", "_id=bad&_id=demo"] {
            assert!(
                allows_connection(allowed, &format!("host?{query}")),
                "{query}"
            );
        }
        assert!(!allows_connection(allowed, "host?_id=demo&_id=bad"));
        assert!(!allows_connection(allowed, "host?_id=demo&x=%"));
    }

    #[tokio::test(start_paused = true)]
    async fn login_keys_rotate_without_invalidating_an_outstanding_challenge() {
        let keys = RotatingKey::new(Config::default().key_rotation_period_seconds).unwrap();
        let first = keys.acquire().unwrap();
        tokio::time::advance(Duration::from_secs(59)).await;
        assert_eq!(keys.acquire().unwrap().public, first.public);
        tokio::time::advance(Duration::from_secs(1)).await;
        assert_ne!(keys.acquire().unwrap().public, first.public);
        assert!(RotatingKey::new(0).is_none());

        let client = Exchange::generate().unwrap();
        let server_key = first.public;
        let client_key = client.public;
        let transcript = Transcript {
            salt: 42,
            client_name: "alice",
            server_key: &server_key,
            client_key: &client_key,
        };
        let server = first.agree(&client_key, &transcript).unwrap();
        let client = client.agree(&server_key, &transcript).unwrap();
        assert_eq!(server.auth_digest, client.auth_digest);
    }

    #[tokio::test]
    async fn online_login_encrypts_and_uses_the_session_profile() {
        let (url, session_server) = fake_session_server(
            200,
            r#"{"id":"069a79f444e94726a5befca90e38aaf5","name":"alice","properties":[{"name":"textures","value":"e30=","signature":"c2ln"}]}"#,
        );
        let (mut client, server) = start(shared(&url), Logins::default()).await;
        let (outbound, inbound, hash) = handshake(&mut client, false).await;
        accept_encryption(&mut client, &outbound, &inbound).await;

        // Vanilla sends compression only after the session check, encrypted.
        let threshold = client.compression_threshold().await;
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
        assert_eq!(r.uuid().unwrap(), Uuid::nil());
        assert_eq!(r.u8().unwrap(), 2);
        assert_eq!(r.remaining(), 0);

        client.acknowledge_login(threshold);
        client.select_core_pack();
        client.send(config_ids::FINISH_CONFIGURATION, |_| {});
        client.flush().await;
        let profile = server.await.unwrap().unwrap().unwrap();
        assert_eq!((profile.uuid, profile.name.as_str()), (NOTCH, "alice"));
        assert_eq!(profile.properties[0].signature.as_deref(), Some("c2ln"));

        assert_eq!(
            session_server.join().unwrap(),
            format!("GET /session/minecraft/hasJoined?username=alice&serverId={hash} HTTP/1.1")
        );
    }

    #[tokio::test]
    async fn prevent_proxy_connections_names_the_players_address() {
        let (url, session_server) = fake_session_server(204, "");
        let mut shared = shared(&url);
        shared.config.prevent_proxy_connections = true;
        let (mut client, server) = start(shared, Logins::default()).await;
        let (.., hash) = handshake(&mut client, false).await;
        client.disconnected().await;
        assert!(server.await.unwrap().is_err());
        assert_eq!(
            session_server.join().unwrap(),
            format!(
                "GET /session/minecraft/hasJoined?username=alice&serverId={hash}&ip=127.0.0.1 \
                 HTTP/1.1"
            )
        );
    }

    #[test]
    fn rate_limit_goes_by_a_moving_average() {
        let start = Instant::now();
        let rate = |second: u32, packets: u32, limit: &mut RateLimit| {
            let now = start + Duration::from_secs(second.into());
            (0..packets).try_for_each(|_| limit.count(now))
        };
        assert!(RateLimit::new(0, start).is_none());
        // Four times the limit for one second is as far as it goes.
        let mut limit = RateLimit::new(10, start).unwrap();
        assert_eq!(rate(0, 40, &mut limit), Ok(()));
        assert_eq!(rate(1, 10, &mut limit), Ok(()));
        let mut limit = RateLimit::new(10, start).unwrap();
        assert_eq!(rate(0, 44, &mut limit), Ok(()));
        assert_eq!(rate(1, 1, &mut limit), Err(11.));
        // A steady rate has to stay over it for a while.
        let mut limit = RateLimit::new(10, start).unwrap();
        let ends = (0..20).find(|&second| rate(second, 12, &mut limit).is_err());
        assert_eq!(ends, Some(7));
        // And a long silence forgets a burst.
        let mut limit = RateLimit::new(10, start).unwrap();
        assert_eq!(rate(0, 40, &mut limit), Ok(()));
        assert_eq!(rate(3600, 40, &mut limit), Ok(()));
        assert_eq!(rate(3601, 1, &mut limit), Ok(()));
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
    async fn wrong_integrity_value_is_a_protocol_error() {
        let (mut client, server) = start(shared(NOWHERE), Logins::default()).await;
        handshake(&mut client, true).await;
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
        let key: Payload = |out| {
            out.put_varint(login::X25519_DER_LEN as i32);
            out.put_slice(&[0; login::X25519_DER_LEN + 32]);
        };
        for (id, payload, message) in [
            (serverbound::HELLO, hello, "Unexpected hello packet"),
            (serverbound::KEY, key, "Unexpected key packet"),
        ] {
            let (mut client, server) = start(offline(), Logins::default()).await;
            client.begin(PROTOCOL_VERSION, 2, "alice").await;
            client.compression_threshold().await;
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
        let logins = logins(1, HANG);
        let (mut client, server) = start(shared(&url), logins.clone()).await;
        handshake(&mut client, false).await;
        while logins.lookups.available_permits() > 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        skip(HANG).await;
        let reason = translated("multiplayer.disconnect.slow_login");
        assert_eq!(client.disconnected().await, reason);
        assert!(matches!(server.await.unwrap(), Err(ConnError::TimedOut)));
    }

    #[tokio::test]
    async fn queued_lookups_leave_with_their_client() {
        let session_server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", session_server.local_addr().unwrap());
        let logins = logins(1, HANG);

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
        let left = tokio::time::timeout(HANG, second_server).await;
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
        use glowberry_data::packets::configuration::clientbound as config;
        let timeout = HANG;
        let logins = Logins {
            configuration: timeout * 3,
            ..logins(1, timeout)
        };
        let (mut client, server) = start(offline(), logins).await;
        client.begin(PROTOCOL_VERSION, 2, "alice").await;
        let threshold = client.compression_threshold().await;
        let (id, payload) = client.recv().await;
        assert_eq!(id, clientbound::LOGIN_FINISHED);
        assert_eq!(payload.last(), Some(&2));
        client.acknowledge_login(threshold);
        client.flush().await;

        while client.recv().await.0 != config::SELECT_KNOWN_PACKS {}
        skip(timeout * 2).await;
        client.select_core_pack();
        client.send(config_ids::FINISH_CONFIGURATION, |_| {});
        client.flush().await;
        let profile = server.await.unwrap().unwrap().unwrap();
        assert_eq!(profile.uuid, offline_uuid("alice"));
    }

    #[tokio::test]
    async fn compressed_offline_login_sends_known_pack_or_full_registries() {
        use glowberry_data::packets::configuration::clientbound as ids;
        for (known_pack, custom_transformers) in [(true, false), (false, false), (true, true)] {
            let (mut client, server) = start(
                offline(),
                Logins {
                    custom_transformers,
                    ..Logins::default()
                },
            )
            .await;
            client.begin(PROTOCOL_VERSION, 2, "alice").await;
            let threshold = client.compression_threshold().await;
            let (id, payload) = client.recv().await;
            assert_eq!(id, clientbound::LOGIN_FINISHED);
            assert_eq!(payload.last(), Some(&2));
            client.acknowledge_login(threshold);
            let core = KnownPack::vanilla_core();
            client.send(config_ids::SELECT_KNOWN_PACKS, |out| {
                out.put_varint(i32::from(known_pack));
                if known_pack {
                    out.put_string(&core.namespace);
                    out.put_string(&core.id);
                    out.put_string(&core.version);
                }
            });
            client.flush().await;

            for expected in [
                ids::CUSTOM_PAYLOAD,
                ids::UPDATE_ENABLED_FEATURES,
                ids::SELECT_KNOWN_PACKS,
            ] {
                assert_eq!(client.recv().await.0, expected);
            }
            for registry in SyncedRegistry::all() {
                let (id, payload) = client.recv().await;
                assert_eq!(id, ids::REGISTRY_DATA);
                let mut r = Reader::new(&payload);
                assert_eq!(r.string(32767).unwrap(), registry.name);
                assert_eq!(r.varint().unwrap() as usize, registry.entries.len());
                for (index, entry) in registry.entries.iter().enumerate() {
                    assert_eq!(r.string(32767).unwrap(), *entry);
                    let contents = !known_pack
                        || (custom_transformers && registry.name == "minecraft:block_transformer");
                    assert_eq!(r.bool().unwrap(), contents);
                    if contents {
                        let nbt = registry.entry_nbt(index);
                        assert!(!nbt.is_empty());
                        assert_eq!(r.bytes(nbt.len()).unwrap(), nbt);
                    }
                }
                assert_eq!(r.remaining(), 0);
            }
            assert_eq!(client.recv().await.0, ids::UPDATE_TAGS);
            assert_eq!(client.recv().await.0, ids::FINISH_CONFIGURATION);
            client.send(config_ids::FINISH_CONFIGURATION, |_| {});
            client.flush().await;
            assert_eq!(
                server.await.unwrap().unwrap().unwrap().uuid,
                offline_uuid("alice")
            );
        }
    }

    #[tokio::test]
    async fn malformed_login_sends_a_disconnect_reason() {
        let (mut client, server) = start(offline(), Logins::default()).await;
        client.send(handshake_ids::INTENTION, |out| {
            out.put_varint(PROTOCOL_VERSION);
            out.put_string("localhost");
            out.put_u16(25565);
            out.put_varint(2);
        });
        client.send(serverbound::HELLO, |_| {});
        client.flush().await;
        assert_eq!(client.disconnected().await["text"], "packet ended early");
        assert!(matches!(server.await.unwrap(), Err(ConnError::Decode(_))));
    }

    #[tokio::test]
    async fn duplicate_pack_selection_disconnects_after_one_registry_response() {
        use glowberry_data::packets::configuration::clientbound as ids;

        let (mut client, server) = start(offline(), Logins::default()).await;
        client.begin(PROTOCOL_VERSION, 2, "alice").await;
        let threshold = client.compression_threshold().await;
        assert_eq!(client.recv().await.0, clientbound::LOGIN_FINISHED);
        client.acknowledge_login(threshold);
        client.select_core_pack();
        client.select_core_pack();
        client.flush().await;

        for _ in 0..3 {
            client.recv().await;
        }
        for _ in SyncedRegistry::all() {
            assert_eq!(client.recv().await.0, ids::REGISTRY_DATA);
        }
        assert_eq!(client.recv().await.0, ids::UPDATE_TAGS);
        assert_eq!(client.recv().await.0, ids::FINISH_CONFIGURATION);
        assert_eq!(client.recv().await.0, ids::DISCONNECT);
        assert!(matches!(
            server.await.unwrap(),
            Err(ConnError::Kicked(PACKET_ERROR))
        ));
    }

    #[tokio::test]
    async fn a_blocked_play_write_releases_the_shared_chunk_before_waiting() {
        use glowberry_protocol::frame::SharedBody;

        let (send, queue) = queue::play_channel();
        let (other, pending) = queue::play_channel();
        let body = Bytes::from(vec![7; 32 * 1024]);
        let chunk = Arc::new(SharedBody::new(body.clone()));
        let weak = Arc::downgrade(&chunk);
        send.send_chunk(chunk.clone());
        other.send_chunk(chunk.clone());
        drop(send);

        // A faster writer populates the frame while both queues still own it.
        let mut encoder = FrameEncoder::default();
        encoder.enable_compression(256);
        let mut frame = BytesMut::new();
        chunk.encode(&mut encoder, &mut frame);
        assert!(frame.len() <= body.len() / 4);

        let (mut writer, _reader) = tokio::io::duplex(1);
        let mut buf = BytesMut::new();
        {
            let write = write_play(&mut writer, &mut buf, &mut encoder, &queue, true);
            tokio::pin!(write);
            tokio::select! {
                biased;
                _ = &mut write => panic!("the frame cannot fit in one byte"),
                () = std::future::ready(()) => {}
            }
            assert_eq!(weak.strong_count(), 1);
            let (packets, _) = pending.drain().unwrap();
            assert_eq!(packets, [body]);
            assert!(weak.upgrade().is_none());
        }
        assert_eq!(&buf[..], &frame[1..]);
    }

    #[tokio::test]
    async fn only_compressed_connections_release_a_burst_with_a_small_tail() {
        for compressed in [false, true] {
            let (send, queue) = queue::play_channel();
            let mut encoder = FrameEncoder::default();
            if compressed {
                // Keep the first frame large enough to fill a batch.
                encoder.enable_compression(128 * 1024);
            }
            send.send(Bytes::from(vec![1; 64 * 1024]));
            send.send(Bytes::from_static(b"tail"));
            drop(send);

            let mut buf = BytesMut::with_capacity(64 * 1024 + 64);
            write_play(
                &mut tokio::io::sink(),
                &mut buf,
                &mut encoder,
                &queue,
                compressed,
            )
            .await
            .unwrap();
            assert_eq!(buf.capacity() == 0, compressed);
        }
    }

    #[tokio::test]
    async fn a_play_flood_sends_a_disconnect_without_filling_the_game_queue() {
        use glowberry_data::packets::play::{clientbound as outbound, serverbound as inbound};

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stream = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (server, peer) = listener.accept().await.unwrap();
        let (send, events) = std::sync::mpsc::channel();
        let server = tokio::spawn(async move {
            let shared = offline();
            play(
                Conn::new(server, None),
                peer.ip(),
                1,
                Profile {
                    uuid: Uuid::nil(),
                    name: "alice".into(),
                    properties: Vec::new(),
                    client: ClientInformation::default(),
                    tables: glowberry_data::swaps(),
                },
                send,
                Logins::default(),
                &shared,
            )
            .await
        });

        let mut client = Client {
            conn: Conn::new(stream, None),
        };
        // Valid but unused packets also count against the connection's rate.
        for _ in 0..PACKET_BURST * 5 {
            client.send(inbound::PONG, |out| out.put_i32(0));
        }
        client.flush().await;
        assert_eq!(
            tokio::time::timeout(HANG, client.recv())
                .await
                .expect("sustained flood did not close the connection")
                .0,
            outbound::DISCONNECT
        );
        assert!(matches!(server.await.unwrap(), Err(ConnError::RateLimited)));
        assert!(matches!(events.try_recv().unwrap(), Event::Join(_)));
        assert!(matches!(
            events.try_recv().unwrap(),
            Event::Leave { conn: 1 }
        ));
        assert!(events.try_recv().is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn both_debug_queries_share_a_burst_separate_from_suggestions() {
        use glowberry_data::packets::play::serverbound as ids;

        let mut burst = BytesMut::new();
        let mut encoder = FrameEncoder::default();
        for id in [
            ids::COMMAND_SUGGESTION,
            ids::ENTITY_TAG_QUERY,
            ids::BLOCK_ENTITY_TAG_QUERY,
        ]
        .into_iter()
        .cycle()
        .take(32)
        {
            let mut body = BytesMut::new();
            body.put_varint(id);
            body.put_varint(1);
            if id == ids::BLOCK_ENTITY_TAG_QUERY {
                body.put_i64(0);
            } else {
                body.put_varint(0);
            }
            encoder.encode(&body, &mut burst);
        }
        let (_out, queue) = queue::play_channel();
        let (send, events) = std::sync::mpsc::channel();
        let result = read_play(
            &mut &burst[..],
            &mut BytesMut::new(),
            &mut FrameDecoder::default(),
            1,
            &send,
            &queue,
            PlayHandling {
                guest_payloads: false,
                pack_required: false,
                rate_limit: 0,
            },
        )
        .await;
        assert!(matches!(result, Err(ConnError::RateLimited)));
        assert_eq!(events.try_iter().count(), 31);
    }

    #[tokio::test]
    async fn a_movement_burst_waits_for_packet_and_game_queue_budget() {
        use glowberry_data::packets::play::serverbound as ids;

        let (mut writer, mut reader) = tokio::io::duplex(4096);
        let mut body = BytesMut::new();
        body.put_varint(ids::MOVE_PLAYER_STATUS_ONLY);
        body.put_u8(0);
        let mut burst = BytesMut::new();
        let mut encoder = FrameEncoder::default();
        for _ in 0..300 {
            encoder.encode(&body, &mut burst);
        }
        writer.write_all(&burst).await.unwrap();
        let (out, queue) = queue::play_channel();
        let (send, events) = std::sync::mpsc::channel();
        let task = tokio::spawn(async move {
            read_play(
                &mut reader,
                &mut BytesMut::new(),
                &mut FrameDecoder::default(),
                1,
                &send,
                &queue,
                PlayHandling {
                    guest_payloads: false,
                    pack_required: false,
                    rate_limit: 0,
                },
            )
            .await
        });
        let mut queued = Vec::new();
        tokio::time::timeout(HANG, async {
            while queued.len() < PACKET_BURST as usize {
                queued.extend(events.try_iter());
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the burst did not fill the queue");
        assert_eq!(queued.len(), PACKET_BURST as usize);
        assert!(!task.is_finished());
        queued.clear();
        tokio::time::timeout(HANG, async {
            let mut received = PACKET_BURST;
            while received < 300 {
                match events.try_recv() {
                    Ok(Event::Packet { .. }) => received += 1,
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    _ => panic!("unexpected event or closed reader"),
                }
            }
        })
        .await
        .expect("the rest of the burst did not reach the game");
        assert!(!task.is_finished());
        drop(writer);
        assert!(matches!(task.await.unwrap(), Err(ConnError::Closed)));
        drop(out);
    }

    #[test]
    fn source_throttle_refills_and_expires() {
        let now = Instant::now();
        let burst = 3;
        let mut throttle = Throttle {
            ips: HashMap::new(),
            next_cleanup: now,
            burst,
        };
        let ip = "192.0.2.1".parse().unwrap();
        for _ in 0..burst {
            assert!(throttle.allow(ip, now));
        }
        assert!(!throttle.allow(
            "::ffff:192.0.2.1".parse::<IpAddr>().unwrap().to_canonical(),
            now
        ));
        assert!(throttle.allow(ip, now + IP_REFILL));
        assert!(throttle.allow("192.0.2.2".parse().unwrap(), now + IP_REFILL * (burst + 1)));
        assert!(!throttle.ips.contains_key(&ip));
    }

    #[test]
    fn source_throttle_skips_loopback_and_can_be_disabled() {
        let now = Instant::now();
        let mut throttle = Throttle {
            ips: HashMap::new(),
            next_cleanup: now,
            burst: 1,
        };
        for addr in ["127.0.0.1", "::1", "::ffff:127.0.0.1"] {
            let ip = addr.parse::<IpAddr>().unwrap().to_canonical();
            assert!(throttle.allow(ip, now));
            assert!(throttle.allow(ip, now));
        }
        throttle.burst = 0;
        let ip = "192.0.2.1".parse().unwrap();
        assert!(throttle.allow(ip, now));
        assert!(throttle.allow(ip, now));
        assert!(throttle.ips.is_empty());
    }

    #[test]
    fn mapped_peer_matches_ipv4_ban() {
        let dir = tempfile::tempdir().unwrap();
        let mut lists = crate::admin::AdminLists::load(dir.path(), false).unwrap();
        lists
            .ban_ip("192.0.2.1".into(), "Server".into(), None)
            .unwrap();
        let ip = "::ffff:192.0.2.1".parse::<IpAddr>().unwrap().to_canonical();
        assert!(
            lists
                .check_login(Uuid::nil(), ip)
                .unwrap_err()
                .contains("multiplayer.disconnect.banned_ip.reason")
        );
    }

    #[test]
    fn pending_slots_are_shared_by_the_two_forms_of_an_address() {
        let mut addresses = PendingAddresses::default();
        let ip = "192.0.2.1".parse().unwrap();
        let mut permits = (0..MAX_PENDING_PER_IP)
            .map(|_| addresses.acquire(ip, 8).unwrap().unwrap())
            .collect::<Vec<_>>();
        assert!(
            addresses
                .acquire(
                    "::ffff:192.0.2.1".parse::<IpAddr>().unwrap().to_canonical(),
                    8
                )
                .is_err()
        );
        let _other = addresses
            .acquire("192.0.2.2".parse().unwrap(), 8)
            .unwrap()
            .unwrap();
        drop(permits.pop());
        assert!(addresses.acquire(ip, 8).unwrap().is_some());
    }

    #[test]
    fn pending_slots_skip_loopback_and_can_be_disabled() {
        let mut addresses = PendingAddresses::default();
        for addr in ["127.0.0.1", "::1", "::ffff:127.0.0.1"] {
            let ip = addr.parse::<IpAddr>().unwrap().to_canonical();
            assert!(addresses.acquire(ip, 8).unwrap().is_none());
        }
        let ip = "192.0.2.1".parse().unwrap();
        assert!(addresses.acquire(ip, 0).unwrap().is_none());
        assert!(addresses.0.is_empty());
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
        let (outbound, inbound, _) = handshake(&mut client, false).await;
        accept_encryption(&mut client, &outbound, &inbound).await;
        client.compression_threshold().await;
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
            std::env::temp_dir().join(format!("glowberry-net-admin-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let shared = Shared {
            admin: std::sync::RwLock::new(crate::admin::AdminLists::load(&dir, true).unwrap()),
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

        let mut lists = crate::admin::AdminLists::load(&dir, false).unwrap();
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

        let mut lists = crate::admin::AdminLists::load(&dir, false).unwrap();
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
