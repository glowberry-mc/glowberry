//! Protocol 778 online-mode session keys.

use glowberry_data::PROTOCOL_VERSION;
use glowberry_protocol::{frame::StreamKey, packets::login::X25519_DER_LEN};
use ring::{error::Unspecified, hkdf, hmac};
use x25519_dalek::{PublicKey as PeerKey, StaticSecret};

pub const SERVER_ID: &str = "server";

/// DER SEQUENCE containing the X25519 algorithm OID and a 32-byte BIT STRING.
const SPKI_HEADER: [u8; 12] = [0x30, 42, 0x30, 5, 6, 3, 0x2b, 0x65, 0x6e, 3, 33, 0];
const PROTOCOL_SALT: [i64; 3] = [
    3195254534265565831,
    8302438179253405948,
    6794457759077931664,
];

pub type PublicKey = [u8; X25519_DER_LEN];

/// A login keeps its own copy until agreement, even if the server rotates meanwhile.
#[derive(Clone)]
pub struct Exchange {
    private: StaticSecret,
    pub public: PublicKey,
}

impl Exchange {
    pub fn generate() -> Result<Self, Unspecified> {
        let mut seed = zeroize::Zeroizing::new([0; 32]);
        getrandom::fill(&mut *seed).map_err(|_| Unspecified)?;
        let private = StaticSecret::from(*seed);
        let raw = PeerKey::from(&private);
        let mut public = [0; X25519_DER_LEN];
        public[..SPKI_HEADER.len()].copy_from_slice(&SPKI_HEADER);
        public[SPKI_HEADER.len()..].copy_from_slice(raw.as_bytes());
        Ok(Self { private, public })
    }

    pub fn agree(
        self,
        peer: &PublicKey,
        transcript: &Transcript<'_>,
    ) -> Result<SessionKeys, Unspecified> {
        let raw = peer.strip_prefix(&SPKI_HEADER).ok_or(Unspecified)?;
        let peer = PeerKey::from(<[u8; 32]>::try_from(raw).map_err(|_| Unspecified)?);
        let secret = self.private.diffie_hellman(&peer);
        if !secret.was_contributory() {
            return Err(Unspecified);
        }
        Ok(transcript.derive(secret.as_bytes()))
    }
}

pub struct Transcript<'a> {
    pub salt: i64,
    pub client_name: &'a str,
    pub server_key: &'a PublicKey,
    pub client_key: &'a PublicKey,
}

impl Transcript<'_> {
    fn derive(&self, shared_secret: &[u8]) -> SessionKeys {
        let mut salt = [0; 32];
        for (bytes, value) in salt
            .as_chunks_mut::<8>()
            .0
            .iter_mut()
            .zip([self.salt].into_iter().chain(PROTOCOL_SALT))
        {
            bytes.copy_from_slice(&value.to_be_bytes());
        }
        let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, &salt).extract(shared_secret);
        let names = format!("a={SERVER_ID};b={}", self.client_name);
        let protocol = format!(";protocol={PROTOCOL_VERSION}");
        let auth_key = hmac::Key::new(
            hmac::HMAC_SHA256,
            &expand::<32>(&prk, &[b"authenticate;", names.as_bytes()]),
        );
        let mut auth = hmac::Context::with_key(&auth_key);
        auth.update(self.server_key);
        auth.update(b"+");
        auth.update(self.client_key);
        let digest = auth.sign();

        SessionKeys {
            server_key: expand(&prk, &[b"a_to_b;", names.as_bytes(), protocol.as_bytes()]),
            client_key: expand(&prk, &[b"b_to_a;", names.as_bytes(), protocol.as_bytes()]),
            integrity_key: hmac::Key::new(
                hmac::HMAC_SHA256,
                &expand::<32>(&prk, &[b"verify;", names.as_bytes()]),
            ),
            auth_digest: base32hex(digest.as_ref().first_chunk::<25>().unwrap()),
        }
    }

    pub fn verify(&self, keys: &SessionKeys, signature: &[u8; 32]) -> Result<(), Unspecified> {
        hmac::verify(&keys.integrity_key, &self.integrity_message(), signature)
    }

    #[cfg(test)]
    pub fn sign(&self, keys: &SessionKeys) -> [u8; 32] {
        hmac::sign(&keys.integrity_key, &self.integrity_message())
            .as_ref()
            .try_into()
            .unwrap()
    }

    fn integrity_message(&self) -> Vec<u8> {
        [
            &PROTOCOL_VERSION.to_be_bytes()[..],
            b"+",
            &self.salt.to_be_bytes(),
            b"+\x01+", // Online mode requests session authentication.
            SERVER_ID.as_bytes(),
            b"+",
            self.server_key,
            b"+",
            self.client_name.as_bytes(),
            b"+",
            self.client_key,
        ]
        .concat()
    }
}

