//! Lightweight startup protocol client for `cargo xtask startup` and shared
//! protocol helpers reused by `explore`.

use std::{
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
    let (mut got_pos, mut got_chunk) = (false, false);
    while !(got_pos && got_chunk) {
        match next_event(
            play,
            deadline,
            "timed out waiting for position and first chunk",
        )
        .await?
        {
            Event::Pos(_) if !got_pos => {
                got_pos = true;
                play.conn
                    .write(Default::default(), ServerboundPlayerLoaded)
                    .await?;
            }
            Event::Chunk(_) if !got_chunk => {
                got_chunk = true;
                emit("FIRST_CHUNK");
            }
            _ => {}
        }
    }
    Ok(())
}

pub(crate) fn emit(line: &str) {
    println!("{line}");
    let _ = std::io::stdout().flush();
}

pub(crate) fn fail(msg: &str) -> AppExit {
    emit(&format!("ERR {}", msg.replace(['\n', '\r'], " ")));
    AppExit::error()
}
