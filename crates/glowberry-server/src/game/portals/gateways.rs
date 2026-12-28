//! Travel through End gateways, for players and everything else. This was
//! written against the recordings of `tools/dragon-probe`.
//!
//! A gateway opened by the dragon's death doesn't know where it leads. The
//! first to use it looks for an island a thousand blocks out and builds the
//! gateway back. That takes chunks nobody has seen, so like other portals it
//! leaves the traveller where they are until the workers have made them.

use glowberry_data::{Aabb, block};
use glowberry_features::{end, random::CarverRandom};
use glowberry_protocol::packets::{block::BlockPos, play::PlayerPosition};

use super::{Arrival, COOLDOWN, Travel, load_exit, pane};
use crate::{
    entity::physics::is_full_block,
    game::{ConnId, Game, commands},
    world::{
        Dimension, World,
        chunk::{Chunk, ChunkPos},
    },
};

/// How far out the search for an island starts, in chunks.
const START: i32 = 64;
/// How many chunks it goes in, and then out.
const STEPS: i32 = 16;
/// How far round an exit there may be ground to land on.
const LANDING: i32 = 5;
/// How far a new gateway stands above the ground it was made for.
const RISE: i32 = 10;
/// The top layer of an island made where there was none.
const ISLAND: i32 = 75;

/// A trip through the gateway at `gate`.
pub(super) struct Route {
    gate: BlockPos,
    search: Search,
}

/// The way to an exit nobody has used yet. Distances are in chunks.
#[derive(Clone, Copy)]
enum Search {
    /// Coming in until there is nothing.
    In(i32),
    /// Going out again until there is something.
    Out { from: i32, to: i32 },
    /// Here is where the other gateway goes.
    Found(BlockPos),
}

impl Route {
    pub(super) fn new(gate: BlockPos) -> Self {
        Self {
            gate,
            search: Search::In(START),
        }
    }

    /// The chunk of the gateway it started from.
    pub(super) fn source(&self) -> ChunkPos {
        ChunkPos::of_block(self.gate)
    }
}

pub(super) fn touches(gate: BlockPos, body: &Aabb) -> bool {
    let shape = pane(block::END_GATEWAY, gate).expect("a gateway has a shape");
    (0..3).all(|axis| {
        body.min[axis] + 1e-5 < shape.max[axis] && body.max[axis] - 1e-5 > shape.min[axis]
    })
}

/// The highest full block near a column but not in it. Bedrock doesn't
/// count, which rules out the gateway itself.
fn ground(world: &World, centre: BlockPos, reach: i32) -> Option<BlockPos> {
    let mut best: Option<BlockPos> = None;
    for x in centre.x - reach..=centre.x + reach {
        for z in centre.z - reach..=centre.z + reach {
            if [x, z] == [centre.x, centre.z] {
                continue;
            }
            let Some(chunk) = world.loaded(ChunkPos::of_block(BlockPos::new(x, 0, z))) else {
                continue;
            };
            let floor = best.map_or(world.min_y(), |best| best.y + 1);
            let top = chunk.height(0, (x & 15) as usize, (z & 15) as usize);
            let found = (floor..top).rev().find(|&y| {
                let state = world.block(BlockPos::new(x, y, z));
                state != block::BEDROCK && is_full_block(state)
            });
            best = found.map(|y| BlockPos::new(x, y, z)).or(best);
        }
    }
    best
}

impl Game {
    /// Something touches a gateway. Returns whether it lets anything in,
    /// which it won't again for a while.
    pub(super) fn wake_gateway(&mut self, gate: BlockPos, body: &Aabb) -> bool {
        let touched = self.world.touch_gateway(gate, body);
        if touched == Some(true) {
            self.announce_gateway(gate);
        }
        // Outside the End an unlinked gateway still rests, but there
        // is no trip to interrupt the visitor's turn.
        touched.is_some()
            && (self.dimension() == Dimension::End
                || self
                    .world
                    .gateway(gate)
                    .is_some_and(|gateway| gateway.exit.is_some()))
    }

    /// Shows the beam of a gateway that has started to rest.
    pub(in crate::game) fn announce_gateway(&mut self, gate: BlockPos) {
        self.edit_blocks(|level| level.queue_block_event(gate, 1, 0));
    }

    pub(super) fn enter_gateway(&mut self, index: usize, gate: BlockPos) {
        let here = self.dimension();
        let conn: ConnId = self.players[index].conn;
        self.travels.push(Travel {
            conn,
            from: here,
            to: here,
            arrival: Arrival::Gateway(Route::new(gate)),
            held: [ChunkPos::of_block(gate); 2],
        });
    }

