//! The management server's certificate, from a PKCS#12 file as vanilla takes.

use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
    sync::Arc,
};

use rustls::{
    ServerConfig,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
};
use tokio_rustls::TlsAcceptor;

use crate::config::{Keystore, Secret};

/// Any problem stops the server from starting, so that a mistake here can
/// never leave the service open in plain text.
pub(super) fn load(keystore: &Keystore) -> Result<TlsAcceptor, String> {
    let Keystore { path, password } = keystore;
    if path.as_os_str().is_empty() {
        return Err(
            "management-server-tls-enabled needs management-server-tls-keystore to name a \
             PKCS#12 file"
                .into(),
        );
    }
    let problem = |what: String| format!("management server keystore {}: {what}", path.display());
    // The leaf certificate has to come before those that signed it.
    let own = unpack(path, password, &["-nodes", "-clcerts"]).map_err(problem)?;
    let signers = unpack(path, password, &["-nokeys", "-cacerts"]).map_err(problem)?;
    let key = PrivateKeyDer::from_pem_slice(&own).map_err(|_| problem("has no key".into()))?;
    let certificates: Vec<_> = CertificateDer::pem_slice_iter(&own)
        .chain(CertificateDer::pem_slice_iter(&signers))
        .collect::<Result<_, _>>()
        .map_err(|error| problem(error.to_string()))?;
    // As in `auth::agent`, ring for its size.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|error| error.to_string())?
        .with_no_client_auth()
        .with_single_cert(certificates, key)
        .map_err(|error| problem(error.to_string()))?;
    Ok(TlsAcceptor::from(Arc::new(config)))
}

/// Has the `openssl` tool read the file, as the text filter does. The password
/// goes in through a pipe and the key comes out through one, so neither shows
/// in the process list or touches the disk.
fn unpack(path: &Path, password: &Secret, what: &[&str]) -> Result<Vec<u8>, String> {
    // Fails with a clearer message than the tool's own.
    std::fs::File::open(path).map_err(|error| error.to_string())?;
    // Keep a name that starts with a dash from being read as an option.
    let path = std::path::absolute(path).map_err(|error| error.to_string())?;
    let mut child = Command::new("openssl")
        .args(["pkcs12", "-passin", "stdin"])
        .args(what)
        .arg("-in")
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("running openssl: {error}"))?;
    let mut input = child.stdin.take().expect("a piped input");
    // A tool that has already given up closes the pipe, and its status says why.
    let _ = input.write_all(password.line().as_bytes());
    drop(input);
    let output = child
        .wait_with_output()
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err("openssl can't open it. Check that it is a PKCS#12 file and the password".into())
    }
}

#[cfg(test)]
mod tests {
    use rustls::{ClientConfig, RootCertStore};
    use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};
    use tokio_rustls::TlsConnector;

    use super::*;

    /// Has the same tool make a certificate signed by an authority of its own.
    fn keystore(dir: &Path) -> Keystore {
        let script = "set -e
            new='openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes'
            $new -subj /CN=authority -keyout ca.key -out ca.pem
            $new -subj /CN=localhost -addext subjectAltName=DNS:localhost \\
                -addext basicConstraints=critical,CA:FALSE \\
                -CA ca.pem -CAkey ca.key -keyout own.key -out own.pem
            openssl pkcs12 -export -inkey own.key -in own.pem -certfile ca.pem \\
                -out -own.p12 -passout pass:hunter22";
        let mut shell = Command::new("sh");
        let made = shell.args(["-c", script]).current_dir(dir).output();
        let made = made.unwrap();
        assert!(
            made.status.success(),
            "{}",
            String::from_utf8_lossy(&made.stderr)
        );
        Keystore {
            path: dir.join("-own.p12"),
            password: "hunter22".to_owned().into(),
        }
    }

    #[tokio::test]
    async fn a_keystore_serves_its_certificate() {
        let dir = tempfile::tempdir().unwrap();
        let acceptor = load(&keystore(dir.path())).unwrap();
        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from_pem_file(dir.path().join("ca.pem")).unwrap())
            .unwrap();
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let client = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let (near, far) = duplex(1024);
        let server = tokio::spawn(async move {
            let mut stream = acceptor.accept(far).await.unwrap();
            stream.write_all(b"hello").await.unwrap();
            stream.shutdown().await.unwrap();
        });
        let client = TlsConnector::from(Arc::new(client));
        let mut stream = client
            .connect("localhost".try_into().unwrap(), near)
            .await
            .unwrap();
        let mut text = String::new();
        stream.read_to_string(&mut text).await.unwrap();
        assert_eq!(text, "hello");
        server.await.unwrap();
    }

    #[test]
    fn an_unusable_keystore_is_an_error_without_the_password() {
        let dir = tempfile::tempdir().unwrap();
        let good = keystore(dir.path());
        let not_a_store = dir.path().join("own.pem");
        for (path, password) in [
            (good.path, "hunter23"),
            (not_a_store, "hunter23"),
            (dir.path().join("nothing"), "hunter23"),
            (dir.path().into(), "hunter23"),
            ("".into(), "hunter23"),
        ] {
            let error = load(&Keystore {
                path,
                password: password.to_owned().into(),
            });
            let error = error.err().unwrap();
            assert!(error.contains("keystore"), "{error}");
            assert!(!error.contains(password), "{error}");
        }
    }
}
