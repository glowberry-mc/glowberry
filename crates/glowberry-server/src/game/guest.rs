//! Minimal opt-in C-ABI host bridge for a Tier 1 native guest isolate.
//!
//! Dormant unless `GLOWBERRY_GUEST_LIB` points to a compiled guest shared
//! library. Names no Minecraft classes or mod identifiers; speaks only
//! Glowberry's domain events (player join, player leave, system messages).

#![allow(unsafe_code)]

use std::{
    collections::HashMap,
    ffi::{CStr, CString, c_char, c_int, c_void},
    ptr,
    time::Instant,
};

use glowberry_protocol::{Text, packets::play};
use tracing::{error, info, warn};
use uuid::Uuid;

use super::{ConnId, Game};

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
    *const c_char,
    c_int,
    *mut c_void,
    *const c_void,
    *const c_void,
    *const c_void,
    *const c_void,
    *const c_void,
) -> c_int;
type GuestJoinFn =
    unsafe extern "C" fn(*mut c_void, *mut c_void, i64, i64, i64, *const c_char, c_int) -> c_int;
type GuestLeaveFn = unsafe extern "C" fn(*mut c_void, *mut c_void, i64) -> c_int;

enum GuestAction {
    BroadcastPlain {
        text: String,
        overlay: bool,
    },
    BroadcastTranslated {
        key: String,
        arg0: String,
        overlay: bool,
    },
    SendPlayerText {
        conn: ConnId,
        text: String,
    },
}

struct CallCtx<'a> {
    known_names: &'a HashMap<Uuid, String>,
    actions: Vec<GuestAction>,
}

unsafe fn slice_str(ptr: *const c_char, len: c_int) -> String {
    if ptr.is_null() || len <= 0 {
        return String::new();
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len as usize) };
    String::from_utf8_lossy(bytes).into_owned()
}

unsafe extern "C" fn cb_log(_ctx: *mut c_void, level: c_int, ptr: *const c_char, len: c_int) {
    let msg = unsafe { slice_str(ptr, len) };
    match level {
        0 => tracing::debug!(target: "glowberry::guest", "{msg}"),
        2 => error!(target: "glowberry::guest", "{msg}"),
        _ => info!(target: "glowberry::guest", "{msg}"),
    }
}

