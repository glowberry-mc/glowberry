use super::*;
use std::sync::Arc;

pub type Signature = Arc<[u8; 256]>;

#[derive(Debug, Default)]
pub struct ChatInput {
    pub text: String,
    pub timestamp: i64,
    pub salt: i64,
    pub signatures: Vec<(String, Signature)>,
    pub offset: i32,
    pub bits: u32,
    pub checksum: u8,
}

impl ChatInput {
    pub(super) fn read(r: &mut crate::Reader<'_>, command: bool) -> Result<Box<Self>, DecodeError> {
        let text = r.string(if command { 32767 } else { 256 })?.to_owned();
        let timestamp = r.i64()?;
        let salt = r.i64()?;
        let count = if command {
            crate::item::read_len(r, 8)?
        } else {
            usize::from(r.bool()?)
        };
        let mut signatures = Vec::with_capacity(count);
        for _ in 0..count {
            let name = if command {
                r.string(16)?.to_owned()
            } else {
                String::new()
            };
            let bytes: &[u8; 256] = r.bytes(256)?.try_into().unwrap();
            signatures.push((name, Arc::new(*bytes)));
        }
        let offset = r.varint()?;
        let [a, b, c, checksum] = *r.bytes(4)?.first_chunk().unwrap();
        Ok(Box::new(Self {
            text,
            timestamp,
            salt,
            signatures,
            offset,
            bits: u32::from_le_bytes([a, b, c, 0]),
            checksum,
        }))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Session {
    pub id: Uuid,
    pub expires: i64,
    pub key: Box<[u8]>,
    pub proof: Box<[u8]>,
}

pub struct Signed {
    pub index: i32,
    pub signature: Signature,
    pub salt: i64,
    pub seen: Vec<Signature>,
}

pub(super) fn write_session(out: &mut BytesMut, session: Option<&Session>) {
    out.put_bool(session.is_some());
    if let Some(s) = session {
        out.put_uuid(s.id);
        out.put_i64(s.expires);
        for data in [&s.key, &s.proof] {
            out.put_varint(data.len() as i32);
            out.extend_from_slice(data);
        }
    }
}

pub struct SessionUpdate<'a>(pub Uuid, pub &'a Session);
impl Clientbound for SessionUpdate<'_> {
    const ID: i32 = clientbound::PLAYER_INFO_UPDATE;
    fn write(&self, out: &mut BytesMut) {
        out.put_u8(2);
        out.put_varint(1);
        out.put_uuid(self.0);
        write_session(out, Some(self.1));
    }
}

pub struct DeleteChat<'a>(pub &'a Signature);
impl Clientbound for DeleteChat<'_> {
    const ID: i32 = clientbound::DELETE_CHAT;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(0);
        out.extend_from_slice(&**self.0);
    }
}
