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
    frame::{FrameDecoder, FrameEncoder, FrameError},
    packets::{
        config::{self, KnownPack},
        handshake::{Intent, Intention},
        login, play, status,
    },
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream, tcp::OwnedReadHalf},
    sync::mpsc,
};
use tracing::{debug, info, warn};
use uuid::Uuid;

use crate::{
    Shared,
    game::{ConnId, Event, Joining},
};

/// Vanilla drops connections that stay silent this long before play.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(30);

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
}

impl Conn {
    async fn read(&mut self) -> Result<Bytes, ConnError> {
        read_body(&mut self.stream, &mut self.read_buf, &self.decoder).await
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
    decoder: &FrameDecoder,
) -> Result<Bytes, ConnError> {
    loop {
        if let Some(body) = decoder.decode(buf)? {
            return Ok(body);
        }
        if stream.read_buf(buf).await? == 0 {
            return Err(ConnError::Closed);
        }
    }
}

async fn handle(
    stream: TcpStream,
    id: ConnId,
    shared: Arc<Shared>,
    events: Sender<Event>,
) -> Result<(), ConnError> {
    stream.set_nodelay(true)?;
    let mut conn = Conn {
        stream,
        read_buf: BytesMut::with_capacity(512),
        write_buf: BytesMut::new(),
        decoder: FrameDecoder::default(),
        encoder: FrameEncoder::default(),
    };
    let player = match tokio::time::timeout(LOGIN_TIMEOUT, before_play(&mut conn, &shared)).await {
        Ok(Ok(Some(player))) => player,
        Ok(Ok(None)) => return Ok(()),
        Ok(Err(error)) => return Err(error),
        Err(_) => return Err(ConnError::TimedOut),
    };
    play(conn, id, player, events).await
}

/// Who finished configuration, ready to join the world.
struct Profile {
    uuid: Uuid,
    name: String,
    view_distance: u8,
}

/// Runs the phases before play. `None` means the connection was only a
/// server list ping.
async fn before_play(conn: &mut Conn, shared: &Shared) -> Result<Option<Profile>, ConnError> {
    let intention = Intention::decode(&conn.read().await?)?;
    match intention.intent {
        Intent::Status => status(conn, shared).await.map(|()| None),
        Intent::Login => {
            let (uuid, name) = login(conn, shared, intention.protocol_version).await?;
            let view_distance = configure(conn).await?;
            Ok(Some(Profile {
                uuid,
                name,
                view_distance,
            }))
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

async fn refuse_login(conn: &mut Conn, reason: &str) -> io::Result<()> {
    let json = serde_json::json!({ "text": reason }).to_string();
    conn.send(&login::LoginDisconnect { reason_json: &json })
        .await
}

/// Offline mode login. Online mode (encryption and session checks) comes later.
async fn login(
    conn: &mut Conn,
    shared: &Shared,
    protocol: i32,
) -> Result<(Uuid, String), ConnError> {
    let login::Serverbound::Hello { name, .. } = login::Serverbound::decode(&conn.read().await?)?
    else {
        return Err(ConnError::Refused("expected hello".into()));
    };
    if protocol != PROTOCOL_VERSION {
        refuse_login(conn, &format!("This server runs Minecraft {VERSION_NAME}")).await?;
        return Err(ConnError::Refused(format!(
            "{name} uses protocol {protocol}"
        )));
    }
    if shared.online.load(Ordering::Relaxed) >= shared.config.max_players {
        refuse_login(conn, "The server is full!").await?;
        return Err(ConnError::Refused("server full".into()));
    }

    let threshold = shared.config.compression_threshold;
    conn.send(&login::LoginCompression {
        threshold: threshold as i32,
    })
    .await?;
    conn.encoder.enable_compression(threshold);
    conn.decoder.enable_compression(threshold);

    let uuid = offline_uuid(&name);
    conn.send(&login::LoginFinished {
        uuid,
        name: &name,
        session_id: shared.session_id,
    })
    .await?;
    loop {
        match login::Serverbound::decode(&conn.read().await?)? {
            login::Serverbound::LoginAcknowledged => return Ok((uuid, name)),
            other => debug!("ignoring {other:?} during login"),
        }
    }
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
        decoder,
        encoder,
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
        view_distance: profile.view_distance,
        out,
    };
    if events.send(Event::Join(joining)).is_err() {
        return Ok(()); // the game thread has stopped
    }
    let result = read_play(&mut reader, &mut read_buf, &decoder, id, &events).await;
    let _ = events.send(Event::Leave { conn: id });
    result
}

async fn read_play(
    reader: &mut OwnedReadHalf,
    buf: &mut BytesMut,
    decoder: &FrameDecoder,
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
    use super::*;

    #[test]
    fn offline_uuid_matches_vanilla() {
        // Java's UUID.nameUUIDFromBytes("OfflinePlayer:Notch").
        assert_eq!(
            offline_uuid("Notch").to_string(),
            "b50ad385-829d-3141-a216-7e7d7539ba7f"
        );
    }
}
