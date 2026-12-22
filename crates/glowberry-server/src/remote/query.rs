//! Server details over UDP for server lists, in the GameSpy 4 protocol.
//!
//! A UDP source address proves nothing, so a stranger only ever gets a
//! challenge back: a few bytes, at a limited rate. Status goes to addresses
//! that return the token from their challenge. Tokens are derived from the
//! address and the time rather than stored, so a flood takes no memory.

use std::{
    net::SocketAddr,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use ring::{hmac, rand};
use tokio::{
    net::UdpSocket,
    sync::{mpsc, oneshot},
    time::Instant,
};

use super::Request;
use crate::{Shared, net::charge};

const MAGIC: [u8; 2] = [0xfe, 0xfd];
const CHALLENGE: u8 = 9;
const STATUS: u8 = 0;
/// Enough to tell every request apart. The kernel drops the rest.
const MAX_REQUEST: usize = 64;
const MAX_DATAGRAM: usize = 65_507;

/// A token lasts for the rest of its window and the whole of the next.
const TOKEN_WINDOW: Duration = Duration::from_secs(30);
/// Vanilla builds the full status at most this often.
const STATUS_LIFETIME: Duration = Duration::from_secs(5);
/// Each kind of reply has a rate for all addresses together, after a burst.
const REPLY_COST: Duration = Duration::from_millis(5);
const REPLY_BURST: Duration = Duration::from_secs(1);

pub(super) struct Query {
    socket: UdpSocket,
    shared: Arc<Shared>,
    requests: mpsc::Sender<Request>,
    tokens: Tokens,
    full: Option<(Instant, Vec<u8>)>,
}

impl Query {
    pub fn new(socket: UdpSocket, shared: Arc<Shared>, requests: mpsc::Sender<Request>) -> Self {
        Self {
            socket,
            shared,
            requests,
            tokens: Tokens::new(),
            full: None,
        }
    }

    pub async fn serve(mut self) {
        let start = Instant::now();
        let (mut challenges, mut statuses) = (start, start);
        let mut buffer = [0; MAX_REQUEST];
        loop {
            // An error here reports an earlier reply that couldn't be delivered.
            let Ok((length, address)) = self.socket.recv_from(&mut buffer).await else {
                tokio::task::yield_now().await;
                continue;
            };
            let Some((kind, session, rest)) = parse(&buffer[..length]) else {
                continue;
            };
            let now = Instant::now();
            // Vanilla passes the session id through text, so other bytes than
            // ASCII come back as replacement characters.
            let session = String::from_utf8_lossy(session);
            let mut reply = [&[kind], session.as_bytes()].concat();
            match kind {
                CHALLENGE if charge(&mut challenges, now, REPLY_COST, REPLY_BURST) => {
                    let token = self.tokens.issue(address, now);
                    reply.extend_from_slice(token.to_string().as_bytes());
                    reply.push(0);
                }
                STATUS => {
                    let Some((token, padding)) = rest.split_first_chunk() else {
                        continue;
                    };
                    if !self.tokens.check(address, u32::from_be_bytes(*token), now)
                        || !charge(&mut statuses, now, REPLY_COST, REPLY_BURST)
                    {
                        continue;
                    }
                    // Four bytes of padding ask for the full status.
                    if padding.len() == 4 {
                        let Some(status) = self.full(now).await else {
                            return;
                        };
                        reply.extend_from_slice(status);
                    } else {
                        self.basic(&mut reply);
                    }
                }
                _ => continue,
            }
            let _ = self.socket.send_to(&reply, address).await;
        }
    }

    fn basic(&self, reply: &mut Vec<u8>) {
        let config = &self.shared.config;
        text(reply, &config.motd.get());
        text(reply, "SMP");
        text(reply, &self.world());
        text(
            reply,
            &self.shared.online.load(Ordering::Relaxed).to_string(),
        );
        text(reply, &config.max_players.get().to_string());
        reply.extend_from_slice(&config.bind.port().to_le_bytes());
        text(reply, &self.address());
    }

    /// `None` once the game has stopped.
    async fn full(&mut self, now: Instant) -> Option<&[u8]> {
        let fresh = |(made, _): &(Instant, _)| now < *made + STATUS_LIFETIME;
        if !self.full.as_ref().is_some_and(fresh) {
            let (reply, players) = oneshot::channel();
            self.requests.send(Request::Players(reply)).await.ok()?;
            let players = players.await.ok()?;
            self.full = Some((now, self.build(&players)));
        }
        self.full.as_ref().map(|(_, status)| status.as_slice())
    }

    fn build(&self, players: &[String]) -> Vec<u8> {
        let config = &self.shared.config;
        let mut out = b"splitnum\0\x80\0".to_vec();
        for (key, value) in [
            ("hostname", config.motd.get().as_str()),
            ("gametype", "SMP"),
            ("game_id", "MINECRAFT"),
            ("version", glowberry_data::VERSION_NAME),
            ("plugins", ""),
            ("map", &self.world()),
            ("numplayers", &players.len().to_string()),
            ("maxplayers", &config.max_players.get().to_string()),
            ("hostport", &config.bind.port().to_string()),
            ("hostip", &self.address()),
        ] {
            text(&mut out, key);
            text(&mut out, value);
        }
        out.extend_from_slice(b"\0\x01player_\0\0");
        for name in players {
            // Leave room for the kind, the session id and the last NUL.
            if out.len() + name.len() > MAX_DATAGRAM - 32 {
                break;
            }
            text(&mut out, name);
        }
        out.push(0);
        out
    }

    fn world(&self) -> String {
        let folder = self.shared.config.world.file_name().unwrap_or_default();
        folder.to_string_lossy().into_owned()
    }

    fn address(&self) -> String {
        self.shared.config.bind.ip().to_string()
    }
}

/// The kind, the session id and what follows them.
fn parse(request: &[u8]) -> Option<(u8, &[u8; 4], &[u8])> {
    let (&kind, rest) = request.strip_prefix(&MAGIC)?.split_first()?;
    let (session, rest) = rest.split_first_chunk()?;
    Some((kind, session, rest))
}

fn text(out: &mut Vec<u8>, value: &str) {
    out.extend_from_slice(value.as_bytes());
    out.push(0);
}

struct Tokens {
    key: hmac::Key,
    start: Instant,
}

impl Tokens {
    fn new() -> Self {
        Self {
            key: hmac::Key::generate(hmac::HMAC_SHA256, &rand::SystemRandom::new())
                .expect("reading random bytes"),
            start: Instant::now(),
        }
    }

    fn issue(&self, address: SocketAddr, now: Instant) -> u32 {
        self.token(address, self.window(now))
    }

    fn check(&self, address: SocketAddr, token: u32, now: Instant) -> bool {
        let window = self.window(now);
        token == self.token(address, window)
            || window > 0 && token == self.token(address, window - 1)
    }

    fn window(&self, now: Instant) -> u64 {
        (now - self.start).as_secs() / TOKEN_WINDOW.as_secs()
    }

    /// Positive as a signed 32-bit number, which is how clients read it.
    fn token(&self, address: SocketAddr, window: u64) -> u32 {
        let tag = hmac::sign(&self.key, format!("{address} {window}").as_bytes());
        let bytes = tag.as_ref().first_chunk().expect("a 32 byte tag");
        u32::from_be_bytes(*bytes) >> 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_belongs_to_an_address_and_expires() {
        let tokens = Tokens::new();
        let start = tokens.start;
        let address: SocketAddr = "192.0.2.1:4000".parse().unwrap();
        let token = tokens.issue(address, start);
        assert!(i32::try_from(token).is_ok());
        assert!(tokens.check(address, token, start + TOKEN_WINDOW));
        assert!(!tokens.check(address, token, start + 2 * TOKEN_WINDOW));
        for other in ["192.0.2.1:4001", "192.0.2.2:4000"] {
            assert!(!tokens.check(other.parse().unwrap(), token, start));
        }
        assert!(!Tokens::new().check(address, token, start));
    }

    #[test]
    fn short_and_foreign_datagrams_are_ignored() {
        let request = [0xfe, 0xfd, STATUS, 1, 2, 3, 4, 5, 6];
        for length in 0..7 {
            assert!(parse(&request[..length]).is_none());
        }
        assert_eq!(parse(&request), Some((STATUS, &[1, 2, 3, 4], &[5, 6][..])));
        assert!(parse(&[0xfe, 0xfe, STATUS, 1, 2, 3, 4]).is_none());
    }

    #[tokio::test]
    async fn a_flood_gets_a_limited_number_of_challenges() {
        let start = Instant::now();
        let mut next = start;
        let answered = (0..10_000)
            .filter(|_| charge(&mut next, start, REPLY_COST, REPLY_BURST))
            .count();
        assert_eq!(answered, 200);
    }
}
