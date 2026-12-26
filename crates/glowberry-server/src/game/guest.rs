//! Clean-room C-ABI v3 host bridge for a Tier 1 native guest isolate.
//!
//! Completely dormant unless switched on (either by `GLOWBERRY_GUEST_LIB` or
//! by automatic Tier 1 detection from `mods/`). Speaks only Glowberry's domain
//! concepts (players, dimensions, blocks, items, loot, commands, chat, sounds
//! and particles) with zero external class names.

#![allow(unsafe_code)]

use std::{
    ffi::{c_char, c_double, c_int, c_void},
    path::Path,
    ptr,
};

use glowberry_data::{
    BLOCK_STATE_COUNT, BlockId, BlockState, ItemId, StaticRegistry, TagKey, tags,
};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{
    Text,
    item::ItemStack,
    packets::{
        block::{BlockPos, Hand},
        commands::{CommandSuggestions, Suggestion},
        play::{self, LevelParticles, Sound, SoundSource},
    },
};
use serde_json::Value;
#[cfg(unix)]
use std::{
    ffi::{CStr, CString},
    time::Instant,
};
use tracing::{error, info, warn};
use uuid::Uuid;

use super::{ConnId, Game};
use crate::game::tables::Stage;
use crate::{
    block::flags,
    entity::item::BLOCK_DROP_DELAY,
    loot::{self, Breaking},
    world::Dimension,
};

pub(super) const EVENT_TICK_START: u64 = 1 << 0;
pub(super) const EVENT_TICK_END: u64 = 1 << 1;
pub(super) const EVENT_PLAYER_DEATH: u64 = 1 << 4;
pub(super) const EVENT_USE_BLOCK: u64 = 1 << 5;

const ABI_VERSION: c_int = 3;
const VTABLE_LEN: usize = 30;

#[cfg(unix)]
const RTLD_NOW: c_int = 2;

#[cfg(unix)]
unsafe extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlerror() -> *const c_char;
}

type CreateIsolateFn =
    unsafe extern "C" fn(*mut c_void, *mut *mut c_void, *mut *mut c_void) -> c_int;
type TearDownIsolateFn = unsafe extern "C" fn(*mut c_void) -> c_int;
type GuestInitFn = unsafe extern "C" fn(
    *mut c_void,
    c_int,
    *const c_char,
    c_int,
    *const c_char,
    c_int,
    *mut c_void,
    *const *const c_void,
    c_int,
) -> c_int;
type GuestMaskFn = unsafe extern "C" fn(*mut c_void) -> i64;
type GuestCtxFn = unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int;
type GuestJoinFn =
    unsafe extern "C" fn(*mut c_void, *mut c_void, i64, i64, i64, *const c_char, c_int) -> c_int;
type GuestConnFn = unsafe extern "C" fn(*mut c_void, *mut c_void, i64) -> c_int;
type GuestUseBlockFn = unsafe extern "C" fn(
    *mut c_void,
    *mut c_void,
    i64,
    c_int,
    c_int,
    c_int,
    c_int,
    c_int,
    c_int,
) -> c_int;
type GuestPayloadFn = unsafe extern "C" fn(
    *mut c_void,
    *mut c_void,
    i64,
    *const c_char,
    c_int,
    *const u8,
    c_int,
) -> c_int;
type GuestGetTreeFn = unsafe extern "C" fn(*mut c_void, *mut c_char, c_int) -> c_int;
type GuestExecCmdFn =
    unsafe extern "C" fn(*mut c_void, *mut c_void, i64, c_int, *const c_char, c_int) -> c_int;
type GuestCompleteCmdFn = unsafe extern "C" fn(
    *mut c_void,
    *mut c_void,
    i64,
    c_int,
    *const c_char,
    c_int,
    *mut c_char,
    c_int,
) -> c_int;
type GuestHandleStatsFn = unsafe extern "C" fn(*mut c_void, *mut i64) -> c_int;

/// Context passed across a single C-ABI call while `Game.guest` is taken out
/// of `Game` (eliminating aliasing and preventing re-entrant guest dispatch).
struct CallCtx<'a> {
    game: Option<&'a mut Game>,
    // Damage can run inside loops that still hold player indices.
    deferred: Option<&'a mut Vec<Transfer>>,
    // A first-time player is already in the live list when their join hook runs.
    first_join: Option<Uuid>,
}

struct Transfer {
    conn: ConnId,
    target: Dimension,
    pos: [f64; 3],
    rot: [f32; 2],
}

fn dimension(game: &Game, id: c_int) -> Option<Dimension> {
    match id {
        0 => Some(Dimension::Overworld),
        1 => Some(Dimension::Nether),
        2 if game.shared.config.experimental_end => Some(Dimension::End),
        _ => None,
    }
}

// World access may borrow an existing dimension, only travel may open one.
fn open_dimension(game: &Game, id: c_int) -> Option<Dimension> {
    dimension(game, id).filter(|&d| game.is_open(d))
}

fn valid_block(x: i32, y: i32, z: i32) -> bool {
    super::commands::valid_teleport_position([x, y, z].map(f64::from))
}

fn dim_to_id(dim: Dimension) -> i64 {
    match dim {
        Dimension::Overworld => 0,
        Dimension::Nether => 1,
        Dimension::End => 2,
    }
}

fn sound_source_from_ord(ord: c_int) -> SoundSource {
    match ord {
        0 => SoundSource::Master,
        1 => SoundSource::Music,
        2 => SoundSource::Records,
        3 => SoundSource::Weather,
        4 => SoundSource::Blocks,
        5 => SoundSource::Hostile,
        6 => SoundSource::Neutral,
        7 => SoundSource::Players,
        8 => SoundSource::Ambient,
        9 => SoundSource::Voice,
        _ => SoundSource::Players,
    }
}

unsafe fn slice_str(ptr: *const c_char, len: c_int) -> String {
    if ptr.is_null() || !(1..=1_048_576).contains(&len) {
        return String::new();
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len as usize) };
    String::from_utf8_lossy(bytes).into_owned()
}

unsafe fn write_str(s: &str, out_buf: *mut c_char, out_cap: c_int) -> c_int {
    if out_buf.is_null() || out_cap <= 0 {
        return 0;
    }
    let bytes = s.as_bytes();
    let n = bytes.len().min(out_cap as usize);
    unsafe {
        ptr::copy_nonoverlapping(bytes.as_ptr(), out_buf.cast::<u8>(), n);
    }
    n as c_int
}

fn json_value_to_nbt(v: &Value) -> Tag {
    match v {
        Value::Null => Tag::String(String::new().into_boxed_str()),
        Value::Bool(b) => Tag::Byte(i8::from(*b)),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Tag::Int(i as i32)
            } else {
                Tag::Double(n.as_f64().unwrap_or(0.0))
            }
        }
        Value::String(s) => Tag::String(s.clone().into_boxed_str()),
        Value::Array(arr) => Tag::List(arr.iter().map(json_value_to_nbt).collect()),
        Value::Object(map) => {
            let mut c = Compound::new();
            for (k, val) in map {
                c.insert(k.as_str(), json_value_to_nbt(val));
            }
            Tag::Compound(Box::new(c))
        }
    }
}