struct KeyLength<const N: usize>;
impl<const N: usize> hkdf::KeyType for KeyLength<N> {
    fn len(&self) -> usize {
        N
    }
}

fn expand<const N: usize>(prk: &hkdf::Prk, info: &[&[u8]]) -> [u8; N] {
    let mut key = [0; N];
    prk.expand(info, KeyLength::<N>)
        .and_then(|out| out.fill(&mut key))
        .expect("protocol key fits HKDF output");
    key
}

pub struct SessionKeys {
    server_key: [u8; 16],
    client_key: [u8; 16],
    integrity_key: hmac::Key,
    pub auth_digest: String,
}

impl SessionKeys {
    pub fn streams(&self, signature: &[u8; 32]) -> (StreamKey, StreamKey) {
        // Vanilla seeds java.util.Random with Arrays.hashCode(byte[]).
        let hash = signature.iter().fold(1i32, |hash, &byte| {
            hash.wrapping_mul(31).wrapping_add(i32::from(byte as i8))
        });
        const MASK: u64 = (1 << 48) - 1;
        const MULTIPLIER: u64 = 0x5deece66d;
        let mut seed = (hash as u64 ^ MULTIPLIER) & MASK;
        let mut next_iv = || {
            let mut iv = [0; 16];
            for word in iv.as_chunks_mut::<4>().0 {
                seed = (seed.wrapping_mul(MULTIPLIER) + 11) & MASK;
                *word = ((seed >> 16) as u32).to_le_bytes();
            }
            iv
        };
        (
            StreamKey {
                key: self.server_key,
                iv: next_iv(),
            },
            StreamKey {
                key: self.client_key,
                iv: next_iv(),
            },
        )
    }
}

/// The 25-byte digest fills exactly 40 base32hex characters, without padding.
fn base32hex(digest: &[u8; 25]) -> String {
    let mut text = String::with_capacity(40);
    for chunk in digest.as_chunks::<5>().0 {
        let mut word = [0; 8];
        word[3..].copy_from_slice(chunk);
        let word = u64::from_be_bytes(word);
        for shift in (0..8).rev() {
            let digit = ((word >> (shift * 5)) & 31) as u8;
            text.push(char::from(if digit < 10 {
                b'0' + digit
            } else {
                b'A' + digit - 10
            }));
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex<const N: usize>(encoded: &str) -> [u8; N] {
        assert_eq!(encoded.len(), N * 2);
        std::array::from_fn(|i| u8::from_str_radix(&encoded[i * 2..i * 2 + 2], 16).unwrap())
    }

    #[test]
    fn session_key_derivation_matches_vanilla_26_4() {
        // RFC 7748 section 6.1 keys, with the digests and streams captured
        // from the 26.4 server's key exchange using these inputs.
        let server_key = hex(
            "302a300506032b656e0321008520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a",
        );
        let client_key = hex(
            "302a300506032b656e032100de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f",
        );
        let shared_secret =
            hex::<32>("4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742");
        let transcript = Transcript {
            salt: 0xfedc_ba98_7654_3210u64 as i64,
            client_name: "alice",
            server_key: &server_key,
            client_key: &client_key,
        };
        let keys = transcript.derive(&shared_secret);
        let integrity = hex("ca0910f6efdccdbf871a4570f0171f274028a4deabc8faa25f881242377d0359");
        assert!(transcript.verify(&keys, &integrity).is_ok());
        assert_eq!(keys.auth_digest, "TFTB0S1UB478BP0AIKVRITHOMA7L9639PKUOU5B3");
        let (outbound, inbound) = keys.streams(&integrity);
        assert_eq!(outbound.key, hex("bf7b97fc10db12249234ef83c463658d"));
        assert_eq!(inbound.key, hex("9db857b283362d3f733b985b53b10b01"));
        assert_eq!(outbound.iv, hex("f4ca783025856366d7badb8fd6d83c0c"));
        assert_eq!(inbound.iv, hex("dd01d7f6aa91a04449b66f3a5af6eea0"));
    }
}
