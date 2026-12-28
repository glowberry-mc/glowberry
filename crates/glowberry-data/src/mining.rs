//! Pure survival mining speed calculation matching vanilla.

use crate::{BlockId, ItemId};

/// Status and environment modifiers that affect block breaking speed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MiningModifiers {
    /// Haste (or Conduit Power) level: 0 for none, 1 for Haste I, 2 for Haste II, etc.
    pub haste: u8,
    /// Mining Fatigue level: 0 for none, 1 for Mining Fatigue I, etc.
    pub mining_fatigue: u8,
    /// True when standing on the ground.
    pub on_ground: bool,
}

impl Default for MiningModifiers {
    fn default() -> Self {
        Self {
            haste: 0,
            mining_fatigue: 0,
            on_ground: true,
        }
    }
}

/// Fraction of `block` broken per game tick (20 TPS) using `tool` and `modifiers`.
/// `efficiency` and `submerged` are the player's attribute values.
///
/// Returns `0.0` for unbreakable blocks (negative hardness) and `>= 1.0` for
/// instant breaks (zero hardness or fast enough to finish in one tick).
pub fn destroy_progress_with_attributes(
    block: BlockId,
    tool: Option<ItemId>,
    modifiers: MiningModifiers,
    efficiency: f32,
    submerged: f32,
) -> f32 {
    let tool = tool.and_then(ItemId::tool);
    let speed = tool.map_or(1., |t| t.mining_speed(block));
    let correct = tool.is_some_and(|t| t.can_harvest(block));
    modifiers.progress(block, speed, correct, efficiency, submerged)
}

impl MiningModifiers {
    /// Apply the player's modifiers after resolving the stack's rules for this block.
    pub fn progress(
        self,
        block: BlockId,
        mut speed: f32,
        correct: bool,
        efficiency: f32,
        submerged: f32,
    ) -> f32 {
        let hardness = block.data().destroy_speed;
        if hardness < 0.0 {
            return 0.0;
        }
        if hardness == 0.0 {
            return 1.0;
        }

        if speed > 1.0 {
            speed += efficiency;
        }
        if self.haste > 0 {
            speed *= 1.0 + f32::from(self.haste) * 0.2;
        }
        if self.mining_fatigue > 0 {
            let penalty = match self.mining_fatigue {
                1 => 0.3,
                2 => 0.09,
                3 => 0.0027,
                _ => 0.00081,
            };
            speed *= penalty;
        }
        speed *= submerged;
        if !self.on_ground {
            speed /= 5.0;
        }

        let can_harvest = !block.needs_harvest_tool() || correct;
        let divisor = if can_harvest { 30.0 } else { 100.0 };
        speed / hardness / divisor
    }
}
