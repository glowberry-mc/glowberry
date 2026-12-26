//! Shared portal exits, player travel and respawns.
//!
//! A player who has stood in a portal long enough becomes a [`Travel`].
//! Vanilla loads the far side there and then, holding up its tick;
//! Glowberry leaves the player where they are until the chunks around their
//! way out have come in, which takes a few ticks, and a little longer when
//! the Nether has to open first. Then the portal on the far side is found
//! or built and the player changes dimension.

use glowberry_anvil::{RuleValue, gamerules::find_rule, player::RespawnPoint};
use glowberry_data::{block, property::Axis};
use glowberry_protocol::packets::{
    block::{BlockPos, LevelEvent},
    play::GameMode,
};

mod end;
mod entities;
mod gateways;
pub(super) use entities::{Crossing, pane};

use super::{ConnId, Game};
use crate::{
    block::portal,
    world::{Dimension, World, chunk::ChunkPos},
};
use end::touches_end_portal;

/// Ticks before someone who came through a portal, or tried to, can go
/// through one again. Standing in a portal keeps restarting it.
const COOLDOWN: u32 = 10;

/// A player waiting for chunks at their destination.
pub(super) struct Travel {
    conn: ConnId,
    from: Dimension,
    to: Dimension,
    arrival: Arrival,
    /// The corners of the chunks to keep loaded on the far side.
    held: [ChunkPos; 2],
}

#[cfg(test)]
impl Travel {
    /// Only there to keep a chunk loaded.
    pub(super) fn holding(dimension: Dimension, pos: ChunkPos) -> Self {
        Self {
            conn: 0,
            from: dimension,
            to: dimension,
            arrival: Arrival::EndPlatform,
            held: [pos; 2],
        }
    }
}

enum Arrival {
    NetherPortal {
        exit: BlockPos,
        axis: Axis,
        standing: [f64; 3],
    },
    EndPlatform,
    Gateway(gateways::Route),
    Respawn {
        target: SpawnTarget,
        death: bool,
    },
}

enum SpawnTarget {
    Saved(RespawnPoint),
    World(super::respawn::Search),
}

impl Travel {
    /// Whether this travel still needs a chunk of a dimension.
    pub(super) fn holds(&self, dimension: Dimension, pos: ChunkPos) -> bool {
        let [low, high] = self.held;
        dimension == self.to
            && (low.x..=high.x).contains(&pos.x)
            && (low.z..=high.z).contains(&pos.z)
    }
}

pub(super) fn load_exit(
    world: &mut World,
    held: &mut [ChunkPos; 2],
    centre: BlockPos,
    reach: i32,
) -> bool {
    let corner = |reach: i32| ChunkPos {
        x: (centre.x + reach) >> 4,
        z: (centre.z + reach) >> 4,
    };
    *held = [corner(-reach), corner(reach)];
    let [low, high] = *held;
    let mut loaded = true;
    for x in low.x..=high.x {
        for z in low.z..=high.z {
            loaded &= world.chunk(ChunkPos { x, z }).is_some();
        }
    }
    loaded
}

fn scaled_exit(
    [x, y, z]: [f64; 3],
    from: Dimension,
    to: Dimension,
    border: crate::world::border::Border,
) -> BlockPos {
    let scale = from.coordinate_scale() / to.coordinate_scale();
    let [x, z] = border.clamp_column([x * scale, z * scale]);
    BlockPos::new(x, y.floor() as i32, z)
}

impl Game {
    fn rule(&self, id: &str) -> RuleValue {
        let rule = find_rule(id).expect("vanilla gamerule");
        self.world.game_rules().get(rule)
    }

    /// One tick of a player's portal timers: the cooldown runs down, time
    /// in a portal builds up and drains four times as fast outside one.
    pub(super) fn tick_portal(&mut self, index: usize) {
        let world = &self.world;
        let player = &mut self.players[index];
        if player.vitals.is_dead() || player.awaiting_teleport.is_some() {
            return;
        }
        player.portal_cooldown = player.portal_cooldown.saturating_sub(1);
        if player.controls.vehicle != 0 {
            return;
        }
        let body = player.hitbox();
        let low = body.min.map(|n| n.floor() as i32);
        let high = body.max.map(|n| n.floor() as i32);
        let entry = (player.game_mode != GameMode::Spectator)
            .then(|| {
                (low[0]..=high[0])
                    .flat_map(|x| (low[1]..=high[1]).map(move |y| (x, y)))
                    .flat_map(|(x, y)| (low[2]..=high[2]).map(move |z| BlockPos::new(x, y, z)))
                    .find(|&pos| {
                        let state = world.block(pos);
                        if state == block::END_PORTAL {
                            touches_end_portal(pos, &body)
                        } else if state == block::END_GATEWAY {
                            gateways::touches(pos, &body)
                        } else {
                            portal::is_portal(state) && portal::Gate::touches(state, pos, &body)
                        }
                    })
            })
            .flatten();
        let Some(entry) = entry else {
            player.portal_time = player.portal_time.saturating_sub(4);
            return;
        };
        let is_gateway = world.block(entry) == block::END_GATEWAY;
        if is_gateway && !self.wake_gateway(entry, &body) {
            return;
        }
        let world = &self.world;
        let player = &mut self.players[index];
        let is_end_portal = world.block(entry) == block::END_PORTAL;
        // An unseen credits screen opens as soon as the player touches the exit.
        if is_end_portal && world.dimension() == Dimension::End && !player.seen_credits {
            self.enter_end_portal(index);
            return;
        }
        if player.portal_cooldown > 0 {
            player.portal_cooldown = COOLDOWN;
            return;
        }
        if self.travels.iter().any(|travel| travel.conn == player.conn) {
            return;
        }
        if is_end_portal {
            self.enter_end_portal(index);
            return;
        }
        if is_gateway {
            self.enter_gateway(index, entry);
            return;
        }
        let waited = player.portal_time;
        player.portal_time = waited.saturating_add(1);
        let creative = player.game_mode == GameMode::Creative;
        let conn = player.conn;

        let delay = self.rule(if creative {
            "minecraft:players_nether_portal_creative_delay"
        } else {
            "minecraft:players_nether_portal_default_delay"
        });
        let RuleValue::Int(delay) = delay else {
            unreachable!("integer gamerule");
        };
        if i64::from(waited) < i64::from(delay) {
            return;
        }
        let to = match self.dimension() {
            Dimension::Overworld | Dimension::End => Dimension::Nether,
            Dimension::Nether => Dimension::Overworld,
        };
        let allowed = self.rule("minecraft:allow_entering_nether_using_portals");
        if to == Dimension::Nether && allowed == RuleValue::Bool(false) {
            return;
        }
        let Some(gate) = portal::Gate::around(|pos| self.world.block(pos), entry) else {
            return;
        };
        let from = self.dimension();
        let player = &mut self.players[index];
        player.portal_cooldown = COOLDOWN;
        let exit = scaled_exit(player.position, from, to, self.world.border_in(to));
        let here = ChunkPos::of_block(exit);
        // Anything alive comes out in the middle of the portal's depth,
        // however far through they had walked.
        let [across, up, _] = gate.standing(player.position, 0.6, body.max[1] - body.min[1]);
        let standing = [across, up, 0.0];
        self.travels.push(Travel {
            conn,
            from,
            to,
            arrival: Arrival::NetherPortal {
                exit,
                axis: gate.axis,
                standing,
            },
            held: [here, here],
        });
    }

