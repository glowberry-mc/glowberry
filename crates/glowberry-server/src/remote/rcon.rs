//! Console commands over TCP, in the protocol Source engine tools speak: a
//! little-endian length, then an id, a type, text and two NULs.

use std::time::Duration;

use tokio::{
    io::{AsyncRead, AsyncReadExt},
    sync::oneshot,
    time::{Instant, sleep, timeout, timeout_at},
};
use tracing::{info, warn};

use super::{
    Asking, FAILED_LOGIN_DELAY, LOGIN_TIMEOUT, MESSAGE_TIMEOUT, Peer, Request, stopped, write,
};
use crate::config::Secret;

/// The largest content vanilla takes, which leaves its length out.
const MAX_PACKET: usize = 1456;
/// An id, a type and the two NULs.
const MIN_PACKET: usize = 10;
/// Refused logins and commands before the connection closes.
const MAX_REFUSALS: u32 = 5;
/// A client with nothing to say for this long has to log in again.
const IDLE_TIMEOUT: Duration = Duration::from_secs(600);
/// UTF-16 units in each packet of a reply.
const REPLY_UNITS: usize = 4096;

const LOGIN: i32 = 3;
const COMMAND: i32 = 2;
const RESPONSE: i32 = 0;

struct Packet {
    id: i32,
    kind: i32,
    /// The text up to its first NUL.
    body: Vec<u8>,
}

pub(super) async fn session(peer: Peer, password: Secret, requests: Asking) {
    let _ = serve(peer, &password, &requests).await;
}

/// `None` when the connection should close, whatever the reason.
async fn serve(peer: Peer, password: &Secret, requests: &Asking) -> Option<()> {
    let Peer {
        mut stream,
        login,
        mut stop,
    } = peer;
    let ip = login.ip;
    let mut login = Some(login);
    let mut session = None;
    let mut logged_in = false;
    let mut deadline = Instant::now() + LOGIN_TIMEOUT;
    let mut refusals = 0;
    loop {
        if logged_in {
            deadline = Instant::now() + IDLE_TIMEOUT;
        }
        let packet = tokio::select! {
            () = stopped(&mut stop) => return None,
            packet = timeout_at(deadline, read(&mut stream)) => packet.ok()??,
        };
        let Packet { id, kind, body } = packet;
        match kind {
            LOGIN if password.matches(&body) => {
                if session.is_none() {
                    session = Some(login.take()?.accept()?);
                    info!("RCON client logged in from {ip}");
                }
                logged_in = true;
                respond(&mut stream, id, COMMAND, "").await?;
            }
            LOGIN | COMMAND if kind == LOGIN || !logged_in => {
                if kind == LOGIN {
                    warn!("RCON login from {ip} with the wrong password");
                    sleep(FAILED_LOGIN_DELAY).await;
                }
                if std::mem::take(&mut logged_in) {
                    deadline = Instant::now() + LOGIN_TIMEOUT;
                }
                respond(&mut stream, -1, COMMAND, "").await?;
                refusals += 1;
                if refusals == MAX_REFUSALS {
                    return None;
                }
            }
            COMMAND => {
                let line = String::from_utf8_lossy(&body).into_owned();
                let (reply, output) = oneshot::channel();
                requests.send(Request::Command { line, reply }).await?;
                // The game thread always answers or drops the request, and a
                // stopping server still sends the answer to `stop`.
                respond(&mut stream, id, RESPONSE, &output.await.ok()?).await?;
            }
            _ => {
                let text = format!("Unknown request {kind:x}");
                respond(&mut stream, id, RESPONSE, &text).await?;
            }
        }
    }
}

/// Vanilla expects each packet in one read. TCP makes no such promise, so this
/// also takes packets that arrive split or together.
async fn read(stream: &mut (impl AsyncRead + Unpin)) -> Option<Packet> {
    let first = stream.read_u8().await.ok()?;
    let rest = async {
        let mut length = [first, 0, 0, 0];
        stream.read_exact(&mut length[1..]).await.ok()?;
        let length = usize::try_from(i32::from_le_bytes(length)).ok()?;
        if !(MIN_PACKET..=MAX_PACKET).contains(&length) {
            return None;
        }
        let mut content = vec![0; length];
        stream.read_exact(&mut content).await.ok()?;
        Some(content)
    };
    let content = timeout(MESSAGE_TIMEOUT, rest).await.ok()??;
    let (id, rest) = content.split_first_chunk()?;
    let (kind, text) = rest.split_first_chunk()?;
    // The last byte ends the text whatever it holds, as in vanilla.
    let text = &text[..text.len() - 1];
    let body = text.split(|byte| *byte == 0).next().unwrap_or_default();
    Some(Packet {
        id: i32::from_le_bytes(*id),
        kind: i32::from_le_bytes(*kind),
        body: body.to_vec(),
    })
}

