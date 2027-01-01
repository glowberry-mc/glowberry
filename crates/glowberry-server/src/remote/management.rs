//! Vanilla's management protocol: JSON-RPC 2.0 over a WebSocket. This side
//! reads and checks messages. `game::management` has the methods themselves,
//! which run on the game thread.

use std::{sync::Arc, time::Duration};

use serde_json::{Map, Value, json};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::{broadcast, oneshot},
    time::{Instant, sleep, sleep_until, timeout_at},
};
use tokio_rustls::TlsAcceptor;
use tracing::{info, warn};

use super::{
    Asking, FAILED_LOGIN_DELAY, LOGIN_TIMEOUT, MESSAGE_TIMEOUT, Peer, Request, Stop,
    gate::Login,
    http::{self, Access},
    stopped,
    websocket::{self, Decoder, Event},
    write,
};
use crate::{
    game::management::{Action, CallError, METHODS, Method, Query},
    notices::Notices,
};

const MAX_HEAD: usize = 8192;
/// Requests in one batch.
const MAX_BATCH: usize = 64;
/// How long all the profile lookups behind one message can take.
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(20);
/// A quiet client gets a ping, and has as long again to answer.
const PING_INTERVAL: Duration = Duration::from_secs(30);

/// The version of the API that vanilla's schema gives.
const API_VERSION: &str = "3.1.0";

const PARSE_ERROR: i32 = -32700;
const INVALID_REQUEST: i32 = -32600;
const METHOD_NOT_FOUND: i32 = -32601;
const INVALID_PARAMS: i32 = -32602;

pub(super) struct Api {
    pub access: Access,
    pub tls: Option<TlsAcceptor>,
    pub notices: Notices,
    pub requests: Asking,
    /// Where profiles come from in online mode.
    pub session_server: String,
}

/// A checked call, ready for the game thread.
pub(crate) struct Call {
    pub method: &'static Method,
    pub param: Value,
}

/// What the game thread makes of some calls.
pub(crate) enum Outcome {
    /// Each call's result or error.
    Done(Vec<Result<Value, CallError>>),
    /// Nothing has run. Look these players up and ask again.
    Unknown(Vec<Call>, Vec<Query>, u64),
}

pub(super) async fn session(peer: Peer, api: Arc<Api>) {
    let Peer {
        stream,
        login,
        stop,
    } = peer;
    let deadline = Instant::now() + LOGIN_TIMEOUT;
    let _ = match &api.tls {
        Some(tls) => match timeout_at(deadline, tls.accept(stream)).await {
            Ok(Ok(stream)) => serve(stream, login, stop, &api, deadline).await,
            _ => return,
        },
        None => serve(stream, login, stop, &api, deadline).await,
    };
}

/// `None` when the connection should close, whatever the reason.
async fn serve(
    mut stream: impl AsyncRead + AsyncWrite + Unpin,
    login: Login,
    mut stop: Stop,
    api: &Api,
    deadline: Instant,
) -> Option<()> {
    let mut decoder = Decoder::default();
    let head = tokio::select! {
        () = stopped(&mut stop) => return None,
        head = timeout_at(deadline, read_head(&mut stream, &mut decoder.buffer)) => head.ok()??,
    };
    let ip = login.ip;
    let opened = http::answer(&head, &api.access).and_then(|response| {
        let full = || http::refuse("503 Service Unavailable", "", "Too many connections");
        Ok((response, login.accept().ok_or_else(full)?))
    });
    let (response, _session) = match opened {
        Ok(opened) => opened,
        Err(refusal) => {
            if refusal.guess {
                warn!("management login from {ip} with the wrong secret");
                sleep(FAILED_LOGIN_DELAY).await;
            }
            write(&mut stream, refusal.response.as_bytes()).await?;
            let _ = stream.shutdown().await;
            return None;
        }
    };
    drop(login);
    // Subscribe first, so that nothing goes missing after the client is let in.
    let mut notices = api.notices.subscribe()?;
    // A paused game only sends its heartbeat while someone listens.
    if api.notices.started() {
        api.requests.wake()?;
    }
    write(&mut stream, response.as_bytes()).await?;
    info!("management client connected from {ip}");
    let result = talk(&mut stream, decoder, &mut notices, stop, api).await;
    info!("management client from {ip} disconnected");
    let _ = stream.shutdown().await;
    result
}

