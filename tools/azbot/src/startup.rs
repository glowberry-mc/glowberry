//! Lightweight startup protocol client for `cargo xtask startup` and shared
//! protocol helpers reused by `explore`.

use std::{
    collections::HashSet,
    io::{BufRead, ErrorKind, Write},
    time::{Duration, Instant},
};

use azalea::{
    app::AppExit,
    chat::FormattedText,
    core::position::{ChunkPos, Vec3},
    protocol::{
        common::client_information::ClientInformation,
        packets::{ClientIntention, config::s_resource_pack::Action, game::*},
    },
};
use eyre::{Result, bail, eyre};

use super::client_config::{Play, join};

const TIMEOUT: Duration = Duration::from_secs(120);

pub(crate) enum Event {
    Pos(Vec3),
    Chunk(ChunkPos),
    Forget(ChunkPos),
    Chat(FormattedText),
    Other,
}

pub async fn run(name: &str, address: &str) -> AppExit {
    emit("ARMED");
    let armed = tokio::task::spawn_blocking(|| {
        std::io::stdin()
            .lock()
            .read_line(&mut String::new())
            .is_ok_and(|n| n > 0)
    })
    .await
    .unwrap_or(false);
    if !armed {
        return AppExit::error();
    }

    let started = Instant::now();
    let mut play = match join_with_retry(
        name,
        address,
        TIMEOUT,
        Duration::from_millis(2),
        "startup timed out",
    )
    .await
    {
        Ok(play) => {
            emit("PLAY");
            play
        }
        Err(error) => return fail(&error.to_string()),
    };

    match wait_for_world(&mut play, started + TIMEOUT).await {
        Ok(()) => {
            emit("OK");
            AppExit::Success
        }
        Err(error) => fail(&error.to_string()),
    }
}

pub(crate) async fn join_with_retry(
    name: &str,
    address: &str,
    timeout: Duration,
    retry_delay: Duration,
    timeout_msg: &str,
) -> Result<Play> {
    let started = Instant::now();
    loop {
        if started.elapsed() >= timeout {
            bail!("{timeout_msg}");
        }
        match join(name, address, ClientIntention::Login, Action::Declined, &[]).await {
            Ok(Ok(play)) => return Ok(play),
            Ok(Err(reason)) => bail!("server refused login: {reason}"),
            Err(error) if is_connection_refused(&error) => {
                tokio::time::sleep(retry_delay).await;
            }
            Err(error) => bail!("join failed: {error}"),
        }
    }
}

pub(crate) async fn send_client_info(play: &mut Play, view_distance: u8) -> Result<()> {
    let client_information = ClientInformation {
        view_distance,
        ..Default::default()
    };
    play.conn
        .write(
            Default::default(),
            ServerboundClientInformation { client_information },
        )
        .await?;
    Ok(())
}

pub(crate) async fn next_event(
    play: &mut Play,
    deadline: Instant,
    timeout_msg: &str,
) -> Result<Event> {
    let rem = deadline
        .checked_duration_since(Instant::now())
        .ok_or_else(|| eyre!("{timeout_msg}"))?;
    let pkt = tokio::time::timeout(rem, play.next())
        .await
        .map_err(|_| eyre!("{timeout_msg}"))??;
    handle_packet(play, pkt).await
}

pub(crate) async fn handle_packet(play: &mut Play, pkt: ClientboundGamePacket) -> Result<Event> {
    match pkt {
        ClientboundGamePacket::KeepAlive(p) => {
            play.conn
                .write(Default::default(), ServerboundKeepAlive { id: p.id })
                .await?;
            Ok(Event::Other)
        }
        ClientboundGamePacket::PlayerPosition(p) => {
            play.conn
                .write(
                    Default::default(),
                    ServerboundAcceptTeleportation {
                        id: p.id,
                        position: p.change.pos,
                        direction: p.change.look_direction,
                    },
                )
                .await?;
            Ok(Event::Pos(p.change.pos))
        }
        ClientboundGamePacket::ChunkBatchFinished(_) => {
            play.conn
                .write(
                    Default::default(),
                    ServerboundChunkBatchReceived {
                        desired_chunks_per_tick: 64.0,
                    },
                )
                .await?;
            Ok(Event::Other)
        }
        ClientboundGamePacket::LevelChunkWithLight(p) => Ok(Event::Chunk(ChunkPos::new(p.x, p.z))),
        ClientboundGamePacket::ForgetLevelChunk(p) => Ok(Event::Forget(p.pos)),
        ClientboundGamePacket::SystemChat(p) => Ok(Event::Chat(p.content)),
        ClientboundGamePacket::Disconnect(p) => bail!("disconnected: {}", p.reason),
        ClientboundGamePacket::PlayerCombatKill(_) => bail!("died"),
        _ => Ok(Event::Other),
    }
}

fn is_connection_refused(error: &eyre::Report) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|io| io.kind() == ErrorKind::ConnectionRefused)
    })
}

async fn wait_for_world(play: &mut Play, deadline: Instant) -> Result<()> {
    send_client_info(play, 10).await?;
    let mut view: Option<HashSet<ChunkPos>> = None;
    let mut loaded = HashSet::new();
    let mut first = true;
    while !view.as_ref().is_some_and(|v| v.is_subset(&loaded)) {
        match next_event(play, deadline, "timed out waiting for the full view").await? {
            Event::Pos(pos) => {
                if view.replace(startup_view(pos.into())).is_some() {
                    continue;
                }
                play.conn
                    .write(Default::default(), ServerboundPlayerLoaded)
                    .await?;
            }
            Event::Chunk(pos) => {
                if first {
                    emit("FIRST_CHUNK");
                    first = false;
                }
                loaded.insert(pos);
            }
            Event::Forget(pos) => {
                loaded.remove(&pos);
            }
            _ => {}
        }
    }
    Ok(())
}

// Distance ten, including the extra ring of neighbours sent in 26.4.
fn startup_view(center: ChunkPos) -> HashSet<ChunkPos> {
    let mut view = HashSet::new();
    for x in -11i32..=11 {
        for z in -11i32..=11 {
            let distance = |d: i32| d.unsigned_abs().saturating_sub(2).pow(2);
            if distance(x) + distance(z) < 100 {
                view.insert(ChunkPos::new(center.x + x, center.z + z));
            }
        }
    }
    view
}

#[test]
fn startup_view_includes_the_border_but_not_the_corners() {
    let view = startup_view(ChunkPos::new(-3, 7));
    assert_eq!(view.len(), 473);
    assert!(view.contains(&ChunkPos::new(-14, 7)));
    assert!(!view.contains(&ChunkPos::new(-14, 18)));
}

pub(crate) fn emit(line: &str) {
    println!("{line}");
    let _ = std::io::stdout().flush();
}

pub(crate) fn fail(msg: &str) -> AppExit {
    emit(&format!("ERR {}", msg.replace(['\n', '\r'], " ")));
    AppExit::error()
}
