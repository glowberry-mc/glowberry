//! Lightweight startup protocol client for `cargo xtask startup`.

use std::{
    io::{BufRead, ErrorKind, Write},
    time::{Duration, Instant},
};

use azalea::{
    app::AppExit,
    protocol::{
        common::client_information::ClientInformation,
        packets::{ClientIntention, config::s_resource_pack::Action, game::*},
    },
};
use eyre::{Result, bail, eyre};

use super::client_config::{Play, join};

const TIMEOUT: Duration = Duration::from_secs(120);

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
    let mut play = loop {
        if started.elapsed() >= TIMEOUT {
            return fail("startup timed out");
        }
        match join(name, address, ClientIntention::Login, Action::Declined, &[]).await {
            Ok(Ok(play)) => {
                emit("PLAY");
                break play;
            }
            Ok(Err(reason)) => return fail(&format!("server refused login: {reason}")),
            Err(error) if is_connection_refused(&error) => {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            Err(error) => return fail(&format!("join failed: {error}")),
        }
    };

    match wait_for_world(&mut play, started).await {
        Ok(()) => {
            emit("OK");
            AppExit::Success
        }
        Err(error) => fail(&error.to_string()),
    }
}

fn is_connection_refused(error: &eyre::Report) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|io| io.kind() == ErrorKind::ConnectionRefused)
    })
}

async fn wait_for_world(play: &mut Play, started: Instant) -> Result<()> {
    let client_information = ClientInformation {
        view_distance: 10,
        ..Default::default()
    };
    play.conn
        .write(
            Default::default(),
            ServerboundClientInformation { client_information },
        )
        .await?;

    let (mut got_pos, mut got_chunk) = (false, false);
    while !(got_pos && got_chunk) {
        let rem = TIMEOUT
            .checked_sub(started.elapsed())
            .ok_or_else(|| eyre!("timed out waiting for position and first chunk"))?;
        let pkt = tokio::time::timeout(rem, play.next())
            .await
            .map_err(|_| eyre!("timed out waiting for position and first chunk"))??;
        match pkt {
            ClientboundGamePacket::KeepAlive(p) => {
                let pkt = ServerboundKeepAlive { id: p.id };
                play.conn.write(Default::default(), pkt).await?;
            }
            ClientboundGamePacket::PlayerPosition(p) => {
                let accept = ServerboundAcceptTeleportation {
                    id: p.id,
                    position: p.change.pos,
                    direction: p.change.look_direction,
                };
                play.conn.write(Default::default(), accept).await?;
                if !got_pos {
                    got_pos = true;
                    play.conn
                        .write(Default::default(), ServerboundPlayerLoaded)
                        .await?;
                }
            }
            ClientboundGamePacket::ChunkBatchFinished(_) => {
                let ack = ServerboundChunkBatchReceived {
                    desired_chunks_per_tick: 64.0,
                };
                play.conn.write(Default::default(), ack).await?;
            }
            ClientboundGamePacket::LevelChunkWithLight(_) if !got_chunk => {
                got_chunk = true;
                emit("FIRST_CHUNK");
            }
            ClientboundGamePacket::Disconnect(p) => bail!("disconnected: {}", p.reason),
            ClientboundGamePacket::PlayerCombatKill(_) => bail!("died"),
            _ => {}
        }
    }
    Ok(())
}

fn emit(line: &str) {
    println!("{line}");
    let _ = std::io::stdout().flush();
}

fn fail(msg: &str) -> AppExit {
    emit(&format!("ERR {}", msg.replace(['\n', '\r'], " ")));
    AppExit::error()
}