/// The request up to its blank line. Whatever follows stays in the buffer.
async fn read_head(stream: &mut (impl AsyncRead + Unpin), buffer: &mut Vec<u8>) -> Option<Vec<u8>> {
    loop {
        if let Some(end) = buffer.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
            let mut head: Vec<u8> = buffer.drain(..end + 4).collect();
            head.truncate(end);
            return Some(head);
        }
        if buffer.len() >= MAX_HEAD || stream.read_buf(buffer).await.ok()? == 0 {
            return None;
        }
    }
}

async fn talk(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
    mut decoder: Decoder,
    notices: &mut broadcast::Receiver<Arc<str>>,
    mut stop: Stop,
    api: &Api,
) -> Option<()> {
    let mut heard = Instant::now();
    let mut pinged = false;
    // When the message now arriving began.
    let mut began = None;
    loop {
        loop {
            match decoder.next() {
                Ok(Some(event)) => {
                    // A ping between fragments leaves the clock running.
                    if !decoder.is_fragmented() {
                        began = None;
                    }
                    match event {
                        Event::Text(message) => {
                            let reply = api.answer(&message).await?;
                            if let Some(reply) = reply {
                                write(stream, &websocket::text(&reply)).await?;
                            }
                            // More calls may be waiting, but notices can't
                            // wait for the last of them.
                            forward(stream, notices).await?;
                        }
                        Event::Ping(content) => write(stream, &websocket::pong(&content)).await?,
                        Event::Close(content) => {
                            return write(stream, &websocket::close(&content)).await;
                        }
                    }
                }
                Ok(None) => break,
                Err(violation) => return write(stream, &violation.close()).await,
            }
        }
        let deadline = if decoder.is_partial() {
            *began.get_or_insert_with(Instant::now) + MESSAGE_TIMEOUT
        } else {
            began = None;
            heard + PING_INTERVAL * if pinged { 2 } else { 1 }
        };
        tokio::select! {
            biased;
            () = stopped(&mut stop) => {
                forward(stream, notices).await?;
                return write(stream, &websocket::Violation(1001, "server stopped").close()).await;
            }
            notice = notices.recv() => match notice {
                Ok(notice) => write(stream, &websocket::text(&notice)).await?,
                Err(_) => return write(stream, &TOO_SLOW.close()).await,
            },
            read = stream.read_buf(&mut decoder.buffer) => {
                if read.ok()? == 0 {
                    return None;
                }
                heard = Instant::now();
                pinged = false;
            }
            () = sleep_until(deadline) => {
                if pinged || decoder.is_partial() {
                    return None;
                }
                pinged = true;
                write(stream, &websocket::ping()).await?;
            }
        }
    }
}

const TOO_SLOW: websocket::Violation = websocket::Violation(1013, "too slow to read notifications");

/// Sends the notices there are so far. `None` closes the connection.
async fn forward(
    stream: &mut (impl AsyncWrite + Unpin),
    notices: &mut broadcast::Receiver<Arc<str>>,
) -> Option<()> {
    use broadcast::error::TryRecvError::{Closed, Empty, Lagged};
    loop {
        match notices.try_recv() {
            Ok(notice) => write(stream, &websocket::text(&notice)).await?,
            Err(Empty | Closed) => return Some(()),
            Err(Lagged(_)) => {
                write(stream, &TOO_SLOW.close()).await?;
                return None;
            }
        }
    }
}

/// A JSON-RPC error, as a client sees it.
struct Problem {
    code: i32,
    data: Option<String>,
}

impl Problem {
    fn new(code: i32, data: impl Into<String>) -> Self {
        Self {
            code,
            data: Some(data.into()),
        }
    }

    fn reply(self, id: &Value) -> Value {
        let message = match self.code {
            PARSE_ERROR => "Parse error",
            INVALID_REQUEST => "Invalid Request",
            METHOD_NOT_FOUND => "Method not found",
            _ => "Invalid params",
        };
        let mut error = json!({ "code": self.code, "message": message });
        if let Some(data) = self.data {
            error["data"] = data.into();
        }
        json!({ "jsonrpc": "2.0", "id": id, "error": error })
    }
}

/// What a message in a batch comes to before the game thread sees it.
enum Prepared {
    Nothing,
    Reply(Value),
    /// The next of the calls to run. Without an id the client wants no answer.
    Call(Option<Value>),
}

