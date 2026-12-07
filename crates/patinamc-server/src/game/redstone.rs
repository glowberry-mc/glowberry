//! The game thread's side of redstone: what blocks can't do alone.

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(super) use tests::trace_effect;

#[cfg(test)]
impl super::Game {
    /// Summons what a layout asks for, as the probe's `summon` does.
    pub(super) fn summon_for_trace(&mut self, _kind: &str, _position: [f64; 3]) {}

    /// The moving piston blocks in a layout's bounds, as the probe lists them.
    pub(super) fn moving_for_trace(
        &self,
        _bounds: &[i32; 4],
        _base: i32,
        _heights: std::ops::RangeInclusive<i32>,
    ) -> Vec<String> {
        Vec::new()
    }

    /// The entities a layout left, as the probe lists them.
    pub(super) fn entities_for_trace(&self, _base: i32) -> Vec<String> {
        Vec::new()
    }

    pub(super) fn discard_entities_for_trace(&mut self) {}
}
