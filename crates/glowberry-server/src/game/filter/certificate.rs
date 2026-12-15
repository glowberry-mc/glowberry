//! The version 1 service uses the application certificate for a client
//! credentials grant. Only the filter worker holds the resulting access token.
use base64::prelude::*;
use ring::{digest, rand, signature};
use serde_json::{Value, json};
use std::{
    io::Write,
    process::{Command, Stdio},
    time::{Duration, SystemTime},
};
use uuid::Uuid;

pub(super) struct Certificate {
    key: signature::RsaKeyPair,
    thumbprint: String,
    endpoint: String,
    token: String,
    refresh: u64,
}

fn pem(data: &str, label: &str) -> Option<Vec<u8>> {
    let (_, body) = data.split_once(&format!("-----BEGIN {label}-----"))?;
    let (encoded, _) = body.split_once(&format!("-----END {label}-----"))?;
    BASE64_STANDARD
        .decode(encoded.lines().collect::<String>())
        .ok()
}

impl Certificate {
    pub(super) fn load(config: &Value) -> Option<Self> {
        let tenant = config["tenantId"].as_str()?;
        if tenant.is_empty()
            || !tenant
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.'))
        {
            return None;
        }
        config["applicationId"].as_str()?;
        config["scope"].as_str()?;
        config["apiPath"].as_str()?;
        // Only this opt-in service needs a PKCS#12 reader. Neither the password
        // nor the unpacked key goes in the argument list or a temporary file.
        let mut child = Command::new("openssl")
            .args([
                "pkcs12",
                "-nodes",
                "-clcerts",
                "-passin",
                "stdin",
                "-in",
                config["certificatePath"].as_str()?,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        writeln!(
            child.stdin.take()?,
            "{}",
            config["certificatePassword"].as_str().unwrap_or("")
        )
        .ok()?;
        let output = child.wait_with_output().ok()?;
        if !output.status.success() {
            return None;
        }
        let data = std::str::from_utf8(&output.stdout).ok()?;
        let key = signature::RsaKeyPair::from_pkcs8(&pem(data, "PRIVATE KEY")?).ok()?;
        let cert = pem(data, "CERTIFICATE")?;
        Some(Self {
            key,
            thumbprint: BASE64_URL_SAFE_NO_PAD.encode(digest::digest(&digest::SHA256, &cert)),
            endpoint: format!("https://login.microsoftonline.com/{tenant}/oauth2/v2.0/token"),
            token: String::new(),
            refresh: 0,
        })
    }

    pub(super) fn bearer(&mut self, config: &Value) -> Option<&str> {
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .ok()?
            .as_secs();
        if self.refresh <= now {
            let app = config["applicationId"].as_str()?;
            let encode = |v: Value| BASE64_URL_SAFE_NO_PAD.encode(v.to_string());
            let header = encode(json!({"alg":"PS256","typ":"JWT","x5t#S256":self.thumbprint}));
            let claims = encode(
                json!({"iss":app,"sub":app,"aud":self.endpoint,"jti":Uuid::new_v4().to_string(),"nbf":now,"exp":now+300}),
            );
            let payload = format!("{header}.{claims}");
            let mut sig = vec![0; self.key.public().modulus_len()];
            self.key
                .sign(
                    &signature::RSA_PSS_SHA256,
                    &rand::SystemRandom::new(),
                    payload.as_bytes(),
                    &mut sig,
                )
                .ok()?;
            let assertion = format!("{payload}.{}", BASE64_URL_SAFE_NO_PAD.encode(sig));
            let mut response = crate::auth::agent(&self.endpoint, Duration::from_secs(5))
                .post(&self.endpoint)
                .send_form([
                    ("client_id", app),
                    ("scope", config["scope"].as_str()?),
                    ("grant_type", "client_credentials"),
                    (
                        "client_assertion_type",
                        "urn:ietf:params:oauth:client-assertion-type:jwt-bearer",
                    ),
                    ("client_assertion", &assertion),
                ])
                .ok()?;
            if !response.status().is_success() {
                return None;
            }
            let data: Value = serde_json::from_str(
                &response
                    .body_mut()
                    .with_config()
                    .limit(65536)
                    .read_to_string()
                    .ok()?,
            )
            .ok()?;
            self.token = format!("Bearer {}", data["access_token"].as_str()?);
            self.refresh = now.saturating_add(data["expires_in"].as_u64()?.saturating_sub(60));
        }
        Some(&self.token)
    }
}

#[test]
fn local_certificate_grant() {
    use std::io::{BufRead, BufReader, Read};
    let Ok(file) = std::env::var("GLOWBERRY_CHAT_TEST_CERTIFICATE") else {
        return;
    };
    let config = json!({"tenantId":"test","applicationId":"app","scope":"chat","apiPath":"check","certificatePath":file,"certificatePassword":"test"});
    let mut certificate = Certificate::load(&config).unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    certificate.endpoint = format!("http://{}/token", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let mut socket = BufReader::new(listener.accept().unwrap().0);
        let mut length = 0;
        loop {
            let mut line = String::new();
            assert_ne!(socket.read_line(&mut line).unwrap(), 0);
            if line == "\r\n" {
                break;
            }
            if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length: ") {
                length = n.trim().parse().unwrap();
            }
        }
        let mut body = vec![0; length];
        socket.read_exact(&mut body).unwrap();
        let body = String::from_utf8(body).unwrap();
        let assertion = body.split("client_assertion=").nth(1).unwrap();
        assert_eq!(assertion.split('.').count(), 3);
        let response = r#"{"access_token":"test-token","expires_in":3600}"#;
        write!(
            socket.get_mut(),
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
            response.len()
        )
        .unwrap();
    });
    assert_eq!(certificate.bearer(&config), Some("Bearer test-token"));
    server.join().unwrap();
    assert_eq!(certificate.bearer(&config), Some("Bearer test-token"));
}
