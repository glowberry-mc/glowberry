//! Remote administration: the services an operator can reach without joining.
//! Each is off by default, and a disabled one opens no listener and starts no
//! task. Everything a peer sends is untrusted until it logs in. The tasks only
//! do networking and hand the work to the game thread over a bounded queue.

mod gate;
mod http;
mod management;
mod query;
mod rcon;
pub(crate) mod schema;
mod tls;
mod websocket;

use std::{io, net::SocketAddr, sync::Arc, time::Duration};

use tokio::{
    io::{AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream, UdpSocket, lookup_host},
    sync::{mpsc, oneshot, watch},
    time::timeout,
};
use tracing::{info, warn};

use crate::{
    Shared,
    config::Config,
    game::{Event, management::Profile},
    net::DISCONNECT_TIMEOUT,
    notices::Notices,
};
use gate::{Gate, Login};
pub(crate) use management::{Call, Outcome};

/// Requests waiting for the game thread, which takes them once per tick.
const QUEUE: usize = 32;
/// How long a peer has to log in, all attempts included.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 10 });
/// How long a peer has to finish a message it has started.
const MESSAGE_TIMEOUT: Duration = LOGIN_TIMEOUT;
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
/// Holds back the answer to a wrong password, which bounds the guessing rate.
const FAILED_LOGIN_DELAY: Duration = Duration::from_millis(if cfg!(test) { 10 } else { 1000 });

/// Work for the game thread.
pub(crate) enum Request {
    /// Runs a console command and answers with its output.
    Command {
        line: String,
        reply: oneshot::Sender<String>,
    },
    /// Runs calls from a management client in order, all in one tick.
    Management {
        calls: Vec<Call>,
        /// Players looked up since the last attempt, if there was one.
        profiles: Option<Vec<Profile>>,
        reply: oneshot::Sender<Outcome>,
    },
    /// Answers with the names of everyone online.
    Players(oneshot::Sender<Vec<String>>),
}

pub(crate) type Requests = mpsc::Receiver<Request>;
/// Turns true when the server stops.
type Stop = watch::Receiver<bool>;

/// Hands requests to the game thread, which may be asleep in a pause.
#[derive(Clone)]
struct Asking {
    queue: mpsc::Sender<Request>,
    events: Option<std::sync::mpsc::Sender<Event>>,
}

impl Asking {
    /// `None` once the game has stopped.
    async fn send(&self, request: Request) -> Option<()> {
        self.queue.send(request).await.ok()?;
        self.wake()
    }

    fn wake(&self) -> Option<()> {
        match &self.events {
            Some(events) => events.send(Event::Wake).ok(),
            None => Some(()),
        }
    }
}

pub(crate) struct Services {
    requests: Asking,
    stop: watch::Sender<bool>,
    management: Option<Arc<management::Api>>,
    /// Off unless the management server is on.
    pub notices: Notices,
}

impl Services {
    /// `None` when every service is off. Fails when the management server is
    /// on without what it needs to be safe.
    pub fn new(
        config: &Config,
        events: &std::sync::mpsc::Sender<Event>,
    ) -> Result<Option<(Self, Requests)>, String> {
        if config.rcon.is_none() && config.query_port.is_none() && config.management.is_none() {
            return Ok(None);
        }
        let (queue, receiver) = mpsc::channel(QUEUE);
        let requests = Asking {
            queue,
            events: Some(events.clone()),
        };
        let mut notices = Notices::default();
        let management = match &config.management {
            None => None,
            Some(settings) => {
                notices = Notices::new();
                Some(Arc::new(management::Api {
                    access: http::Access {
                        secret: settings.secret.clone(),
                        origins: settings.origins.clone(),
                    },
                    tls: settings.tls.as_ref().map(tls::load).transpose()?,
                    notices: notices.clone(),
                    requests: requests.clone(),
                    session_server: config.session_server.clone(),
                }))
            }
        };
        let services = Self {
            requests,
            stop: watch::Sender::new(false),
            management,
            notices,
        };
        Ok(Some((services, receiver)))
    }

