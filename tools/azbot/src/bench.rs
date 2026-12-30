//! Lightweight Minecraft 26.4 protocol clients for `cargo xtask bench`.

use std::{
    collections::HashSet,
    io::{BufRead, Write},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use azalea::{
    FormattedText,
    app::AppExit,
    core::position::{ChunkPos, Vec3},
    ping::ping_server,
    protocol::{
        common::{client_information::ClientInformation, movements::MoveFlags},
        packets::{
            ClientIntention,
            config::s_resource_pack::Action,
            game::{
                ClientboundGamePacket, ServerboundAcceptTeleportation, ServerboundChatCommand,
                ServerboundChunkBatchReceived, ServerboundClientInformation,
                ServerboundClientTickEnd, ServerboundKeepAlive, ServerboundMovePlayerPos,
                ServerboundPlayerAbilities, ServerboundPlayerLoaded,
            },
        },
    },
};
use eyre::{Result, bail, eyre};
use tokio::sync::{Mutex, Notify};

use super::client_config::{Play, join};

const DESIRED_CHUNKS_PER_TICK: f32 = 64.0;

pub async fn dispatch(
    name: &str,
    addr: &str,
    mode: &str,
    mut args: impl Iterator<Item = String>,
) -> AppExit {
    let (mut bots, mut vd, mut quiet, mut waypoints, mut step, mut timeout) =
        (4usize, 10u8, 5u64, 12usize, 4i32, 180u64);
    while let Some(flag) = args.next() {
        let Some(val) = args.next() else { break };
        match flag.as_str() {
            "--bots" => bots = val.parse().unwrap_or(bots),
            "--view-distance" => vd = val.parse().unwrap_or(vd),
            "--quiet-secs" => quiet = val.parse().unwrap_or(quiet),
            "--waypoints" => waypoints = val.parse().unwrap_or(waypoints),
            "--step-chunks" => step = val.parse().unwrap_or(step),
            "--timeout-secs" => timeout = val.parse().unwrap_or(timeout),
            _ => {}
        }
    }
    match mode {
        "--bench-ping" => run_ping(addr).await,
        "--bench-startup" => run_startup(name, addr, timeout).await,
        "--bench-memory" => run_memory(name, addr, bots, vd, quiet, timeout).await,
        "--bench-explore" => run_explore(name, addr, bots, vd, waypoints, step, timeout).await,
        _ => AppExit::error(),
    }
}

async fn run_ping(address: &str) -> AppExit {
    match tokio::time::timeout(Duration::from_secs(10), ping_server(address)).await {
        Ok(Ok(info)) => {
            emit(&format!(
                "BENCH_PING {{\"ok\":true,\"online\":{},\"max\":{}}}",
                info.players.as_ref().map_or(0, |p| p.online),
                info.players.as_ref().map_or(0, |p| p.max),
            ));
            AppExit::Success
        }
        Ok(Err(e)) => {
            emit(&format!(
                "BENCH_PING {{\"ok\":false,\"error\":{}}}",
                json_str(&e.to_string())
            ));
            AppExit::error()
        }
        Err(_) => {
            emit("BENCH_PING {\"ok\":false,\"error\":\"status ping timed out\"}");
            AppExit::error()
        }
    }
}

async fn run_startup(name: &str, address: &str, timeout_secs: u64) -> AppExit {
    emit("ARMED");
    if !read_stdin_line().await {
        return AppExit::error();
    }
    let timeout = Duration::from_secs(timeout_secs);
    let started = Instant::now();
    let mut attempts = 0u32;

    let mut play = loop {
        if started.elapsed() >= timeout {
            emit(&format!(
                "BENCH_RESULT {{\"ok\":false,\"error\":\"startup timed out after {timeout_secs}s\",\"attempts\":{attempts}}}"
            ));
            return AppExit::error();
        }
        attempts += 1;
        match join(name, address, ClientIntention::Login, Action::Declined, &[]).await {
            Ok(Ok(play)) => {
                emit("PLAY");
                break play;
            }
            Ok(Err(reason)) => {
                emit(&format!(
                    "BENCH_RESULT {{\"ok\":false,\"error\":{},\"attempts\":{attempts}}}",
                    json_str(&format!("server refused login: {reason}"))
                ));
                return AppExit::error();
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(2)).await,
        }
    };

    let res: Result<(bool, u64)> = async {
        send_client_info(&mut play, 10).await?;
        let (mut got_pos, mut chunks) = (false, 0u64);
        while !(got_pos && chunks >= 1) {
            let rem = timeout
                .checked_sub(started.elapsed())
                .ok_or_else(|| eyre!("timed out waiting for initial position and chunk"))?;
            let pkt = tokio::time::timeout(rem, play.next())
                .await
                .map_err(|_| eyre!("timed out waiting for initial position and chunk"))??;
            match handle_common(&mut play, pkt).await? {
                CommonEvent::Position(_) if !got_pos => {
                    got_pos = true;
                    play.conn
                        .write(Default::default(), ServerboundPlayerLoaded)
                        .await?;
                }
                CommonEvent::Chunk(_) => {
                    chunks += 1;
                    if chunks == 1 {
                        emit("FIRST_CHUNK");
                    }
                }
                _ => {}
            }
        }
        Ok((got_pos, chunks))
    }
    .await;

    match res {
        Ok((got_pos, chunks)) => {
            emit(&format!(
                "BENCH_RESULT {{\"ok\":true,\"chunks_received\":{chunks},\"got_position\":{got_pos},\"attempts\":{attempts}}}"
            ));
            AppExit::Success
        }
        Err(e) => {
            emit(&format!(
                "BENCH_RESULT {{\"ok\":false,\"error\":{},\"attempts\":{attempts}}}",
                json_str(&e.to_string())
            ));
            AppExit::error()
        }
    }
}

struct Shared {
    go: Notify,
    timed_start: OnceLock<Instant>,
    stop: AtomicBool,
    failed: Mutex<Option<String>>,
    connected: AtomicUsize,
    ready: AtomicUsize,
    gates_done: AtomicUsize,
    done: AtomicUsize,
    reached_end: AtomicUsize,
    unique_new: AtomicUsize,
    corridor_recv: AtomicUsize,
    corridor_exp: AtomicUsize,
    rubber_bands: AtomicUsize,
    min_chunks: AtomicUsize,
    max_elapsed_us: AtomicU64,
    max_wait_us: AtomicU64,
    ticks: Mutex<Vec<[f64; 4]>>,
}

impl Shared {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            go: Notify::new(),
            timed_start: OnceLock::new(),
            stop: AtomicBool::new(false),
            failed: Mutex::new(None),
            connected: AtomicUsize::new(0),
            ready: AtomicUsize::new(0),
            gates_done: AtomicUsize::new(0),
            done: AtomicUsize::new(0),
            reached_end: AtomicUsize::new(0),
            unique_new: AtomicUsize::new(0),
            corridor_recv: AtomicUsize::new(0),
            corridor_exp: AtomicUsize::new(0),
            rubber_bands: AtomicUsize::new(0),
            min_chunks: AtomicUsize::new(usize::MAX),
            max_elapsed_us: AtomicU64::new(0),
            max_wait_us: AtomicU64::new(0),
            ticks: Mutex::new(Vec::new()),
        })
    }

    async fn fail(&self, msg: String) {
        let mut slot = self.failed.lock().await;
        if slot.is_none() {
            *slot = Some(msg);
        }
    }

    async fn wait_until(&self, counter: &AtomicUsize, target: usize, deadline: Instant) -> bool {
        while Instant::now() < deadline {
            if self.failed.lock().await.is_some() {
                return false;
            }
            if counter.load(Ordering::Relaxed) == target {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        false
    }
}

async fn run_memory(
    prefix: &str,
    address: &str,
    bots: usize,
    vd: u8,
    quiet_secs: u64,
    timeout_secs: u64,
) -> AppExit {
    let s = Shared::new();
    let handles: Vec<_> = (0..bots)
        .map(|i| {
            let (s, name, addr) = (Arc::clone(&s), format!("{prefix}{i}"), address.to_owned());
            let target = (
                ((i % 4) * 192) as f64 + 0.5,
                320.0,
                ((i / 4) * 192) as f64 + 0.5,
            );
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(i as u64 * 40)).await;
                let res: Result<()> = async {
                    let mut play = join_play(&name, &addr, vd, &s.connected).await?;
                    let _g = DisconnectGuard(&s.connected);
                    let chunks =
                        teleport_and_load(&mut play, target, vd, quiet_secs, &s.stop).await?;
                    s.min_chunks.fetch_min(chunks.len(), Ordering::Relaxed);
                    s.ready.fetch_add(1, Ordering::Relaxed);
                    while !s.stop.load(Ordering::Relaxed) {
                        if let Ok(pkt) =
                            tokio::time::timeout(Duration::from_millis(150), play.next()).await
                        {
                            let _ = handle_common(&mut play, pkt?).await?;
                        }
                    }
                    Ok(())
                }
                .await;
                if let Err(e) = res {
                    s.fail(format!("{name}: {e}")).await;
                }
            })
        })
        .collect();

    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    if s.wait_until(&s.ready, bots, deadline).await {
        emit("MEMORY_READY");
        let stop_rx = tokio::spawn(read_stdin_line());
        tokio::pin!(stop_rx);
        loop {
            tokio::select! {
                _ = &mut stop_rx => break,
                _ = tokio::time::sleep(Duration::from_millis(100)) => {
                    if s.failed.lock().await.is_some() { break; }
                }
            }
        }
    } else if s.failed.lock().await.is_none() {
        s.fail(format!(
            "memory timed out after {timeout_secs}s (ready={}/{bots})",
            s.ready.load(Ordering::Relaxed)
        ))
        .await;
    }

    let final_conn = s.connected.load(Ordering::Relaxed);
    s.stop.store(true, Ordering::Relaxed);
    for h in handles {
        let _ = h.await;
    }
    let err = s.failed.lock().await.clone().or_else(|| {
        (final_conn != bots).then(|| format!("only {final_conn}/{bots} bots connected at settle"))
    });
    let min_c = match s.min_chunks.load(Ordering::Relaxed) {
        usize::MAX => 0,
        v => v,
    };
    let (ok, ready) = (err.is_none(), s.ready.load(Ordering::Relaxed));
    emit(&format!(
        "BENCH_RESULT {{\"ok\":{ok},\"error\":{},\"bots_expected\":{bots},\"bots_connected\":{final_conn},\"bots_positioned\":{ready},\"bots_view_ready\":{ready},\"min_chunks_per_bot\":{min_c}}}",
        err.as_deref().map_or_else(|| "null".into(), json_str),
    ));
    if ok {
        AppExit::Success
    } else {
        AppExit::error()
    }
}

