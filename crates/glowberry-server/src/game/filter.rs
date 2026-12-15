//! A configured filter owns one ordered queue. Keep the inbound admission
//! permit until the result is applied so outstanding work remains bounded.
#[cfg(not(target_arch = "wasm32"))]
use super::*;

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
#[derive(Default, Debug, PartialEq)]
pub(super) enum Mask {
    #[default]
    Pass,
    Hide,
    Replace(Vec<u64>),
}

impl Mask {
    pub(super) fn apply(&self, text: &str) -> Option<String> {
        match self {
            Self::Pass => None,
            Self::Hide => Some(String::new()),
            Self::Replace(words) => {
                let units: Vec<_> = text
                    .encode_utf16()
                    .enumerate()
                    .map(|(i, ch)| {
                        if words
                            .get(i / 64)
                            .is_some_and(|word| word & (1 << (i % 64)) != 0)
                        {
                            u16::from(b'#')
                        } else {
                            ch
                        }
                    })
                    .collect();
                Some(String::from_utf16_lossy(&units))
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod certificate;
#[cfg(not(target_arch = "wasm32"))]
pub(super) use native::Worker;
#[cfg(not(target_arch = "wasm32"))]
mod native {
    use super::*;
    use base64::prelude::*;
    use play::Serverbound as Packet;
    use serde_json::{Value, json};
    use std::sync::mpsc::{SyncSender, sync_channel};

    const CAPACITY: usize = 32;

    struct Job {
        deadline: std::time::Instant,
        reply: SyncSender<Vec<Mask>>,
        uuid: Uuid,
        name: String,
        lines: Vec<String>,
    }
    // The game retains the packet and its admission permit. Dropping the
    // receiver on timeout makes a late response harmless.
    struct Pending {
        conn: ConnId,
        event: Event,
        deadline: std::time::Instant,
        reply: Option<Receiver<Vec<Mask>>>,
        lines: usize,
    }

    pub(in crate::game) struct Worker {
        tx: SyncSender<Job>,
        pending: std::collections::VecDeque<Pending>,
        timeout: Duration,
    }

    impl Worker {
        pub(in crate::game) fn new(config: &crate::config::Config) -> Option<Box<Self>> {
            let raw = config.text_filtering_config.trim();
            if raw.is_empty() {
                return None;
            }
            let data: Value = serde_json::from_str(raw).unwrap_or(Value::Null);
            let mut certificate = match config.text_filtering_version {
                0 if data["apiKey"].as_str().is_some_and(|key| !key.is_empty())
                    && data["apiServer"].is_string() =>
                {
                    None
                }
                1 if data["apiServer"].is_string() && data["fullyFilteredEvents"].is_array() => {
                    match certificate::Certificate::load(&data) {
                        Some(cert) => Some(cert),
                        None => {
                            warn!(
                                "Could not load text filter credentials. Check the certificate configuration and OpenSSL installation"
                            );
                            return None;
                        }
                    }
                }
                _ => {
                    warn!("Invalid or unsupported text filtering configuration");
                    return None;
                }
            };
            let timeout = if certificate.is_some() {
                Duration::from_millis(data["connectionReadTimeoutMs"].as_u64().unwrap_or(2000))
            } else {
                Duration::from_secs(5)
            };
            let (tx, requests) = sync_channel::<Job>(CAPACITY);
            std::thread::Builder::new()
                .name("text filter".into())
                .spawn(move || {
                    for job in requests {
                        if std::time::Instant::now() >= job.deadline {
                            continue;
                        }
                        let masks = job
                            .lines
                            .iter()
                            .map(|line| {
                                if line.is_empty() {
                                    Mask::Pass
                                } else {
                                    request(
                                        &data,
                                        certificate.as_mut(),
                                        job.uuid,
                                        &job.name,
                                        line,
                                        job.deadline,
                                    )
                                    .unwrap_or(Mask::Hide)
                                }
                            })
                            .collect();
                        let _ = job.reply.send(masks);
                    }
                })
                .expect("start text filter");
            Some(Box::new(Self {
                tx,
                pending: Default::default(),
                timeout,
            }))
        }
    }

    impl Game {
        pub(in crate::game) fn queue_text(
            &mut self,
            index: usize,
            packet: Packet,
            permit: InboundPermit,
        ) {
            let p = &self.players[index];
            let lines = match &packet {
                Packet::Chat(i) => vec![i.text.clone()],
                Packet::ChatCommand(cmd) => commands::signable(self, index, cmd)
                    .map(|(_, text)| text.to_owned())
                    .into_iter()
                    .collect(),
                Packet::SignedCommand(i) => commands::signable(self, index, &i.text)
                    .map(|(_, text)| text.to_owned())
                    .into_iter()
                    .collect(),
                Packet::ChatAck(_) | Packet::ChatSession(_) => Vec::new(),
                Packet::SignUpdate { lines, .. } => lines.to_vec(),
                Packet::EditBook { pages, title, .. } => {
                    pages.iter().chain(title).cloned().collect()
                }
                _ => unreachable!(),
            };
            let conn = p.conn;
            let filter = self.filter.as_mut().unwrap();
            // Only wait for an earlier packet from this connection. Acks,
            // session changes and ordinary commands never visit the worker.
            if lines.is_empty() && !filter.pending.iter().any(|item| item.conn == conn) {
                self.apply_packet(index, packet);
                return;
            }
            let now = std::time::Instant::now();
            let deadline = now.checked_add(filter.timeout).unwrap_or(now);
            let count = lines.len();
            let reply = if lines.is_empty() {
                None
            } else {
                let (reply, rx) = sync_channel(1);
                // A full or closed channel drops the sender, giving the same
                // result as a failed request.
                let _ = filter.tx.try_send(Job {
                    deadline,
                    reply,
                    uuid: p.uuid,
                    name: p.name.clone(),
                    lines,
                });
                Some(rx)
            };
            filter.pending.push_back(Pending {
                conn,
                event: Event::Packet {
                    conn,
                    packet,
                    permit,
                },
                deadline,
                reply,
                lines: count,
            });
            if filter.pending.len() > CAPACITY {
                self.filtered();
            }
        }

        pub(in crate::game) fn filtered(&mut self) {
            while let Some(worker) = self.filter.as_mut() {
                let Some(item) = worker.pending.front() else {
                    break;
                };
                let masks = match &item.reply {
                    None => Vec::new(),
                    Some(rx) => match rx.try_recv() {
                        Ok(masks) => masks,
                        Err(TryRecvError::Empty)
                            if worker.pending.len() <= CAPACITY
                                && std::time::Instant::now() < item.deadline =>
                        {
                            break;
                        }
                        Err(_) => (0..item.lines).map(|_| Mask::Hide).collect(),
                    },
                };
                let item = worker.pending.pop_front().unwrap();
                self.masks = Some(masks);
                self.handle(item.event);
                self.masks = None;
            }
        }
    }

    fn request(
        config: &Value,
        certificate: Option<&mut certificate::Certificate>,
        uuid: Uuid,
        name: &str,
        text: &str,
        deadline: std::time::Instant,
    ) -> Option<Mask> {
        deadline.checked_duration_since(std::time::Instant::now())?;
        let (scheme, base) = config["apiServer"].as_str()?.split_once("://")?;
        let authority = base.split(['/', '?', '#']).next()?;
        let modern = certificate.is_some();
        let path = if modern {
            config["apiPath"].as_str()?
        } else {
            config["endpoints"]["chat"].as_str().unwrap_or("v1/chat")
        };
        let url = format!("{scheme}://{authority}/{}", path.trim_start_matches('/'));
        let rule = config["ruleId"].as_i64().unwrap_or(1);
        let server = config["serverId"].as_str().unwrap_or("");
        let room = config["roomId"].as_str().unwrap_or("Java:Chat");
        let body = if modern {
            json!({"userId":uuid.to_string(),"userDisplayName":name,"server":server,"room":room,"area":"JavaChatRealms","data":text,"language":"*"})
        } else if path == "v1/chat" {
            json!({"rule":rule,"server":server,"room":room,"player":uuid.to_string(),"player_display_name":name,"text":text,"language":"*"})
        } else {
            json!({"rule_id":rule.to_string(),"category":server,"subcategory":room,"user_id":uuid.to_string(),"user_display_name":name,"text":text,"language":"*"})
        };
        let auth = match certificate {
            Some(cert) => cert.bearer(config)?.to_owned(),
            None => format!(
                "Basic {}",
                BASE64_STANDARD.encode(config["apiKey"].as_str()?)
            ),
        };
        let timeout = deadline.checked_duration_since(std::time::Instant::now())?;
        let mut reply = crate::auth::agent(&url, timeout)
            .post(&url)
            .header("Content-Type", "application/json; charset=utf-8")
            .header("Authorization", auth)
            .send(body.to_string())
            .ok()?;
        if !reply.status().is_success() {
            return None;
        }
        let data: Value = serde_json::from_str(
            &reply
                .body_mut()
                .with_config()
                .limit(65536)
                .read_to_string()
                .ok()?,
        )
        .ok()?;
        parse(config, text, &data, modern)
    }

    fn parse(config: &Value, text: &str, data: &Value, modern: bool) -> Option<Mask> {
        let indices = if modern {
            let result = data.get("result")?.as_object()?;
            if result.get("filtered") == Some(&Value::Bool(false)) {
                return Some(Mask::Pass);
            }
            let blocked = config["fullyFilteredEvents"].as_array()?;
            if result
                .get("events")
                .and_then(Value::as_array)
                .is_some_and(|events| events.iter().any(|e| blocked.contains(&e["id"])))
            {
                return Some(Mask::Hide);
            }
            result
                .get("redactedTextIndex")
                .and_then(Value::as_array)
                .map_or(&[][..], Vec::as_slice)
        } else {
            if data["response"] == true {
                return Some(Mask::Pass);
            }
            data["hashed"].as_str()?;
            data["hashes"].as_array()?.as_slice()
        };
        mask(text, indices, config["hashesToDrop"].as_i64().unwrap_or(-1))
    }

    #[test]
    fn redactions_use_utf16_and_honour_full_filter_events() {
        let config = json!({"fullyFilteredEvents":["hide"]});
        let legacy = json!({"hashed":"abc","hashes":[2]});
        let modern = json!({"result":{"filtered":true,"redactedTextIndex":[2]}});
        for (reply, version) in [(&legacy, false), (&modern, true)] {
            let mask = parse(&config, "🦊b", reply, version).unwrap();
            assert_eq!(mask.apply("🦊b").as_deref(), Some("🦊#"));
        }
        assert_eq!(
            parse(
                &config,
                "test",
                &json!({"result":{"events":[{"id":"hide"}]}}),
                true
            ),
            Some(Mask::Hide)
        );
        assert_eq!(
            parse(&json!({"hashesToDrop":1}), "test", &legacy, false),
            Some(Mask::Hide)
        );
    }

    fn mask(text: &str, indices: &[Value], threshold: i64) -> Option<Mask> {
        if indices.is_empty() {
            return Some(Mask::Pass);
        }
        let len = text.encode_utf16().count();
        if (threshold == 0 && indices.len() == len)
            || (threshold > 0 && indices.len() >= threshold as usize)
        {
            return Some(Mask::Hide);
        }
        let mut words = Vec::new();
        for index in indices {
            let i = usize::try_from(index.as_u64()?).ok()?;
            if i >= len {
                continue;
            }
            if words.len() <= i / 64 {
                words.resize(i / 64 + 1, 0);
            }
            words[i / 64] |= 1 << (i % 64);
        }
        Some(Mask::Replace(words))
    }
}
