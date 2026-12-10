use bytes::BytesMut;
use slabmc_data::packets::{configuration, play};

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

/// Validates the mod list. SlabMC needs no client mod state.
pub(super) fn read_mod_list(r: &mut Reader<'_>) -> Result<bool, DecodeError> {
    if r.string(32767)? != "minecraft:mod_list" {
        return Ok(false);
    }
    let mods = r.varint()?;
    if !(0..=8192).contains(&mods) {
        return Err(DecodeError::Invalid("invalid mod count"));
    }
    for _ in 0..mods {
        r.string(32767)?;
        let properties = r.varint()?;
        if !(0..=32).contains(&properties) {
            return Err(DecodeError::Invalid("invalid mod property count"));
        }
        for _ in 0..properties {
            r.string(32767)?;
            r.string(128)?;
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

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
