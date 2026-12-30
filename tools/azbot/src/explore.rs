//! Lightweight chunk-streaming flight client for `cargo xtask explore`.

use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use azalea::{
    app::AppExit,
    chat::FormattedText,
    core::position::{ChunkPos, Vec3},
    protocol::{common::movements::MoveFlags, packets::game::*},
};
use eyre::{Result, bail};

use super::{
    client_config::Play,
    startup::{Event, emit, fail, handle_packet, join_with_retry, next_event, send_client_info},
};

const VIEW_DISTANCE: u8 = 16;
const START_X: f64 = 1000.5;
const FLY_Y: f64 = 160.0;
const START_Z: f64 = 1000.5;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(60);
const LOAD_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_MOVE_LATE_MS: u128 = 50;

pub async fn run(name: &str, address: &str, stress: bool) -> AppExit {
    match run_inner(name, address, stress).await {
        Ok((mean_ms, p50_ms, p95_ms, chunks, early)) => {
            emit(&format!(
                "OK {mean_ms:.3} {p50_ms:.3} {p95_ms:.3} {chunks} {early}"
            ));
            AppExit::Success
        }
        Err(error) => fail(&error.to_string()),
    }
}

async fn run_inner(
    name: &str,
    address: &str,
    stress: bool,
) -> Result<(f64, f64, f64, usize, usize)> {
    // Normal elytra (~34 blocks/s) vs stress (~141 blocks/s), both flying from
    // chunk (62, 62) to (89, 89) so the destination view circle never overlaps start.
    let (steps, step_delta) = if stress { (85, 5.0) } else { (355, 1.2) };
    let end_x = START_X + step_delta * steps as f64;
    let end_z = START_Z + step_delta * steps as f64;

    let mut play = join_with_retry(
        name,
        address,
        CONNECT_TIMEOUT,
        Duration::from_millis(5),
        "timed out connecting to server",
    )
    .await?;
    send_client_info(&mut play, VIEW_DISTANCE).await?;

    // Wait for initial spawn position, then teleport to the untimed start point.
    let deadline = Instant::now() + LOAD_TIMEOUT;
    loop {
        if let Event::Pos(_) =
            next_event(&mut play, deadline, "timed out waiting for spawn").await?
        {
            play.conn
                .write(Default::default(), ServerboundPlayerLoaded)
                .await?;
            break;
        }
    }
    send_cmd(&mut play, &format!("tp @s {START_X} {FLY_Y} {START_Z}")).await?;
    let mut loaded = HashSet::new();
    let mut at_start = false;
    let start_chunks = view_chunks(chunk_coord(START_X), chunk_coord(START_Z));
    while !(at_start && start_chunks.iter().all(|c| loaded.contains(c))) {
        match next_event(&mut play, deadline, "timed out loading start view").await? {
            Event::Pos(pos) if near(pos, START_X, FLY_Y, START_Z) => at_start = true,
            Event::Chunk(c) => {
                loaded.insert(c);
            }
            _ => {}
        }
    }

    // Sync flight start to an idle server tick and verify all three start coords.
    send_cmd(&mut play, &format!("tp @s {START_X} {FLY_Y} {START_Z}")).await?;
    loop {
        if let Event::Pos(pos) = next_event(&mut play, deadline, "timed out syncing start").await? {
            if !near(pos, START_X, FLY_Y, START_Z) {
                bail!("unexpected start position {pos:?}");
            }
            break;
        }
    }

    let mut chunks: HashMap<ChunkPos, (Option<Instant>, Option<Instant>)> =
        view_chunks(chunk_coord(end_x), chunk_coord(end_z))
            .into_iter()
            .map(|c| (c, (None, None)))
            .collect();
    let mut remaining = chunks.len();
    let mut max_late_ms = 0u128;

    let t0 = Instant::now();
    for step in 1..=steps {
        let scheduled = t0 + Duration::from_millis(50 * (step - 1) as u64);
        let x = START_X + step_delta * step as f64;
        let z = START_Z + step_delta * step as f64;
        play.conn
            .write(
                Default::default(),
                ServerboundMovePlayerPos {
                    pos: Vec3::new(x, FLY_Y, z),
                    flags: MoveFlags::default(),
                },
            )
            .await?;
        play.conn
            .write(Default::default(), ServerboundClientTickEnd)
            .await?;

        let now = Instant::now();
        max_late_ms = max_late_ms.max(now.saturating_duration_since(scheduled).as_millis());
        let (px, pz) = (chunk_coord(x), chunk_coord(z));
        for (&c, (entered, _)) in &mut chunks {
            if entered.is_none() && in_view(px, pz, c.x, c.z, u32::from(VIEW_DISTANCE)) {
                *entered = Some(now);
            }
        }

        if step < steps {
            let tick_end = t0 + Duration::from_millis(50 * step as u64);
            while let Some(rem) = tick_end.checked_duration_since(Instant::now()) {
                let Ok(pkt) = tokio::time::timeout(rem, play.next()).await else {
                    break;
                };
                record_flight_event(
                    handle_packet(&mut play, pkt?).await?,
                    &mut chunks,
                    &mut remaining,
                )?;
            }
        }
    }
    if max_late_ms > MAX_MOVE_LATE_MS {
        bail!("client move schedule lagged by {max_late_ms} ms");
    }

    // Drain until every expected chunk in the destination view circle arrives.
    let drain_deadline = Instant::now() + LOAD_TIMEOUT;
    while remaining > 0 {
        let ev = next_event(&mut play, drain_deadline, "timed out waiting for chunks").await?;
        record_flight_event(ev, &mut chunks, &mut remaining)?;
    }

    // Let the final move settle before confirming all three coordinates outside
    // the timed window.
    tokio::time::sleep(Duration::from_millis(100)).await;
    send_cmd(&mut play, "data get entity @s Pos").await?;
    let confirm_deadline = Instant::now() + Duration::from_secs(5);
    let mut got_pos = None;
    while Instant::now() < confirm_deadline {
        if let Event::Chat(text) = next_event(
            &mut play,
            confirm_deadline,
            "timed out confirming end position",
        )
        .await?
            && let Some(pos) = parse_entity_pos(&text)
        {
            got_pos = Some(pos);
            break;
        }
    }
    match got_pos {
        Some(pos) if near(pos, end_x, FLY_Y, end_z) => {}
        Some(pos) => {
            bail!("end position mismatch: got {pos:?}, expected ({end_x}, {FLY_Y}, {end_z})")
        }
        None => bail!("server did not confirm end position"),
    }

    let mut early = 0usize;
    let mut latencies = Vec::with_capacity(chunks.len());
    for &(entered, arrived) in chunks.values() {
        let (Some(entered), Some(arrived)) = (entered, arrived) else {
            bail!("missing chunk timestamp");
        };
        if arrived < entered {
            early += 1;
            latencies.push(0.0);
        } else {
            latencies.push((arrived - entered).as_secs_f64() * 1000.0);
        }
    }
    latencies.sort_by(f64::total_cmp);
    let mean = latencies.iter().sum::<f64>() / latencies.len() as f64;
    let mid = latencies.len() / 2;
    let p50 = if latencies.len().is_multiple_of(2) {
        (latencies[mid - 1] + latencies[mid]) * 0.5
    } else {
        latencies[mid]
    };
    let p95 = latencies[(latencies.len() * 95).div_ceil(100) - 1];
    Ok((mean, p50, p95, chunks.len(), early))
}

