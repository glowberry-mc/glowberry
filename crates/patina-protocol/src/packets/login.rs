use bytes::{BufMut, BytesMut};
use patina_data::packets::login::{clientbound, serverbound};
use uuid::Uuid;

use crate::{Clientbound, DecodeError, WriteExt, packets::split_id};

#[derive(Debug)]
pub enum Serverbound {
    Hello {
        name: String,
        uuid: Uuid,
    },
    /// The client's answer to [`Hello`]: the shared secret and the verify
    /// token, each encrypted with the server's public key.
    Key {
        secret: Vec<u8>,
        verify_token: Vec<u8>,
    },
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
            serverbound::KEY => {
                let mut array = || {
                    let len = usize::try_from(r.varint()?)
                        .map_err(|_| DecodeError::Invalid("negative length"))?;
                    Ok::<_, DecodeError>(r.bytes(len)?.to_vec())
                };
                Self::Key {
                    secret: array()?,
                    verify_token: array()?,
                }
            }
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

/// The encryption request. Starts online mode login.
pub struct Hello<'a> {
    /// Always empty since 1.7; it still goes into the server hash.
    pub server_id: &'a str,
    /// The server's RSA public key, DER encoded (X.509 `SubjectPublicKeyInfo`).
    pub public_key: &'a [u8],
    pub verify_token: &'a [u8],
    /// Whether the client must tell the session server it is joining.
    pub should_authenticate: bool,
}

impl Clientbound for Hello<'_> {
    const ID: i32 = clientbound::HELLO;
    fn write(&self, out: &mut BytesMut) {
        out.put_string(self.server_id);
        out.put_varint(self.public_key.len() as i32);
        out.put_slice(self.public_key);
        out.put_varint(self.verify_token.len() as i32);
        out.put_slice(self.verify_token);
        out.put_bool(self.should_authenticate);
    }
}

/// A game profile property. In practice the only one is `textures`: the
/// player's skin and cape, signed by Mojang so clients can trust it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileProperty {
    pub name: String,
    pub value: String,
    pub signature: Option<String>,
}

pub(crate) fn write_properties(out: &mut BytesMut, properties: &[ProfileProperty]) {
    out.put_varint(properties.len() as i32);
    for property in properties {
        out.put_string(&property.name);
        out.put_string(&property.value);
        out.put_bool(property.signature.is_some());
        if let Some(signature) = &property.signature {
            out.put_string(signature);
        }
    }
}

/// Ends login with the player's profile.
pub struct LoginFinished<'a> {
    pub uuid: Uuid,
    pub name: &'a str,
    pub properties: &'a [ProfileProperty],
    pub session_id: Uuid,
}

impl Clientbound for LoginFinished<'_> {
    const ID: i32 = clientbound::LOGIN_FINISHED;
    fn write(&self, out: &mut BytesMut) {
        out.put_uuid(self.uuid);
        out.put_string(self.name);
        write_properties(out, self.properties);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encode;

    #[test]
    fn login_finished_matches_vanilla_layout() {
        let properties = [ProfileProperty {
            name: "textures".into(),
            value: "dmFs".into(),
            signature: Some("c2ln".into()),
        }];
        let body = encode(&LoginFinished {
            uuid: Uuid::from_u128(0x0102_0304_0506_0708_090a_0b0c_0d0e_0f10),
            name: "jeb_",
            properties: &properties,
            session_id: Uuid::nil(),
        });
        let mut expected = vec![clientbound::LOGIN_FINISHED as u8];
        expected.extend(1..=16u8);
        expected.extend(b"\x04jeb_");
        // One property: name, value, then a present signature.
        expected.extend(b"\x01\x08textures\x04dmFs\x01\x04c2ln");
        expected.extend([0; 16]);
        assert_eq!(body[..], expected[..]);
    }

    #[test]
    fn decodes_key() {
        let body = vec![serverbound::KEY as u8, 3, 1, 2, 3, 4, 9, 8, 7, 6];
        let Serverbound::Key {
            secret,
            verify_token,
        } = Serverbound::decode(&body).unwrap()
        else {
            panic!("expected a key packet");
        };
        assert_eq!((secret, verify_token), (vec![1, 2, 3], vec![9, 8, 7, 6]));
    }
}
