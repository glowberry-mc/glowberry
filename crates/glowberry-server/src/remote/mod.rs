//! Remote administration: the services an operator can reach without joining.
//! Each is off by default, and a disabled one opens no listener and starts no
//! task. Everything a peer sends is untrusted until it logs in. The tasks only
//! do networking and hand the work to the game thread over a bounded queue.

mod gate;
mod query;
mod rcon;

use std::{net::SocketAddr, sync::Arc, time::Duration};

use tokio::{
    io::{AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream, UdpSocket},
    sync::{mpsc, oneshot, watch},
    time::timeout,
};
use tracing::{info, warn};

use crate::{Shared, config::Config, net::DISCONNECT_TIMEOUT};
use gate::{Gate, Login};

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
    /// Answers with the names of everyone online.
    Players(oneshot::Sender<Vec<String>>),
}

pub(crate) type Requests = mpsc::Receiver<Request>;
/// Turns true when the server stops.
type Stop = watch::Receiver<bool>;

pub(crate) struct Services {
    requests: mpsc::Sender<Request>,
    stop: watch::Sender<bool>,
}

impl Services {
    /// `None` when every service is off.
    pub fn new(config: &Config) -> Option<(Self, Requests)> {
        if config.rcon.is_none() && config.query_port.is_none() {
            return None;
        }
        let (requests, receiver) = mpsc::channel(QUEUE);
        let stop = watch::Sender::new(false);
        Some((Self { requests, stop }, receiver))
    }

    /// As in vanilla, a service that can't start leaves the server running.
    pub async fn start(&self, shared: &Arc<Shared>) {
        if let Some(rcon) = &shared.config.rcon {
            if rcon.password.is_blank() {
                warn!("rcon.password is blank, so RCON stays off");
            } else if let Some(listener) =
                listen("RCON", shared, rcon.port, TcpListener::bind).await
            {
                let password = rcon.password.clone();
                let requests = self.requests.clone();
                accept(listener, self.stop.subscribe(), move |peer| {
                    rcon::session(peer, password.clone(), requests.clone())
                });
            }
        }
        if let Some(port) = shared.config.query_port
            && let Some(socket) = listen("Query", shared, port, UdpSocket::bind).await
        {
            let query = query::Query::new(socket, shared.clone(), self.requests.clone());
            let mut stop = self.stop.subscribe();
            tokio::spawn(async move {
                tokio::select! {
                    _ = stop.wait_for(|stop| *stop) => {}
                    () = query.serve() => {}
                }
            });
        }
    }

    /// Lets answers already on their way out finish, for a moment at most.
    pub async fn stop(self) {
        self.stop.send_replace(true);
        let _ = timeout(DISCONNECT_TIMEOUT, self.stop.closed()).await;
    }
}

/// Opens a port on the game's own address.
async fn listen<T, F: Future<Output = std::io::Result<T>>>(
    name: &str,
    shared: &Shared,
    port: u16,
    bind: impl Fn(SocketAddr) -> F,
) -> Option<T> {
    let address = SocketAddr::new(shared.config.bind.ip(), port);
    match bind(address).await {
        Ok(socket) => {
            info!("{name} listening on {address}");
            Some(socket)
        }
        Err(error) => {
            warn!("{name} can't listen on {address}: {error}");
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

fn accept<F>(listener: TcpListener, mut stop: Stop, serve: impl Fn(Peer) -> F + Send + 'static)
where
    F: Future<Output = ()> + Send + 'static,
{
    tokio::spawn(async move {
        let gate = Arc::new(Gate::default());
        loop {
            let accepted = tokio::select! {
                _ = stop.wait_for(|stop| *stop) => return,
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
