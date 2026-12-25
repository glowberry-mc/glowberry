//! Checks that an online player owns the account they claim.

use std::{
    net::IpAddr,
    sync::Arc,
    time::{Duration, Instant},
};

use glowberry_protocol::packets::login::ProfileProperty;
use serde_json::Value;
use uuid::Uuid;

pub mod exchange;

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

/// Asks the session server whether `name` has joined a server with this digest.
/// `None` means it hasn't: the session is invalid. Blocks, so run it off the
/// async workers. Gives up at `deadline`, counted from before the call waited
/// for a thread, so a backlog can't keep a login's lookup alive after it.
/// With `address` the player must also have authenticated from there.
///
/// Follows authlib: an empty answer or one without an id is invalid, as is
/// any 4xx; transport failures and 5xx mean the service is unavailable.
pub fn has_joined(
    session_server: &str,
    name: &str,
    hash: &str,
    address: Option<IpAddr>,
    deadline: Instant,
) -> Result<Option<Joined>, Unavailable> {
    let budget = deadline.saturating_duration_since(Instant::now());
    if budget.is_zero() {
        return Err(Unavailable);
    }
    let agent = agent(session_server, budget);
    let mut request = agent
        .get(format!("{session_server}/session/minecraft/hasJoined"))
        .query("username", name)
        .query("serverId", hash);
    if let Some(address) = address {
        request = request.query("ip", address.to_string());
    }
    let mut response = request.call().map_err(|_| Unavailable)?;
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

pub(crate) fn agent(session_server: &str, budget: Duration) -> ureq::Agent {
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
    ureq::Agent::config_builder()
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
        .new_agent()
}

pub fn certificate_keys(url: &str) -> Option<Vec<Vec<u8>>> {
    use base64::prelude::*;
    let mut response = agent(url, CONNECT_TIMEOUT).get(url).call().ok()?;
    if !response.status().is_success() {
        return None;
    }
    let body = response
        .body_mut()
        .with_config()
        .limit(64 * 1024)
        .read_to_string()
        .ok()?;
    let data: Value = serde_json::from_str(&body).ok()?;
    data["playerCertificateKeys"]
        .as_array()?
        .iter()
        .map(|entry| BASE64_STANDARD.decode(entry["publicKey"].as_str()?).ok())
        .collect()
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
        assert!(has_joined(&url, "alice", "0", None, deadline).is_err());
        // Well inside authlib's 5 second read timeout.
        assert!(start.elapsed() < Duration::from_secs(3));
        // A lookup that waited past its deadline doesn't call at all.
        assert!(has_joined(&url, "alice", "0", None, start).is_err());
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
            None,
            deadline,
        );
        assert!(matches!(result, Ok(None)), "{result:?}");
    }
}
