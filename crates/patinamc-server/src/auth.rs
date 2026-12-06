//! Online mode: the server's key pair, the server hash, and the session
//! server check that proves a player owns the account they claim.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use patinamc_protocol::packets::login::ProfileProperty;
use rsa::{PrivateKey, pkcs8::EncodePublicKey};
use serde_json::Value;
use sha1::{Digest, Sha1};
use uuid::Uuid;

/// The RSA key pair clients encrypt the shared secret with. Vanilla makes a
/// fresh 1024 bit pair each time it starts.
#[derive(Clone)]
pub struct ServerKey {
    private: PrivateKey,
    /// X.509 `SubjectPublicKeyInfo`, as Java's `PublicKey.getEncoded` gives it.
    public_der: Box<[u8]>,
}

impl ServerKey {
    pub fn generate() -> Self {
        let private =
            PrivateKey::new(&mut getrandom::SysRng, 1024).expect("generating the server's RSA key");
        let public_der = private
            .to_public_key()
            .to_public_key_der()
            .expect("encoding the server's public key")
            .into_vec()
            .into();
        Self {
            private,
            public_der,
        }
    }

    pub fn public_der(&self) -> &[u8] {
        &self.public_der
    }

    /// RSA PKCS#1 v1.5 decryption, as the client encrypts with.
    pub fn decrypt(&self, ciphertext: &[u8]) -> Option<Vec<u8>> {
        self.private.pkcs1v15_decrypt(ciphertext).ok()
    }
}

/// The hash both sides send the session server: SHA-1 over the server id, the
/// shared secret and the public key, printed the way Java's
/// `new BigInteger(digest).toString(16)` prints it (signed, no leading zeros).
pub fn server_hash(server_id: &str, secret: &[u8], public_key: &[u8]) -> String {
    let mut digest: [u8; 20] = Sha1::new()
        .chain_update(server_id)
        .chain_update(secret)
        .chain_update(public_key)
        .finalize()
        .into();
    let negative = digest[0] & 0x80 != 0;
    if negative {
        // Two's complement, so the hex below is the magnitude.
        let mut carry = true;
        for byte in digest.iter_mut().rev() {
            (*byte, carry) = (!*byte).overflowing_add(u8::from(carry));
        }
    }
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    let hex = hex.trim_start_matches('0');
    format!(
        "{}{}",
        if negative { "-" } else { "" },
        if hex.is_empty() { "0" } else { hex }
    )
}

/// The profile the session server vouches for.
#[derive(Debug, PartialEq, Eq)]
pub struct Joined {
    pub uuid: Uuid,
    pub properties: Vec<ProfileProperty>,
}

/// The session server could not be reached or failed. Vanilla tells the player
/// the authentication servers are down.
#[derive(Debug)]
pub struct Unavailable;

/// Authlib's timeouts for its session calls.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const READ_TIMEOUT: Duration = Duration::from_secs(5);

/// Asks the session server whether `name` has joined a server with this hash.
/// `None` means it hasn't: the session is invalid. Blocks, so run it off the
/// async workers. Gives up at `deadline`, counted from before the call waited
/// for a thread, so a backlog can't keep a login's lookup alive after it.
///
/// Follows authlib: an empty answer or one without an id is invalid, as is
/// any 4xx; transport failures and 5xx mean the service is unavailable.
pub fn has_joined(
    session_server: &str,
    name: &str,
    hash: &str,
    deadline: Instant,
) -> Result<Option<Joined>, Unavailable> {
    let budget = deadline.saturating_duration_since(Instant::now());
    if budget.is_zero() {
        return Err(Unavailable);
    }
    // ring is deprecated in rustls for lacking post-quantum key exchange, but
    // it's 2 MB smaller than aws-lc-rs, and a session check carries nothing
    // that needs to stay secret for years.
    #[allow(deprecated)]
    let crypto = rustls::crypto::ring::default_provider();
    let tls = ureq::tls::TlsConfig::builder()
        .unversioned_rustls_crypto_provider(Arc::new(crypto))
        .build();
    // A short-lived agent: logins are rare, and an idle pooled TLS connection
    // would cost memory the rest of the time.
    let agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .http_status_as_error(false)
        // Java follows redirects but never from HTTPS to HTTP, which would
        // let anyone on the path rewrite the profile.
        .https_only(is_https(session_server))
        // Vanilla ignores proxy settings unless told otherwise; so do we.
        .proxy(None)
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_per_read(Some(READ_TIMEOUT))
        .timeout_global(Some(budget))
        .build()
        .new_agent();
    let mut response = agent
        .get(format!("{session_server}/session/minecraft/hasJoined"))
        .query("username", name)
        .query("serverId", hash)
        .call()
        .map_err(|_| Unavailable)?;
    let status = response.status().as_u16();
    if status >= 500 {
        return Err(Unavailable);
    }
    if status >= 400 {
        return Ok(None);
    }
    let body = response
        .body_mut()
        .with_config()
        .limit(64 * 1024)
        .read_to_string()
        .map_err(|_| Unavailable)?;
    Ok(parse_profile(&body))
}

