#[allow(unsafe_code)]
mod ffi {
    #[link(wasm_import_module = "glowberry")]
    unsafe extern "C" {
        pub fn register_command(name: *const u8, len: usize, level: u32, handler: i32) -> i32;
        pub fn client_update(
            player: i32,
            kind: i32,
            key: *const u8,
            key_len: usize,
            value: *const u8,
            value_len: usize,
        ) -> i32;
        pub fn random_f64() -> f64;
        pub fn teleport(player: i32, x: f64, y: f64, z: f64, feedback: i32) -> i32;
        pub fn send_message(player: i32, text: *const u8, len: usize) -> i32;
    }
}

#[derive(Clone, Copy)]
pub struct Player(i32);

impl Player {
    #[doc(hidden)]
    pub fn from_raw(id: i32) -> Self {
        Self(id)
    }

    /// Queues an absolute teleport, preserving the player's facing.
    #[allow(unsafe_code)]
    pub fn teleport(self, [x, y, z]: [f64; 3], feedback: bool) -> bool {
        // The host validates the player id and coordinates.
        unsafe { ffi::teleport(self.0, x, y, z, feedback.into()) == 0 }
    }

    /// Queues a plain system message to the player.
    #[allow(unsafe_code)]
    pub fn send_message(self, text: &str) -> bool {
        // The guest string stays live for the synchronous call.
        unsafe { ffi::send_message(self.0, text.as_ptr(), text.len()) == 0 }
    }
}

#[repr(i32)]
pub enum Chat {
    Continue = 0,
    Cancel = 1,
}

/// Registers a literal command from `init`. The handler receives the supplied number.
#[allow(unsafe_code)]
pub fn register_command(name: &str, level: u8, handler: i32) -> bool {
    // The guest string stays live for the synchronous call.
    unsafe { ffi::register_command(name.as_ptr(), name.len(), level.into(), handler) == 0 }
}

/// Returns a uniform sample in [0, 1) from this plugin's random source.
#[allow(unsafe_code)]
pub fn random_f64() -> f64 {
    // This import takes no guest pointers.
    unsafe { ffi::random_f64() }
}

#[doc(hidden)]
pub mod chat_buffer {
    use crate::MAX_TEXT_BYTES;

    // The host writes this buffer between two synchronous calls on one thread.
    static mut BUFFER: [u8; MAX_TEXT_BYTES] = [0; MAX_TEXT_BYTES];

    pub fn pointer(len: usize) -> *mut u8 {
        if len > MAX_TEXT_BYTES {
            return std::ptr::null_mut();
        }
        (&raw mut BUFFER).cast()
    }

    #[allow(unsafe_code)]
    pub fn receive(
        player: super::Player,
        ptr: *mut u8,
        len: usize,
        handler: fn(super::Player, &str) -> super::Chat,
    ) -> super::Chat {
        let buffer = pointer(len);
        if buffer.is_null() || ptr != buffer {
            return super::Chat::Continue;
        }
        // This is our initialised buffer, and no host writes it during a handler.
        let bytes = unsafe { std::slice::from_raw_parts(buffer, len) };
        match std::str::from_utf8(bytes) {
            Ok(text) => handler(player, text),
            Err(_) => super::Chat::Continue,
        }
    }
}

