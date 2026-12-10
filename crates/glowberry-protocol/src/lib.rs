//! The Minecraft Java Edition wire format: framing and compression, the
//! primitive encodings, network NBT, text components and packets.
//!
//! Packets that the server sends implement [`Clientbound`]. Packets it receives
//! decode into one enum per connection phase. Packet ids come from
//! `glowberry_data::packets`, so a version bump moves them automatically.

pub mod codec;
pub mod frame;
pub mod item;
pub mod nbt;
pub mod packets;
pub mod text;

pub use codec::{DecodeError, Reader, WriteExt};
pub use packets::{Clientbound, encode};
pub use text::Text;
