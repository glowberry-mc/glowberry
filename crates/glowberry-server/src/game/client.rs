//! A connection can visit configuration again. Only the socket task sees
//! configuration packets. The game owns the player only during play.
use super::*;
use glowberry_mod_api::{ClientAction as Action, ClientEvent, PackResult};
use glowberry_protocol::packets::{
    common::{ClientUpdate, Cookie, PackAnswer},
    config::ResourcePackPush,
};

#[derive(Clone, Copy)]
pub(super) enum Owner {
    Native(usize),
    #[cfg(feature = "plugins")]
    Plugin(u64),
}

pub(crate) enum Reply {
    Pack(PackAnswer),
    Cookie(Cookie),
}

impl Reply {
    fn event(&self) -> ClientEvent<'_> {
        match self {
            Self::Cookie(cookie) => ClientEvent::Cookie {
                key: &cookie.key,
                value: cookie.value.as_deref(),
            },
            Self::Pack(answer) => ClientEvent::Pack {
                id: *answer.id.as_bytes(),
                result: [
                    PackResult::Loaded,
                    PackResult::Declined,
                    PackResult::DownloadFailed,
                    PackResult::Accepted,
                    PackResult::Downloaded,
                    PackResult::InvalidUrl,
                    PackResult::ReloadFailed,
                    PackResult::Discarded,
                ][answer.status as usize],
            },
        }
    }
}

#[derive(Default)]
pub(crate) struct Requests {
    packs: Vec<(Uuid, bool, Owner)>,
    cookies: Vec<(String, Owner)>,
    pub packets: Option<Vec<Bytes>>,
    replies: Vec<(Owner, Reply)>,
}

impl Requests {
    pub fn waiting(&self) -> bool {
        !self.packs.is_empty() || !self.cookies.is_empty()
    }

    pub fn answer(&mut self, reply: Reply) -> Result<(), &'static str> {
        let mut declined = false;
        let owner = match &reply {
            Reply::Cookie(cookie) => {
                let at = self
                    .cookies
                    .iter()
                    .position(|(key, _)| *key == cookie.key)
                    .ok_or(crate::net::UNEXPECTED_COOKIE)?;
                self.cookies.swap_remove(at).1
            }
            Reply::Pack(answer) => {
                let Some(at) = self.packs.iter().position(|(id, ..)| *id == answer.id) else {
                    return Ok(());
                };
                let (_, required, owner) = self.packs[at];
                declined = required && answer.status == 1;
                if answer.finished() {
                    self.packs.swap_remove(at);
                }
                owner
            }
        };
        if self.replies.len() >= 64 {
            return Err("disconnect.packetError");
        }
        self.replies.push((owner, reply));
        if declined {
            return Err(crate::net::PACK_DECLINED);
        }
        Ok(())
    }

    fn packet(&mut self, owner: Owner, action: Action) -> Option<Bytes> {
        let configuring = self.packets.is_some();
        let prompt;
        let update = match &action {
            Action::PushPack {
                id,
                url,
                hash,
                required,
                prompt: text,
            } => {
                let id = Uuid::from_bytes(*id);
                if self.packs.len() == 16 || self.packs.iter().any(|(key, ..)| *key == id) {
                    return None;
                }
                self.packs.push((id, *required, owner));
                prompt = text
                    .as_ref()
                    .map(|s| glowberry_nbt::Tag::string(s.as_str()));
                ClientUpdate::Push(ResourcePackPush {
                    id,
                    url,
                    hash,
                    required: *required,
                    prompt: prompt.as_ref(),
                })
            }
            Action::RemovePack(id) => {
                let id = id.map(Uuid::from_bytes);
                self.packs
                    .retain(|(key, ..)| id.is_some_and(|id| *key != id));
                ClientUpdate::Remove(id)
            }
            Action::RequestCookie(key) => {
                if self.cookies.len() == 16 || self.cookies.iter().any(|(k, _)| k == key) {
                    return None;
                }
                self.cookies.push((key.clone(), owner));
                ClientUpdate::Request(key)
            }
            Action::StoreCookie { key, value } => ClientUpdate::Store(key, value),
            Action::ReportDetails(entries) => ClientUpdate::Details(entries),
            Action::Reconfigure => return None,
        };
        Some(update.encode(configuring))
    }
}

pub(super) fn valid(action: &Action) -> bool {
    let cookie = |key: &str| {
        key.len() <= 256
            && glowberry_protocol::codec::valid_identifier(key)
            && key
                .split_once(':')
                .is_some_and(|(ns, path)| !ns.is_empty() && !path.is_empty())
    };
    match action {
        Action::PushPack {
            url, hash, prompt, ..
        } => {
            url.len() <= 2048
                && crate::net::is_web_link(url)
                && (hash.is_empty()
                    || (hash.len() == 40 && hash.bytes().all(|c| c.is_ascii_hexdigit())))
                && prompt.as_ref().is_none_or(|s| s.len() <= 1024)
        }
        Action::StoreCookie { key, value } => cookie(key) && value.len() <= 5120,
        Action::RequestCookie(key) => cookie(key),
        Action::ReportDetails(entries) => {
            entries.len() <= 32
                && entries.iter().enumerate().all(|(i, (k, v))| {
                    k.len() <= 128
                        && v.len() <= 1024
                        && !entries[..i].iter().any(|(other, _)| other == k)
                })
        }
        _ => true,
    }
}