/// Exports a plugin's ABI version and its supplied handlers.
///
/// Each entry is optional. `init` takes no arguments. `command` takes a
/// `Player` and an `i32` handler number. `chat` takes a `Player` and a
/// `&str`, and returns `Chat`.
#[macro_export]
macro_rules! plugin {
    ($($event:ident = $handler:path),* $(,)?) => {
        #[allow(unsafe_code)]
        #[unsafe(no_mangle)]
        extern "C" fn glowberry_abi() -> i32 {
            $crate::ABI_VERSION
        }

        $($crate::plugin!(@export $event $handler);)*
    };
    (@export init $handler:path) => {
        #[allow(unsafe_code)]
        #[unsafe(no_mangle)]
        extern "C" fn glowberry_init() {
            $handler();
        }
    };
    (@export command $handler:path) => {
        #[allow(unsafe_code)]
        #[unsafe(no_mangle)]
        extern "C" fn glowberry_command(player: i32, handler: i32) {
            $handler($crate::Player::from_raw(player), handler);
        }
    };
    (@export client $handler:path) => {
        #[allow(unsafe_code)]
        #[unsafe(no_mangle)]
        extern "C" fn glowberry_client_buffer() -> *mut u8 { $crate::client_buffer::pointer() }

        #[allow(unsafe_code)]
        #[unsafe(no_mangle)]
        extern "C" fn on_client(player:i32,kind:u32,key:usize,len:usize) {
            $crate::client_buffer::receive(player,kind,key,len,$handler);
        }
    };
    (@export chat $handler:path) => {
        #[allow(unsafe_code)]
        #[unsafe(no_mangle)]
        extern "C" fn glowberry_buffer(len: usize) -> *mut u8 {
            $crate::chat_buffer::pointer(len)
        }

        #[allow(unsafe_code)]
        #[unsafe(no_mangle)]
        extern "C" fn on_chat(player: i32, ptr: *mut u8, len: usize) -> i32 {
            $crate::chat_buffer::receive($crate::Player::from_raw(player), ptr, len, $handler) as i32
        }
    };
}

/// A pack result is the protocol status (0 to 7). A missing cookie is
/// distinct from a stored cookie with an empty value.
pub enum ClientReply<'a> {
    Pack {
        id: [u8; 16],
        status: u8,
    },
    Cookie {
        key: &'a str,
        value: Option<&'a [u8]>,
    },
}

impl Player {
    #[allow(unsafe_code)]
    fn update(self, kind: i32, key: &[u8], value: &[u8]) -> bool {
        unsafe {
            ffi::client_update(
                self.0,
                kind,
                key.as_ptr(),
                key.len(),
                value.as_ptr(),
                value.len(),
            ) == 0
        }
    }

    pub fn push_pack(
        self,
        id: [u8; 16],
        url: &str,
        hash: &str,
        required: bool,
        prompt: Option<&str>,
    ) -> bool {
        if url.contains('\0') || hash.contains('\0') {
            return false;
        }
        let mut data = format!("{url}\0{hash}");
        if let Some(text) = prompt {
            data.push('\0');
            data.push_str(text);
        }
        self.update(i32::from(required), &id, data.as_bytes())
    }

    pub fn remove_pack(self, id: Option<[u8; 16]>) -> bool {
        self.update(2, id.as_ref().map_or(&[], |v| &v[..]), &[])
    }

    pub fn store_cookie(self, key: &str, value: &[u8]) -> bool {
        self.update(3, key.as_bytes(), value)
    }

    pub fn request_cookie(self, key: &str) -> bool {
        self.update(4, key.as_bytes(), &[])
    }

    pub fn report_details(self, entries: &[(&str, &str)]) -> bool {
        let mut data = Vec::new();
        for &(key, value) in entries {
            for part in [key, value] {
                if part.contains('\0') {
                    return false;
                }
                data.extend_from_slice(part.as_bytes());
                data.push(0);
            }
        }
        self.update(5, &[], &data)
    }

    /// Further client updates in this callback run before returning to play.
    pub fn reconfigure(self) -> bool {
        self.update(6, &[], &[])
    }
}

#[doc(hidden)]
pub mod client_buffer {
    use super::{ClientReply, Player};
    static mut BUFFER: [u8; 5376] = [0; 5376];

    pub fn pointer() -> *mut u8 {
        (&raw mut BUFFER).cast()
    }

    #[allow(unsafe_code)]
    pub fn receive(
        player: i32,
        kind: u32,
        key: usize,
        len: usize,
        handler: fn(Player, ClientReply<'_>),
    ) {
        if key > len || len > 5376 {
            return;
        }
        // The host filled this buffer synchronously. Writes from a handler
        // are queued, so it cannot re-enter the guest while it is borrowed.
        let (key, value) = unsafe { std::slice::from_raw_parts(pointer(), len) }.split_at(key);
        let reply = match kind {
            0..=7 if key.len() == 16 => ClientReply::Pack {
                id: key.try_into().unwrap(),
                status: kind as u8,
            },
            8 | 9 => {
                let Ok(key) = std::str::from_utf8(key) else {
                    return;
                };
                ClientReply::Cookie {
                    key,
                    value: (kind == 9).then_some(value),
                }
            }
            _ => return,
        };
        handler(Player::from_raw(player), reply);
    }
}
