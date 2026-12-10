#[allow(unsafe_code)]
mod ffi {
    #[link(wasm_import_module = "glowberry")]
    unsafe extern "C" {
        pub fn register_command(name: *const u8, len: usize, level: u32, handler: i32) -> i32;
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
