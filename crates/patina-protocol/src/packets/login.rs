use bytes::BytesMut;
use patina_data::packets::login::{clientbound, serverbound};
use uuid::Uuid;

use crate::{Clientbound, DecodeError, WriteExt, packets::split_id};

#[derive(Debug)]
pub enum Serverbound {
    Hello { name: String, uuid: Uuid },
    LoginAcknowledged,
    Other(i32),
}

impl Serverbound {
    pub fn decode(body: &[u8]) -> Result<Self, DecodeError> {
        let (id, mut r) = split_id(body)?;
        Ok(match id {
            serverbound::HELLO => Self::Hello {
                name: r.string(16)?.to_owned(),
                uuid: r.uuid()?,
            },
            serverbound::LOGIN_ACKNOWLEDGED => Self::LoginAcknowledged,
            other => Self::Other(other),
        })
    }
}

pub struct LoginCompression {
    pub threshold: i32,
}

impl Clientbound for LoginCompression {
    const ID: i32 = clientbound::LOGIN_COMPRESSION;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.threshold);
    }
}

/// Ends login. Offline mode has no skin properties to send.
pub struct LoginFinished<'a> {
    pub uuid: Uuid,
    pub name: &'a str,
    pub session_id: Uuid,
}

impl Clientbound for LoginFinished<'_> {
    const ID: i32 = clientbound::LOGIN_FINISHED;
    fn write(&self, out: &mut BytesMut) {
        out.put_uuid(self.uuid);
        out.put_string(self.name);
        out.put_varint(0); // profile properties
        out.put_uuid(self.session_id);
    }
}

/// Refuses a login. Unlike later phases, the reason is a JSON text component.
pub struct LoginDisconnect<'a> {
    pub reason_json: &'a str,
}

impl Clientbound for LoginDisconnect<'_> {
    const ID: i32 = clientbound::LOGIN_DISCONNECT;
    fn write(&self, out: &mut BytesMut) {
        out.put_string(self.reason_json);
    }
}