impl Api {
    /// The outer `None` means the game has stopped, the inner one that the
    /// message needs no reply.
    async fn answer(&self, message: &str) -> Option<Option<String>> {
        let message = match serde_json::from_str(message) {
            Ok(message) => message,
            Err(error) => {
                let problem = Problem::new(PARSE_ERROR, error.to_string());
                return Some(Some(problem.reply(&Value::Null).to_string()));
            }
        };
        let (batch, messages) = match message {
            Value::Array(messages) => (true, messages),
            message => (false, vec![message]),
        };
        if messages.len() > MAX_BATCH {
            let problem = Problem::new(INVALID_REQUEST, "Too many requests in one batch");
            return Some(Some(problem.reply(&Value::Null).to_string()));
        }
        let mut calls = Vec::new();
        let started = self.notices.started();
        let messages = messages
            .into_iter()
            .map(|m| prepare(m, &mut calls, started));
        let prepared: Vec<_> = messages.collect();
        let mut results = if calls.is_empty() {
            Vec::new()
        } else {
            self.run(calls).await?
        }
        .into_iter();
        let replies = prepared.into_iter().filter_map(|prepared| match prepared {
            Prepared::Nothing => None,
            Prepared::Reply(reply) => Some(reply),
            Prepared::Call(id) => {
                let result = results.next()?;
                let id = id?;
                Some(match result {
                    Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
                    Err(CallError::InvalidParams(problem)) => {
                        Problem::new(INVALID_PARAMS, problem).reply(&id)
                    }
                    Err(CallError::Internal) => json!({
                        "jsonrpc": "2.0", "id": id,
                        "error": { "code": -32603, "message": "Internal error" }
                    }),
                })
            }
        });
        let mut replies: Vec<_> = replies.collect();
        Some(if batch {
            Some(Value::from(replies).to_string())
        } else {
            replies.pop().map(|reply| reply.to_string())
        })
    }

    async fn run(&self, calls: Vec<Call>) -> Option<Vec<Result<Value, CallError>>> {
        let (mut calls, mut profiles) = (calls, None);
        loop {
            let (reply, outcome) = oneshot::channel();
            let request = Request::Management {
                calls,
                profiles,
                reply,
            };
            self.requests.send(request).await?;
            match outcome.await.ok()? {
                Outcome::Done(results) => return Some(results),
                Outcome::Unknown(again, players, joins) => {
                    calls = again;
                    profiles = Some((joins, self.look_up(players).await));
                }
            }
        }
    }

    /// Asks the session service about players, one at a time. Those it doesn't
    /// know, or is too slow about, stay unknown.
    async fn look_up(&self, players: Vec<Query>) -> Vec<crate::game::management::Profile> {
        let server = self.session_server.clone();
        let (reply, found) = oneshot::channel();
        // Its own thread: the runtime would wait for a blocking task to stop.
        std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + LOOKUP_TIMEOUT;
            let found = players
                .iter()
                .take_while(|_| std::time::Instant::now() < deadline)
                .filter_map(|player| player.lookup(&server));
            let _ = reply.send(found.collect());
        });
        found.await.unwrap_or_default()
    }
}

fn prepare(message: Value, calls: &mut Vec<Call>, started: bool) -> Prepared {
    let Value::Object(mut message) = message else {
        let problem = Problem {
            code: INVALID_REQUEST,
            data: None,
        };
        return Prepared::Reply(problem.reply(&Value::Null));
    };
    let name = message.remove("method");
    // An answer to something the server never asked.
    if name.is_none() && (message.contains_key("result") || message.contains_key("error")) {
        return Prepared::Nothing;
    }
    let id = message.remove("id");
    if !matches!(
        id,
        None | Some(Value::Null | Value::String(_) | Value::Number(_))
    ) {
        let data = "Invalid request id - only String, Number and NULL supported";
        return Prepared::Reply(Problem::new(INVALID_REQUEST, data).reply(&Value::Null));
    }
    let Some(Value::String(name)) = name else {
        let problem = Problem {
            code: INVALID_REQUEST,
            data: None,
        };
        return Prepared::Reply(problem.reply(&id.unwrap_or_default()));
    };
    let bare = name.strip_prefix("minecraft:").unwrap_or(&name);
    if bare == "rpc.discover" {
        return match id {
            Some(id) => {
                let result = discover();
                Prepared::Reply(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
            }
            None => Prepared::Nothing,
        };
    }
    match find(&name, bare).and_then(|method| {
        if !started {
            return Err(Problem::new(
                INVALID_REQUEST,
                format!("Method cannot be dispatched pre server initialization: {name}"),
            ));
        }
        let param = param(method, message.remove("params"))?;
        Ok(Call { method, param })
    }) {
        Ok(call) => {
            calls.push(call);
            Prepared::Call(id)
        }
        Err(problem) => match id {
            Some(id) => Prepared::Reply(problem.reply(&id)),
            None => Prepared::Nothing,
        },
    }
}

fn find(name: &str, bare: &str) -> Result<&'static Method, Problem> {
    let unknown = || Problem::new(METHOD_NOT_FOUND, format!("Method not found: {name}"));
    let method = METHODS.iter().find(|method| method.name == bare);
    let method = method.ok_or_else(unknown)?;
    match method.action {
        Action::Call(_) | Action::CallWithProfiles(_) => Ok(method),
        Action::Notice => Err(unknown()),
    }
}

