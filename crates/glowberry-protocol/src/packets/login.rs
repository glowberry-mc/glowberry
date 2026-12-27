use bytes::{BufMut, BytesMut};
use glowberry_data::packets::login::{clientbound, serverbound};
use uuid::Uuid;

use crate::{Clientbound, DecodeError, WriteExt, packets::split_id};

#[derive(Debug)]
pub enum Serverbound {
    Hello {
        name: String,
        uuid: Uuid,
    },
    Key {
        public_key: [u8; X25519_DER_LEN],
        integrity: [u8; 32],
    },
    OptionsApplied,
    LoginAcknowledged,
    Other(i32),
}

impl Serverbound {
    pub fn decode(body: &[u8]) -> Result<Self, DecodeError> {
        let (id, mut r) = split_id(body)?;
        let packet = match id {
            serverbound::HELLO => Self::Hello {
                name: r.string(16)?.to_owned(),
                uuid: r.uuid()?,
            },
            serverbound::KEY => {
                if r.varint()? != X25519_DER_LEN as i32 {
                    return Err(DecodeError::Invalid("invalid X25519 key length"));
                }
                Self::Key {
                    public_key: r.array()?,
                    integrity: r.array()?,
                }
            }
            serverbound::COOKIE_RESPONSE => {
                super::common::read_cookie(&mut r)?;
                Self::Other(id)
            }
            serverbound::OPTIONS_APPLIED => Self::OptionsApplied,
            serverbound::LOGIN_ACKNOWLEDGED => Self::LoginAcknowledged,
            other => return Ok(Self::Other(other)),
        };
        r.finish()?;
        Ok(packet)
    }
}

pub struct SetupCompression {
    pub threshold: i32,
}

impl Clientbound for SetupCompression {
    const ID: i32 = clientbound::SETUP_COMPRESSION;
    fn write(&self, out: &mut BytesMut) {
        out.put_varint(self.threshold);
    }
}

/// Size of an RFC 8410 SubjectPublicKeyInfo containing an X25519 key.
pub const X25519_DER_LEN: usize = 44;

pub struct KeyRequest<'a> {
    pub salt: i64,
    pub server_id: &'a str,
    pub public_key: &'a [u8; X25519_DER_LEN],
    pub should_authenticate: bool,
}

impl Clientbound for KeyRequest<'_> {
    const ID: i32 = clientbound::KEY;
    fn write(&self, out: &mut BytesMut) {
        out.put_i64(self.salt);
        out.put_string(self.server_id);
        out.put_varint(X25519_DER_LEN as i32);
        out.put_slice(self.public_key);
        out.put_bool(self.should_authenticate);
    }
}

pub const ENABLE_ENCRYPTION: u8 = 1;
pub const ENABLE_COMPRESSION: u8 = 2;

pub struct ApplyOptions(pub u8);

impl Clientbound for ApplyOptions {
    const ID: i32 = clientbound::APPLY_OPTIONS;
    fn write(&self, out: &mut BytesMut) {
        out.put_u8(self.0);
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

/// Login profile property limits. Field lengths count UTF-16 code units.
const MAX_PROPERTIES: usize = 16;
const MAX_NAME: usize = 64;
const MAX_VALUE: usize = 32767;
const MAX_SIGNATURE: usize = 1024;

/// Whether vanilla could send these properties. It refuses to encode any
/// more or longer, and its client refuses to decode them.
pub fn properties_fit(properties: &[ProfileProperty]) -> bool {
    let fits = |text: &str, max: usize| text.encode_utf16().count() <= max;
    properties.len() <= MAX_PROPERTIES
        && properties.iter().all(|property| {
            fits(&property.name, MAX_NAME)
                && fits(&property.value, MAX_VALUE)
                && (property.signature.as_deref()).is_none_or(|s| fits(s, MAX_SIGNATURE))
        })
}

/// Writes the profile's property list in the login packet format.
/// Check them with [`properties_fit`] first.
pub(crate) fn write_properties(out: &mut BytesMut, properties: &[ProfileProperty]) {
    debug_assert!(properties_fit(properties), "properties vanilla can't send");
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
    pub options: u8,
}

impl Clientbound for LoginFinished<'_> {
    const ID: i32 = clientbound::LOGIN_FINISHED;
    fn write(&self, out: &mut BytesMut) {
        out.put_uuid(self.uuid);
        out.put_string(self.name);
        write_properties(out, self.properties);
        out.put_uuid(self.session_id);
        out.put_u8(self.options);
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
            options: ENABLE_COMPRESSION,
        });
        let mut expected = vec![clientbound::LOGIN_FINISHED as u8];
        expected.extend(1..=16u8);
        expected.extend(b"\x04jeb_");
        // One property: name, value, then a present signature.
        expected.extend(b"\x01\x08textures\x04dmFs\x01\x04c2ln");
        expected.extend([0; 16]);
        expected.push(2);
        assert_eq!(body[..], expected[..]);
    }

    #[test]
    fn property_limits_match_vanilla() {
        let property = |name: &str, value: &str, signature: Option<&str>| ProfileProperty {
            name: name.into(),
            value: value.into(),
            signature: signature.map(Into::into),
        };
        let skin = property("textures", "e30=", Some("c2ln"));
        assert!(properties_fit(&vec![skin.clone(); 16]));
        assert!(!properties_fit(&vec![skin; 17]));

        // Java counts UTF-16 units: an emoji is two, an accented letter one.
        assert!(properties_fit(&[property(&"é".repeat(64), "", None)]));
        assert!(!properties_fit(&[property(&"😀".repeat(33), "", None)]));
        assert!(properties_fit(&[property("a", &"v".repeat(32767), None)]));
        assert!(!properties_fit(&[property("a", &"v".repeat(32768), None)]));
        assert!(properties_fit(&[property(
            "a",
            "",
            Some(&"s".repeat(1024))
        )]));
        assert!(!properties_fit(&[property(
            "a",
            "",
            Some(&"s".repeat(1025))
        )]));
    }

    #[test]
    fn decodes_key_and_fixed_length_integrity_value() {
        let key = [1; X25519_DER_LEN];
        let signature = [9; 32];
        let mut body = BytesMut::new();
        body.put_varint(serverbound::KEY);
        body.put_varint(X25519_DER_LEN as i32);
        body.put_slice(&key);
        body.put_slice(&signature);

        let Serverbound::Key {
            public_key,
            integrity,
        } = Serverbound::decode(&body).unwrap()
        else {
            panic!("expected a key packet");
        };
        assert_eq!(public_key, key);
        assert_eq!(integrity, signature);
        assert!(Serverbound::decode(&body[..body.len() - 1]).is_err());
    }
}
