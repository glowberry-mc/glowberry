//! Entities other than players. Owned by the game thread.
//!
//! Following docs/memory.md: each entity type has a pool of plain structs
//! with slots reused through a free list, entities tick in the order they
//! joined the level (a level-wide list, not pool by pool), area lookups go
//! section by section with each section in insertion order, and network ids
//! are handed out once and never reused.

pub mod item;
pub mod orb;
pub mod physics;
pub mod saved;

use std::collections::HashMap;

use patinamc_data::Aabb;
use patinamc_protocol::item::ItemStack;

use crate::{rng::Rng, world::chunk::ChunkPos};
use item::DroppedItem;
use physics::Terrain;

/// A 16 block cube of the world, packed for use as a key.
type SectionKey = u64;

fn section_of(pos: [f64; 3]) -> SectionKey {
    let [x, y, z] = pos.map(|v| (v.floor() as i64) >> 4);
    // 22 bits each for x and z, 20 for y: far beyond the world's limits.
    ((x as u64 & 0x3F_FFFF) << 42) | ((z as u64 & 0x3F_FFFF) << 20) | (y as u64 & 0xF_FFFF)
}

/// Where an entity lives in its pool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot(u32);

#[derive(Default)]
pub struct Entities {
    items: Vec<Option<DroppedItem>>,
    free: Vec<u32>,
    /// Tick order: every live entity, oldest first.
    order: Vec<Slot>,
    /// Each section's entities, oldest first.
    sections: HashMap<SectionKey, Vec<Slot>>,
    /// The section each item is filed under.
    filed: Vec<SectionKey>,
}

impl Entities {
    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn item(&self, slot: Slot) -> &DroppedItem {
        self.items[slot.0 as usize].as_ref().expect("live slot")
    }

    pub fn item_mut(&mut self, slot: Slot) -> &mut DroppedItem {
        self.items[slot.0 as usize].as_mut().expect("live slot")
    }

    /// Every live entity, in tick order.
    pub fn slots(&self) -> impl Iterator<Item = Slot> + '_ {
        self.order.iter().copied()
    }

    pub fn add_item(&mut self, entity: DroppedItem) -> Slot {
        let section = section_of(entity.pos);
        let slot = match self.free.pop() {
            Some(index) => {
                self.items[index as usize] = Some(entity);
                self.filed[index as usize] = section;
                Slot(index)
            }
            None => {
                self.items.push(Some(entity));
                self.filed.push(section);
                Slot(self.items.len() as u32 - 1)
            }
        };
        self.order.push(slot);
        self.sections.entry(section).or_default().push(slot);
        slot
    }

    /// Takes out every entity marked removed and returns their network ids.
    pub fn sweep(&mut self) -> Vec<i32> {
        self.remove_where(|entity| entity.removed)
    }

    /// Removes matching items without disturbing the order of survivors.
    pub fn remove_where(&mut self, mut remove: impl FnMut(&DroppedItem) -> bool) -> Vec<i32> {
        let mut gone = Vec::new();
        let items = &mut self.items;
        let sections = &mut self.sections;
        let filed = &self.filed;
        let free = &mut self.free;
        self.order.retain(|&slot| {
            let index = slot.0 as usize;
            let removed = remove(items[index].as_ref().expect("live slot"));
            if removed {
                if let Some(entity) = items[index].take() {
                    gone.push(entity.id);
                }
                unfile(sections, filed[index], slot);
                free.push(slot.0);
            }
            !removed
        });
        gone
    }

    /// Moves an entity to the section list for where it now is.
    fn refile(&mut self, slot: Slot) {
        let index = slot.0 as usize;
        let section = section_of(self.item(slot).pos);
        if self.filed[index] != section {
            unfile(&mut self.sections, self.filed[index], slot);
            self.sections.entry(section).or_default().push(slot);
            self.filed[index] = section;
        }
    }

    /// Entities whose boxes meet `area`, section by section, each section
    /// oldest first, as vanilla's lookups return them.
    pub fn items_in(&self, area: &Aabb) -> Vec<Slot> {
        let lo = area.min.map(|v| ((v - 2.0).floor() as i64) >> 4);
        let hi = area.max.map(|v| ((v + 2.0).floor() as i64) >> 4);
        let mut found = Vec::new();
        for x in lo[0]..=hi[0] {
            for z in lo[2]..=hi[2] {
                for y in lo[1]..=hi[1] {
                    let key = section_of([x, y, z].map(|c| (c * 16) as f64));
                    let Some(slots) = self.sections.get(&key) else {
                        continue;
                    };
                    for &slot in slots {
                        let entity = self.item(slot);
                        let b = entity.bbox();
                        if !entity.removed
                            && (0..3).all(|i| b.max[i] > area.min[i] && b.min[i] < area.max[i])
                        {
                            found.push(slot);
                        }
                    }
                }
            }
        }
        found
    }

    /// Ticks every entity in tick order. Entities added meanwhile wait for
    /// the next tick, as in vanilla.
    pub fn tick(&mut self, terrain: &dyn Terrain, rng: &mut Rng) {
        let order = self.order.clone();
        for slot in order {
            let item = self.item(slot);
            if item.removed || !terrain.is_loaded(ChunkPos::containing(item.pos[0], item.pos[2])) {
                continue;
            }
            let moved = self.item_mut(slot).tick(terrain, rng);
            self.refile(slot);
            let entity = self.item(slot);
            let rate = if moved { 2 } else { 40 };
            if !entity.removed && entity.ticks.is_multiple_of(rate) && entity.mergeable() {
                self.merge_neighbours(slot);
            }
        }
    }

    /// Merges an item with stacks of the same kind close by.
    fn merge_neighbours(&mut self, slot: Slot) {
        let b = self.item(slot).bbox();
        let area = Aabb {
            min: [b.min[0] - 0.5, b.min[1], b.min[2] - 0.5],
            max: [b.max[0] + 0.5, b.max[1], b.max[2] + 0.5],
        };
        for other in self.items_in(&area) {
            if other == slot || !self.item(other).mergeable() {
                continue;
            }
            self.try_merge(slot, other);
            if self.item(slot).removed {
                break;
            }
        }
    }

    fn try_merge(&mut self, this: Slot, other: Slot) {
        let (a, b) = (self.item(this), self.item(other));
        if a.owner != b.owner || !stacks_merge(&a.stack, &b.stack) {
            return;
        }
        // The smaller stack joins the larger one.
        if b.stack.count() < a.stack.count() {
            self.merge_into(this, other);
        } else {
            self.merge_into(other, this);
        }
    }

    fn merge_into(&mut self, to: Slot, from: Slot) {
        let (from_count, from_delay, from_age) = {
            let from = self.item(from);
            (from.stack.count(), from.pickup_delay, from.age)
        };
        let target = self.item_mut(to);
        let max = i32::from(target.stack.max_stack_size()).min(64);
        let moved = (max - target.stack.count()).min(from_count);
        target.stack = target.stack.with_count(target.stack.count() + moved);
        target.sync.stack_changed = true;
        target.pickup_delay = target.pickup_delay.max(from_delay);
        target.age = target.age.min(from_age);
        let source = self.item_mut(from);
        source.stack = source.stack.with_count(from_count - moved);
        source.sync.stack_changed = true;
        if source.stack.is_empty() {
            source.removed = true;
        }
    }
}