fn record_flight_event(
    ev: Event,
    chunks: &mut HashMap<ChunkPos, (Option<Instant>, Option<Instant>)>,
    remaining: &mut usize,
) -> Result<()> {
    match ev {
        Event::Pos(pos) => bail!("unexpected server teleport during flight to {pos:?}"),
        Event::Chunk(c) => {
            if let Some((_, arrived)) = chunks.get_mut(&c)
                && arrived.is_none()
            {
                *arrived = Some(Instant::now());
                *remaining -= 1;
            }
        }
        _ => {}
    }
    Ok(())
}

async fn send_cmd(play: &mut Play, command: &str) -> Result<()> {
    play.conn
        .write(
            Default::default(),
            ServerboundChatCommand {
                command: command.to_owned(),
            },
        )
        .await?;
    Ok(())
}

fn near(pos: Vec3, x: f64, y: f64, z: f64) -> bool {
    (pos.x - x).abs() <= 1.0 && (pos.y - y).abs() <= 1.0 && (pos.z - z).abs() <= 1.0
}

fn parse_entity_pos(text: &FormattedText) -> Option<Vec3> {
    let FormattedText::Translatable(tr) = text else {
        return None;
    };
    if tr.key != "commands.data.entity.query" {
        return None;
    }
    let raw = tr.args.get(1)?.to_string();
    let inner = raw.trim().strip_prefix('[')?.strip_suffix(']')?;
    let mut nums = inner.split(',').map(|p| {
        p.trim()
            .trim_end_matches(['d', 'D', 'f', 'F'])
            .parse::<f64>()
            .ok()
    });
    Some(Vec3::new(nums.next()??, nums.next()??, nums.next()??))
}

fn chunk_coord(v: f64) -> i32 {
    (v.floor() as i32).div_euclid(16)
}

fn in_view(cx: i32, cz: i32, x: i32, z: i32, radius: u32) -> bool {
    let dx = x.abs_diff(cx);
    let dz = z.abs_diff(cz);
    if dx > radius || dz > radius {
        return false;
    }
    let ax = dx.saturating_sub(1);
    let az = dz.saturating_sub(1);
    ax * ax + az * az < radius * radius
}

fn view_chunks(cx: i32, cz: i32) -> Vec<ChunkPos> {
    let r = i32::from(VIEW_DISTANCE);
    (-r..=r)
        .flat_map(move |dx| {
            (-r..=r).filter_map(move |dz| {
                let (x, z) = (cx + dx, cz + dz);
                in_view(cx, cz, x, z, u32::from(VIEW_DISTANCE)).then_some(ChunkPos::new(x, z))
            })
        })
        .collect()
}
