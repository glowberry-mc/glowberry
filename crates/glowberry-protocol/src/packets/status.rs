use bytes::{BufMut, BytesMut};
use glowberry_data::packets::status::{clientbound, serverbound};

use crate::{Clientbound, DecodeError, WriteExt, packets::split_id};

#[derive(Debug)]
pub enum Serverbound {
    StatusRequest,
    PingRequest(i64),
}

impl Serverbound {
    pub fn decode(body: &[u8]) -> Result<Self, DecodeError> {
        let (id, mut r) = split_id(body)?;
        match id {
            serverbound::STATUS_REQUEST => Ok(Self::StatusRequest),
            serverbound::PING_REQUEST => Ok(Self::PingRequest(r.i64()?)),
            _ => Err(DecodeError::Invalid("unknown status packet")),
        }
    }
}

/// The server list entry, as a JSON document.
pub struct StatusResponse<'a>(pub &'a str);

impl Clientbound for StatusResponse<'_> {
    const ID: i32 = clientbound::STATUS_RESPONSE;
    fn write(&self, out: &mut BytesMut) {
        out.put_string(self.0);
    }
}

pub struct PongResponse(pub i64);

impl Clientbound for PongResponse {
    const ID: i32 = clientbound::PONG_RESPONSE;
    fn write(&self, out: &mut BytesMut) {
        out.put_i64(self.0);
    }
}
