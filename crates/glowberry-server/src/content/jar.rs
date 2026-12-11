//! Obtains and verifies the pinned jar before handing it to a baker.

use std::{
    fs::{self, File},
    io::{self, Read, Seek, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

use glowberry_bake::{JarSource, zip::Archive};
use glowberry_data::{SERVER_JAR_SHA1, SERVER_JAR_SIZE, SERVER_JAR_URL, VERSION_NAME};
use sha1_smol::Sha1;
use tracing::{info, warn};

use super::AcceptedEula;

const PIN: Download<'static> = Download {
    url: SERVER_JAR_URL,
    sha1: SERVER_JAR_SHA1,
    size: SERVER_JAR_SIZE,
};
const PART_PREFIX: &str = "server.jar.part-";
const PART_RANDOM_LEN: usize = 6;
const PART_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

struct Download<'a> {
    url: &'a str,
    sha1: [u8; 20],
    size: u64,
}

/// After the caller's EULA check, find, verify or download the server jar.
/// Returns the verified file still open so a concurrent replacement cannot
/// change which bytes are passed to the ZIP reader.
pub(super) fn get(
    _: AcceptedEula,
    cache: &Path,
    requested: Option<&Path>,
) -> Result<(File, PathBuf), String> {
    if let Some(path) = requested {
        return verified(path, &PIN)
            .map(|file| (file, path.to_owned()))
            .map_err(|e| {
                format!(
                    "reading {}: {e}. Use Minecraft {VERSION_NAME}'s server jar.",
                    path.display()
                )
            });
    }
    let path = cache.join("server.jar");
    match verified(&path, &PIN) {
        Ok(file) => return Ok((file, path)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) if e.kind() == io::ErrorKind::InvalidData => {
            warn!(
                "{} is unusable ({e}). Downloading it again.",
                path.display()
            );
        }
        Err(e) => return Err(format!("reading {}: {e}", path.display())),
    }
    info!(
        "Downloading Minecraft {VERSION_NAME}'s server jar ({} MiB) to {} from {}",
        PIN.size.div_ceil(1024 * 1024),
        path.display(),
        PIN.url,
    );
    download(&agent(), &PIN, &path)
        .map(|file| (file, path.clone()))
        .map_err(|e| {
            format!(
                "Could not download Minecraft {VERSION_NAME}'s server jar: {e}.\n\
             Download it from {} and set GLOWBERRY_SERVER_JAR to its path, or put it at {}.",
                PIN.url,
                path.display(),
            )
        })
}

pub(super) fn source(cache: &Path, file: File, path: &Path) -> Result<JarSource<File>, String> {
    let mut outer = Archive::open(file).map_err(|e| format!("reading {}: {e}", path.display()))?;
    let entry = format!("META-INF/versions/{VERSION_NAME}/server-{VERSION_NAME}.jar");
    fs::create_dir_all(cache)
        .map_err(|e| format!("creating cache directory {}: {e}", cache.display()))?;
    let mut inner = tempfile::tempfile_in(cache)
        .map_err(|e| format!("creating a temporary jar in {}: {e}", cache.display()))?;
    if !outer.copy(&entry, 256 << 20, &mut inner).map_err(|e| {
        format!(
            "extracting {entry} from {} into {}: {e}",
            path.display(),
            cache.display()
        )
    })? {
        return Err(format!("{} is missing {entry}", path.display()));
    }
    JarSource::new(inner, path.display().to_string(), PIN.sha1)
        .map_err(|e| format!("reading the inner jar from {}: {e}", path.display()))
}

/// Recover space after an interrupted download. Use the last write time so
/// concurrent downloads that are still making progress keep their files.
pub(super) fn remove_stale_downloads(cache: &Path) {
    let Ok(entries) = fs::read_dir(cache) else {
        return;
    };
    let cutoff = SystemTime::now() - PART_MAX_AGE;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(suffix) = name
            .to_str()
            .and_then(|name| name.strip_prefix(PART_PREFIX))
        else {
            continue;
        };
        if suffix.len() == PART_RANDOM_LEN
            && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
            && entry.metadata().is_ok_and(|meta| {
                meta.is_file() && meta.modified().is_ok_and(|modified| modified < cutoff)
            })
        {
            let path = entry.path();
            if let Err(e) = fs::remove_file(&path)
                && e.kind() != io::ErrorKind::NotFound
            {
                warn!("Could not remove stale download {}: {e}", path.display());
            }
        }
    }
}

fn agent() -> ureq::Agent {
    #[allow(deprecated)]
    let crypto = rustls::crypto::ring::default_provider();
    let tls = ureq::tls::TlsConfig::builder()
        .unversioned_rustls_crypto_provider(Arc::new(crypto))
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .https_only(true)
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_per_read(Some(Duration::from_secs(30)))
        .build()
        .new_agent()
}

