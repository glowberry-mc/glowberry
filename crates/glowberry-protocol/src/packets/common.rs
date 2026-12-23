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

/// What a client did with a resource pack it was offered. Its id isn't kept:
/// vanilla takes an answer about any pack as one about its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackAnswer {
    /// Accepted or downloaded, with more to come.
    Working,
    Declined,
    /// Loaded, dropped or failed one way or another. Vanilla lets them all in.
    Settled,
}

impl PackAnswer {
    pub(super) fn read(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        r.uuid()?;
        Ok(match r.varint()? {
            1 => Self::Declined,
            3 | 4 => Self::Working,
            // Loaded, download failed, invalid address, reload failed, discarded.
            0 | 2 | 5..=7 => Self::Settled,
            _ => return Err(DecodeError::Invalid("resource pack answer")),
        })
    }
}

/// Checks a cookie and drops it.
pub(super) fn read_cookie(r: &mut Reader<'_>) -> Result<(), DecodeError> {
    r.identifier()?;
    if r.bool()? {
        let len = crate::item::read_len(r, 5120)?;
        r.bytes(len)?;
    }
    Ok(())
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
}