fn text_from_json(json: &str) -> Text {
    if let Ok(val) = serde_json::from_str::<Value>(json) {
        Text::from_nbt(json_value_to_nbt(&val))
    } else {
        Text::plain(json.to_owned())
    }
}

fn is_crop_block_name(name: &str) -> bool {
    matches!(
        name,
        "minecraft:wheat"
            | "minecraft:carrots"
            | "minecraft:potatoes"
            | "minecraft:beetroots"
            | "minecraft:torchflower_crop"
            | "minecraft:pitcher_crop"
    )
}

fn crop_max_age(name: &str) -> i32 {
    match name {
        "minecraft:wheat" | "minecraft:carrots" | "minecraft:potatoes" => 7,
        "minecraft:beetroots" | "minecraft:nether_wart" => 3,
        "minecraft:cocoa" => 2,
        "minecraft:torchflower_crop" => 1,
        "minecraft:pitcher_crop" => 4,
        _ => 0,
    }
}

fn clone_item_for_block(block_id: BlockId) -> i32 {
    let name = block_id.name();
    let mapped = match name {
        "minecraft:wheat" => "minecraft:wheat_seeds",
        "minecraft:carrots" => "minecraft:carrot",
        "minecraft:potatoes" => "minecraft:potato",
        "minecraft:beetroots" => "minecraft:beetroot_seeds",
        "minecraft:nether_wart" => "minecraft:nether_wart",
        "minecraft:cocoa" => "minecraft:cocoa_beans",
        "minecraft:torchflower_crop" => "minecraft:torchflower_seeds",
        "minecraft:pitcher_crop" => "minecraft:pitcher_pod",
        _ => return i32::from(block_id.as_item().0),
    };
    ItemId::from_name(mapped).map_or_else(|| i32::from(block_id.as_item().0), |id| i32::from(id.0))
}

// =========================================================================
// Vtable callbacks (0..29)
// =========================================================================

// A panic must never unwind through a C function pointer into the isolate.
fn guarded<R>(fallback: R, run: impl FnOnce() -> R) -> R {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).unwrap_or(fallback)
}

