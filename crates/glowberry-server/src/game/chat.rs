//! Signing is per sender. Acknowledgements belong to the receiving connection,
//! including when the recipient hasn't supplied a key of their own.
use super::*;
use glowberry_protocol::packets::config::Visibility;
use play::{ChatInput, Session, Signature, Signed};
use std::collections::VecDeque;

const WINDOW: usize = 20;
const INVALID: &str = "multiplayer.disconnect.chat_validation_failed";
const MISSING: &str = "chat.disabled.missingProfileKey";
const BAD_COMMAND: &str = "chat.disabled.invalid_command_signature";

#[derive(Default)]
pub(super) struct State {
    chain: Option<Box<Chain>>,
    inbox: Option<Box<Inbox>>,
}

struct Chain {
    session: Session,
    next: Option<i32>,
    timestamp: i64,
}

struct Inbox {
    entries: VecDeque<Option<Signature>>,
    acknowledged: u32,
}

impl Inbox {
    fn advance(&mut self, n: usize) -> bool {
        if n > self.entries.len() - WINDOW {
            return false;
        }
        self.entries.drain(..n);
        self.acknowledged >>= n.min(WINDOW) as u32;
        true
    }
    fn track(&mut self, sig: &Signature) -> bool {
        if self.entries.back().and_then(Option::as_ref) == Some(sig) {
            return true;
        }
        if self.entries.len() == 4096 {
            return false;
        }
        self.entries.push_back(Some(sig.clone()));
        true
    }
}

impl State {
    pub(super) fn session(&self) -> Option<&Session> {
        self.chain.as_ref().map(|c| &c.session)
    }
    fn advance(&mut self, n: i32) -> bool {
        n == 0 || self.inbox.as_mut().is_some_and(|i| i.advance(n as usize))
    }
    fn seen(&mut self, input: &ChatInput) -> Option<Vec<Signature>> {
        if !self.advance(input.offset) || input.bits >> WINDOW != 0 {
            return None;
        }
        let mut seen = Vec::new();
        let mut checksum = 1u8;
        if let Some(inbox) = &mut self.inbox {
            if inbox.acknowledged & !input.bits != 0 {
                return None;
            }
            inbox.acknowledged = input.bits;
            for (index, slot) in inbox.entries.iter_mut().take(WINDOW).enumerate() {
                if input.bits & (1 << index) == 0 {
                    *slot = None;
                    continue;
                }
                let sig = slot.as_ref()?;
                let hash = sig
                    .iter()
                    .fold(1u8, |a, b| a.wrapping_mul(31).wrapping_add(*b));
                checksum = checksum.wrapping_mul(31).wrapping_add(hash);
                seen.push(sig.clone());
            }
        } else if input.bits != 0 {
            return None;
        }
        (input.checksum == 0 || input.checksum == checksum.max(1)).then_some(seen)
    }
}

fn now() -> i64 {
    crate::host::system_time()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

// The wire uses SubjectPublicKeyInfo. ring expects the enclosed PKCS#1 key.
// Both the 2048 bit profile and larger authority keys use two-byte lengths.
#[cfg(not(target_arch = "wasm32"))]
fn rsa(key: &[u8]) -> Option<&[u8]> {
    const RSA_ENCRYPTION: &[u8] = b"\x30\x0d\x06\x09\x2a\x86\x48\x86\xf7\x0d\x01\x01\x01\x05\x00";
    let [0x30, 0x82, a, b, rest @ ..] = key else {
        return None;
    };
    let [3, 0x82, c, d, 0, body @ ..] = rest.strip_prefix(RSA_ENCRYPTION)? else {
        return None;
    };
    (usize::from(u16::from_be_bytes([*a, *b])) == key.len() - 4
        && usize::from(u16::from_be_bytes([*c, *d])) == body.len() + 1)
        .then_some(body)
}

#[cfg(not(target_arch = "wasm32"))]
fn trusted(keys: &[Vec<u8>], uuid: Uuid, s: &Session) -> bool {
    use ring::signature::*;
    if rsa(&s.key).is_none() {
        return false;
    }
    let payload = [uuid.as_bytes().as_slice(), &s.expires.to_be_bytes(), &s.key].concat();
    keys.iter().filter_map(|key| rsa(key)).any(|key| {
        UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA1_FOR_LEGACY_USE_ONLY, key)
            .verify(&payload, &s.proof)
            .is_ok()
    })
}

#[cfg(target_arch = "wasm32")]
fn trusted(_: &[Vec<u8>], _: Uuid, _: &Session) -> bool {
    false
}