async fn run_explore(
    prefix: &str,
    address: &str,
    bots: usize,
    vd: u8,
    waypoints: usize,
    step_chunks: i32,
    timeout_secs: u64,
) -> AppExit {
    const RAYS: [(i32, i32); 8] = [
        (1, 0),
        (-1, 0),
        (0, 1),
        (0, -1),
        (1, 1),
        (-1, 1),
        (1, -1),
        (-1, -1),
    ];
    let s = Shared::new();
    let handles: Vec<_> = (0..bots)
        .map(|i| {
            let (s, name, addr) = (Arc::clone(&s), format!("{prefix}{i}"), address.to_owned());
            let (dx, dz) = RAYS[i % RAYS.len()];
            let dist = 1024 + (i / RAYS.len()) as i32 * 2048;
            let start = (
                f64::from(dx * dist) + 0.5,
                200.0,
                f64::from(dz * dist) + 0.5,
            );
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(i as u64 * 40)).await;
                if let Err(e) = explore_bot(
                    &name,
                    &addr,
                    i == 0,
                    bots,
                    start,
                    (dx, dz),
                    vd,
                    waypoints,
                    step_chunks,
                    &s,
                )
                .await
                {
                    s.fail(format!("{name}: {e}")).await;
                }
            })
        })
        .collect();

    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    if s.wait_until(&s.ready, bots, deadline).await {
        emit("EXPLORE_START");
        if read_stdin_line().await {
            let _ = s.timed_start.set(Instant::now());
            s.go.notify_waiters();
            if s.wait_until(&s.done, bots, deadline).await {
                emit("EXPLORE_DONE");
                let _ = read_stdin_line().await;
            } else if s.failed.lock().await.is_none() {
                s.fail(format!(
                    "explore timed out after {timeout_secs}s (done={}/{bots})",
                    s.done.load(Ordering::Relaxed)
                ))
                .await;
            }
        }
    } else if s.failed.lock().await.is_none() {
        s.fail(format!(
            "explore warm-up timed out (ready={}/{bots})",
            s.ready.load(Ordering::Relaxed)
        ))
        .await;
    }

    let final_conn = s.connected.load(Ordering::Relaxed);
    s.stop.store(true, Ordering::Relaxed);
    s.go.notify_waiters();
    for h in handles {
        let _ = h.await;
    }
    let err = s.failed.lock().await.clone().or_else(|| {
        (final_conn != bots).then(|| format!("only {final_conn}/{bots} bots connected at end"))
    });
    let ok = err.is_none();
    let elapsed_ms = s.max_elapsed_us.load(Ordering::Relaxed) as f64 / 1000.0;
    let corridor_wait_ms = s.max_wait_us.load(Ordering::Relaxed) as f64 / 1000.0;
    let ticks: Vec<String> = s
        .ticks
        .lock()
        .await
        .iter()
        .map(|[m, p50, p95, p99]| {
            format!(
                "{{\"mean_ms\":{m:.3},\"p50_ms\":{p50:.3},\"p95_ms\":{p95:.3},\"p99_ms\":{p99:.3}}}"
            )
        })
        .collect();
    emit(&format!(
        "BENCH_RESULT {{\"ok\":{ok},\"error\":{},\"bots_expected\":{bots},\"bots_connected\":{final_conn},\"bots_reached_end\":{},\"unique_new_chunks\":{},\"corridor_chunks_received\":{},\"corridor_chunks_expected\":{},\"elapsed_ms\":{elapsed_ms:.3},\"corridor_wait_ms\":{corridor_wait_ms:.3},\"rubber_bands\":{},\"tick_samples\":[{}]}}",
        err.as_deref().map_or_else(|| "null".into(), json_str),
        s.reached_end.load(Ordering::Relaxed),
        s.unique_new.load(Ordering::Relaxed),
        s.corridor_recv.load(Ordering::Relaxed),
        s.corridor_exp.load(Ordering::Relaxed),
        s.rubber_bands.load(Ordering::Relaxed),
        ticks.join(","),
    ));
    if ok {
        AppExit::Success
    } else {
        AppExit::error()
    }
}