/// Picks the parameter out of a list or an object, and checks its shape.
fn param(method: &Method, params: Option<Value>) -> Result<Value, Problem> {
    let invalid = |data: &str| Err(Problem::new(INVALID_PARAMS, data));
    let Some((name, shape)) = method.param else {
        return match params {
            None => Ok(Value::Null),
            Some(Value::Array(params)) if params.is_empty() => Ok(Value::Null),
            _ => invalid("Expected no params, or an empty array"),
        };
    };
    let value = match params {
        Some(Value::Array(params)) => match <[Value; 1]>::try_from(params) {
            Ok([value]) => value,
            Err(_) => return invalid("Expected exactly one element in the params array"),
        },
        Some(Value::Object(mut params)) => match params.remove(name) {
            Some(value) => value,
            None => {
                return invalid(&format!(
                    "Params passed by-name, but expected param [{name}] does not exist"
                ));
            }
        },
        _ => return invalid("Expected params as array or named"),
    };
    match shape.check(&value) {
        Ok(()) => Ok(value),
        Err(problem) => invalid(&problem),
    }
}

/// An OpenRPC description of every method.
fn discover() -> Value {
    let mut schemas = Map::new();
    let methods: Vec<_> = METHODS
        .iter()
        .map(|method| {
            let params = method.param.iter().map(|(name, shape)| {
                json!({ "name": name, "required": true, "schema": shape.describe(&mut schemas) })
            });
            let params: Vec<_> = params.collect();
            let mut described = json!({
                "name": format!("minecraft:{}", method.name),
                "params": params,
            });
            if let Some((name, shape)) = method.result {
                let schema = shape.describe(&mut schemas);
                described["result"] = json!({ "name": name, "schema": schema });
            }
            described
        })
        .collect();
    json!({
        "openrpc": "1.3.2",
        "info": { "title": "Minecraft Server JSON-RPC", "version": API_VERSION },
        "methods": methods,
        "components": { "schemas": schemas },
    })
}

#[cfg(test)]
mod tests {
    use crate::world::wait::{HANG, skip};
    use std::net::SocketAddr;

    use tokio::{
        net::{TcpListener, TcpStream},
        sync::watch,
        time::timeout,
    };

    use super::*;
    use crate::remote::accept;

    /// The method table against the schema Mojang's data generator writes.
    #[test]
    fn methods_match_the_generated_schema() {
        let data = std::env::var("GLOWBERRY_DATA_DIR").expect("Cargo sets the data directory");
        let path = format!("{data}/reports/json-rpc-api-schema.json");
        let mut vanilla: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        for method in vanilla["methods"].as_array_mut().unwrap() {
            method.as_object_mut().unwrap().remove("description");
        }
        let ours = discover();
        for key in ["openrpc", "info", "components"] {
            assert_eq!(ours[key], vanilla[key]);
        }
        let names = |schema: &Value| {
            let methods = schema["methods"].as_array().unwrap().iter();
            methods
                .map(|method| method["name"].to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&ours), names(&vanilla));
        for (ours, vanilla) in ours["methods"]
            .as_array()
            .unwrap()
            .iter()
            .zip(vanilla["methods"].as_array().unwrap())
        {
            assert_eq!(ours, vanilla);
        }
    }