pub(crate) struct Visit {
    #[cfg(feature = "plugins")]
    entity: i32,
    pub requests: Requests,
    pub name: String,
    pub properties: Vec<ProfileProperty>,
    pub settings: ClientInformation,
    chat: chat::State,
    chat_index: i32,
    chat_spam: i32,
    command_spam: i32,
    pub required_pack: Option<Uuid>,
}

impl Game {
    pub(super) fn client_action(&mut self, index: usize, owner: Owner, action: Action) -> bool {
        if !valid(&action) {
            return false;
        }
        let player = &mut self.players[index];
        let requests = player.requests.get_or_insert_with(Box::default);
        if matches!(action, Action::Reconfigure) {
            if requests.waiting() || requests.packets.is_some() || player.data.is_none() {
                return false;
            }
            requests.packets = Some(Vec::new());
            self.pending_input
                .push_back(Event::Reconfigure { conn: player.conn });
            return true;
        }
        if requests.packets.as_ref().is_some_and(|p| p.len() >= 16) {
            return false;
        }
        let replaces = match &action {
            Action::RemovePack(None) => true,
            Action::RemovePack(Some(id)) | Action::PushPack { id, .. } => {
                player.out.required_pack == Some(Uuid::from_bytes(*id))
            }
            _ => false,
        };
        let Some(packet) = requests.packet(owner, action) else {
            return false;
        };
        if replaces {
            player.out.required_pack = None;
        }
        if let Some(queue) = &mut requests.packets {
            queue.push(packet);
        } else {
            player.out.enable_replies();
            player.send_bytes(packet);
        }
        true
    }

    fn client_event(&mut self, index: usize, owner: Owner, event: ClientEvent<'_>) {
        match owner {
            Owner::Native(slot) => {
                let handlers = std::mem::take(&mut self.clients);
                let mut count = 0;
                handlers[slot](*self.players[index].uuid.as_bytes(), event, &mut |action| {
                    count += 1;
                    count <= 16 && self.client_action(index, owner, action)
                });
                self.clients = handlers;
            }
            #[cfg(feature = "plugins")]
            Owner::Plugin(id) => self.plugin_reply(index, id, event),
        }
    }

    fn deliver_replies(&mut self, index: usize, requests: &mut Requests) {
        for (owner, reply) in requests.replies.drain(..) {
            self.client_event(index, owner, reply.event());
        }
    }

    pub(super) fn client_reply(&mut self, index: usize, reply: Reply) {
        let player = &mut self.players[index];
        let conn = player.conn;
        let requests = player.requests.get_or_insert_with(Box::default);
        if requests.packets.is_some() {
            // Configuration questions have not been sent yet.
            if matches!(reply, Reply::Cookie(_)) {
                self.leave(conn, Some(kick(crate::net::UNEXPECTED_COOKIE)));
            }
            return;
        }
        let refused = matches!(&reply, Reply::Pack(answer) if answer.status == 1 && player.out.required_pack == Some(answer.id));
        let result = requests.answer(reply);
        let replies = std::mem::take(&mut requests.replies);
        for (owner, reply) in replies {
            self.client_event(index, owner, reply.event());
        }
        if refused {
            self.leave(conn, Some(kick(crate::net::PACK_DECLINED)));
        } else if let Err(key) = result {
            self.leave(conn, Some(kick(key)));
        }
    }

    pub(super) fn reconfigure(&mut self, conn: ConnId) {
        let Some(index) = self.locate(conn) else {
            return;
        };
        let Some(requests) = self.players[index].requests.take() else {
            return;
        };
        let Some(player) = self.depart(conn, None) else {
            return;
        };
        player.out.handoff(Box::new(Visit {
            #[cfg(feature = "plugins")]
            entity: player.entity_id,
            requests: *requests,
            name: player.name,
            properties: player.properties,
            settings: player.client,
            chat: player.chat,
            chat_index: player.chat_index,
            chat_spam: player.chat_spam,
            command_spam: player.command_spam,
            required_pack: player.out.required_pack,
        }));
    }

    /// A refusal is still a result. There is no longer a player to act on.
    pub(super) fn failed_visit(&mut self, uuid: Uuid, visit: Visit) {
        for (owner, reply) in visit.requests.replies {
            match owner {
                Owner::Native(slot) => {
                    self.clients[slot](*uuid.as_bytes(), reply.event(), &mut |_| false)
                }
                #[cfg(feature = "plugins")]
                Owner::Plugin(id) => self.failed_plugin_reply(visit.entity, id, reply.event()),
            }
        }
    }

    pub(super) fn client_joined(&mut self, index: usize, visit: Option<Box<Visit>>) {
        let returned = visit.is_some();
        if let Some(mut visit) = visit {
            self.deliver_replies(index, &mut visit.requests);
        }
        for slot in 0..self.clients.len() {
            self.client_event(
                index,
                Owner::Native(slot),
                if returned {
                    ClientEvent::Returned
                } else {
                    ClientEvent::Joined
                },
            );
        }
    }
}

impl Visit {
    pub(super) fn restore(&mut self, player: &mut Player) {
        player.chat = std::mem::take(&mut self.chat);
        player.chat_index = self.chat_index;
        player.chat_spam = self.chat_spam;
        player.command_spam = self.command_spam;
        player.out.required_pack = self.required_pack;
        player.out.enable_replies();
    }
}