#[allow(clippy::too_many_arguments)]
async fn explore_bot(
    name: &str,
    address: &str,
    query_ticks: bool,
    total_bots: usize,
    start: (f64, f64, f64),
    dir: (i32, i32),
    vd: u8,
    waypoints: usize,
    step_chunks: i32,
    s: &Shared,
) -> Result<()> {
    let mut play = join_play(name, address, vd, &s.connected).await?;
    let _g = DisconnectGuard(&s.connected);
    let mut chunks = teleport_and_load(&mut play, start, vd, 2, &s.stop).await?;

    let notified = s.go.notified();
    tokio::pin!(notified);
    s.ready.fetch_add(1, Ordering::Relaxed);
    loop {
        tokio::select! {
            _ = &mut notified => break,
            pkt = play.next() => {
                if let CommonEvent::Chunk(c) = handle_common(&mut play, pkt?).await? {
                    chunks.insert(c);
                }
            }
        }
    }

    let t0 = *s
        .timed_start
        .get()
        .ok_or_else(|| eyre!("missing timed_start"))?;
    let baseline_len = chunks.len();
    let (sx, sy, sz) = start;
    let (scx, scz) = (chunk_coord(sx), chunk_coord(sz));
    let half = i32::from(vd).min(4);
    let mut corridor = HashSet::new();
    for wp in 1..=waypoints {
        let (wcx, wcz) = (
            scx + dir.0 * step_chunks * wp as i32,
            scz + dir.1 * step_chunks * wp as i32,
        );
        for ox in -half..=half {
            for oz in -half..=half {
                corridor.insert(ChunkPos::new(wcx + ox, wcz + oz));
            }
        }
    }
    s.corridor_exp.fetch_add(corridor.len(), Ordering::Relaxed);

    let step_blocks = f64::from(step_chunks * 16);
    let (mut cx, mut cz) = (sx, sz);
    let mut next_tick = Instant::now() + Duration::from_secs(5);
    let mut pending_mean = None;
    let mut gate_wait = Duration::ZERO;

    for wp in 1..=waypoints {
        let (tx, tz) = (
            sx + f64::from(dir.0) * step_blocks * wp as f64,
            sz + f64::from(dir.1) * step_blocks * wp as f64,
        );
        let (wcx, wcz) = (chunk_coord(tx), chunk_coord(tz));

        for step in 1..=16usize {
            if s.stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            let f = step as f64 / 16.0;
            play.conn
                .write(
                    Default::default(),
                    ServerboundMovePlayerPos {
                        pos: Vec3::new(cx + (tx - cx) * f, sy, cz + (tz - cz) * f),
                        flags: MoveFlags::default(),
                    },
                )
                .await?;
            play.conn
                .write(Default::default(), ServerboundClientTickEnd)
                .await?;

            if query_ticks && Instant::now() >= next_tick {
                next_tick = Instant::now() + Duration::from_secs(5);
                send_cmd(&mut play, "tick query").await?;
            }
            let tick_end = Instant::now() + Duration::from_millis(50);
            while let Some(rem) = tick_end.checked_duration_since(Instant::now()) {
                let Ok(pkt) = tokio::time::timeout(rem, play.next()).await else {
                    break;
                };
                drain_explore(&mut play, pkt?, &mut chunks, &mut pending_mean, s, None).await?;
            }
        }
        (cx, cz) = (tx, tz);

        // Directly measure monotonic time spent blocked at this waypoint gate.
        let gate_r = if wp == waypoints {
            i32::from(vd).min(6)
        } else {
            half
        };
        let gate_start = Instant::now();
        while !has_square(&chunks, wcx, wcz, gate_r) {
            if s.stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            if query_ticks && Instant::now() >= next_tick {
                next_tick = Instant::now() + Duration::from_secs(5);
                send_cmd(&mut play, "tick query").await?;
            }
            if let Ok(pkt) = tokio::time::timeout(Duration::from_millis(100), play.next()).await {
                drain_explore(&mut play, pkt?, &mut chunks, &mut pending_mean, s, None).await?;
            }
        }
        gate_wait += gate_start.elapsed();
    }

    // Stop elapsed and gate-wait timers immediately when this bot passes its
    // final gate, before server-side `/data get` and `/tick query` confirmation.
    s.max_elapsed_us
        .fetch_max(t0.elapsed().as_micros() as u64, Ordering::Relaxed);
    s.max_wait_us
        .fetch_max(gate_wait.as_micros() as u64, Ordering::Relaxed);
    s.unique_new
        .fetch_add(chunks.len().saturating_sub(baseline_len), Ordering::Relaxed);
    s.corridor_recv.fetch_add(
        corridor.iter().filter(|c| chunks.contains(c)).count(),
        Ordering::Relaxed,
    );
    if s.gates_done.fetch_add(1, Ordering::Relaxed) + 1 == total_bots {
        emit("EXPLORE_GATES_DONE");
    }

    // Confirm final position from the server via `/data get entity @s Pos`
    // (validity check outside the timed window) and collect a final tick sample.
    send_cmd(&mut play, "data get entity @s Pos").await?;
    let ticks_before = s.ticks.lock().await.len();
    if query_ticks {
        send_cmd(&mut play, "tick query").await?;
    }
    let mut server_pos = None;
    let confirm_until = Instant::now() + Duration::from_secs(5);
    while Instant::now() < confirm_until {
        if server_pos.is_some() && (!query_ticks || s.ticks.lock().await.len() > ticks_before) {
            break;
        }
        let rem = confirm_until.saturating_duration_since(Instant::now());
        let Ok(pkt) = tokio::time::timeout(rem, play.next()).await else {
            break;
        };
        drain_explore(
            &mut play,
            pkt?,
            &mut chunks,
            &mut pending_mean,
            s,
            Some(&mut server_pos),
        )
        .await?;
    }

    let (end_x, end_z) = (
        sx + f64::from(dir.0) * step_blocks * waypoints as f64,
        sz + f64::from(dir.1) * step_blocks * waypoints as f64,
    );
    if server_pos.is_some_and(|p| (p.x - end_x).abs() <= 1.0 && (p.z - end_z).abs() <= 1.0) {
        s.reached_end.fetch_add(1, Ordering::Relaxed);
    }
    s.done.fetch_add(1, Ordering::Relaxed);

    while !s.stop.load(Ordering::Relaxed) {
        if let Ok(pkt) = tokio::time::timeout(Duration::from_millis(100), play.next()).await {
            let _ = handle_common(&mut play, pkt?).await?;
        }
    }
    Ok(())
}