    /// Moves on every player waiting for the far side of a portal.
    pub(super) fn run_travels(&mut self) {
        if self.travels.is_empty() {
            return;
        }
        let mut travels = std::mem::take(&mut self.travels);
        travels.retain_mut(|travel| !self.arrive(travel));
        self.travels = travels;
    }

    /// Takes a traveller through if the far side is loaded. Returns
    /// whether the travel is over, one way or another.
    fn arrive(&mut self, travel: &mut Travel) -> bool {
        let Some(index) = self.locate(travel.conn) else {
            return true;
        };
        let death = matches!(travel.arrival, Arrival::Respawn { death: true, .. });
        if self.dimension() != travel.from || self.players[index].vitals.is_dead() != death {
            // The player may have teleported or died while the chunks loaded.
            return true;
        }
        if let Arrival::Gateway(route) = &mut travel.arrival {
            return self.arrive_by_gateway(index, route, &mut travel.held);
        }
        let Arrival::NetherPortal {
            exit,
            axis,
            standing,
        } = travel.arrival
        else {
            return self.arrive_at_spawn(index, travel);
        };
        let player = &self.players[index];
        let body_height = {
            let body = player.hitbox();
            body.max[1] - body.min[1]
        };
        let (yaw, pitch) = (player.yaw, player.pitch);

        self.enter(travel.to);
        let gate = match self.exit_gate(exit, axis, &mut travel.held) {
            Ok(Some(gate)) => gate,
            Ok(None) => return true,
            Err(()) => return false,
        };
        let position = gate.position(standing, 0.6, body_height);
        let turn = if gate.axis == axis { 0.0 } else { 90.0 };
        let Some(index) = self.locate(travel.conn) else {
            return true;
        };
        self.players[index].portal_cooldown = COOLDOWN;
        let index = self.change_dimension(index, travel.to, position, [yaw + turn, pitch], false);
        let player = &mut self.players[index];
        player.portal_time = 0;
        player.send(&LevelEvent {
            event: LevelEvent::PORTAL_TRAVEL,
            pos: BlockPos::new(0, 0, 0),
            data: 0,
            global: false,
        });
        true
    }

    /// An error means the search still needs chunks. None means no site fits.
    fn exit_gate(
        &mut self,
        exit: BlockPos,
        axis: Axis,
        held: &mut [ChunkPos; 2],
    ) -> Result<Option<portal::Gate>, ()> {
        let radius = if self.dimension() == Dimension::Nether {
            16
        } else {
            128
        };
        // The list covers chunks that aren't loaded; one coming in may
        // change the answer, so ask again once everything is here.
        let found = self.world.nearest_portal(exit, radius);
        let (centre, reach) = match found {
            Some(pos) => (pos, portal::MAX_SIDE),
            None => (exit, portal::BUILD_REACH),
        };
        if !load_exit(&mut self.world, held, centre, reach) {
            return Err(());
        }

        let gate = match found {
            Some(pos) => portal::Gate::around(|pos| self.world.block(pos), pos),
            None => {
                let (bottom, top) = (self.world.min_y(), self.world.max_y());
                let top = top.min(bottom + self.dimension().logical_height() - 1);
                let world = &self.world;
                let surface = |x: i32, z: i32| {
                    let chunk = world.loaded(ChunkPos {
                        x: x >> 4,
                        z: z >> 4,
                    });
                    chunk.map_or(bottom, |chunk| {
                        chunk.height(2, (x & 15) as usize, (z & 15) as usize)
                    })
                };
                let site = portal::site(
                    |pos| world.block(pos),
                    &self.rules,
                    exit,
                    axis,
                    (bottom, top),
                    surface,
                    world.border().columns(),
                );
                site.map(|site| {
                    let mut level = blocks!(self);
                    let gate = portal::raise(&mut level, site, axis);
                    let effects = level.effects;
                    self.apply_effects(effects);
                    gate
                })
            }
        };
        if found.is_some() && gate.is_none() {
            return Err(());
        }
        Ok(gate)
    }
}