// A callback can temporarily switch to another open dimension. Restore the
// caller's world on all exits, including a failed player or registry lookup.
fn with_context<R>(
    call: Option<&mut CallCtx<'_>>,
    fallback: R,
    run: impl FnOnce(&mut CallCtx<'_>) -> R,
) -> R {
    let Some(call) = call else {
        return fallback;
    };
    let previous = call.game.as_deref().map(Game::dimension);
    let result = guarded(fallback, || run(call));
    if let (Some(game), Some(dim)) = (call.game.as_deref_mut(), previous) {
        game.enter(dim);
    }
    result
}

unsafe extern "C" fn cb_log(_ctx: *mut c_void, level: c_int, ptr: *const c_char, len: c_int) {
    guarded((), || {
        let msg = unsafe { slice_str(ptr, len) };
        match level {
            0 => tracing::debug!(target: "glowberry::guest", "{msg}"),
            2 => error!(target: "glowberry::guest", "{msg}"),
            _ => info!(target: "glowberry::guest", "{msg}"),
        }
    })
}

unsafe extern "C" fn cb_get_tick_count(ctx: *mut c_void) -> c_int {
    with_context(unsafe { ctx.cast::<CallCtx<'_>>().as_mut() }, 0, |call| {
        call.game.as_ref().map_or(0, |g| g.ticks as c_int)
    })
}

unsafe extern "C" fn cb_broadcast_text(
    ctx: *mut c_void,
    ptr: *const c_char,
    len: c_int,
    overlay: c_int,
) {
    with_context(unsafe { ctx.cast::<CallCtx<'_>>().as_mut() }, (), |call| {
        let json = unsafe { slice_str(ptr, len) };
        if let Some(game) = call.game.as_deref() {
            let text = text_from_json(&json);
            game.broadcast(&play::SystemChat {
                text: &text,
                overlay: overlay != 0,
            });
        }
    })
}

unsafe extern "C" fn cb_send_player_text(
    ctx: *mut c_void,
    conn_id: i64,
    ptr: *const c_char,
    len: c_int,
    overlay: c_int,
) {
    with_context(unsafe { ctx.cast::<CallCtx<'_>>().as_mut() }, (), |call| {
        let json = unsafe { slice_str(ptr, len) };
        if let Some(game) = call.game.as_deref() {
            let text = text_from_json(&json);
            if let Some(player) = game.all_players().find(|p| p.conn == conn_id as ConnId) {
                player.send(&play::SystemChat {
                    text: &text,
                    overlay: overlay != 0,
                });
            }
        }
    })
}

unsafe extern "C" fn cb_lookup_cached_name(
    ctx: *mut c_void,
    uuid_hi: i64,
    uuid_lo: i64,
    out_buf: *mut c_char,
    out_cap: c_int,
) -> c_int {
    with_context(unsafe { ctx.cast::<CallCtx<'_>>().as_mut() }, 0, |call| {
        let raw = ((uuid_hi as u64 as u128) << 64) | (uuid_lo as u64 as u128);
        let uuid = Uuid::from_u128(raw);
        let Some(game) = call.game.as_deref() else {
            return 0;
        };
        if call.first_join == Some(uuid) {
            return 0;
        }
        let Some(player) = game.all_players().find(|p| p.uuid == uuid) else {
            return 0;
        };
        unsafe { write_str(&player.name, out_buf, out_cap) }
    })
}

unsafe extern "C" fn cb_get_player_state(
    ctx: *mut c_void,
    conn_id: i64,
    out_i64: *mut i64,
    out_f64: *mut c_double,
    name_buf: *mut c_char,
    name_cap: c_int,
) -> c_int {
    with_context(unsafe { ctx.cast::<CallCtx<'_>>().as_mut() }, -1, |call| {
        if out_i64.is_null() || out_f64.is_null() {
            return -1;
        }
        let Some(game) = call.game.as_deref_mut() else {
            return -1;
        };
        let Some(idx) = game.locate(conn_id as ConnId) else {
            return -1;
        };
        let dim_id = dim_to_id(game.dimension());
        let perm = game
            .commands
            .permission(&game.shared, game.players[idx].uuid);
        let p = &game.players[idx];
        let raw_uuid = p.uuid.as_u128();
        let hi = (raw_uuid >> 64) as u64 as i64;
        let lo = raw_uuid as u64 as i64;
        let gm = p.game_mode as i64;
        let crouch = i64::from(p.sneaking);
        let food = i64::from(p.vitals.food);
        let xp_lvl = i64::from(p.experience.level);
        let pos = p.position;
        let yaw = f64::from(p.yaw);
        let pitch = f64::from(p.pitch);
        let vel = p.known_movement;
        unsafe {
            *out_i64.add(0) = hi;
            *out_i64.add(1) = lo;
            *out_i64.add(2) = dim_id;
            *out_i64.add(3) = gm;
            *out_i64.add(4) = crouch;
            *out_i64.add(5) = food;
            *out_i64.add(6) = xp_lvl;
            *out_i64.add(7) = i64::from(perm);

            *out_f64.add(0) = pos[0];
            *out_f64.add(1) = pos[1];
            *out_f64.add(2) = pos[2];
            *out_f64.add(3) = yaw;
            *out_f64.add(4) = pitch;
            *out_f64.add(5) = vel[0];
            *out_f64.add(6) = vel[1];
            *out_f64.add(7) = vel[2];

            write_str(&p.name, name_buf, name_cap)
        }
    })
}

unsafe extern "C" fn cb_find_player_by_name(
    ctx: *mut c_void,
    ptr: *const c_char,
    len: c_int,
) -> i64 {
    with_context(unsafe { ctx.cast::<CallCtx<'_>>().as_mut() }, -1, |call| {
        let target = unsafe { slice_str(ptr, len) };
        let Some(game) = call.game.as_deref() else {
            return -1;
        };
        game.all_players()
            .find(|p| p.name.eq_ignore_ascii_case(&target))
            .map_or(-1, |p| p.conn as i64)
    })
}

unsafe extern "C" fn cb_find_player_by_uuid(ctx: *mut c_void, hi: i64, lo: i64) -> i64 {
    with_context(unsafe { ctx.cast::<CallCtx<'_>>().as_mut() }, -1, |call| {
        let raw = ((hi as u64 as u128) << 64) | (lo as u64 as u128);
        let uuid = Uuid::from_u128(raw);
        let Some(game) = call.game.as_deref() else {
            return -1;
        };
        game.all_players()
            .find(|p| p.uuid == uuid)
            .map_or(-1, |p| p.conn as i64)
    })
}

unsafe extern "C" fn cb_list_online_players(
    ctx: *mut c_void,
    out_conns: *mut i64,
    cap: c_int,
) -> c_int {
    with_context(unsafe { ctx.cast::<CallCtx<'_>>().as_mut() }, 0, |call| {
        if out_conns.is_null() || cap <= 0 {
            return 0;
        }
        let Some(game) = call.game.as_deref() else {
            return 0;
        };
        let mut n = 0usize;
        for p in game.all_players() {
            if n >= cap as usize {
                break;
            }
            unsafe {
                *out_conns.add(n) = p.conn as i64;
            }
            n += 1;
        }
        n as c_int
    })
}

unsafe extern "C" fn cb_get_player_hand(
    ctx: *mut c_void,
    conn_id: i64,
    off_hand: c_int,
    out_i32: *mut c_int,
) -> c_int {
    with_context(unsafe { ctx.cast::<CallCtx<'_>>().as_mut() }, 0, |call| {
        if out_i32.is_null() {
            return 0;
        }
        let Some(game) = call.game.as_deref_mut() else {
            return 0;
        };
        let Some(idx) = game.locate(conn_id as ConnId) else {
            return 0;
        };
        let actor = game.players[idx].actor();
        let stack = if off_hand != 0 {
            actor.off_hand
        } else {
            actor.main_hand
        };
        let item_id = i32::from(stack.item().0);
        let count = stack.count();
        let damage = stack
            .integer_component("minecraft:damage", Some(0))
            .unwrap_or(0);
        let max_dmg = stack
            .integer_component(
                "minecraft:max_damage",
                stack.item().max_damage().map(i32::from),
            )
            .unwrap_or(0);
        let is_hoe = tags::item::HOES.contains(u32::from(stack.item().0));
        unsafe {
            *out_i32.add(0) = item_id;
            *out_i32.add(1) = count;
            *out_i32.add(2) = damage;
            *out_i32.add(3) = max_dmg;
            *out_i32.add(4) = c_int::from(is_hoe);
        }
        1
    })
}

unsafe extern "C" fn cb_set_player_hand_count(
    ctx: *mut c_void,
    conn_id: i64,
    off_hand: c_int,
    count: c_int,
) {
    with_context(unsafe { ctx.cast::<CallCtx<'_>>().as_mut() }, (), |call| {
        let Some(game) = call.game.as_deref_mut() else {
            return;
        };
        if let Some(idx) = game.locate(conn_id as ConnId) {
            let player = &mut game.players[idx];
            let slot =
                super::bows::hand_slot(player, if off_hand != 0 { Hand::Off } else { Hand::Main });
            let held = player.inventory.slot(slot);
            if !held.is_empty() {
                let next = count.clamp(0, i32::from(held.max_stack_size()));
                player
                    .inventory
                    .set_slot(slot, crate::inventory::with_count(held, next));
            }
        }
    })
}

unsafe extern "C" fn cb_damage_held_item(
    ctx: *mut c_void,
    conn_id: i64,
    off_hand: c_int,
    amount: c_int,
) {
    with_context(unsafe { ctx.cast::<CallCtx<'_>>().as_mut() }, (), |call| {
        if amount <= 0 {
            return;
        }
        let Some(game) = call.game.as_deref_mut() else {
            return;
        };
        if let Some(idx) = game.locate(conn_id as ConnId) {
            game.damage_held_item(idx, off_hand != 0, amount.min(i32::from(u16::MAX)) as u16);
        }
    })
}

unsafe extern "C" fn cb_add_exhaustion(ctx: *mut c_void, conn_id: i64, amount: c_double) {
    with_context(unsafe { ctx.cast::<CallCtx<'_>>().as_mut() }, (), |call| {
        if !(amount as f32).is_finite() || amount <= 0.0 {
            return;
        }
        let Some(game) = call.game.as_deref_mut() else {
            return;
        };
        if let Some(idx) = game.locate(conn_id as ConnId) {
            game.players[idx].add_exhaustion(amount as f32);
        }
    })
}

unsafe extern "C" fn cb_give_xp(ctx: *mut c_void, conn_id: i64, points: c_int) {
    with_context(unsafe { ctx.cast::<CallCtx<'_>>().as_mut() }, (), |call| {
        if points <= 0 {
            return;
        }
        let Some(game) = call.game.as_deref_mut() else {
            return;
        };
        if let Some(idx) = game.locate(conn_id as ConnId) {
            game.players[idx].experience.add(points);
            game.players[idx].sync_experience();
        }
    })
}

unsafe extern "C" fn cb_teleport_player(
    ctx: *mut c_void,
    conn_id: i64,
    target_dim: c_int,
    x: c_double,
    y: c_double,
    z: c_double,
    yaw: c_double,
    pitch: c_double,
) -> c_int {
    with_context(unsafe { ctx.cast::<CallCtx<'_>>().as_mut() }, 0, |call| {
        let Some(game) = call.game.as_deref_mut() else {
            return 0;
        };
        let pos = [x, y, z];
        let rot = [yaw as f32, pitch as f32];
        if !super::commands::valid_teleport_position(pos)
            || !rot.iter().all(|angle| angle.is_finite())
        {
            return 0;
        }
        let Some(dest_dim) = dimension(game, target_dim) else {
            return 0;
        };
        let Some(idx) = game.locate(conn_id as ConnId) else {
            return 0;
        };
        if let Some(queue) = &mut call.deferred
            && (game.dimension() != dest_dim || queue.iter().any(|t| t.conn == conn_id as ConnId))
        {
            if queue.len() >= 1024 {
                return 0;
            }
            queue.push(Transfer {
                conn: conn_id as ConnId,
                target: dest_dim,
                pos,
                rot,
            });
        } else if game.dimension() == dest_dim {
            game.teleport_player(idx, pos, rot, [false; 5]);
        } else {
            let _ = game.change_dimension(idx, dest_dim, pos, rot, false);
        }
        1
    })
}

unsafe extern "C" fn cb_get_block_state(
    ctx: *mut c_void,
    dim_id: c_int,
    x: c_int,
    y: c_int,
    z: c_int,
) -> c_int {
    with_context(unsafe { ctx.cast::<CallCtx<'_>>().as_mut() }, 0, |call| {
        let Some(game) = call.game.as_deref_mut() else {
            return 0;
        };
        let Some(target) = open_dimension(game, dim_id) else {
            return 0;
        };
        if !valid_block(x, y, z) {
            return 0;
        }
        game.enter(target);
        let state = game.world.block(BlockPos::new(x, y, z));
        state.0 as c_int
    })
}

fn guest_state(id: c_int) -> Option<BlockState> {
    let id = u16::try_from(id).ok()?;
    (u32::from(id) < BLOCK_STATE_COUNT).then_some(BlockState(id))
}

unsafe extern "C" fn cb_get_block_state_info(
    _ctx: *mut c_void,
    state_id: c_int,
    out_i32: *mut c_int,
    name_buf: *mut c_char,
    name_cap: c_int,
) -> c_int {
    guarded(0, || {
        if out_i32.is_null() {
            return 0;
        }
        let Some(state) = guest_state(state_id) else {
            unsafe { out_i32.write_bytes(0, 6) };
            return 0;
        };
        let block_id = state.block();
        let name = block_id.name();
        let is_crop = is_crop_block_name(name);
        let age_val = state.get_str("age").and_then(|s| s.parse::<i32>().ok());
        let has_age = age_val.is_some();
        let age = age_val.unwrap_or(0);
        let max_age = if has_age { crop_max_age(name) } else { 0 };
        let clone_item = clone_item_for_block(block_id);
        unsafe {
            *out_i32.add(0) = i32::from(block_id.0);
            *out_i32.add(1) = c_int::from(is_crop);
            *out_i32.add(2) = c_int::from(has_age);
            *out_i32.add(3) = age;
            *out_i32.add(4) = max_age;
            *out_i32.add(5) = clone_item;
            write_str(name, name_buf, name_cap)
        }
    })
}

unsafe extern "C" fn cb_set_block_state_age(
    _ctx: *mut c_void,
    state_id: c_int,
    new_age: c_int,
) -> c_int {
    guarded(0, || {
        let Some(state) = guest_state(state_id) else {
            return 0;
        };
        let age_str = new_age.to_string();
        state
            .with_str("age", &age_str)
            .map_or(state_id, |s| s.0 as c_int)
    })
}

unsafe extern "C" fn cb_set_block_and_update(
    ctx: *mut c_void,
    dim_id: c_int,
    x: c_int,
    y: c_int,
    z: c_int,
    state_id: c_int,
) -> c_int {
    with_context(unsafe { ctx.cast::<CallCtx<'_>>().as_mut() }, 0, |call| {
        let Some(game) = call.game.as_deref_mut() else {
            return 0;
        };
        let Some(state) = guest_state(state_id) else {
            return 0;
        };
        let Some(target) = open_dimension(game, dim_id) else {
            return 0;
        };
        if !valid_block(x, y, z) {
            return 0;
        }
        game.enter(target);
        let mut level = blocks!(game);
        let changed = level.set_block(BlockPos::new(x, y, z), state, flags::DEFAULT);
        let effects = level.effects;
        game.apply_effects(effects);
        c_int::from(changed)
    })
}

unsafe extern "C" fn cb_remove_block(
    ctx: *mut c_void,
    dim_id: c_int,
    x: c_int,
    y: c_int,
    z: c_int,
    _is_moving: c_int,
) -> c_int {
    unsafe { cb_set_block_and_update(ctx, dim_id, x, y, z, BlockState::AIR.0 as c_int) }
}

unsafe extern "C" fn cb_has_block_entity(
    ctx: *mut c_void,
    dim_id: c_int,
    x: c_int,
    y: c_int,
    z: c_int,
) -> c_int {
    with_context(unsafe { ctx.cast::<CallCtx<'_>>().as_mut() }, 0, |call| {
        let Some(game) = call.game.as_deref_mut() else {
            return 0;
        };
        let Some(target) = open_dimension(game, dim_id) else {
            return 0;
        };
        if !valid_block(x, y, z) {
            return 0;
        }
        game.enter(target);
        let has = game.world.block_entity(BlockPos::new(x, y, z)).is_some();
        c_int::from(has)
    })
}

unsafe extern "C" fn cb_may_interact(
    ctx: *mut c_void,
    conn_id: i64,
    dim_id: c_int,
    x: c_int,
    y: c_int,
    z: c_int,
) -> c_int {
    with_context(unsafe { ctx.cast::<CallCtx<'_>>().as_mut() }, 0, |call| {
        let Some(game) = call.game.as_deref_mut() else {
            return 0;
        };
        let Some(target) = open_dimension(game, dim_id) else {
            return 0;
        };
        if !valid_block(x, y, z) {
            return 0;
        }
        game.enter(target);
        let allowed = if let Some(idx) = game
            .players
            .iter()
            .position(|p| p.conn == conn_id as ConnId)
        {
            !game.spawn_protects(idx, BlockPos::new(x, y, z))
        } else {
            false
        };
        c_int::from(allowed)
    })
}

unsafe extern "C" fn cb_check_tag(
    _ctx: *mut c_void,
    is_item: c_int,
    id: c_int,
    ptr: *const c_char,
    len: c_int,
) -> c_int {
    guarded(0, || {
        let tag_name = unsafe { slice_str(ptr, len) };
        let registry = if is_item != 0 {
            "minecraft:item"
        } else {
            "minecraft:block"
        };
        let ok = id >= 0
            && TagKey::lookup(registry, &tag_name).is_some_and(|tag| tag.contains(id as u32));
        c_int::from(ok)
    })
}

unsafe extern "C" fn cb_lookup_registry(
    _ctx: *mut c_void,
    kind: c_int,
    name_ptr: *const c_char,
    name_len_or_id: c_int,
    out_i32: *mut c_int,
    out_name: *mut c_char,
    out_name_cap: c_int,
) -> c_int {
    guarded(-1, || match kind {
        0 => {
            let name = unsafe { slice_str(name_ptr, name_len_or_id) };
            BlockId::from_name(&name).map_or(-1, |id| i32::from(id.0))
        }
        1 => {
            let name = unsafe { slice_str(name_ptr, name_len_or_id) };
            ItemId::from_name(&name).map_or(-1, |id| i32::from(id.0))
        }
        2 => {
            let Ok(id) = u16::try_from(name_len_or_id) else {
                return -1;
            };
            if StaticRegistry::get("minecraft:block")
                .is_none_or(|r| usize::from(id) >= r.entries.len())
            {
                return -1;
            }
            i32::from(BlockId(id).as_item().0)
        }
        3 => {
            if !out_i32.is_null() {
                unsafe {
                    *out_i32 = 0;
                }
            }
            let Ok(id) = u16::try_from(name_len_or_id) else {
                return 0;
            };
            if StaticRegistry::get("minecraft:item")
                .is_none_or(|r| usize::from(id) >= r.entries.len())
            {
                return 0;
            }
            let iid = ItemId(id);
            if !out_i32.is_null() {
                unsafe {
                    *out_i32 = i32::from(iid.max_damage().unwrap_or(0));
                }
            }
            unsafe { write_str(iid.name(), out_name, out_name_cap) }
        }
        _ => -1,
    })
}

unsafe extern "C" fn cb_get_block_drops(
    ctx: *mut c_void,
    dim_id: c_int,
    state_id: c_int,
    x: c_int,
    y: c_int,
    z: c_int,
    conn_id: i64,
    off_hand: c_int,
    out_pairs: *mut c_int,
    max_pairs: c_int,
) -> c_int {
    with_context(unsafe { ctx.cast::<CallCtx<'_>>().as_mut() }, 0, |call| {
        if out_pairs.is_null() || max_pairs <= 0 {
            return 0;
        }
        let Some(game) = call.game.as_deref_mut() else {
            return 0;
        };
        let Some(state) = guest_state(state_id) else {
            return 0;
        };
        let Some(target) = open_dimension(game, dim_id) else {
            return 0;
        };
        if !valid_block(x, y, z) {
            return 0;
        }
        game.enter(target);
        let tool = game
            .all_players()
            .find(|p| p.conn == conn_id as ConnId)
            .map(|p| {
                let actor = p.actor();
                if off_hand != 0 {
                    actor.off_hand.clone()
                } else {
                    actor.main_hand.clone()
                }
            })
            .unwrap_or_default();
        let pos = BlockPos::new(x, y, z);
        let saved = loot::saved_block(&game.world, pos);
        let drops = state.block().loot_owner().map_or_else(Vec::new, |id| {
            loot::block_sequence(&mut game.world, id, |world, rng| {
                loot::block_drops(
                    &Breaking {
                        state,
                        pos,
                        tool: &tool,
                        metadata: world.block_entity(pos).and_then(|e| e.metadata()),
                        breaker: conn_id >= 0,
                        luck: 0.,
                        explosion_radius: None,
                        block_at: &|at| world.block(at),
                        stage: Stage::block(world, saved.as_ref()),
                    },
                    rng,
                )
            })
        });

        let mut count = 0usize;
        for stack in drops {
            if stack.is_empty() || count >= max_pairs as usize {
                break;
            }
            unsafe {
                *out_pairs.add(count * 2) = i32::from(stack.item().0);
                *out_pairs.add(count * 2 + 1) = stack.count();
            }
            count += 1;
        }
        count as c_int
    })
}

unsafe extern "C" fn cb_pop_item_drop(
    ctx: *mut c_void,
    dim_id: c_int,
    x: c_int,
    y: c_int,
    z: c_int,
    item_id: c_int,
    count: c_int,
) {
    with_context(unsafe { ctx.cast::<CallCtx<'_>>().as_mut() }, (), |call| {
        if count <= 0 {
            return;
        }
        let Ok(id) = u16::try_from(item_id) else {
            return;
        };
        if StaticRegistry::get("minecraft:item").is_none_or(|r| usize::from(id) >= r.entries.len())
        {
            return;
        }
        let iid = ItemId(id);
        let stack = ItemStack::new(iid, count, None);
        if stack.is_empty() || count > i32::from(stack.max_stack_size()) {
            return;
        }
        let Some(game) = call.game.as_deref_mut() else {
            return;
        };
        let Some(target) = open_dimension(game, dim_id) else {
            return;
        };
        if !valid_block(x, y, z) {
            return;
        }
        game.enter(target);
        let pos = [
            f64::from(x) + 0.5 + game.rng.between_f64(-0.25, 0.25),
            f64::from(y) + 0.5 + game.rng.between_f64(-0.25, 0.25),
            f64::from(z) + 0.5 + game.rng.between_f64(-0.25, 0.25),
        ];
        let vel = [
            game.rng.between_f64(-0.1, 0.1),
            0.2,
            game.rng.between_f64(-0.1, 0.1),
        ];
        game.spawn_item(pos, vel, stack, BLOCK_DROP_DELAY, None);
    })
}

unsafe extern "C" fn cb_spawn_xp_orb(
    ctx: *mut c_void,
    dim_id: c_int,
    x: c_double,
    y: c_double,
    z: c_double,
    amount: c_int,
) {
    with_context(unsafe { ctx.cast::<CallCtx<'_>>().as_mut() }, (), |call| {
        if !(1..=65_535).contains(&amount) || !super::commands::valid_teleport_position([x, y, z]) {
            return;
        }
        let Some(game) = call.game.as_deref_mut() else {
            return;
        };
        let Some(target) = open_dimension(game, dim_id) else {
            return;
        };
        game.enter(target);
        game.spawn_experience([x, y, z], amount);
    })
}

unsafe extern "C" fn cb_play_sound(
    ctx: *mut c_void,
    dim_id: c_int,
    x: c_double,
    y: c_double,
    z: c_double,
    sound_ptr: *const c_char,
    sound_len: c_int,
    source_ord: c_int,
    volume: c_double,
    pitch: c_double,
) {
    with_context(unsafe { ctx.cast::<CallCtx<'_>>().as_mut() }, (), |call| {
        if !super::commands::valid_teleport_position([x, y, z])
            || ![volume, pitch].iter().all(|&x| (x as f32).is_finite())
        {
            return;
        }
        let sound_id = unsafe { slice_str(sound_ptr, sound_len) };
        let Some(game) = call.game.as_deref_mut() else {
            return;
        };
        let Some(target) = open_dimension(game, dim_id) else {
            return;
        };
        let seed = game.rng.next_u64() as i64;
        let packet = Sound {
            id: &sound_id,
            fixed_range: None,
            source: sound_source_from_ord(source_ord) as i32,
            position: [x, y, z],
            volume: volume as f32,
            pitch: pitch as f32,
            seed,
        };
        game.broadcast_in(target, &packet);
    })
}

unsafe extern "C" fn cb_send_particles(
    ctx: *mut c_void,
    dim_id: c_int,
    part_ptr: *const c_char,
    part_len: c_int,
    x: c_double,
    y: c_double,
    z: c_double,
    count: c_int,
    dx: c_double,
    dy: c_double,
    dz: c_double,
    speed: c_double,
) {
    with_context(unsafe { ctx.cast::<CallCtx<'_>>().as_mut() }, (), |call| {
        if !(1..=16_384).contains(&count)
            || !super::commands::valid_teleport_position([x, y, z])
            || ![dx, dy, dz, speed].iter().all(|&x| (x as f32).is_finite())
        {
            return;
        }
        let name = unsafe { slice_str(part_ptr, part_len) };
        let Some(particle_id) =
            StaticRegistry::get("minecraft:particle_type").and_then(|reg| reg.id_of(&name))
        else {
            return;
        };
        let Some(game) = call.game.as_deref() else {
            return;
        };
        let packet = LevelParticles {
            particle_id: particle_id as i32,
            override_limiter: false,
            always_show: false,
            uniform: false,
            position: [x, y, z],
            delta: [dx as f32, dy as f32, dz as f32],
            speed: speed as f32,
            count,
        };
        if let Some(target) = open_dimension(game, dim_id) {
            game.broadcast_in(target, &packet);
        }
    })
}

unsafe extern "C" fn cb_send_payload(
    ctx: *mut c_void,
    conn: i64,
    channel: *const c_char,
    len: c_int,
    data: *const u8,
    size: c_int,
) {
    with_context(unsafe { ctx.cast::<CallCtx<'_>>().as_mut() }, (), |call| {
        if channel.is_null()
            || !(1..=32767).contains(&len)
            || !(0..=1_048_576).contains(&size)
            || (size > 0 && data.is_null())
        {
            return;
        }
        let Some(game) = call.game.as_deref() else {
            return;
        };
        if let Some(player) = game.all_players().find(|p| p.conn == conn as ConnId) {
            let channel = unsafe { slice_str(channel, len) };
            let data = if size == 0 {
                &[]
            } else {
                unsafe { std::slice::from_raw_parts(data, size as usize) }
            };
            player.send(&play::CustomPayload {
                channel: &channel,
                data,
            });
        }
    })
}

fn build_vtable() -> [*const c_void; VTABLE_LEN] {
    [
        cb_log as *const c_void,
        cb_get_tick_count as *const c_void,
        cb_broadcast_text as *const c_void,
        cb_send_player_text as *const c_void,
        cb_lookup_cached_name as *const c_void,
        cb_get_player_state as *const c_void,
        cb_find_player_by_name as *const c_void,
        cb_find_player_by_uuid as *const c_void,
        cb_list_online_players as *const c_void,
        cb_get_player_hand as *const c_void,
        cb_set_player_hand_count as *const c_void,
        cb_damage_held_item as *const c_void,
        cb_add_exhaustion as *const c_void,
        cb_give_xp as *const c_void,
        cb_teleport_player as *const c_void,
        cb_get_block_state as *const c_void,
        cb_get_block_state_info as *const c_void,
        cb_set_block_state_age as *const c_void,
        cb_set_block_and_update as *const c_void,
        cb_remove_block as *const c_void,
        cb_has_block_entity as *const c_void,
        cb_may_interact as *const c_void,
        cb_check_tag as *const c_void,
        cb_lookup_registry as *const c_void,
        cb_get_block_drops as *const c_void,
        cb_pop_item_drop as *const c_void,
        cb_spawn_xp_orb as *const c_void,
        cb_play_sound as *const c_void,
        cb_send_particles as *const c_void,
        cb_send_payload as *const c_void,
    ]
}

pub(super) struct Guest {
    deferred: Vec<Transfer>,
    _lib: *mut c_void,
    isolate_thread: *mut c_void,
    tear_down: TearDownIsolateFn,
    event_mask: u64,
    server_started: GuestCtxFn,
    server_stopping: GuestCtxFn,
    tick_start: GuestCtxFn,
    tick_end: GuestCtxFn,
    on_join: GuestJoinFn,
    on_leave: GuestConnFn,
    on_death: GuestConnFn,
    on_use_block: GuestUseBlockFn,
    on_payload: GuestPayloadFn,
    on_break: GuestUseBlockFn,
    get_command_tree: GuestGetTreeFn,
    execute_command: GuestExecCmdFn,
    complete_command: GuestCompleteCmdFn,
    handle_stats: Option<GuestHandleStatsFn>,
}

impl Guest {
    #[cfg(unix)]
    pub(super) fn load(lib_path: &Path, cfg_dir: &Path, world_dir: &Path) -> Option<Box<Self>> {
        let path_str = lib_path.to_str()?;
        let cfg_str = cfg_dir.to_str()?;
        let world_str = world_dir.to_str()?;
        let started = Instant::now();
        let c_path = CString::new(path_str).ok()?;
        let lib = unsafe { dlopen(c_path.as_ptr(), RTLD_NOW) };
        if lib.is_null() {
            let err = unsafe { dlerror() };
            let msg = if err.is_null() {
                "unknown error".to_owned()
            } else {
                unsafe { CStr::from_ptr(err) }
                    .to_string_lossy()
                    .into_owned()
            };
            error!(path = path_str, error = %msg, "failed to open native guest library");
            return None;
        }

        let load_sym = |name: &str| -> Option<*mut c_void> {
            let c_name = CString::new(name).ok()?;
            let sym = unsafe { dlsym(lib, c_name.as_ptr()) };
            if sym.is_null() {
                error!(
                    path = path_str,
                    symbol = name,
                    "missing symbol in native guest library"
                );
                None
            } else {
                Some(sym)
            }
        };

        let load_opt_sym = |name: &str| -> Option<*mut c_void> {
            let c_name = CString::new(name).ok()?;
            let sym = unsafe { dlsym(lib, c_name.as_ptr()) };
            (!sym.is_null()).then_some(sym)
        };

        let create_iso: CreateIsolateFn =
            unsafe { std::mem::transmute(load_sym("graal_create_isolate")?) };
        let tear_down: TearDownIsolateFn =
            unsafe { std::mem::transmute(load_sym("graal_tear_down_isolate")?) };
        let init_fn: GuestInitFn = unsafe { std::mem::transmute(load_sym("gb_guest_init")?) };
        let mask_fn: GuestMaskFn =
            unsafe { std::mem::transmute(load_sym("gb_guest_get_event_mask")?) };
        let server_started: GuestCtxFn =
            unsafe { std::mem::transmute(load_sym("gb_guest_server_started")?) };
        let server_stopping: GuestCtxFn =
            unsafe { std::mem::transmute(load_sym("gb_guest_server_stopping")?) };
        let tick_start: GuestCtxFn =
            unsafe { std::mem::transmute(load_sym("gb_guest_tick_start")?) };
        let tick_end: GuestCtxFn = unsafe { std::mem::transmute(load_sym("gb_guest_tick_end")?) };
        let on_join: GuestJoinFn =
            unsafe { std::mem::transmute(load_sym("gb_guest_on_player_join")?) };
        let on_leave: GuestConnFn =
            unsafe { std::mem::transmute(load_sym("gb_guest_on_player_leave")?) };
        let on_death: GuestConnFn =
            unsafe { std::mem::transmute(load_sym("gb_guest_on_player_death")?) };
        let on_use_block: GuestUseBlockFn =
            unsafe { std::mem::transmute(load_sym("gb_guest_on_use_block")?) };
        let on_payload: GuestPayloadFn =
            unsafe { std::mem::transmute(load_sym("gb_guest_on_payload")?) };
        let on_break: GuestUseBlockFn =
            unsafe { std::mem::transmute(load_sym("gb_guest_on_break")?) };
        let get_command_tree: GuestGetTreeFn =
            unsafe { std::mem::transmute(load_sym("gb_guest_get_command_tree")?) };
        let execute_command: GuestExecCmdFn =
            unsafe { std::mem::transmute(load_sym("gb_guest_execute_command")?) };
        let complete_command: GuestCompleteCmdFn =
            unsafe { std::mem::transmute(load_sym("gb_guest_complete_command")?) };
        let handle_stats: Option<GuestHandleStatsFn> =
            load_opt_sym("gb_guest_handle_stats").map(|s| unsafe { std::mem::transmute(s) });

        let mut isolate: *mut c_void = ptr::null_mut();
        let mut thread: *mut c_void = ptr::null_mut();
        let rc = unsafe { create_iso(ptr::null_mut(), &mut isolate, &mut thread) };
        if rc != 0 || thread.is_null() {
            error!(path = path_str, rc, "failed to create native guest isolate");
            return None;
        }

        let vtable = build_vtable();
        let mut call_ctx = CallCtx {
            game: None,
            deferred: None,
            first_join: None,
        };
        let rc = unsafe {
            init_fn(
                thread,
                ABI_VERSION,
                cfg_str.as_ptr().cast::<c_char>(),
                cfg_str.len() as c_int,
                world_str.as_ptr().cast::<c_char>(),
                world_str.len() as c_int,
                ptr::from_mut(&mut call_ctx).cast(),
                vtable.as_ptr(),
                vtable.len() as c_int,
            )
        };
        if rc != 0 {
            error!(path = path_str, rc, "native guest init failed");
            unsafe { tear_down(thread) };
            return None;
        }
        let Ok(event_mask) = u64::try_from(unsafe { mask_fn(thread) }) else {
            error!("native guest failed to export its event mask");
            unsafe { tear_down(thread) };
            return None;
        };
        info!(
            path = path_str,
            cfg_dir = cfg_str,
            world_dir = world_str,
            event_mask = format_args!("0x{event_mask:x}"),
            elapsed_ms = started.elapsed().as_secs_f64() * 1000.0,
            "loaded Tier 1 native guest isolate"
        );
        Some(Box::new(Self {
            deferred: Vec::new(),
            _lib: lib,
            isolate_thread: thread,
            tear_down,
            event_mask,
            server_started,
            server_stopping,
            tick_start,
            tick_end,
            on_join,
            on_leave,
            on_death,
            on_use_block,
            on_payload,
            on_break,
            get_command_tree,
            execute_command,
            complete_command,
            handle_stats,
        }))
    }

    #[cfg(not(unix))]
    pub(super) fn load(_lib_path: &Path, _cfg_dir: &Path, _world_dir: &Path) -> Option<Box<Self>> {
        error!("native Fabric guests require Unix");
        None
    }

    pub(super) fn event_mask(&self) -> u64 {
        self.event_mask
    }

    pub(super) fn command_tree_json(&self) -> Option<String> {
        guest_json(65536, 1024 * 1024, |buf| unsafe {
            (self.get_command_tree)(
                self.isolate_thread,
                buf.as_mut_ptr().cast(),
                buf.len() as c_int,
            )
        })
    }

    pub(super) fn handle_stats(&self) -> Option<(i64, i64, i64)> {
        let f = self.handle_stats?;
        let mut out = [0i64; 3];
        if unsafe { f(self.isolate_thread, out.as_mut_ptr()) } < 0 {
            return None;
        }
        Some((out[0], out[1], out[2]))
    }
}

// The guest returns the full UTF-8 length. Retry once, and never parse a prefix.
fn guest_json(
    initial: usize,
    limit: usize,
    mut write: impl FnMut(&mut [u8]) -> c_int,
) -> Option<String> {
    let mut buf = vec![0; initial];
    let mut n = usize::try_from(write(&mut buf)).ok()?;
    if n > limit {
        warn!(n, limit, "guest command data too large");
        return None;
    }
    if n > initial {
        buf.resize(n, 0);
        n = usize::try_from(write(&mut buf)).ok()?;
    }
    if n == 0 || n > buf.len() {
        return None;
    }
    buf.truncate(n);
    String::from_utf8(buf).ok()
}

impl Drop for Guest {
    fn drop(&mut self) {
        unsafe { (self.tear_down)(self.isolate_thread) };
    }
}

impl Game {
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn init_guest(&mut self, guest: Box<Guest>) -> bool {
        let Some(tree) = guest.command_tree_json() else {
            error!("guest did not export its command tree");
            return false;
        };
        if let Err(message) = self.commands.register_guest_tree(&tree) {
            error!(%message, "invalid guest command tree");
            return false;
        }
        let mut ctx = CallCtx {
            game: Some(self),
            deferred: None,
            first_join: None,
        };
        let rc =
            unsafe { (guest.server_started)(guest.isolate_thread, ptr::from_mut(&mut ctx).cast()) };
        if rc != 0 {
            error!(rc, "guest failed to start");
            return false;
        }
        self.guest = Some(guest);
        true
    }

    pub(super) fn guest_mask(&self) -> u64 {
        self.guest.as_ref().map_or(0, |g| g.event_mask())
    }

    pub(super) fn guest_server_stopping(&mut self) {
        let Some(guest) = self.guest.take() else {
            return;
        };
        let mut ctx = CallCtx {
            game: Some(self),
            deferred: None,
            first_join: None,
        };
        let rc = unsafe {
            (guest.server_stopping)(guest.isolate_thread, ptr::from_mut(&mut ctx).cast())
        };
        if rc != 0 {
            warn!(rc, "native guest server_stopping returned error");
        }
        if let Some((live, created, evicted)) = guest.handle_stats() {
            info!(
                live,
                created, evicted, "Fabric guest handle stats at shutdown"
            );
        }
        self.guest = Some(guest);
    }

    pub(super) fn guest_tick_start(&mut self) {
        if self.guest_mask() & EVENT_TICK_START == 0 {
            return;
        }
        let Some(guest) = self.guest.take() else {
            return;
        };
        let mut ctx = CallCtx {
            game: Some(self),
            deferred: None,
            first_join: None,
        };
        let _ = unsafe { (guest.tick_start)(guest.isolate_thread, ptr::from_mut(&mut ctx).cast()) };
        self.guest = Some(guest);
    }

    pub(super) fn guest_tick_end(&mut self) {
        static LOG_STATS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let log_stats = *LOG_STATS.get_or_init(|| {
            std::env::var("GLOWBERRY_GUEST_LOG_STATS")
                .is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        });
        if log_stats
            && self.ticks > 0
            && self.ticks.is_multiple_of(1200)
            && let Some((live, created, evicted)) =
                self.guest.as_ref().and_then(|g| g.handle_stats())
        {
            info!(
                tick = self.ticks,
                live, created, evicted, "Fabric guest handle stats"
            );
        }
        if self.guest_mask() & EVENT_TICK_END == 0 {
            return;
        }
        let Some(guest) = self.guest.take() else {
            return;
        };
        let mut ctx = CallCtx {
            game: Some(self),
            deferred: None,
            first_join: None,
        };
        let _ = unsafe { (guest.tick_end)(guest.isolate_thread, ptr::from_mut(&mut ctx).cast()) };
        self.guest = Some(guest);
    }

    pub(super) fn guest_player_join(
        &mut self,
        conn: ConnId,
        uuid: Uuid,
        name: &str,
        first_join: bool,
    ) -> bool {
        let Some(guest) = self.guest.take() else {
            return false;
        };
        let raw = uuid.as_u128();
        let hi = (raw >> 64) as u64 as i64;
        let lo = raw as u64 as i64;
        let rc = {
            let mut ctx = CallCtx {
                game: Some(self),
                deferred: None,
                first_join: first_join.then_some(uuid),
            };
            unsafe {
                (guest.on_join)(
                    guest.isolate_thread,
                    ptr::from_mut(&mut ctx).cast(),
                    conn as i64,
                    hi,
                    lo,
                    name.as_ptr().cast::<c_char>(),
                    name.len() as c_int,
                )
            }
        };
        if rc != 0 {
            warn!(conn, rc, "native guest on_player_join returned error");
        }
        self.guest = Some(guest);
        rc == 0
    }

    pub(super) fn guest_player_leave(&mut self, conn: ConnId) -> bool {
        let Some(guest) = self.guest.take() else {
            return false;
        };
        let rc = {
            let mut ctx = CallCtx {
                game: Some(self),
                deferred: None,
                first_join: None,
            };
            unsafe {
                (guest.on_leave)(
                    guest.isolate_thread,
                    ptr::from_mut(&mut ctx).cast(),
                    conn as i64,
                )
            }
        };
        if rc != 0 {
            warn!(conn, rc, "native guest on_player_leave returned error");
        }
        self.guest = Some(guest);
        rc == 0
    }

    // Finish the enclosing packet or dimension tick before moving anyone out
    // of a player loop. A death can originate in combat, effects or starvation.
    pub(super) fn finish_guest_transfers(&mut self) {
        let Some(guest) = self.guest.as_mut() else {
            return;
        };
        if guest.deferred.is_empty() {
            return;
        }
        let transfers = std::mem::take(&mut guest.deferred);
        let prev = self.dimension();
        for transfer in transfers {
            let Some(index) = self.locate(transfer.conn) else {
                continue;
            };
            if self.dimension() == transfer.target {
                self.teleport_player(index, transfer.pos, transfer.rot, [false; 5]);
            } else {
                self.change_dimension(index, transfer.target, transfer.pos, transfer.rot, false);
            }
        }
        self.enter(prev);
    }

    pub(super) fn guest_player_death(&mut self, conn: ConnId) {
        if self.guest_mask() & EVENT_PLAYER_DEATH == 0 {
            return;
        }
        let Some(mut guest) = self.guest.take() else {
            return;
        };
        {
            let mut ctx = CallCtx {
                game: Some(self),
                deferred: Some(&mut guest.deferred),
                first_join: None,
            };
            let _ = unsafe {
                (guest.on_death)(
                    guest.isolate_thread,
                    ptr::from_mut(&mut ctx).cast(),
                    conn as i64,
                )
            };
        }
        self.guest = Some(guest);
    }

    /// Returns true if the guest consumed or cancelled the block interaction.
    pub(super) fn guest_use_block(
        &mut self,
        index: usize,
        pos: BlockPos,
        face: glowberry_data::property::Direction,
        hand: Hand,
    ) -> bool {
        if self.guest_mask() & EVENT_USE_BLOCK == 0 {
            return false;
        }
        let Some(guest) = self.guest.take() else {
            return false;
        };
        let conn = self.players[index].conn;
        let dim_id = dim_to_id(self.dimension()) as c_int;
        let face_ord = match face {
            glowberry_data::property::Direction::Down => 0,
            glowberry_data::property::Direction::Up => 1,
            glowberry_data::property::Direction::North => 2,
            glowberry_data::property::Direction::South => 3,
            glowberry_data::property::Direction::West => 4,
            glowberry_data::property::Direction::East => 5,
        };
        let off_hand = c_int::from(hand == Hand::Off);
        let result = {
            let mut ctx = CallCtx {
                game: Some(self),
                deferred: None,
                first_join: None,
            };
            unsafe {
                (guest.on_use_block)(
                    guest.isolate_thread,
                    ptr::from_mut(&mut ctx).cast(),
                    conn as i64,
                    dim_id,
                    pos.x,
                    pos.y,
                    pos.z,
                    face_ord,
                    off_hand,
                )
            }
        };
        self.guest = Some(guest);
        result > 0
    }

    pub(super) fn guest_payload(&mut self, conn: ConnId, channel: &str, data: &[u8]) {
        let Some(guest) = self.guest.take() else {
            return;
        };
        let mut ctx = CallCtx {
            game: Some(self),
            deferred: None,
            first_join: None,
        };
        unsafe {
            (guest.on_payload)(
                guest.isolate_thread,
                ptr::from_mut(&mut ctx).cast(),
                conn as i64,
                channel.as_ptr().cast(),
                channel.len() as c_int,
                data.as_ptr(),
                data.len() as c_int,
            );
        }
        self.guest = Some(guest);
    }

    pub(super) fn guest_break(
        &mut self,
        index: usize,
        pos: BlockPos,
        state: BlockState,
        removed_entity: Option<bool>,
    ) -> bool {
        let Some(mut guest) = self.guest.take() else {
            return true;
        };
        let conn = self.players[index].conn;
        let dim = dim_to_id(self.dimension());
        let mut ctx = CallCtx {
            game: Some(self),
            deferred: Some(&mut guest.deferred),
            first_join: None,
        };
        let result = unsafe {
            (guest.on_break)(
                guest.isolate_thread,
                ptr::from_mut(&mut ctx).cast(),
                conn as i64,
                dim as c_int,
                pos.x,
                pos.y,
                pos.z,
                state.0 as c_int,
                removed_entity.map_or(0, |present| 1 + c_int::from(present)),
            )
        };
        self.guest = Some(guest);
        result > 0
    }

    pub(super) fn guest_execute_command(&mut self, source: usize, level: u8, input: &str) {
        let Some(guest) = self.guest.take() else {
            return;
        };
        let conn = self.players[source].conn;
        {
            let mut ctx = CallCtx {
                game: Some(self),
                deferred: None,
                first_join: None,
            };
            let _ = unsafe {
                (guest.execute_command)(
                    guest.isolate_thread,
                    ptr::from_mut(&mut ctx).cast(),
                    conn as i64,
                    c_int::from(level),
                    input.as_ptr().cast::<c_char>(),
                    input.len() as c_int,
                )
            };
        }
        self.guest = Some(guest);
    }

    pub(super) fn guest_complete_command(
        &mut self,
        source: usize,
        level: u8,
        id: i32,
        input: &str,
    ) {
        let Some(guest) = self.guest.take() else {
            return;
        };
        let conn = self.players[source].conn;
        let json = guest_json(16384, 256 * 1024, |buf| {
            let mut ctx = CallCtx {
                game: Some(self),
                deferred: None,
                first_join: None,
            };
            unsafe {
                (guest.complete_command)(
                    guest.isolate_thread,
                    ptr::from_mut(&mut ctx).cast(),
                    conn as i64,
                    c_int::from(level),
                    input.as_ptr().cast::<c_char>(),
                    input.len() as c_int,
                    buf.as_mut_ptr().cast::<c_char>(),
                    buf.len() as c_int,
                )
            }
        });
        self.guest = Some(guest);

        #[derive(serde::Deserialize)]
        struct CompResp {
            start: i32,
            length: i32,
            matches: Vec<String>,
        }

        let mut start = 0;
        let mut length = 0;
        let mut suggestions = Vec::new();
        if let Some(json) = json
            && let Ok(resp) = serde_json::from_str::<CompResp>(&json)
        {
            start = resp.start;
            length = resp.length;
            suggestions = resp
                .matches
                .into_iter()
                .map(|text| Suggestion {
                    text,
                    tooltip: None,
                })
                .collect();
        }
        if let Some(player) = self.all_players().find(|p| p.conn == conn) {
            player.send(&CommandSuggestions {
                id,
                start,
                length,
                suggestions: &suggestions,
            });
        }
    }
}

#[cfg(test)]
mod tests;