async fn teleport_and_load(
    play: &mut Play,
    target: (f64, f64, f64),
    vd: u8,
    quiet_secs: u64,
    stop: &AtomicBool,
) -> Result<HashSet<ChunkPos>> {
    let (tx, ty, tz) = target;
    let (cx, cz) = (chunk_coord(tx), chunk_coord(tz));
    let inner = i32::from(vd).min(6) as u32;
    let edge = u32::from(vd);
    let required = ((2 * inner + 1) * (2 * inner + 1) + 4) as usize;
    let (mut sent_tp, mut at_target) = (false, false);
    let (mut all, mut req) = (HashSet::new(), HashSet::new());
    let mut last_chunk = Instant::now();
    let quiet = Duration::from_secs(quiet_secs);

    while !(at_target && req.len() == required && last_chunk.elapsed() >= quiet) {
        if stop.load(Ordering::Relaxed) {
            return Ok(all);
        }
        let Ok(pkt) = tokio::time::timeout(Duration::from_millis(150), play.next()).await else {
            continue;
        };
        match handle_common(play, pkt?).await? {
            CommonEvent::Position(pos) => {
                if !sent_tp {
                    sent_tp = true;
                    play.conn
                        .write(Default::default(), ServerboundPlayerLoaded)
                        .await?;
                    play.conn
                        .write(
                            Default::default(),
                            ServerboundPlayerAbilities { is_flying: true },
                        )
                        .await?;
                    send_cmd(play, &format!("tp @s {tx} {ty} {tz}")).await?;
                }
                if (pos.x - tx).abs() < 0.5 && (pos.z - tz).abs() < 0.5 {
                    at_target = true;
                }
            }
            CommonEvent::Chunk(c) => {
                if all.insert(c) {
                    last_chunk = Instant::now();
                }
                let (dx, dz) = (c.x.abs_diff(cx), c.z.abs_diff(cz));
                if (dx <= inner && dz <= inner)
                    || (dx == edge && dz == 0)
                    || (dx == 0 && dz == edge)
                {
                    req.insert(c);
                }
            }
            _ => {}
        }
    }
    Ok(all)
}

