//! Packets, grouped by connection phase.
//!
//! Clientbound packets are structs implementing [`Clientbound`]. Anything can
//! implement it, so the server (and later mods) can add packets without
//! touching this crate. Serverbound packets decode into one enum per phase;
//! packets the server doesn't handle yet decode to an `Other` variant.

pub mod advancements;
pub mod block;
pub mod commands;
pub mod common;
pub mod config;
pub mod entity;
pub mod handshake;
pub mod inventory;
pub mod login;
pub mod play;
pub mod scoreboard;
pub mod status;
pub mod survival;

use bytes::{Bytes, BytesMut};

use crate::codec::WriteExt;

/// A packet the server sends.
pub trait Clientbound {
    /// The packet id for the phase this packet belongs to.
    const ID: i32;

    /// Writes the payload, without the packet id.
    fn write(&self, out: &mut BytesMut);
}

/// Encodes a packet body (id and payload), ready to be framed. Encode once and
/// clone the [`Bytes`] to broadcast the same packet to many players.
pub fn encode<P: Clientbound>(packet: &P) -> Bytes {
    let mut out = BytesMut::new();
    out.put_varint(P::ID);
    packet.write(&mut out);
    out.freeze()
}

/// Splits a received body into its packet id and payload.
pub(crate) fn split_id(body: &[u8]) -> Result<(i32, crate::Reader<'_>), crate::DecodeError> {
    let mut reader = crate::Reader::new(body);
    let id = reader.varint()?;
    if id < 0 {
        return Err(crate::DecodeError::Invalid("negative packet id"));
    }
    Ok((id, reader))
}
