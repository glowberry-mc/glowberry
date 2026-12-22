//! The HTTP request that opens a WebSocket, and who may make it.

use base64::prelude::*;

use crate::config::Secret;

/// The subprotocol a browser names in front of the secret, since scripts
/// can't set the `Authorization` header.
const PROTOCOL: &str = "minecraft-v1";

/// Who may connect.
pub(super) struct Access {
    pub secret: Secret,
    /// Sites whose pages may connect, exactly as browsers name them.
    pub origins: Vec<String>,
}

pub(super) struct Refusal {
    pub response: String,
    /// Someone sent a wrong secret, which might be a guess.
    pub guess: bool,
}

struct Request<'a> {
    method: &'a str,
    path: &'a str,
    headers: Vec<(&'a str, &'a str)>,
}

impl<'a> Request<'a> {
    /// `None` for anything that isn't HTTP.
    fn parse(head: &'a str) -> Option<Self> {
        let mut lines = head.split("\r\n");
        let mut words = lines.next()?.split(' ');
        let (method, path, version) = (words.next()?, words.next()?, words.next()?);
        if !version.starts_with("HTTP/1.") {
            return None;
        }
        let headers = lines
            .filter(|line| !line.is_empty())
            .map(|line| {
                line.split_once(':')
                    .map(|(name, value)| (name, value.trim()))
            })
            .collect::<Option<_>>()?;
        Some(Self {
            method,
            path,
            headers,
        })
    }

    fn header(&self, name: &str) -> Option<&'a str> {
        self.all(name).next()
    }

    /// A header can come more than once.
    fn all(&self, name: &str) -> impl Iterator<Item = &'a str> {
        let headers = self.headers.iter();
        headers
            .filter(move |(other, _)| other.eq_ignore_ascii_case(name))
            .map(|(_, value)| *value)
    }
}

/// The response that turns the connection into a WebSocket, or a refusal.
pub(super) fn answer(head: &[u8], access: &Access) -> Result<String, Refusal> {
    let head = std::str::from_utf8(head).ok();
    let Some(request) = head.and_then(Request::parse) else {
        return Err(unauthorised("Missing API key", false));
    };
    let mut protocol = "";
    // Only programs can send this header, so where they run is no concern.
    let secret = if let Some(value) = request.header("authorization") {
        value.strip_prefix("Bearer ").map(str::to_owned)
    } else {
        // One list, however many headers a proxy splits it over.
        let offered: Vec<_> = request.all("sec-websocket-protocol").collect();
        let offered = offered.join(",");
        let secret = offered
            .split_once(',')
            .filter(|(name, _)| name.trim() == PROTOCOL)
            .map(|(_, secret)| secret.trim().to_owned());
        if secret.is_some() {
            let known = |origin| access.origins.iter().any(|known| known == origin);
            if request.header("origin").is_none() || !request.all("origin").all(known) {
                return Err(unauthorised("Origin Not Allowed", false));
            }
            protocol = "sec-websocket-protocol: minecraft-v1\r\n";
        }
        secret
    };
    let Some(secret) = secret else {
        return Err(unauthorised("Missing API key", false));
    };
    if !access.secret.matches(secret.as_bytes()) {
        return Err(unauthorised("Invalid API key", true));
    }

    if request.path != "/" {
        return Err(refuse("404 Not Found", "", "Not found"));
    }
    if request.method != "GET" {
        let message = format!("Invalid WebSocket handshake method: {}", request.method);
        return Err(refuse("400 Bad Request", "", &message));
    }
    let upgrade = request.header("upgrade").unwrap_or_default();
    if !upgrade.eq_ignore_ascii_case("websocket") {
        let message =
            "not a WebSocket request: an |Upgrade| header must containing the value 'websocket'";
        return Err(refuse("400 Bad Request", "", message));
    }
    let Some(key) = request.header("sec-websocket-key") else {
        let message = "not a WebSocket request: missing key";
        return Err(refuse("400 Bad Request", "", message));
    };
    if request.header("sec-websocket-version") != Some("13") {
        let version = "sec-websocket-version: 13\r\n";
        return Err(refuse("426 Upgrade Required", version, ""));
    }
    let proof = format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    let proof = BASE64_STANDARD.encode(sha1_smol::Sha1::from(proof).digest().bytes());
    Ok(format!(
        "HTTP/1.1 101 Switching Protocols\r\nupgrade: websocket\r\nconnection: upgrade\r\n\
         sec-websocket-accept: {proof}\r\n{protocol}\r\n"
    ))
}

