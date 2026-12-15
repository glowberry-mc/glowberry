//! Native or embedded entropy for gameplay draws.
pub use glowberry_block_updates::rng::Rng;

pub fn new() -> Rng {
    Rng::seeded(crate::host::entropy().unwrap_or(0x9E37_79B9_7F4A_7C15))
}