async fn drain_explore(
    play: &mut Play,
    pkt: ClientboundGamePacket,
    chunks: &mut HashSet<ChunkPos>,
    pending_mean: &mut Option<f64>,
    s: &Shared,
    server_pos: Option<&mut Option<Vec3>>,
) -> Result<()> {
    match handle_common(play, pkt).await? {
        CommonEvent::Position(_) => {
            s.rubber_bands.fetch_add(1, Ordering::Relaxed);
        }
        CommonEvent::Chunk(c) => {
            chunks.insert(c);
        }
        CommonEvent::Chat(text) => {
            if let Some(sample) = parse_tick_query(&text, pending_mean) {
                s.ticks.lock().await.push(sample);
            }
            if let Some(slot) = server_pos
                && slot.is_none()
                && let Some(pos) = parse_entity_pos(&text)
            {
                *slot = Some(pos);
            }
        }
        CommonEvent::Other => {}
    }
    Ok(())
}

enum CommonEvent {
    Position(Vec3),
    Chunk(ChunkPos),
    Chat(FormattedText),
    Other,
}

async fn handle_common(play: &mut Play, pkt: ClientboundGamePacket) -> Result<CommonEvent> {
    match pkt {
        ClientboundGamePacket::KeepAlive(p) => {
            play.conn
                .write(Default::default(), ServerboundKeepAlive { id: p.id })
                .await?;
            Ok(CommonEvent::Other)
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
            Ok(CommonEvent::Position(p.change.pos))
        }
        ClientboundGamePacket::ChunkBatchFinished(_) => {
            play.conn
                .write(
                    Default::default(),
                    ServerboundChunkBatchReceived {
                        desired_chunks_per_tick: DESIRED_CHUNKS_PER_TICK,
                    },
                )
                .await?;
            Ok(CommonEvent::Other)
        }
        ClientboundGamePacket::LevelChunkWithLight(p) => {
            Ok(CommonEvent::Chunk(ChunkPos::new(p.x, p.z)))
        }
        ClientboundGamePacket::SystemChat(p) => Ok(CommonEvent::Chat(p.content)),
        ClientboundGamePacket::Disconnect(p) => bail!("disconnected: {}", p.reason),
        ClientboundGamePacket::PlayerCombatKill(_) => bail!("died"),
        _ => Ok(CommonEvent::Other),
    }
}