    /// Returns whether the trip is over.
    pub(super) fn arrive_by_gateway(
        &mut self,
        index: usize,
        route: &mut Route,
        held: &mut [ChunkPos; 2],
    ) -> bool {
        let target = match self.follow_gateway(route, held) {
            Err(()) => return false,
            Ok(None) => return true,
            Ok(Some(target)) => target,
        };
        let player = &mut self.players[index];
        player.portal_cooldown = COOLDOWN;
        player.portal_time = 0;
        let rotation = [player.yaw, player.pitch];
        self.teleport_player_with(
            index,
            target,
            rotation,
            [false, false, false, true, true],
            PlayerPosition::KEEP_VELOCITY | PlayerPosition::TURN_VELOCITY,
        );
        true
    }

    /// Where a gateway lets out, finding its other end first if it has none.
    /// An error means that still needs chunks. None means it leads nowhere.
    pub(super) fn follow_gateway(
        &mut self,
        route: &mut Route,
        held: &mut [ChunkPos; 2],
    ) -> Result<Option<[f64; 3]>, ()> {
        let Some(gateway) = self.world.gateway(route.gate) else {
            return Ok(None);
        };
        let (exit, exact) = (gateway.exit, gateway.exact);
        let exit = match exit {
            Some(exit) => exit,
            None if self.dimension() == Dimension::End => self.far_gateway(route, held)?,
            None => return Ok(None),
        };
        let (x, z) = (f64::from(exit.x) + 0.5, f64::from(exit.z) + 0.5);
        if !load_exit(&mut self.world, held, exit, if exact { 0 } else { LANDING }) {
            return Err(());
        }
        if exact {
            return Ok(Some([x, f64::from(exit.y), z]));
        }
        Ok(Some(match ground(&self.world, exit, LANDING) {
            Some(at) => [at.x, at.y + 1, at.z].map(f64::from),
            None => [exit.x, exit.y + 3, exit.z].map(f64::from),
        })
        .map(|[x, y, z]| [x + 0.5, y, z + 0.5]))
    }

    /// Looks outwards from a gateway for an island, makes one if there is
    /// none, and puts the gateway back on it.
    fn far_gateway(&mut self, route: &mut Route, held: &mut [ChunkPos; 2]) -> Result<BlockPos, ()> {
        let gate = route.gate;
        let [x, z] = [gate.x, gate.z].map(f64::from);
        let far = x.hypot(z);
        let point = |chunks: i32| {
            let scale = if far > 0. {
                f64::from(chunks * 16) / far
            } else {
                0.
            };
            [x * scale, z * scale]
        };
        let exit = loop {
            let distance = match route.search {
                Search::Found(exit) => break exit,
                Search::In(distance) => distance,
                Search::Out { to, .. } => to,
            };
            let [x, z] = point(distance);
            let at = BlockPos::new(x.floor() as i32, 0, z.floor() as i32);
            if !load_exit(&mut self.world, held, at, 0) {
                return Err(());
            }
            let chunk = ChunkPos::of_block(at);
            let bare = self.world.loaded(chunk).is_none_or(Chunk::is_bare);
            match route.search {
                Search::In(d) if !bare && d > START - STEPS => {
                    route.search = Search::In(d - 1);
                    continue;
                }
                Search::In(from) => {
                    route.search = Search::Out { from, to: from };
                    continue;
                }
                Search::Out { from, to } if bare && to < from + STEPS => {
                    route.search = Search::Out { from, to: to + 1 };
                    continue;
                }
                _ => {}
            }
            let corner = BlockPos::new(chunk.x * 16 + 15, 0, chunk.z * 16 + 15);
            if !load_exit(&mut self.world, held, corner, 16) {
                return Err(());
            }
            if bare {
                let centre = BlockPos::new(x.round() as i32, ISLAND, z.round() as i32);
                let mut random = CarverRandom::new(centre.packed());
                commands::draw(self, false, |canvas, _| {
                    end::island(canvas, &mut random, [centre.x, centre.y, centre.z])
                });
            }
            let at = ground(&self.world, corner, 16)
                .unwrap_or(BlockPos::new(corner.x, ISLAND, corner.z));
            route.search = Search::Found(BlockPos::new(at.x, at.y + RISE, at.z));
        };
        if !load_exit(&mut self.world, held, exit, LANDING) {
            return Err(());
        }
        commands::draw(self, false, |canvas, _| {
            end::gateway(
                canvas,
                [exit.x, exit.y, exit.z],
                Some([gate.x, gate.y, gate.z]),
                false,
            )
        });
        self.world.lead_gateway(gate, exit);
        Ok(exit)
    }
}

#[cfg(test)]
mod tests;