async fn respond(stream: &mut tokio::net::TcpStream, id: i32, kind: i32, text: &str) -> Option<()> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut chunks = units.chunks(REPLY_UNITS);
    // An empty reply still takes a packet.
    let mut chunk = chunks.next().unwrap_or_default();
    loop {
        // A character cut in half by the split becomes a question mark on each side.
        let text: String = char::decode_utf16(chunk.iter().copied())
            .map(|c| c.unwrap_or('?'))
            .collect();
        let length = (text.len() + MIN_PACKET) as i32;
        let mut packet = Vec::with_capacity(text.len() + MIN_PACKET + 4);
        packet.extend_from_slice(&length.to_le_bytes());
        packet.extend_from_slice(&id.to_le_bytes());
        packet.extend_from_slice(&kind.to_le_bytes());
        packet.extend_from_slice(text.as_bytes());
        packet.extend_from_slice(&[0, 0]);
        write(stream, &packet).await?;
        let Some(next) = chunks.next() else {
            return Some(());
        };
        chunk = next;
    }
}

#[cfg(test)]
mod tests {
    use crate::world::wait::{HANG, skip};
    use std::net::SocketAddr;

    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
        sync::watch,
    };

    use super::*;
    use crate::remote::accept;

    /// A service whose game repeats each command back.
    async fn service() -> (SocketAddr, watch::Sender<bool>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let stop = watch::Sender::new(false);
        let (sender, mut queue) = tokio::sync::mpsc::channel(1);
        let requests = Asking {
            queue: sender,
            events: None,
        };
        accept(listener, stop.subscribe(), move |peer| {
            session(peer, Secret::from("swordfish".to_owned()), requests.clone())
        });
        tokio::spawn(async move {
            while let Some(Request::Command { line, reply }) = queue.recv().await {
                let _ = reply.send(line);
            }
        });
        (address, stop)
    }

    fn packet(id: i32, kind: i32, text: &[u8]) -> Vec<u8> {
        let length = (text.len() + 10) as i32;
        let head = [length, id, kind].map(i32::to_le_bytes).concat();
        [&head, text, &[0, 0]].concat()
    }

    async fn reply(stream: &mut TcpStream) -> Option<(i32, i32, String)> {
        let packet = read(stream).await?;
        Some((
            packet.id,
            packet.kind,
            String::from_utf8(packet.body).unwrap(),
        ))
    }

    async fn login(address: SocketAddr) -> TcpStream {
        let mut stream = TcpStream::connect(address).await.unwrap();
        stream
            .write_all(&packet(1, LOGIN, b"swordfish"))
            .await
            .unwrap();
        assert_eq!(reply(&mut stream).await, Some((1, COMMAND, String::new())));
        stream
    }

    #[tokio::test]
    async fn packets_survive_being_split_and_joined() {
        let (address, _stop) = service().await;
        let mut stream = login(address).await;
        let bytes = [
            packet(2, COMMAND, b"one"),
            packet(3, COMMAND, "tw\u{f6}".as_bytes()),
        ]
        .concat();
        for byte in &bytes {
            stream.write_all(&[*byte]).await.unwrap();
        }
        stream.write_all(&bytes).await.unwrap();
        for _ in 0..2 {
            assert_eq!(reply(&mut stream).await, Some((2, RESPONSE, "one".into())));
            assert_eq!(
                reply(&mut stream).await,
                Some((3, RESPONSE, "tw\u{f6}".into()))
            );
        }
    }

    #[tokio::test]
    async fn bad_lengths_close_the_connection() {
        let (address, _stop) = service().await;
        for length in [i32::MIN, -1, 0, 9, 1457, i32::MAX] {
            let mut stream = login(address).await;
            stream.write_all(&length.to_le_bytes()).await.unwrap();
            assert_eq!(stream.read(&mut [0]).await.unwrap_or(0), 0, "{length}");
        }
    }

    #[tokio::test]
    async fn guesses_are_counted_and_commands_need_a_login() {
        let (address, _stop) = service().await;
        let refused = Some((-1, COMMAND, String::new()));
        let mut stream = login(address).await;
        // One wrong guess ends the login that came before it.
        for text in [b"swordfis".as_slice(), b""] {
            stream.write_all(&packet(2, LOGIN, text)).await.unwrap();
            assert_eq!(reply(&mut stream).await, refused);
        }
        for _ in 2..MAX_REFUSALS {
            stream
                .write_all(&packet(3, COMMAND, b"stop"))
                .await
                .unwrap();
            assert_eq!(reply(&mut stream).await, refused);
        }
        assert_eq!(reply(&mut stream).await, None);
    }

    #[tokio::test]
    async fn silent_and_slow_peers_are_dropped() {
        let (address, _stop) = service().await;
        let mut silent = TcpStream::connect(address).await.unwrap();
        let mut slow = login(address).await;
        slow.write_all(&packet(2, COMMAND, b"list")[..7])
            .await
            .unwrap();
        skip(LOGIN_TIMEOUT.max(MESSAGE_TIMEOUT)).await;
        for stream in [&mut silent, &mut slow] {
            let read = timeout(HANG, stream.read(&mut [0])).await.unwrap();
            assert_eq!(read.unwrap_or(0), 0);
        }
    }

    #[tokio::test]
    async fn stopping_does_not_wait_for_idle_clients() {
        let (address, stop) = service().await;
        let _silent = TcpStream::connect(address).await.unwrap();
        let mut client = login(address).await;
        stop.send_replace(true);
        assert_eq!(client.read(&mut [0]).await.unwrap(), 0);
        timeout(HANG, stop.closed()).await.unwrap();
    }
}