fn parse_tick_query(text: &FormattedText, pending_mean: &mut Option<f64>) -> Option<[f64; 4]> {
    let FormattedText::Translatable(tr) = text else {
        return None;
    };
    match tr.key.as_str() {
        "commands.tick.query.rate.running" | "commands.tick.query.rate.sprinting" => {
            *pending_mean = tr.args.get(1)?.to_string().trim().parse().ok();
            None
        }
        "commands.tick.query.percentiles" => Some([
            pending_mean.take()?,
            tr.args.first()?.to_string().trim().parse().ok()?,
            tr.args.get(1)?.to_string().trim().parse().ok()?,
            tr.args.get(2)?.to_string().trim().parse().ok()?,
        ]),
        _ => None,
    }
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

async fn join_play(name: &str, address: &str, vd: u8, connected: &AtomicUsize) -> Result<Play> {
    let mut play = join(name, address, ClientIntention::Login, Action::Declined, &[])
        .await?
        .map_err(|reason| eyre!("refused: {reason}"))?;
    connected.fetch_add(1, Ordering::Relaxed);
    send_client_info(&mut play, vd).await?;
    Ok(play)
}

async fn send_client_info(play: &mut Play, view_distance: u8) -> Result<()> {
    play.conn
        .write(
            Default::default(),
            ServerboundClientInformation {
                client_information: ClientInformation {
                    view_distance,
                    ..Default::default()
                },
            },
        )
        .await?;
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

async fn read_stdin_line() -> bool {
    tokio::task::spawn_blocking(|| {
        let mut line = String::new();
        std::io::stdin()
            .lock()
            .read_line(&mut line)
            .is_ok_and(|n| n > 0)
    })
    .await
    .unwrap_or(false)
}

fn emit(line: &str) {
    println!("{line}");
    let _ = std::io::stdout().flush();
}

fn chunk_coord(v: f64) -> i32 {
    (v.floor() as i32).div_euclid(16)
}

fn has_square(chunks: &HashSet<ChunkPos>, cx: i32, cz: i32, r: i32) -> bool {
    (-r..=r).all(|ox| (-r..=r).all(|oz| chunks.contains(&ChunkPos::new(cx + ox, cz + oz))))
}

struct DisconnectGuard<'a>(&'a AtomicUsize);
impl Drop for DisconnectGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
