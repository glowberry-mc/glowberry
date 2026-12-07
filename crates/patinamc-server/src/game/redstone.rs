//! The game thread's side of redstone: what blocks can't do alone.

#[cfg(test)]
mod tests;

use patinamc_data::property::Direction;
use patinamc_protocol::{item::ItemStack, packets::block::BlockPos};

use super::projectiles::Shot;
use crate::{
    block::{BlockWorld, DirectionExt, Dispense, advance_moving_block, dispense_slot, redstone},
    entity::{arrow::Pickup, projectile},
};

#[cfg(test)]
pub(super) use tests::trace_effect;

impl super::Game {
    /// Tells the comparators beside each container whose contents changed.
    pub(super) fn notify_container_changes(&mut self) {
        if self.world.container_changes.is_empty() {
            return;
        }
        let mut changed = std::mem::take(&mut self.world.container_changes);
        let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
        for pos in changed.drain(..) {
            redstone::notify_comparators(&mut level, pos);
        }
        let effects = level.effects;
        self.world.container_changes = changed;
        self.apply_effects(effects);
    }

    /// Sends what a dispenser or dropper let go of on its way.
    pub(super) fn dispense(&mut self, pos: BlockPos, facing: Direction, item: Dispense) {
        let step = facing.step().map(f64::from);
        let mut position = dispense_slot(pos, facing);
        match item {
            Dispense::Drop(stack) => {
                position[1] -= if facing.is_horizontal() {
                    0.15625
                } else {
                    0.125
                };
                let speed = self.rng.next_f64() * 0.1 + 0.2;
                let rng = &mut self.rng;
                let mut spread =
                    |centre: f64| centre + 0.103365 * (rng.next_f64() - rng.next_f64());
                let velocity = [
                    spread(step[0] * speed),
                    spread(0.2),
                    spread(step[2] * speed),
                ];
                self.spawn_item(position, velocity, stack, 0, None);
            }
            Dispense::Shoot(ammunition) => self.launch_projectile(
                &projectile::ARROW,
                Shot {
                    owner: (0, 0),
                    position,
                    direction: [step[0], step[1] + 0.1, step[2]],
                    inherited: [0.0; 3],
                    speed: 1.1,
                    spread: 6.0,
                    base_damage: 2.0,
                    critical: false,
                    pickup: Pickup::Allowed,
                    ammunition,
                    weapon: ItemStack::EMPTY,
                },
            ),
        }
    }

    /// Carries every block a piston is moving half a block on, or sets it
    /// down, in the order the blocks set off.
    pub(super) fn tick_moving_blocks(&mut self) {
        if self.world.moving_blocks.is_empty() {
            return;
        }
        let mut moving = std::mem::take(&mut self.world.moving_blocks);
        let now = self.world.game_time() as u32;
        let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
        moving.retain(|&pos| {
            // A second entry for a block that already moved this tick is stale.
            if level
                .moving_block(pos)
                .is_none_or(|block| block.ticked == now)
            {
                return false;
            }
            advance_moving_block(&mut level, pos);
            level.moving_block(pos).is_some()
        });
        let effects = level.effects;
        moving.append(&mut self.world.moving_blocks);
        self.world.moving_blocks = moving;
        self.apply_effects(effects);
    }
}

#[cfg(test)]
impl super::Game {
    /// Summons what a layout asks for, as the probe's `summon` does.
    pub(super) fn summon_for_trace(&mut self, _kind: &str, _position: [f64; 3]) {}

    /// The moving piston blocks in a layout's bounds, as the probe lists them.
    pub(super) fn moving_for_trace(
        &self,
        &[min_x, min_z, max_x, max_z]: &[i32; 4],
        base: i32,
        heights: std::ops::RangeInclusive<i32>,
    ) -> Vec<String> {
        let mut found: Vec<_> = self
            .world
            .moving_blocks
            .iter()
            .filter(|pos| {
                (min_x..=max_x).contains(&pos.x)
                    && (min_z..=max_z).contains(&pos.z)
                    && heights.contains(&(pos.y - base))
            })
            .filter_map(|&pos| Some((pos, self.world.moving_block(pos)?)))
            .collect();
        found.sort_by_key(|(pos, _)| (pos.y, pos.z, pos.x));
        found.dedup_by_key(|(pos, _)| *pos);
        found
            .into_iter()
            .map(|(pos, moving)| {
                format!(
                    "m {},{},{} {} {} {} {} {:?}",
                    pos.x,
                    pos.y - base,
                    pos.z,
                    moving.state.id(),
                    format!("{:?}", moving.facing).to_lowercase(),
                    moving.extending,
                    moving.source,
                    f32::from(moving.steps) / 2.0,
                )
            })
            .collect()
    }

    /// The entities a layout left, as the probe lists them.
    pub(super) fn entities_for_trace(&mut self, base: i32) -> Vec<String> {
        use crate::entity::saved::StoredEntity;
        let slots: Vec<_> = self.entities.all_slots().collect();
        let mut lines: Vec<String> = slots
            .into_iter()
            .filter_map(|slot| self.entities.snapshot(slot))
            .filter_map(|entity| {
                let place =
                    |pos: [f64; 3]| format!("{} {} {}", pos[0], pos[1] - f64::from(base), pos[2]);
                Some(match entity {
                    StoredEntity::Item(item) => format!(
                        "n item {} {}x{}",
                        place(item.pos),
                        item.stack.item().name().trim_start_matches("minecraft:"),
                        item.stack.count()
                    ),
                    StoredEntity::Arrow(arrow) => format!("n arrow {}", place(arrow.pos)),
                    StoredEntity::Tnt(tnt) => {
                        format!("n tnt {} fuse={}", place(tnt.pos), tnt.fuse)
                    }
                    StoredEntity::FallingBlock(block) => format!(
                        "n falling_block {} state={}",
                        place(block.pos),
                        block.state.id()
                    ),
                    _ => return None,
                })
            })
            .collect();
        lines.sort();
        lines
    }

    pub(super) fn discard_entities_for_trace(&mut self) {
        self.entities.remove_where(|_, _| true);
    }
}
