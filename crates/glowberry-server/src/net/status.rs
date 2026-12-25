//! What a server list sees: the status reply, the icon and the pings of
//! clients older than the current protocol.

use std::{fs, io::Read, path::Path, sync::atomic::Ordering};

use base64::prelude::*;
use bytes::{BufMut, Bytes, BytesMut};
use glowberry_data::{PROTOCOL_VERSION, VERSION_NAME};
use glowberry_protocol::{DecodeError, packets::status};
use serde_json::{Value, json};
use uuid::Uuid;

use super::{Conn, ConnError};
use crate::Shared;

/// The first byte of every ping from before Minecraft 1.7.
const OLD_PING: u8 = 0xFE;
/// Names a server list can show.
const SAMPLE: usize = 12;
/// The longest status a client reads, in UTF-16 code units.
const MAX_STATUS: usize = 32_767;
/// Room left beside the icon for the rest of the status.
const MAX_ICON: usize = MAX_STATUS - 8 * 1024;

/// A player as server lists may name them. `None` asked not to be listed.
pub(crate) type Listed = Option<(Uuid, Box<str>)>;

/// The server's icon as a `data:` address, from beside `server.properties`
/// or, as in vanilla, from the world. Only its header is checked, as in
/// vanilla. One the status has no room for is left out, where vanilla's
/// server list entry stops working.
pub(crate) fn icon(world: &Path) -> Option<Box<str>> {
    let path = [Path::new("server-icon.png").into(), world.join("icon.png")]
        .into_iter()
        .find(|path| path.is_file())?;
    match read_icon(&path) {
        Ok(icon) => Some(icon),
        Err(reason) => {
            tracing::error!("can't use {} as the server icon: {reason}", path.display());
            None
        }
    }
}

fn read_icon(path: &Path) -> Result<Box<str>, String> {
    const PREFIX: &str = "data:image/png;base64,";
    let mut png = Vec::new();
    let file = fs::File::open(path).map_err(|error| error.to_string())?;
    file.take(MAX_ICON as u64)
        .read_to_end(&mut png)
        .map_err(|error| error.to_string())?;
    let header = png.strip_prefix(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR");
    let Some(size) = header.and_then(|header| header.first_chunk::<8>()) else {
        return Err("it isn't a PNG".into());
    };
    if *size != [0, 0, 0, 64, 0, 0, 0, 64] {
        return Err("it has to be 64 pixels wide and 64 high".into());
    }
    let icon = PREFIX.to_owned() + &BASE64_STANDARD.encode(&png);
    if icon.len() > MAX_ICON {
        return Err(format!(
            "it has to be at most {} bytes",
            (MAX_ICON - PREFIX.len()) / 4 * 3
        ));
    }
    Ok(icon.into())
}

/// Answers a server list. The connection is only for that.
pub(super) async fn reply(conn: &mut Conn, shared: &Shared) -> Result<(), ConnError> {
    let mut sent_status = false;
    loop {
        match status::Serverbound::decode(&conn.read().await?)? {
            status::Serverbound::StatusRequest if !sent_status => {
                sent_status = true;
                let json = describe(shared).to_string();
                conn.send(&status::StatusResponse(&json)).await?;
            }
            status::Serverbound::StatusRequest => {
                return Err(DecodeError::Invalid("duplicate status request").into());
            }
            status::Serverbound::PingRequest(payload) => {
                conn.send(&status::PongResponse(payload)).await?;
                return Ok(());
            }
        }
    }
}

fn describe(shared: &Shared) -> Value {
    let config = &shared.config;
    let mut players = json!({
        "max": config.max_players.get(),
        "online": shared.online.load(Ordering::Relaxed),
    });
    let listed = shared.listed.read().expect("player list lock poisoned");
    if !config.hide_online_players.get() && !listed.is_empty() {
        players["sample"] = sample(&listed);
    }
    drop(listed);
    let mut status = json!({
        "version": { "name": VERSION_NAME, "protocol": PROTOCOL_VERSION },
        "players": players,
        "description": config.motd.get(),
    });
    if config.secure_chat() {
        status["enforcesSecureChat"] = true.into();
    }
    if let Some(contact) = &config.contact {
        status["contact"] = contact.as_str().into();
    }
    if let Some(icon) = &shared.icon {
        status["favicon"] = (&**icon).into();
    }
    status
}

/// Up to twelve players, picked and ordered at random each time.
fn sample(players: &[Listed]) -> Value {
    let mut left: Vec<&Listed> = players.iter().collect();
    let mut picked = Vec::new();
    while picked.len() < SAMPLE && !left.is_empty() {
        let roll = getrandom::u32().unwrap_or_default() as usize;
        let (id, name) = match left.swap_remove(roll % left.len()) {
            Some((id, name)) => (*id, &**name),
            None => (Uuid::nil(), "Anonymous Player"),
        };
        picked.push(json!({ "id": id.to_string(), "name": name }));
    }
    picked.into()
}

/// The answer to a ping from an old client, if that is what these first bytes
/// are. The very oldest send one byte and get less back.
pub(super) fn old_reply(first: &[u8], shared: &Shared) -> Option<Bytes> {
    let detailed = match first {
        [OLD_PING] => false,
        // A handshake of 254 bytes starts the same way, then has its id.
        [OLD_PING, 1] | [OLD_PING, 1, 0xFA, ..] => true,
        _ => return None,
    };
    let motd = shared.config.motd.get();
    let online = shared.online.load(Ordering::Relaxed);
    let max = shared.config.max_players.get();
    let text = if detailed {
        // Vanilla answers with this protocol whatever its own is.
        format!("§1\x00127\0{VERSION_NAME}\0{motd}\0{online}\0{max}")
    } else {
        format!("{motd}§{online}§{max}")
    };
    let mut reply = BytesMut::with_capacity(3 + text.len() * 2);
    // An old client's disconnect packet, which is where it looks.
    reply.put_u8(0xFF);
    reply.put_u16(text.encode_utf16().count() as u16);
    text.encode_utf16().for_each(|unit| reply.put_u16(unit));
    Some(reply.freeze())
}