fn unfile(sections: &mut HashMap<SectionKey, Vec<Slot>>, key: SectionKey, slot: Slot) {
    if let Some(slots) = sections.get_mut(&key) {
        slots.retain(|&s| s != slot);
        if slots.is_empty() {
            sections.remove(&key);
        }
    }
}

/// Whether two item stacks can become one: the same item and components,
/// with room for both.
pub fn stacks_merge(a: &ItemStack, b: &ItemStack) -> bool {
    a.count() + b.count() <= i32::from(b.max_stack_size())
        && a.item() == b.item()
        && match (a.patch(), b.patch()) {
            (None, None) => true,
            // Patches are interned, so equal ones share an allocation.
            (Some(a), Some(b)) => std::sync::Arc::ptr_eq(a, b),
            _ => false,
        }
}

#[cfg(test)]
mod tests {
    use patinamc_data::{ItemId, block};

    use super::*;
    use crate::entity::physics::tests::Grid;

    fn stone(count: i32) -> ItemStack {
        ItemStack::new(ItemId::from_name("minecraft:stone").unwrap(), count, None)
    }

    #[test]
    fn nearby_stacks_merge_into_the_bigger_one() {
        let grid = Grid::floor(block::STONE, 63);
        let mut rng = Rng::seeded(5);
        let mut entities = Entities::default();
        let small = entities.add_item(DroppedItem::new(
            1,
            1,
            [0.5, 64.0, 0.5],
            [0.0; 3],
            stone(3),
            &mut rng,
        ));
        let big = entities.add_item(DroppedItem::new(
            2,
            2,
            [0.9, 64.0, 0.5],
            [0.0; 3],
            stone(10),
            &mut rng,
        ));
        // Resting items look for neighbours every 40 ticks.
        for _ in 0..40 {
            entities.tick(&grid, &mut rng);
        }
        assert!(entities.item(small).removed);
        assert_eq!(entities.item(big).stack.count(), 13);
        assert_eq!(entities.sweep(), [1]);
        assert_eq!(entities.len(), 1);
    }

    #[test]
    fn full_stacks_and_different_items_stay_apart() {
        let grid = Grid::floor(block::STONE, 63);
        let mut rng = Rng::seeded(6);
        let mut entities = Entities::default();
        let dirt = ItemStack::new(ItemId::from_name("minecraft:dirt").unwrap(), 1, None);
        entities.add_item(DroppedItem::new(
            1,
            1,
            [0.5, 64.0, 0.5],
            [0.0; 3],
            stone(64),
            &mut rng,
        ));
        entities.add_item(DroppedItem::new(
            2,
            2,
            [0.6, 64.0, 0.5],
            [0.0; 3],
            stone(1),
            &mut rng,
        ));
        entities.add_item(DroppedItem::new(
            3,
            3,
            [0.7, 64.0, 0.5],
            [0.0; 3],
            dirt,
            &mut rng,
        ));
        for _ in 0..80 {
            entities.tick(&grid, &mut rng);
        }
        assert!(entities.sweep().is_empty());
    }
}
