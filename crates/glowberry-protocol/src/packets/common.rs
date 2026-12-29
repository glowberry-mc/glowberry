use bytes::BytesMut;
use glowberry_data::packets::{configuration, play};
use glowberry_nbt::Limits;

use crate::{Clientbound, DecodeError, Reader, WriteExt};

/// A transfer target and the properties the client should take with it.
pub struct Transfer<'a> {
    pub host: &'a str,
    pub port: u16,
    pub properties: &'a [(&'a str, &'a str)],
}

impl Clientbound for Transfer<'_> {
    const ID: i32 = play::clientbound::TRANSFER;

    fn write(&self, out: &mut BytesMut) {
        out.put_string(self.host);
        out.put_varint(i32::from(self.port));
        out.put_varint(self.properties.len() as i32);
        for (key, value) in self.properties {
            out.put_string(key);
            out.put_string(value);
        }
    }
}

pub struct ConfigurationTransfer<'a>(pub Transfer<'a>);

impl Clientbound for ConfigurationTransfer<'_> {
    const ID: i32 = configuration::clientbound::TRANSFER;

    fn write(&self, out: &mut BytesMut) {
        self.0.write(out);
    }
}

/// Preserve the UUID and every intermediate result for extension callbacks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PackAnswer {
    pub id: uuid::Uuid,
    pub status: u8,
}

impl PackAnswer {
    pub(super) fn read(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let id = r.uuid()?;
        match r.varint()? {
            status @ 0..=7 => Ok(Self {
                id,
                status: status as u8,
            }),
            _ => Err(DecodeError::Invalid("resource pack answer")),
        }
    }

    pub fn finished(self) -> bool {
        !matches!(self.status, 3 | 4)
    }
}

#[derive(Debug)]
pub struct Cookie {
    pub key: String,
    pub value: Option<Box<[u8]>>,
}

pub(super) fn read_cookie(r: &mut Reader<'_>) -> Result<Cookie, DecodeError> {
    let key = r.identifier()?;
    let value = if r.bool()? {
        let len = crate::item::read_len(r, 5120)?;
        Some(r.bytes(len)?.into())
    } else {
        None
    };
    Ok(Cookie {
        key: key.into(),
        value,
    })
}

pub struct StartConfiguration;
impl Clientbound for StartConfiguration {
    const ID: i32 = play::clientbound::START_CONFIGURATION;
    fn write(&self, _: &mut BytesMut) {}
}

/// Common payloads have different packet ids in play and configuration.
pub enum ClientUpdate<'a> {
    Push(super::config::ResourcePackPush<'a>),
    Remove(Option<uuid::Uuid>),
    Store(&'a str, &'a [u8]),
    Request(&'a str),
    Details(&'a [(String, String)]),
}

impl ClientUpdate<'_> {
    pub fn encode(&self, configuring: bool) -> bytes::Bytes {
        use configuration::clientbound as config;
        use play::clientbound as game;
        let ids = match self {
            Self::Push(_) => (game::RESOURCE_PACK_PUSH, config::RESOURCE_PACK_PUSH),
            Self::Remove(_) => (game::RESOURCE_PACK_POP, config::RESOURCE_PACK_POP),
            Self::Store(..) => (game::STORE_COOKIE, config::STORE_COOKIE),
            Self::Request(_) => (game::COOKIE_REQUEST, config::COOKIE_REQUEST),
            Self::Details(_) => (game::CUSTOM_REPORT_DETAILS, config::CUSTOM_REPORT_DETAILS),
        };
        let mut out = BytesMut::new();
        out.put_varint(if configuring { ids.1 } else { ids.0 });
        match self {
            Self::Push(pack) => pack.write(&mut out),
            Self::Remove(id) => {
                out.put_bool(id.is_some());
                if let Some(id) = id {
                    out.put_uuid(*id);
                }
            }
            Self::Store(key, value) => {
                out.put_string(key);
                out.put_varint(value.len() as i32);
                out.extend_from_slice(value);
            }
            Self::Request(key) => out.put_string(key),
            Self::Details(entries) => {
                out.put_varint(entries.len() as i32);
                for (key, value) in *entries {
                    out.put_string(key);
                    out.put_string(value);
                }
            }
        }
        out.freeze()
    }
}

/// Vanilla's allowance for the tag in a click, far below other packets'.
const CLICK_LIMITS: Limits = Limits::new(32_768, 16);

/// Checks what a dialog button or clicked text sends and drops it, as nothing
/// listens yet. The length covers one tag. Vanilla ignores what follows it.
pub(super) fn read_click(r: &mut Reader<'_>) -> Result<(), DecodeError> {
    r.identifier()?;
    let len = crate::item::read_len(r, 65_536)?;
    let mut payload = r.bytes(len)?;
    glowberry_nbt::read_network_optional_slice(&mut payload, CLICK_LIMITS)
        .map_err(|_| DecodeError::Invalid("click payload"))?;
    Ok(())
}

/// Validates the mod list. Glowberry needs no client mod state.
pub(super) fn read_mod_list(r: &mut Reader<'_>) -> Result<bool, DecodeError> {
    Ok(matches!(read_payload(r)?, Payload::ModList))
}

pub(super) enum Payload<'a> {
    ModList,
    Brand,
    Custom(&'a str, &'a [u8]),
}

