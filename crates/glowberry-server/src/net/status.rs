//! What a server list sees: the status reply, the icon and the pings of
//! clients older than the current protocol.

use std::{fs, io::Read, path::Path, sync::atomic::Ordering};

use base64::prelude::*;
use bytes::{BufMut, Bytes, BytesMut};
use glowberry_data::{PROTOCOL_VERSION, VERSION_NAME};
use glowberry_protocol::{DecodeError, packets::status};
use serde::Serialize;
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
                let json = describe(shared);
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

fn describe(shared: &Shared) -> String {
    // Keep the field order of the sorted JSON maps on the wire.
    #[derive(Serialize)]
    struct Status<'a> {
        #[serde(skip_serializing_if = "Option::is_none")]
        contact: Option<&'a str>,
        description: String,
        #[serde(
            rename = "enforcesSecureChat",
            skip_serializing_if = "std::ops::Not::not"
        )]
        secure: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        favicon: Option<&'a str>,
        players: Players,
        version: Version,
    }

    #[derive(Serialize)]
    struct Version {
        name: &'static str,
        protocol: i32,
    }

    #[derive(Serialize)]
    struct Players {
        max: usize,
        online: usize,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        sample: Vec<Player>,
    }

    let config = &shared.config;
    let max = config.max_players.get();
    let online = shared.online.load(Ordering::Relaxed);
    let listed = shared.listed.read().expect("player list lock poisoned");
    let sample = if config.hide_online_players.get() {
        Vec::new()
    } else {
        sample(&listed)
    };
    drop(listed);

    let status = Status {
        contact: config.contact.as_deref(),
        description: config.motd.get(),
        secure: config.secure_chat(),
        favicon: shared.icon.as_deref(),
        players: Players {
            max,
            online,
            sample,
        },
        version: Version {
            name: VERSION_NAME,
            protocol: PROTOCOL_VERSION,
        },
    };
    // Allow for the fixed fields and typical player entries. Escaping can grow it.
    let mut json = Vec::with_capacity(
        160 + status.description.len()
            + status.contact.map_or(0, str::len)
            + status.favicon.map_or(0, str::len)
            + 80 * status.players.sample.len(),
    );
    serde_json::to_writer(&mut json, &status).expect("status serialises");
    String::from_utf8(json).expect("JSON is UTF-8")
}

#[derive(Serialize)]
struct Player {
    id: String,
    name: Box<str>,
}

/// Up to twelve players, picked and ordered at random each time.
fn sample(players: &[Listed]) -> Vec<Player> {
    let mut swaps = [0; SAMPLE];
    let count = SAMPLE.min(players.len());
    let mut picked = Vec::with_capacity(count);
    for i in 0..count {
        let roll = getrandom::u32().unwrap_or_default() as usize;
        let mut index = roll % (players.len() - i);
        swaps[i] = index;
        // Each earlier swap_remove filled its slot from the then last slot.
        // Trace those moves backwards to find the original player.
        for (step, &slot) in swaps[..i].iter().enumerate().rev() {
            if index == slot {
                index = players.len() - 1 - step;
            }
        }
        let (id, name) = players[index]
            .clone()
            .unwrap_or_else(|| (Uuid::nil(), "Anonymous Player".into()));
        picked.push(Player {
            id: id.to_string(),
            name,
        });
    }
    picked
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