fn unauthorised(message: &str, guess: bool) -> Refusal {
    let body = serde_json::json!({ "error": "Unauthorized", "message": message }).to_string();
    let kind = "content-type: application/json\r\n";
    Refusal {
        guess,
        ..refuse("401 Unauthorized", kind, &body)
    }
}

pub(super) fn refuse(status: &str, headers: &str, body: &str) -> Refusal {
    let length = body.len();
    let response = format!(
        "HTTP/1.1 {status}\r\n{headers}content-length: {length}\r\nconnection: close\r\n\r\n{body}"
    );
    Refusal {
        response,
        guess: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "0123456789abcdefghijABCDEFGHIJ0123456789";

    fn open(headers: &str) -> String {
        let access = Access {
            secret: Secret::from(SECRET.to_owned()),
            origins: vec!["https://panel.example".into()],
        };
        let head = format!(
            "GET / HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\n\
             Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n{headers}"
        );
        match answer(head.as_bytes(), &access) {
            Ok(response) => response,
            Err(refusal) => refusal.response,
        }
    }

    #[test]
    fn the_secret_opens_a_socket() {
        let response = open(&format!("authorization: Bearer {SECRET}\r\n"));
        assert!(response.starts_with("HTTP/1.1 101 "));
        // The example from RFC 6455.
        assert!(response.contains("sec-websocket-accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n"));
    }

    #[test]
    fn a_page_needs_a_known_origin_as_well() {
        let offer = format!("Sec-WebSocket-Protocol: minecraft-v1, {SECRET}\r\n");
        for (origin, expected) in [
            ("Origin: https://panel.example\r\n", "HTTP/1.1 101"),
            (
                "Origin: https://panel.example.evil\r\n",
                "Origin Not Allowed",
            ),
            ("Origin: HTTPS://panel.example\r\n", "Origin Not Allowed"),
            ("", "Origin Not Allowed"),
        ] {
            assert!(
                open(&format!("{offer}{origin}")).contains(expected),
                "{origin}"
            );
        }
    }

    #[test]
    fn repeated_headers_count_as_well() {
        let protocol = "Sec-WebSocket-Protocol: ";
        let whole = format!("{protocol}minecraft-v1, {SECRET}\r\n");
        let split = format!("{protocol}minecraft-v1\r\n{protocol}{SECRET}\r\n");
        let good = "Origin: https://panel.example\r\n";
        let bad = "Origin: https://evil.example\r\n";
        for (headers, expected) in [
            (format!("{split}{good}"), "HTTP/1.1 101"),
            (format!("{split}{bad}"), "Origin Not Allowed"),
            (format!("{whole}{good}{good}"), "HTTP/1.1 101"),
            (format!("{whole}{good}{bad}"), "Origin Not Allowed"),
            (format!("{whole}{bad}{good}"), "Origin Not Allowed"),
        ] {
            assert!(open(&headers).contains(expected), "{headers}");
        }
    }

    #[test]
    fn anything_but_the_whole_secret_is_refused() {
        for (header, expected) in [
            (String::new(), "Missing API key"),
            (format!("Authorization: {SECRET}\r\n"), "Missing API key"),
            ("Authorization: Bearer \r\n".into(), "Missing API key"),
            (
                format!("Authorization: Bearer {}\r\n", &SECRET[1..]),
                "Invalid API key",
            ),
            (
                format!("Authorization: Bearer {SECRET}0\r\n"),
                "Invalid API key",
            ),
        ] {
            let response = open(&header);
            assert!(response.starts_with("HTTP/1.1 401 "), "{header}");
            assert!(response.contains(expected), "{header}: {response}");
            assert!(!response.contains(&SECRET[1..]));
        }
    }
}
