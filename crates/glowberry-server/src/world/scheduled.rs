//! The server owns the chunks and their save barriers.
use super::{World, chunk::ChunkPos};
#[cfg(test)]
pub use glowberry_block_updates::scheduled::BlockEvent;
pub use glowberry_block_updates::scheduled::{BlockEvents, ChunkTicks, Kind, TickRun, TickStorage};
#[cfg(test)]
use glowberry_protocol::packets::block::BlockPos;

impl TickStorage for World {
    fn tick_chunk_loaded(&self, at: ChunkPos) -> bool {
        self.chunks.contains_key(&at)
    }
    fn ticks(&self, at: ChunkPos) -> Option<&ChunkTicks> {
        self.chunks.get(&at)?.ticks.as_deref()
    }
    fn edit_ticks(&mut self, at: ChunkPos) -> &mut Option<Box<ChunkTicks>> {
        let chunk = self.chunks.get_mut(&at).expect("indexed chunk");
        chunk.dirty = true;
        &mut chunk.ticks
    }
    fn ticking(&self) -> &std::collections::HashSet<ChunkPos> {
        &self.ticking
    }
    fn ticking_mut(&mut self) -> &mut std::collections::HashSet<ChunkPos> {
        &mut self.ticking
    }
    // A flow search can reach one chunk beyond the ticking chunk.
    fn ready(&self, at: ChunkPos) -> bool {
        !self.forced.still(at)
            && (-1..=1).all(|dz| {
                (-1..=1).all(|dx| {
                    self.chunks.contains_key(&ChunkPos {
                        x: at.x + dx,
                        z: at.z + dz,
                    })
                })
            })
    }
    fn events_wait(&self, at: ChunkPos) -> bool {
        self.forced.still(at)
    }
    fn next_order(&mut self) -> i64 {
        let order = self.next_tick_order;
        self.next_tick_order += 1;
        order
    }
    fn game_time(&self) -> i64 {
        self.time
    }
    fn run(&self) -> &TickRun {
        &self.tick_run
    }
    fn run_mut(&mut self) -> &mut TickRun {
        &mut self.tick_run
    }
    fn events(&mut self) -> &mut BlockEvents {
        &mut self.block_events
    }
    #[cfg(test)]
    fn trace_event(&mut self, event: BlockEvent) {
        if let Some(trace) = &mut self.trace {
            trace.push(super::Traced::Event(event))
        }
    }
    #[cfg(test)]
    fn trace_tick(&mut self, pos: BlockPos, id: u16, delay: u32, priority: i8) {
        if let Some(trace) = &mut self.trace {
            trace.push(super::Traced::Scheduled(pos, id, delay, priority))
        }
    }
}
#[cfg(test)]
mod tests {
    mod random;

    use glowberry_data::block;

    use super::super::chunk::Chunk;
    use super::*;
    use crate::world::{storage, tests::scratch_world};
    use glowberry_nbt::{Compound, Tag};

    fn saved_tick(name: &str, pos: BlockPos, delay: i32, priority: i32) -> Tag {
        Compound::new()
            .with("i", name)
            .with("x", pos.x)
            .with("y", pos.y)
            .with("z", pos.z)
            .with("t", delay)
            .with("p", priority)
            .into()
    }

    #[test]
    fn vanilla_tick_delays_and_priority_survive_the_write_queue() {
        scratch_world("scheduled-save", |world| {
            let at = ChunkPos { x: 0, z: 0 };
            let stone = block::STONE.block();
            let water = block::WATER.data().fluid.kind().0;
            let west = BlockPos::new(4, 0, 4);
            let centre = BlockPos::new(5, 0, 4);
            let east = BlockPos::new(6, 0, 4);
            let mut data = storage::save(at, &Chunk::empty(), 80);
            data.extra.insert(
                "block_ticks",
                Tag::list(vec![
                    saved_tick(stone.name(), west, 8, 0),
                    saved_tick(stone.name(), centre, 8, -2),
                ]),
            );
            data.extra.insert(
                "fluid_ticks",
                Tag::list(vec![
                    saved_tick("minecraft:water", east, 12, 0),
                    saved_tick("mod:custom_fluid", centre, 7, 0),
                ]),
            );

            let mut chunk = storage::load(data, glowberry_light::Height::OVERWORLD).unwrap();
            chunk.ticks.as_mut().unwrap().activate(100);
            world.time = 105;
            world.chunks.insert(at, Box::new(chunk));
            world.ticking.insert(at);

            // A duplicate request leaves the earlier request and its priority alone.
            world.schedule_block_tick(centre, stone, 0);
            assert!(world.due_ticks(Kind::Block).is_empty());

            let queued = world.chunks.get_mut(&at).unwrap();
            let nbt = storage::save(at, queued, 105);
            assert_eq!(
                nbt.extra.list("block_ticks").unwrap(),
                &[
                    saved_tick(stone.name(), west, 3, 0),
                    saved_tick(stone.name(), centre, 3, -2),
                ]
            );
            assert_eq!(
                nbt.extra.list("fluid_ticks").unwrap(),
                &[
                    saved_tick("mod:custom_fluid", centre, 7, 0),
                    saved_tick("minecraft:water", east, 7, 0),
                ]
            );

            // The same chunk can be requested before it reaches the region file.
            let pending = queued.ticks.as_mut().unwrap();
            pending.freeze_at(105);
            pending.activate(200);
            world.time = 202;
            assert!(world.due_ticks(Kind::Block).is_empty());
            world.time = 203;
            assert_eq!(
                world.due_ticks(Kind::Block),
                [(centre, stone.0), (west, stone.0)]
            );
            assert!(world.due_ticks(Kind::Fluid).is_empty());
            world.time = 207;
            assert_eq!(world.due_ticks(Kind::Fluid), [(east, water)]);
            assert!(world.chunks[&at].ticks.is_none());
        });
    }
}