fn download(agent: &ureq::Agent, pin: &Download<'_>, path: &Path) -> io::Result<File> {
    let dir = path.parent().expect("the jar is inside a cache directory");
    fs::create_dir_all(dir).map_err(|e| {
        io::Error::other(format!("creating cache directory {}: {e}", dir.display()))
    })?;
    let mut temporary = tempfile::Builder::new()
        .prefix(PART_PREFIX)
        .rand_bytes(PART_RANDOM_LEN)
        .tempfile_in(dir)
        .map_err(|e| {
            io::Error::other(format!(
                "creating a temporary jar in {}: {e}",
                dir.display()
            ))
        })?;
    let mut response = agent.get(pin.url).call().map_err(io::Error::other)?;
    if !response.status().is_success() {
        return Err(io::Error::other(format!("HTTP {}", response.status())));
    }
    copy_verified(
        response.body_mut().as_reader(),
        temporary.as_file_mut(),
        pin,
    )?;
    temporary.as_file_mut().rewind()?;
    temporary.as_file().sync_all()?;
    let file = temporary.persist(path).map_err(|e| e.error)?;
    #[cfg(unix)]
    File::open(dir)?.sync_all()?;
    Ok(file)
}

fn verified(path: &Path, pin: &Download<'_>) -> io::Result<File> {
    let mut file = File::open(path)?;
    if file.metadata()?.len() != pin.size {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unexpected jar size",
        ));
    }
    copy_verified(&mut file, io::sink(), pin)?;
    file.rewind()?;
    Ok(file)
}

fn copy_verified(mut reader: impl Read, mut out: impl Write, pin: &Download<'_>) -> io::Result<()> {
    let mut hash = Sha1::new();
    let mut buffer = [0; 64 * 1024];
    let mut remaining = pin.size;
    loop {
        let max = remaining.saturating_add(1).min(buffer.len() as u64) as usize;
        let read = reader.read(&mut buffer[..max])?;
        if read == 0 {
            break;
        }
        if read as u64 > remaining {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "jar exceeds its pinned size",
            ));
        }
        remaining -= read as u64;
        let bytes = &buffer[..read];
        hash.update(bytes);
        out.write_all(bytes)?;
    }
    if remaining != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "jar is shorter than its pinned size",
        ));
    }
    let digest = hash.digest();
    if digest.bytes() != pin.sha1 {
        let expected: String = pin.sha1.iter().map(|byte| format!("{byte:02x}")).collect();
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("SHA-1 {digest}, expected {expected}"),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{io::BufRead, net::TcpListener, thread};

    use super::*;

    #[test]
    fn removes_only_stale_download_files() {
        let dir = tempfile::tempdir().unwrap();
        let fresh = tempfile::Builder::new()
            .prefix(PART_PREFIX)
            .rand_bytes(PART_RANDOM_LEN)
            .tempfile_in(dir.path())
            .unwrap();
        let stale = dir.path().join(format!("{PART_PREFIX}Ab123z"));
        let unrelated = dir.path().join(format!("{PART_PREFIX}notes.txt"));
        let jar = dir.path().join("server.jar");
        let modified = SystemTime::now() - 2 * PART_MAX_AGE;
        for path in [&stale, &unrelated, &jar] {
            File::create(path).unwrap().set_modified(modified).unwrap();
        }

        remove_stale_downloads(dir.path());

        assert!(!stale.exists());
        assert!(fresh.path().is_file());
        assert!(unrelated.is_file());
        assert!(jar.is_file());
    }

    #[test]
    fn downloads_only_publish_a_complete_jar_with_the_pinned_digest() {
        let expected = b"test jar";
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.jar");
        let agent = ureq::Agent::config_builder()
            .proxy(None)
            .timeout_global(Some(Duration::from_secs(5)))
            .build()
            .new_agent();
        for (body, length, failure) in [
            (&expected[..], expected.len(), None),
            (&b"bad hash"[..], expected.len(), Some("SHA-1")),
            (&b"test"[..], 4, Some("shorter than its pinned size")),
            (&b"test jar oversize"[..], 17, Some("pinned size")),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let server = thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut reader = io::BufReader::new(&mut stream);
                let mut line = String::new();
                loop {
                    line.clear();
                    assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                    if line == "\r\n" {
                        break;
                    }
                }
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n",
                )
                .unwrap();
                stream.write_all(body).unwrap();
            });
            let pin = Download {
                url: &url,
                sha1: Sha1::from(expected).digest().bytes(),
                size: expected.len() as u64,
            };
            let result = download(&agent, &pin, &path);
            server.join().unwrap();
            if let Some(message) = failure {
                let error = result.unwrap_err().to_string();
                assert!(error.contains(message), "{error}");
            } else {
                let mut published = Vec::new();
                result.unwrap().read_to_end(&mut published).unwrap();
                assert_eq!(published, expected);
                verified(&path, &pin).unwrap();
            }
            assert_eq!(fs::read(&path).unwrap(), expected);
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        }

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);
        let pin = Download { url: &url, ..PIN };
        let missing = dir.path().join("absent.jar");
        assert!(download(&agent, &pin, &missing).is_err());
        assert!(!missing.exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