pub(super) fn read_payload<'a>(r: &mut Reader<'a>) -> Result<Payload<'a>, DecodeError> {
    match r.identifier()? {
        "minecraft:mod_list" | ":mod_list" | "mod_list" => {}
        "minecraft:brand" | ":brand" | "brand" => {
            r.string(32_767)?;
            r.finish()?;
            return Ok(Payload::Brand);
        }
        channel => {
            if r.remaining() > 32_767 {
                return Err(DecodeError::Invalid("custom payload is too large"));
            }
            return Ok(Payload::Custom(channel, r.bytes(r.remaining())?));
        }
    }
    let mods = r.varint()?;
    if !(0..=8192).contains(&mods) {
        return Err(DecodeError::Invalid("invalid mod count"));
    }
    for _ in 0..mods {
        r.identifier()?;
        let properties = r.varint()?;
        if !(0..=32).contains(&properties) {
            return Err(DecodeError::Invalid("invalid mod property count"));
        }
        for _ in 0..properties {
            r.identifier()?;
            r.string(128)?;
        }
    }
    if r.remaining() != 0 {
        return Err(DecodeError::Invalid("trailing mod list payload"));
    }
    Ok(Payload::ModList)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mod_list_requires_identifiers_and_consumes_its_payload() {
        // Captured with vanilla 26.4's mod list codec.
        let valid = b"\x12minecraft:mod_list\x01\x0eexample:client\x01\x0fexample:version\x051.2.3";
        assert!(read_mod_list(&mut Reader::new(valid)).unwrap());
        for invalid in [
            &b"\x12minecraft:mod_list\x01\x0eexample:Client\x01\x0fexample:version\x051.2.3"[..],
            b"\x12minecraft:mod_list\x01\x0eexample:client\x01\x0fexample:Version\x051.2.3",
            b"\x12minecraft:mod_list\x01\x0eexample:client\x01\x0fexample:version\x051.2.3\x00",
        ] {
            assert!(read_mod_list(&mut Reader::new(invalid)).is_err());
        }
    }

    #[test]
    fn transfer_properties_match_vanilla_26_4() {
        let packet = Transfer {
            host: "localhost",
            port: 25631,
            properties: &[("route", "test")],
        };
        let mut payload = BytesMut::new();
        packet.write(&mut payload);
        assert_eq!(
            payload.as_ref(),
            b"\x09localhost\x9f\xc8\x01\x01\x05route\x04test"
        );
    }

    use crate::packets::config::ResourcePackPush;

    #[test]
    fn client_updates_match_the_stock_packet_codecs() {
        let expected: [&[u8]; 6] = [
            b"\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x2a\x15https://example.org/a\0\x01\0",
            b"\x01\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x2a",
            b"\0",
            b"\x08demo:key\x02\0\xff",
            b"\x08demo:key",
            b"\x01\x05Build\x0242",
        ];
        let id = uuid::Uuid::from_u128(42);
        let details = [("Build".into(), "42".into())];
        let updates = [
            ClientUpdate::Push(ResourcePackPush {
                id,
                url: "https://example.org/a",
                hash: "",
                required: true,
                prompt: None,
            }),
            ClientUpdate::Remove(Some(id)),
            ClientUpdate::Remove(None),
            ClientUpdate::Store("demo:key", &[0, 255]),
            ClientUpdate::Request("demo:key"),
            ClientUpdate::Details(&details),
        ];
        use configuration::clientbound as config;
        use play::clientbound as game;
        let ids = [
            [game::RESOURCE_PACK_PUSH, config::RESOURCE_PACK_PUSH],
            [game::RESOURCE_PACK_POP, config::RESOURCE_PACK_POP],
            [game::RESOURCE_PACK_POP, config::RESOURCE_PACK_POP],
            [game::STORE_COOKIE, config::STORE_COOKIE],
            [game::COOKIE_REQUEST, config::COOKIE_REQUEST],
            [game::CUSTOM_REPORT_DETAILS, config::CUSTOM_REPORT_DETAILS],
        ];
        for ((update, expected), [play, config]) in updates.iter().zip(expected).zip(ids) {
            for (configuring, id) in [(false, play), (true, config)] {
                let body = update.encode(configuring);
                let mut reader = Reader::new(&body);
                assert_eq!(reader.varint().unwrap(), id);
                assert_eq!(reader.bytes(reader.remaining()).unwrap(), expected);
            }
        }
        let mut start = BytesMut::new();
        StartConfiguration.write(&mut start);
        assert!(start.is_empty());
        if let Some(path) = std::env::var_os("GLOWBERRY_CLIENT_PACKETS") {
            let mut hex = String::new();
            for byte in expected.concat() {
                use std::fmt::Write;
                write!(hex, "{byte:02x}").unwrap();
            }
            assert_eq!(hex, std::fs::read_to_string(path).unwrap().trim());
        }
    }
}