fn is_https(url: &str) -> bool {
    url.get(..8)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("https://"))
}

/// Reads a `hasJoined` answer: `{"id": "<uuid without dashes>", "properties": [...]}`.
fn parse_profile(body: &str) -> Option<Joined> {
    let json: Value = serde_json::from_str(body).ok()?;
    let uuid = Uuid::try_parse(json.get("id")?.as_str()?).ok()?;
    let properties = json
        .get("properties")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|property| {
            Some(ProfileProperty {
                name: property.get("name")?.as_str()?.to_owned(),
                value: property.get("value")?.as_str()?.to_owned(),
                signature: property
                    .get("signature")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            })
        })
        .collect();
    Some(Joined { uuid, properties })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_hash_matches_minecraft() {
        // The well known examples: SHA-1 of the name alone, printed as Java does.
        assert_eq!(
            server_hash("Notch", &[], &[]),
            "4ed1f46bbe04bc756bcb17c0c7ce3e4632f06a48"
        );
        assert_eq!(
            server_hash("jeb_", &[], &[]),
            "-7c9d5b0044c130109a5d7b5fb5c317c02b4e28c1"
        );
        assert_eq!(
            server_hash("simon", &[], &[]),
            "88e16a1019277b15d58faf0541e11910eb756f6"
        );
    }

    #[test]
    fn server_hash_covers_id_secret_and_key_in_order() {
        assert_eq!(
            server_hash("", b"Not", b"ch"),
            server_hash("Notch", &[], &[])
        );
        assert_ne!(
            server_hash("", b"ch", b"Not"),
            server_hash("Notch", &[], &[])
        );
    }

    #[test]
    fn parses_session_server_profile() {
        let body = r#"{
            "id": "069a79f444e94726a5befca90e38aaf5",
            "name": "Notch",
            "properties": [{ "name": "textures", "value": "e30=", "signature": "c2ln" }],
            "profileActions": []
        }"#;
        assert_eq!(
            parse_profile(body),
            Some(Joined {
                uuid: Uuid::parse_str("069a79f4-44e9-4726-a5be-fca90e38aaf5").unwrap(),
                properties: vec![ProfileProperty {
                    name: "textures".into(),
                    value: "e30=".into(),
                    signature: Some("c2ln".into()),
                }],
            })
        );
        // An empty answer is how the session server says "not joined".
        assert_eq!(parse_profile(""), None);
    }

    #[test]
    fn gives_up_at_the_deadline() {
        // Accepts connections (the backlog does) but never answers.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let start = Instant::now();
        let deadline = start + Duration::from_millis(300);
        assert!(has_joined(&url, "alice", "0", deadline).is_err());
        // Well inside authlib's 5 second read timeout.
        assert!(start.elapsed() < Duration::from_secs(3));
        // A lookup that waited past its deadline doesn't call at all.
        assert!(has_joined(&url, "alice", "0", start).is_err());
        listener.set_nonblocking(true).unwrap();
        assert!(listener.accept().is_ok(), "the first lookup connected");
        assert!(listener.accept().is_err(), "the late lookup connected");
    }

    /// Calls Mojang. A made up hash must come back as not joined.
    #[test]
    #[ignore = "calls Mojang's session server"]
    fn live_session_server_rejects_unknown_session() {
        let deadline = Instant::now() + Duration::from_secs(30);
        let result = has_joined(
            "https://sessionserver.mojang.com",
            "Notch",
            "-1234abcd",
            deadline,
        );
        assert!(matches!(result, Ok(None)), "{result:?}");
    }
}
