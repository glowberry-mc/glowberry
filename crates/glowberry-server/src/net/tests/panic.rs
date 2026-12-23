//! Run the real listener, game thread and IO in a child so a stuck listener,
//! a second panic or a successful exit all fail the test.
use super::*;
use crate::world::{World, chunk::ChunkPos};
use bytes::Buf;
use glowberry_data::packets::{
    configuration::clientbound as config, play::clientbound as outbound,
};
use glowberry_protocol::packets::block::BlockPos;
use std::{
    fs,
    path::Path,
    process::{Child, Command, Stdio},
};

struct ServerProcess(Child);

impl Drop for ServerProcess {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn injected_panic_stops_server() {
    check_shutdown("test-panic", "injected game panic");
}

#[test]
fn damaged_section_stops_server() {
    check_shutdown(
        "test-brewing",
        "a deferred content section failed its checksum",
    );
}

fn check_shutdown(trigger: &str, cause: &str) {
    const CHILD: &str = "GLOWBERRY_TEST_PANIC_CHILD";
    if std::env::var_os(CHILD).is_some() {
        assert_eq!(crate::launch(&[], None), std::process::ExitCode::FAILURE);
        std::process::exit(1);
    }
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log");
    let file = fs::File::create(&log).unwrap();
    let mut server = ServerProcess(
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", thread::current().name().unwrap(), "--nocapture"])
            .current_dir(dir.path())
            .env(CHILD, "1")
            .env("GLOWBERRY_WORLD", "world")
            .env("GLOWBERRY_CACHE", "cache")
            .env(
                "GLOWBERRY_DATA_DIR",
                Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/generated"),
            )
            .env("GLOWBERRY_EULA", "true")
            .env("GLOWBERRY_ONLINE_MODE", "false")
            .env("GLOWBERRY_WHITELIST", "false")
            .env("GLOWBERRY_LEVEL_TYPE", "flat")
            .env("GLOWBERRY_GENERATE_STRUCTURES", "false")
            .env("GLOWBERRY_VIEW_DISTANCE", "2")
            .env("GLOWBERRY_BIND", "127.0.0.1:0")
            .env("RUST_LOG", "info")
            .stdin(Stdio::piped())
            .stdout(file.try_clone().unwrap())
            .stderr(file)
            .spawn()
            .unwrap(),
    );
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let positions = runtime.block_on(async {
        let run = async {
            let address = loop {
                let output = fs::read_to_string(&log).unwrap();
                if let Some((_, rest)) = output.split_once("listening on ")
                    && let Some((address, _)) = rest.split_once('\n')
                {
                    break address.trim().to_owned();
                }
                assert!(server.0.try_wait().unwrap().is_none(), "{output}");
                tokio::time::sleep(Duration::from_millis(20)).await;
            };
            let mut client = Client {
                conn: Conn::new(TcpStream::connect(address).await.unwrap(), None),
            };
            client.begin(PROTOCOL_VERSION, 2, "alice").await;
            let threshold = client.compression_threshold().await;
            assert_eq!(client.recv().await.0, clientbound::LOGIN_FINISHED);
            client.acknowledge_login(threshold);
            client.select_core_pack();
            client.flush().await;
            while client.recv().await.0 != config::FINISH_CONFIGURATION {}
            client.send(config_ids::FINISH_CONFIGURATION, |_| {});
            client.flush().await;
            let positions = [next_chunk(&mut client).await, next_chunk(&mut client).await];

            // The edit forces an early copy of the first chunk. The second
            // stays marked until recovery finishes the pending save.
            let input = server.0.stdin.as_mut().unwrap();
            for pos in positions {
                writeln!(input, "setblock {} -50 {} diamond_block", pos.x, pos.z).unwrap();
            }
            let [first, _] = positions;
            writeln!(
                input,
                "save-all\nsetblock {} -50 {} air\n{trigger}",
                first.x, first.z
            )
            .unwrap();
            loop {
                let (id, body) = client.recv().await;
                if id == outbound::DISCONNECT {
                    assert!(String::from_utf8_lossy(&body).contains("Internal server error"));
                    break;
                }
            }
            drop(client);
            loop {
                if let Some(status) = server.0.try_wait().unwrap() {
                    assert_eq!(status.code(), Some(1));
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            positions
        };
        tokio::time::timeout(Duration::from_secs(120), run)
            .await
            .unwrap_or_else(|_| panic!("{}", fs::read_to_string(&log).unwrap()))
    });
    let output = fs::read_to_string(log).unwrap();
    assert_eq!(output.matches(cause).count(), 1, "{output}");
    assert_eq!(output.matches("panicked at").count(), 1, "{output}");
    let path = dir.path().join("world");
    glowberry_anvil::LevelData::read(&path).unwrap().unwrap();
    glowberry_anvil::PlayerData::read(&path, offline_uuid("alice").as_u128())
        .unwrap()
        .unwrap_or_else(|| panic!("{output}"));
    let mut world = World::open(&Config {
        world: path,
        ..Config::default()
    })
    .unwrap();
    let start = Instant::now();
    for pos in positions {
        while world.chunk(ChunkPos::of_block(pos)).is_none() {
            assert!(start.elapsed() < Duration::from_secs(10));
            thread::sleep(Duration::from_millis(5));
            world.tick();
        }
        assert_eq!(
            world.block(pos),
            glowberry_data::block::DIAMOND_BLOCK,
            "{output}"
        );
    }
    world.shutdown();
}

async fn next_chunk(client: &mut Client) -> BlockPos {
    loop {
        let (id, mut body) = client.recv().await;
        if id == outbound::LEVEL_CHUNK_WITH_LIGHT {
            return BlockPos::new(body.get_i32() * 16, -50, body.get_i32() * 16);
        }
    }
}