impl Chain {
    fn verify(
        &mut self,
        uuid: Uuid,
        input: &ChatInput,
        raw: &str,
        seen: Vec<Signature>,
    ) -> Result<Signed, &'static str> {
        let (_, signature) = input.signatures.first().ok_or(MISSING)?;
        if self.session.expires < now() {
            return Err("chat.disabled.expiredProfileKey");
        }
        let index = self.next.take().ok_or("chat.disabled.chain_broken")?;
        if input.timestamp < self.timestamp {
            return Err("chat.disabled.out_of_order_chat");
        }
        let mut payload = Vec::with_capacity(60 + raw.len() + 256 * seen.len());
        payload.extend(1i32.to_be_bytes());
        payload.extend(uuid.as_bytes());
        payload.extend(self.session.id.as_bytes());
        payload.extend(index.to_be_bytes());
        payload.extend(input.salt.to_be_bytes());
        payload.extend(input.timestamp.div_euclid(1000).to_be_bytes());
        payload.extend((raw.len() as i32).to_be_bytes());
        payload.extend(raw.as_bytes());
        payload.extend((seen.len() as i32).to_be_bytes());
        for sig in &seen {
            payload.extend_from_slice(&**sig);
        }
        #[cfg(not(target_arch = "wasm32"))]
        let valid = rsa(&self.session.key).is_some_and(|key| {
            use ring::signature::*;
            UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, key)
                .verify(&payload, &**signature)
                .is_ok()
        });
        #[cfg(target_arch = "wasm32")]
        let valid = false;
        if !valid {
            return Err("chat.disabled.invalid_signature");
        }
        self.next = index.checked_add(1);
        self.timestamp = input.timestamp;
        Ok(Signed {
            index,
            signature: signature.clone(),
            salt: input.salt,
            seen,
        })
    }
}

impl Game {
    fn chat_disconnect(&mut self, index: usize, key: &'static str) {
        let p = &self.players[index];
        p.send(&play::Disconnect(&Text::translate(key, [])));
        self.leave(p.conn, None);
    }

    pub(super) fn session_update(&mut self, index: usize, session: Session) {
        let p = &mut self.players[index];
        let config = &self.shared.config;
        if !config.online_mode {
            return;
        }
        if let Some(old) = p.chat.session() {
            if old.key == session.key
                && old.proof == session.proof
                && old.expires == session.expires
            {
                return;
            }
            if old.expires > session.expires {
                return self.chat_disconnect(index, "multiplayer.disconnect.expired_public_key");
            }
        }
        if config.certificate_keys.is_empty() {
            return;
        }
        if !trusted(&config.certificate_keys, p.uuid, &session) {
            return self
                .chat_disconnect(index, "multiplayer.disconnect.invalid_public_key_signature");
        }
        let uuid = p.uuid;
        p.chat.chain = Some(Box::new(Chain {
            session,
            next: Some(0),
            timestamp: 0,
        }));
        self.broadcast(&play::SessionUpdate(
            uuid,
            self.players[index].chat.session().unwrap(),
        ));
    }

    pub(super) fn chat_ack(&mut self, index: usize, n: i32) {
        if !self.players[index].chat.advance(n) {
            self.chat_disconnect(index, INVALID)
        }
    }

    pub(super) fn chat_input(
        &mut self,
        index: usize,
        text: &str,
        command: bool,
        input: Option<&ChatInput>,
    ) {
        let p = &mut self.players[index];
        let seen = match input {
            Some(input) => match p.chat.seen(input) {
                Some(v) => v,
                None => return self.chat_disconnect(index, INVALID),
            },
            None => Vec::new(),
        };
        if text.chars().any(|c| c < ' ' || c == '§' || c == '\u{7f}') {
            return self.chat_disconnect(index, "multiplayer.disconnect.illegal_characters");
        }
        if !command && p.client.visibility == Visibility::Hidden {
            p.out.send(encode(&play::SystemChat {
                text: &Text::translate("chat.disabled.options", []).color("red"),
                overlay: false,
            }));
            return;
        }
        let secure = self.shared.config.secure_chat();
        let arg = if !command {
            Some(("", text))
        } else if secure || input.is_some() {
            commands::signable(self, index, text)
        } else {
            None
        };
        let p = &mut self.players[index];
        let result = match (arg, input) {
            (Some(_), None) if secure => Err(BAD_COMMAND),
            (_, Some(i))
                if !i.signatures.is_empty()
                    && (i.signatures.len() != 1
                        || arg.map(|a| a.0) != Some(i.signatures[0].0.as_str())) =>
            {
                if let Some(c) = &mut p.chat.chain {
                    c.next = None;
                }
                Err(BAD_COMMAND)
            }
            (Some((_, raw)), Some(i)) => match &mut p.chat.chain {
                Some(chain) => chain.verify(p.uuid, i, raw, seen).map(Some),
                None if secure => Err(MISSING),
                None => Ok(None),
            },
            _ => Ok(None),
        };
        let conn = p.conn;
        let config = &self.shared.config;
        let (debt, limit) = if command {
            (&mut p.command_spam, config.command_spam_threshold_seconds)
        } else {
            (&mut p.chat_spam, config.chat_spam_threshold_seconds)
        };
        let mut kick = false;
        if (command || result.is_ok())
            && limit > 0
            && !self
                .shared
                .admin
                .read()
                .expect("admin lists")
                .is_operator(p.uuid)
        {
            *debt = debt.saturating_add(20);
            kick = *debt >= limit.saturating_mul(20);
        }
        match result {
            Err(key) => {
                p.send(&play::SystemChat {
                    text: &Text::translate(key, []).color("red"),
                    overlay: false,
                });
            }
            Ok(signed) => {
                self.signed = signed.map(|s| (input.unwrap().timestamp, s));
                if command {
                    commands::execute(self, index, text)
                } else {
                    #[cfg(feature = "plugins")]
                    let plugin = self.plugin_events & plugins::CHAT != 0;
                    #[cfg(not(feature = "plugins"))]
                    let plugin = false;
                    if plugin {
                        #[cfg(feature = "plugins")]
                        self.plugin_chat(index, text);
                    } else {
                        self.relay_chat(index, text);
                    }
                }
                self.signed = None;
            }
        }
        if kick && let Some(i) = self.locate(conn) {
            self.chat_disconnect(i, "disconnect.spam")
        }
    }

