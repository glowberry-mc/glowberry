//! Guest API for core WebAssembly plugins. Build for `wasm32-unknown-unknown`.

pub const ABI_VERSION: i32 = 1;
pub const MAX_TEXT_BYTES: usize = 1024;

#[cfg(target_arch = "wasm32")]
mod guest;
#[cfg(target_arch = "wasm32")]
pub use guest::*;