    /// A server whose game answers every call with its parameter.
    async fn service() -> (SocketAddr, watch::Sender<bool>, Notices) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let stop = watch::Sender::new(false);
        let (sender, mut queue) = tokio::sync::mpsc::channel(1);
        let requests = Asking {
            queue: sender,
            events: None,
        };
        let notices = Notices::new();
        let api = Arc::new(Api {
            access: Access {
                secret: "swordfish".to_owned().into(),
                origins: Vec::new(),
            },
            tls: None,
            notices: notices.clone(),
            requests,
            session_server: String::new(),
        });
        accept(listener, stop.subscribe(), move |peer| {
            session(peer, api.clone())
        });
        tokio::spawn(async move {
            while let Some(Request::Management { calls, reply, .. }) = queue.recv().await {
                let results = calls.into_iter().map(|call| Ok(call.param)).collect();
                let _ = reply.send(Outcome::Done(results));
            }
        });
        (address, stop, notices)
    }

    async fn connect(address: SocketAddr) -> TcpStream {
        let mut stream = TcpStream::connect(address).await.unwrap();
        stream
            .write_all(
                b"GET / HTTP/1.1\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\n\
                  Sec-WebSocket-Key: a\r\nAuthorization: Bearer swordfish\r\n\r\n",
            )
            .await
            .unwrap();
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(stream.read_u8().await.unwrap());
        }
        assert!(head.starts_with(b"HTTP/1.1 101 "));
        stream
    }

    /// The kind and content of the next frame, or `None` once the server hangs up.
    async fn frame(stream: &mut TcpStream) -> Option<(u8, Vec<u8>)> {
        let kind = stream.read_u8().await.ok()? & 15;
        let length = match stream.read_u8().await.ok()? {
            126 => stream.read_u16().await.ok()?.into(),
            length => usize::from(length),
        };
        let mut content = vec![0; length];
        stream.read_exact(&mut content).await.ok()?;
        Some((kind, content))
    }

    fn masked(first: u8, content: &[u8]) -> Vec<u8> {
        let length = (content.len() as u16).to_be_bytes();
        [&[first, 0xfe], &length[..], &[0; 4], content].concat()
    }

    fn masked_control(first: u8) -> Vec<u8> {
        vec![first, 0x80, 0, 0, 0, 0]
    }

    #[tokio::test]
    async fn hostile_frames_close_the_session() {
        let (address, _stop, _) = service().await;
        let huge = [&[0x81, 0xff][..], &(1u64 << 40).to_be_bytes(), &[0; 4]].concat();
        let fragments = [masked(0x01, &[b' '; 40_000]), masked(0x80, &[b' '; 40_000])].concat();
        for (status, bytes) in [
            (1009u16, huge),
            (1009, fragments),
            (1002, vec![0x81, 2, b'{', b'}']),
            (1007, masked(0x81, b"\xff")),
        ] {
            let mut stream = connect(address).await;
            stream.write_all(&bytes).await.unwrap();
            let (kind, content) = frame(&mut stream).await.unwrap();
            assert_eq!((kind, &content[..2]), (8, &status.to_be_bytes()[..]));
            assert_eq!(frame(&mut stream).await, None);
        }
    }

    #[tokio::test]
    async fn silent_and_slow_peers_are_dropped() {
        let (address, _stop, _) = service().await;
        // Half a handshake, half a message, and nothing at all after a ping.
        let mut half_open = TcpStream::connect(address).await.unwrap();
        half_open.write_all(b"GET / HTTP/1.1\r\n").await.unwrap();
        let mut slow = connect(address).await;
        slow.write_all(&masked(0x81, b"[]")[..7]).await.unwrap();
        let mut silent = connect(address).await;
        skip(LOGIN_TIMEOUT.max(MESSAGE_TIMEOUT)).await;
        let dropped = async {
            assert_eq!(half_open.read(&mut [0]).await.unwrap_or(0), 0);
            assert_eq!(frame(&mut slow).await, None);
        };
        timeout(HANG, dropped).await.unwrap();
        skip(PING_INTERVAL).await;
        let ping = timeout(HANG, frame(&mut silent)).await.unwrap();
        assert_eq!(ping, Some((9, Vec::new())));
        skip(PING_INTERVAL).await;
        assert_eq!(timeout(HANG, frame(&mut silent)).await.unwrap(), None);
    }

    #[tokio::test]
    async fn pings_do_not_extend_a_message() {
        let (address, _stop, _) = service().await;
        let mut stream = connect(address).await;
        // Pings alone keep a session open for as long as they come.
        let ping = masked_control(0x89);
        for _ in 0..4 {
            stream.write_all(&ping).await.unwrap();
            assert_eq!(frame(&mut stream).await, Some((10, Vec::new())));
            skip(PING_INTERVAL / 2).await;
        }
        let started = Instant::now();
        stream.write_all(&masked(0x01, b"[")).await.unwrap();
        loop {
            if stream.write_all(&ping).await.is_err() || frame(&mut stream).await.is_none() {
                break;
            }
            assert!(started.elapsed() < MESSAGE_TIMEOUT * 2, "still open");
            skip(MESSAGE_TIMEOUT / 4).await;
        }
        assert!(started.elapsed() >= MESSAGE_TIMEOUT);
    }

    #[tokio::test]
    async fn batches_notices_and_the_stop_reach_a_client() {
        let (address, stop, notices) = service().await;
        let mut stream = connect(address).await;
        let early = masked(0x81, br#"{"id":1,"method":"server/status"}"#);
        stream.write_all(&early).await.unwrap();
        let (_, reply) = frame(&mut stream).await.unwrap();
        let reply: Value = serde_json::from_slice(&reply).unwrap();
        assert_eq!(reply["error"]["code"], -32600);
        assert_eq!(
            reply["error"]["data"],
            "Method cannot be dispatched pre server initialization: server/status"
        );
        notices.start();
        let (_, notice) = frame(&mut stream).await.unwrap();
        assert_eq!(
            notice,
            br#"{"jsonrpc":"2.0","method":"minecraft:notification/server/started"}"#
        );

        // Nesting this deep would overflow a naive parser's stack.
        let call = br#"[{"id":1,"method":"server/save","params":[true]},{"method":"players"}]"#;
        let calls = [masked(0x81, call), masked(0x81, &vec![b'['; 60_000])].concat();
        stream.write_all(&calls).await.unwrap();
        let (_, reply) = frame(&mut stream).await.unwrap();
        assert_eq!(reply, br#"[{"id":1,"jsonrpc":"2.0","result":true}]"#);
        let (_, reply) = frame(&mut stream).await.unwrap();
        assert!(reply.starts_with(br#"{"error":{"code":-32700"#));

        notices.send("server/saved");
        let (_, notice) = frame(&mut stream).await.unwrap();
        assert_eq!(
            notice,
            br#"{"jsonrpc":"2.0","method":"minecraft:notification/server/saved"}"#
        );
        stop.send_replace(true);
        let (kind, content) = frame(&mut stream).await.unwrap();
        assert_eq!((kind, &content[..2]), (8, &1001u16.to_be_bytes()[..]));
        timeout(HANG, stop.closed()).await.unwrap();
    }

    /// One reply per request, worked out without a game to run calls.
    #[test]
    fn malformed_requests_get_their_error() {
        let code = |message: Value| match prepare(message, &mut Vec::new(), true) {
            Prepared::Reply(reply) => reply["error"]["code"].as_i64(),
            Prepared::Nothing => Some(0),
            Prepared::Call(_) => None,
        };
        let list = "allowlist/add";
        for (expected, message) in [
            (Some(-32600), json!(5)),
            (Some(-32600), json!({})),
            (Some(-32600), json!({ "id": 1 })),
            (Some(-32600), json!({ "id": [1], "method": "allowlist" })),
            (
                Some(-32601),
                json!({ "id": 1, "method": "other:allowlist" }),
            ),
            (
                Some(-32601),
                json!({ "id": 1, "method": "notification/server/saved" }),
            ),
            (Some(-32602), json!({ "id": 1, "method": list })),
            (
                Some(-32602),
                json!({ "id": 1, "method": list, "params": [[], []] }),
            ),
            (
                Some(-32602),
                json!({ "id": 1, "method": list, "params": [[{ "id": "x" }]] }),
            ),
            (
                Some(-32602),
                json!({ "id": 1, "method": list, "params": { "remove": [] } }),
            ),
            (
                Some(-32602),
                json!({ "id": 1, "method": "ip_bans/add", "params": [[
                    { "ip": "192.0.2.1", "expires": "9999-12-31T23:59:59-01:00" }
                ]] }),
            ),
            (Some(0), json!({ "method": "nope" })),
            (Some(0), json!({ "id": 1, "result": 1 })),
            (None, json!({ "id": null, "method": "minecraft:allowlist" })),
            (
                None,
                json!({ "method": list, "params": { "add": [{}], "extra": 1 } }),
            ),
        ] {
            assert_eq!(code(message.clone()), expected, "{message}");
        }
    }
}
