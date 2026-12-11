use glowberry_data::packets::handshake::serverbound as ids;

use crate::{DecodeError, packets::split_id};

/// The first packet of every connection.
#[derive(Debug)]
pub struct Intention {
    pub protocol_version: i32,
    pub host: String,
    pub port: u16,
    pub intent: Intent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Intent {
    Status,
    Login,
    Transfer,
}

impl Intention {
    pub fn decode(body: &[u8]) -> Result<Self, DecodeError> {
        let (id, mut r) = split_id(body)?;
        if id != ids::INTENTION {
            return Err(DecodeError::Invalid("expected a handshake"));
        }
        let handshake = Self {
            protocol_version: r.varint()?,
            host: r.string(1024)?.to_owned(),
            port: r.u16()?,
            intent: match r.varint()? {
                1 => Intent::Status,
                2 => Intent::Login,
                3 => Intent::Transfer,
                _ => return Err(DecodeError::Invalid("unknown intent")),
            },
        };
        r.finish()?;
        Ok(handshake)
    }
}
