//! Pure survival mining speed and break time calculation matching vanilla.

use crate::{BlockId, ItemId};

/// Status and environment modifiers that affect block breaking speed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MiningModifiers {
    /// Efficiency enchantment level on the held tool (0 for none).
    pub efficiency: u8,
    /// Haste (or Conduit Power) level: 0 for none, 1 for Haste I, 2 for Haste II, etc.
    pub haste: u8,
    /// Mining Fatigue level: 0 for none, 1 for Mining Fatigue I, etc.
    pub mining_fatigue: u8,
    /// True when submerged in water without Aqua Affinity.
    pub in_water: bool,
    /// True when standing on the ground.
    pub on_ground: bool,
}

impl Default for MiningModifiers {
    fn default() -> Self {
        Self {
            efficiency: 0,
            haste: 0,
            mining_fatigue: 0,
            in_water: false,
            on_ground: true,
        }
    }
}

/// Fraction of `block` broken per game tick (20 TPS) using `tool` and `modifiers`.
///
/// Returns `0.0` for unbreakable blocks (negative hardness) and `>= 1.0` for
/// instant breaks (zero hardness or fast enough to finish in one tick).
pub fn destroy_progress_per_tick(
    block: BlockId,
    tool: Option<ItemId>,
    modifiers: MiningModifiers,
) -> f32 {
    let level = f32::from(modifiers.efficiency);
    let efficiency = if level > 0.0 {
        level * level + 1.0
    } else {
        0.0
    };
    let submerged = if modifiers.in_water { 0.2 } else { 1.0 };
    destroy_progress_with_attributes(block, tool, modifiers, efficiency, submerged)
}

/// Uses the actual attribute values when a stack supplies generated enchantment effects.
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

/// Number of game ticks (20 TPS) required to break `block` in survival mode.
///
/// Returns `None` for unbreakable blocks (such as bedrock) and `Some(0)` when
/// the block breaks instantaneously on the start-destroy tick.
pub fn mining_time_ticks(
    block: BlockId,
    tool: Option<ItemId>,
    modifiers: MiningModifiers,
) -> Option<u32> {
    let progress = destroy_progress_per_tick(block, tool, modifiers);
    if progress <= 0.0 {
        None
    } else if progress >= 1.0 {
        Some(0)
    } else {
        Some((1.0 / progress).ceil() as u32)
    }
}
