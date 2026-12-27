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
    let hardness = block.data().destroy_speed;
    if hardness < 0.0 {
        return 0.0;
    }
    if hardness == 0.0 {
        return 1.0;
    }

    let tool_data = tool.and_then(ItemId::tool);
    let mut speed = tool_data.map_or(1.0, |t| t.mining_speed(block));

    if speed > 1.0 {
        speed += efficiency;
    }
    if modifiers.haste > 0 {
        speed *= 1.0 + f32::from(modifiers.haste) * 0.2;
    }
    if modifiers.mining_fatigue > 0 {
        let penalty = match modifiers.mining_fatigue {
            1 => 0.3,
            2 => 0.09,
            3 => 0.0027,
            _ => 0.00081,
        };
        speed *= penalty;
    }
    speed *= submerged;
    if !modifiers.on_ground {
        speed /= 5.0;
    }

    let can_harvest =
        !block.needs_harvest_tool() || tool_data.is_some_and(|t| t.can_harvest(block));
    let divisor = if can_harvest { 30.0 } else { 100.0 };
    speed / hardness / divisor
}