    pub(super) fn relay_chat(&mut self, index: usize, text: &str) {
        let sender = &self.players[index];
        let prefix = if self.signed.is_some() {
            ""
        } else {
            "[Not Secure] "
        };
        info!("{prefix}<{}> {text}", sender.name);
        self.deliver(index, text, None, self.chat_type, None, None);
    }

    pub(super) fn deliver(
        &mut self,
        index: usize,
        text: &str,
        decoration: Option<Text>,
        kind: i32,
        targets: Option<(Vec<ConnId>, i32)>,
        team: Option<Text>,
    ) {
        let sender = &self.players[index];
        let uuid = sender.uuid;
        let conn = sender.conn;
        let filter_sender = sender.client.text_filtering;
        let name = commands::display_name(self.world.board(), sender);
        let masks = self.masks.take();
        let mut hidden = false;
        let signed = self.signed.take();
        let timestamp = signed.as_ref().map_or_else(now, |s| s.0);
        // Cache one body for each mask,
        // excluding outgoing whispers whose target name changes each time.
        let mut bodies: [Option<(i32, Bytes)>; 2] = [None, None];
        let mut overflow = Vec::new();
        let mut send = |p: &mut Player, chat_type, target_name: Option<&Text>| {
            if p.client.visibility != Visibility::Full {
                return;
            }
            let mask = if p.conn != conn && (filter_sender || p.client.text_filtering) {
                match masks.as_deref().and_then(|m| m.first()) {
                    Some(filter::Mask::Hide) => {
                        hidden = true;
                        return;
                    }
                    Some(filter::Mask::Replace(words)) => words.as_slice(),
                    _ => &[],
                }
            } else {
                &[]
            };
            let signed = signed.as_ref().map(|s| &s.1);
            let packet = play::PlayerChat {
                global_index: p.chat_index,
                sender: uuid,
                content: text,
                timestamp,
                chat_type,
                sender_name: &name,
                target_name,
                decorated_content: decoration.as_ref(),
                signed,
                mask,
            };
            if target_name.is_some() && (team.is_none() || p.conn == conn) {
                p.send(&packet);
            } else {
                let slot = &mut bodies[usize::from(!mask.is_empty())];
                let (index, body) = slot.get_or_insert_with(|| (p.chat_index, encode(&packet)));
                p.send_bytes(if *index == p.chat_index {
                    body.clone()
                } else {
                    encode(&packet)
                });
            }
            p.chat_index = p.chat_index.wrapping_add(1);
            if let Some(s) = signed {
                let inbox = p.chat.inbox.get_or_insert_with(|| {
                    Box::new(Inbox {
                        entries: {
                            let mut slots = VecDeque::with_capacity(32);
                            slots.resize(WINDOW, None);
                            slots
                        },
                        acknowledged: 0,
                    })
                });
                if !inbox.track(&s.signature) {
                    overflow.push(p.conn)
                }
            }
        };
        if let Some((targets, outgoing)) = targets.as_ref()
            && let Some(title) = team.as_ref()
        {
            for p in self.all_players_mut().filter(|p| targets.contains(&p.conn)) {
                send(
                    p,
                    if p.conn == conn { *outgoing } else { kind },
                    Some(title),
                )
            }
        } else if let Some((targets, outgoing)) = targets {
            for target in targets {
                let Some(name) = self
                    .all_players()
                    .find(|p| p.conn == target)
                    .map(|p| commands::display_name(self.world.board(), p))
                else {
                    continue;
                };
                send(&mut self.players[index], outgoing, Some(&name));
                if let Some(p) = self.all_players_mut().find(|p| p.conn == target) {
                    send(p, kind, None)
                }
            }
        } else {
            for p in self.all_players_mut() {
                send(p, kind, None)
            }
        }
        for id in overflow {
            if let Some(i) = self.locate(id) {
                self.chat_disconnect(i, "multiplayer.disconnect.too_many_pending_chats")
            }
        }
        if hidden && let Some(sender) = self.all_players().find(|p| p.conn == conn) {
            sender.send(&play::SystemChat {
                text: &Text::translate("chat.filtered_full", []).color("gray"),
                overlay: false,
            });
        }
    }
}