    /// As in vanilla, a service that can't open its port leaves the server running.
    pub async fn start(&self, shared: &Arc<Shared>) {
        let host = shared.config.bind.ip();
        if let Some(rcon) = &shared.config.rcon {
            if rcon.password.is_blank() {
                warn!("rcon.password is blank, so RCON stays off");
            } else if let Some(listener) = opened(
                "RCON",
                TcpListener::bind((host, rcon.port)).await,
                TcpListener::local_addr,
            ) {
                let password = rcon.password.clone();
                let requests = self.requests.clone();
                accept(listener, self.stop.subscribe(), move |peer| {
                    rcon::session(peer, password.clone(), requests.clone())
                });
            }
        }
        if let Some(port) = shared.config.query_port
            && let Some(socket) = opened(
                "Query",
                UdpSocket::bind((host, port)).await,
                UdpSocket::local_addr,
            )
        {
            let query = query::Query::new(socket, shared.clone(), self.requests.clone());
            let mut stop = self.stop.subscribe();
            tokio::spawn(async move {
                tokio::select! {
                    () = stopped(&mut stop) => {}
                    () = query.serve() => {}
                }
            });
        }
        if let Some(settings) = &shared.config.management
            && let Some(api) = self.management.clone()
        {
            let address = (settings.host.as_str(), settings.port);
            // Java takes the IPv4 address of a name with both, `localhost`
            // included, and doesn't turn to the other when that one is taken.
            let bound = async {
                let found = lookup_host(address).await?;
                match found.min_by_key(SocketAddr::is_ipv6) {
                    Some(address) => TcpListener::bind(address).await,
                    None => Err(io::ErrorKind::AddrNotAvailable.into()),
                }
            };
            if let Some(listener) =
                opened("Management server", bound.await, TcpListener::local_addr)
            {
                if api.tls.is_none() {
                    warn!(
                        "The management server has TLS off, so its secret crosses the network in plain text"
                    );
                }
                accept(listener, self.stop.subscribe(), move |peer| {
                    management::session(peer, api.clone())
                });
            }
        }
    }

    /// Lets answers already on their way out finish, for a moment at most.
    pub async fn stop(self) {
        self.notices.send("server/stopping");
        self.stop.send_replace(true);
        let _ = timeout(DISCONNECT_TIMEOUT, self.stop.closed()).await;
    }
}

/// Reports a port as open, or why it isn't.
fn opened<T>(
    name: &str,
    socket: io::Result<T>,
    address: impl Fn(&T) -> io::Result<SocketAddr>,
) -> Option<T> {
    match socket.and_then(|socket| Ok((address(&socket)?, socket))) {
        Ok((address, socket)) => {
            info!("{name} listening on {address}");
            Some(socket)
        }
        Err(error) => {
            warn!("{name} can't open its port: {error}");
            None
        }
    }
}

/// A new connection, still to log in.
struct Peer {
    stream: TcpStream,
    login: Login,
    stop: Stop,
}

/// Waits for the server to stop, without holding the signal's lock after.
async fn stopped(stop: &mut Stop) {
    let _ = stop.wait_for(|stop| *stop).await;
}

fn accept<F>(listener: TcpListener, mut stop: Stop, serve: impl Fn(Peer) -> F + Send + 'static)
where
    F: Future<Output = ()> + Send + 'static,
{
    tokio::spawn(async move {
        let gate = Arc::new(Gate::default());
        loop {
            let accepted = tokio::select! {
                () = stopped(&mut stop) => return,
                accepted = listener.accept() => accepted,
            };
            match accepted {
                Ok((stream, address)) => {
                    // Refuse by hanging up: an answer would be work for a flood to cause.
                    if let Some(login) = gate.admit(address.ip()) {
                        let _ = stream.set_nodelay(true);
                        let stop = stop.clone();
                        tokio::spawn(serve(Peer {
                            stream,
                            login,
                            stop,
                        }));
                    }
                }
                // Out of file descriptors, most likely. Give them time to free up.
                Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            }
        }
    });
}

/// `None` when the peer has gone or stopped reading.
async fn write(stream: &mut (impl AsyncWrite + Unpin), bytes: &[u8]) -> Option<()> {
    let written = timeout(WRITE_TIMEOUT, async {
        stream.write_all(bytes).await?;
        stream.flush().await
    });
    written.await.ok()?.ok()
}