unsafe extern "C" fn cb_broadcast_plain(
    ctx: *mut c_void,
    ptr: *const c_char,
    len: c_int,
    overlay: c_int,
) {
    if ctx.is_null() {
        return;
    }
    let call = unsafe { &mut *ctx.cast::<CallCtx<'_>>() };
    call.actions.push(GuestAction::BroadcastPlain {
        text: unsafe { slice_str(ptr, len) },
        overlay: overlay != 0,
    });
}

unsafe extern "C" fn cb_broadcast_translated(
    ctx: *mut c_void,
    key_ptr: *const c_char,
    key_len: c_int,
    arg_ptr: *const c_char,
    arg_len: c_int,
    overlay: c_int,
) {
    if ctx.is_null() {
        return;
    }
    let call = unsafe { &mut *ctx.cast::<CallCtx<'_>>() };
    call.actions.push(GuestAction::BroadcastTranslated {
        key: unsafe { slice_str(key_ptr, key_len) },
        arg0: unsafe { slice_str(arg_ptr, arg_len) },
        overlay: overlay != 0,
    });
}

unsafe extern "C" fn cb_send_player_text(
    ctx: *mut c_void,
    conn_id: i64,
    ptr: *const c_char,
    len: c_int,
) {
    if ctx.is_null() {
        return;
    }
    let call = unsafe { &mut *ctx.cast::<CallCtx<'_>>() };
    call.actions.push(GuestAction::SendPlayerText {
        conn: conn_id as ConnId,
        text: unsafe { slice_str(ptr, len) },
    });
}

unsafe extern "C" fn cb_lookup_cached_name(
    ctx: *mut c_void,
    uuid_hi: i64,
    uuid_lo: i64,
    out_buf: *mut c_char,
    out_cap: c_int,
) -> c_int {
    if ctx.is_null() || out_buf.is_null() || out_cap <= 0 {
        return 0;
    }
    let call = unsafe { &*ctx.cast::<CallCtx<'_>>() };
    let raw = ((uuid_hi as u64 as u128) << 64) | (uuid_lo as u64 as u128);
    let uuid = Uuid::from_u128(raw);
    let Some(name) = call.known_names.get(&uuid) else {
        return 0;
    };
    let bytes = name.as_bytes();
    let copy_len = bytes.len().min(out_cap as usize);
    unsafe {
        ptr::copy_nonoverlapping(bytes.as_ptr(), out_buf.cast::<u8>(), copy_len);
    }
    copy_len as c_int
}

pub(super) struct Guest {
    _lib: *mut c_void,
    isolate_thread: *mut c_void,
    tear_down: Option<TearDownIsolateFn>,
    on_join: GuestJoinFn,
    on_leave: GuestLeaveFn,
    known_names: HashMap<Uuid, String>,
}

impl Guest {
    #[cfg(unix)]
    pub(super) fn load_from_env() -> Option<Box<Self>> {
        let path = std::env::var("GLOWBERRY_GUEST_LIB").ok()?;
        if path.is_empty() {
            return None;
        }
        let cfg_dir =
            std::env::var("GLOWBERRY_GUEST_CONFIG").unwrap_or_else(|_| "config".to_owned());
        let started = Instant::now();
        let c_path = CString::new(path.as_str()).ok()?;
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
            error!(path, error = %msg, "failed to open native guest library");
            return None;
        }

        let load_sym = |name: &str| -> Option<*mut c_void> {
            let c_name = CString::new(name).ok()?;
            let sym = unsafe { dlsym(lib, c_name.as_ptr()) };
            if sym.is_null() {
                error!(
                    path,
                    symbol = name,
                    "missing symbol in native guest library"
                );
                None
            } else {
                Some(sym)
            }
        };

        let create_iso: CreateIsolateFn =
            unsafe { std::mem::transmute(load_sym("graal_create_isolate")?) };
        let tear_down: Option<TearDownIsolateFn> = unsafe {
            let c_name = CString::new("graal_tear_down_isolate").ok()?;
            let sym = dlsym(lib, c_name.as_ptr());
            if sym.is_null() {
                None
            } else {
                Some(std::mem::transmute::<*mut c_void, TearDownIsolateFn>(sym))
            }
        };
        let init_fn: GuestInitFn = unsafe { std::mem::transmute(load_sym("gb_guest_init")?) };
        let on_join: GuestJoinFn =
            unsafe { std::mem::transmute(load_sym("gb_guest_on_player_join")?) };
        let on_leave: GuestLeaveFn =
            unsafe { std::mem::transmute(load_sym("gb_guest_on_player_leave")?) };

        let mut isolate: *mut c_void = ptr::null_mut();
        let mut thread: *mut c_void = ptr::null_mut();
        let rc = unsafe { create_iso(ptr::null_mut(), &mut isolate, &mut thread) };
        if rc != 0 || thread.is_null() {
            error!(path, rc, "failed to create native guest isolate");
            return None;
        }

        let known_names = HashMap::new();
        let mut call_ctx = CallCtx {
            known_names: &known_names,
            actions: Vec::new(),
        };
        let rc = unsafe {
            init_fn(
                thread,
                cfg_dir.as_ptr().cast::<c_char>(),
                cfg_dir.len() as c_int,
                (&mut call_ctx as *mut CallCtx<'_>).cast::<c_void>(),
                cb_log as *const c_void,
                cb_broadcast_plain as *const c_void,
                cb_broadcast_translated as *const c_void,
                cb_send_player_text as *const c_void,
                cb_lookup_cached_name as *const c_void,
            )
        };
        if rc != 0 {
            error!(path, rc, "native guest init failed");
            return None;
        }
        info!(
            path,
            cfg_dir,
            elapsed_ms = started.elapsed().as_secs_f64() * 1000.0,
            "loaded Tier 1 native guest isolate"
        );
        Some(Box::new(Self {
            _lib: lib,
            isolate_thread: thread,
            tear_down,
            on_join,
            on_leave,
            known_names,
        }))
    }

    #[cfg(not(unix))]
    pub(super) fn load_from_env() -> Option<Box<Self>> {
        None
    }
}

impl Drop for Guest {
    fn drop(&mut self) {
        if let Some(tear_down) = self.tear_down {
            let _ = unsafe { tear_down(self.isolate_thread) };
        }
    }
}

impl Game {
    pub(super) fn guest_player_join(&mut self, conn: ConnId, uuid: Uuid, name: &str) {
        let Some(mut guest) = self.guest.take() else {
            return;
        };
        let raw = uuid.as_u128();
        let hi = (raw >> 64) as u64 as i64;
        let lo = raw as u64 as i64;
        let actions = {
            let mut ctx = CallCtx {
                known_names: &guest.known_names,
                actions: Vec::new(),
            };
            let rc = unsafe {
                (guest.on_join)(
                    guest.isolate_thread,
                    (&mut ctx as *mut CallCtx<'_>).cast::<c_void>(),
                    conn as i64,
                    hi,
                    lo,
                    name.as_ptr().cast::<c_char>(),
                    name.len() as c_int,
                )
            };
            if rc != 0 {
                warn!(conn, rc, "native guest on_player_join returned error");
            }
            ctx.actions
        };
        guest.known_names.insert(uuid, name.to_owned());
        self.guest = Some(guest);
        self.apply_guest_actions(actions);
    }

    pub(super) fn guest_player_leave(&mut self, conn: ConnId) {
        let Some(guest) = self.guest.take() else {
            return;
        };
        let actions = {
            let mut ctx = CallCtx {
                known_names: &guest.known_names,
                actions: Vec::new(),
            };
            let rc = unsafe {
                (guest.on_leave)(
                    guest.isolate_thread,
                    (&mut ctx as *mut CallCtx<'_>).cast::<c_void>(),
                    conn as i64,
                )
            };
            if rc != 0 {
                warn!(conn, rc, "native guest on_player_leave returned error");
            }
            ctx.actions
        };
        self.guest = Some(guest);
        self.apply_guest_actions(actions);
    }

    fn apply_guest_actions(&self, actions: Vec<GuestAction>) {
        for action in actions {
            match action {
                GuestAction::BroadcastPlain { text, overlay } => {
                    info!(target: "glowberry::guest", broadcast = %text, "guest broadcast");
                    self.broadcast(&play::SystemChat {
                        text: &Text::plain(text),
                        overlay,
                    });
                }
                GuestAction::BroadcastTranslated { key, arg0, overlay } => {
                    let mut root = glowberry_nbt::Compound::new();
                    root.insert("translate", key);
                    root.insert("color", "yellow");
                    if !arg0.is_empty() {
                        root.insert("with", glowberry_nbt::Tag::List(vec![arg0.into()].into()));
                    }
                    let message = Text::from_nbt(glowberry_nbt::Tag::Compound(Box::new(root)));
                    self.broadcast(&play::SystemChat {
                        text: &message,
                        overlay,
                    });
                }
                GuestAction::SendPlayerText { conn, text } => {
                    info!(target: "glowberry::guest", conn, pm = %text, "guest private message");
                    if let Some(player) = self.all_players().find(|p| p.conn == conn) {
                        player.send(&play::SystemChat {
                            text: &Text::plain(text),
                            overlay: false,
                        });
                    }
                }
            }
        }
    }
}
