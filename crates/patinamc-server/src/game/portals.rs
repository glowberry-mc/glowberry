//! Players going through nether portals.
//!
//! A player who has stood in a portal long enough becomes a [`Travel`].
//! Vanilla loads the far side there and then, holding up its tick;
//! PatinaMC leaves the player where they are until the chunks around their
//! way out have come in, which takes a few ticks, and a little longer when
//! the Nether has to open first. Then the portal on the far side is found
//! or built and the player changes dimension.

use patinamc_anvil::{RuleValue, gamerules::find_rule};
use patinamc_data::property::Axis;
use patinamc_protocol::packets::{
    block::{BlockPos, LevelEvent},
    play::GameMode,
};

use super::{ConnId, Game};
use crate::{
    block::{BlockWorld, portal},
    world::{Dimension, chunk::ChunkPos},
};

/// Ticks before someone who came through a portal, or tried to, can go
/// through one again. Standing in a portal keeps restarting it.
const COOLDOWN: u32 = 10;

/// Vanilla's world border sits this far out, and no portal goes beyond it.
const BORDER: f64 = 29_999_984.0;

/// A player waiting for the far side of a portal.
pub(super) struct Travel {
    conn: ConnId,
    to: Dimension,
    /// Where their position lands in the other dimension. The portal
    /// nearest to it is their way out.
    exit: BlockPos,
    /// The axis of the portal they went into, which a new one copies.
    axis: Axis,
    /// Where they stood in it: see [`portal::Gate::standing`].
    standing: [f64; 3],
    /// The corners of the chunks to keep loaded on the far side.
    held: [ChunkPos; 2],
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
        player.portal_cooldown = player.portal_cooldown.saturating_sub(1);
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
                        portal::is_portal(state) && portal::Gate::touches(state, pos, &body)
                    })
            })
            .flatten();
        let Some(entry) = entry else {
            player.portal_time = player.portal_time.saturating_sub(4);
            return;
        };
        if player.portal_cooldown > 0 {
            player.portal_cooldown = COOLDOWN;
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
        if i64::from(waited) < i64::from(delay) || self.travels.iter().any(|t| t.conn == conn) {
            return;
        }
        let to = match self.dimension() {
            Dimension::Overworld => Dimension::Nether,
            Dimension::Nether => Dimension::Overworld,
        };
        let allowed = self.rule("minecraft:allow_entering_nether_using_portals");
        if to == Dimension::Nether && allowed == RuleValue::Bool(false) {
            return;
        }
        let Some(gate) = portal::Gate::around(|pos| self.world.block(pos), entry) else {
            return;
        };
        let player = &mut self.players[index];
        player.portal_cooldown = COOLDOWN;
        let [x, y, z] = player.position;
        let scale = self.world.dimension().coordinate_scale() / to.coordinate_scale();
        let scaled = |n: f64| (n * scale).clamp(-BORDER, BORDER - 1.0).floor() as i32;
        let exit = BlockPos::new(scaled(x), y.floor() as i32, scaled(z));
        let here = ChunkPos::of_block(exit);
        // Anything alive comes out in the middle of the portal's depth,
        // however far through they had walked.
        let [across, up, _] = gate.standing(player.position, body.max[1] - body.min[1]);
        let standing = [across, up, 0.0];
        tracing::debug!(player = %player.name, to = to.id(), ?exit, "entering a portal");
        self.travels.push(Travel {
            conn,
            to,
            exit,
            axis: gate.axis,
            standing,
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
        if self.dimension() == travel.to {
            // A command took them there first.
            return true;
        }
        let player = &self.players[index];
        let body_height = {
            let body = player.hitbox();
            body.max[1] - body.min[1]
        };
        let (yaw, pitch) = (player.yaw, player.pitch);

        self.enter(travel.to);
        let radius = match travel.to {
            Dimension::Nether => 16,
            Dimension::Overworld => 128,
        };
        // The list covers chunks that aren't loaded; one coming in may
        // change the answer, so ask again once everything is here.
        let found = self.world.nearest_portal(travel.exit, radius);
        let (centre, reach) = match found {
            Some(pos) => (pos, portal::MAX_SIDE),
            None => (travel.exit, portal::BUILD_REACH),
        };
        let corner = |reach: i32| ChunkPos {
            x: (centre.x + reach) >> 4,
            z: (centre.z + reach) >> 4,
        };
        travel.held = [corner(-reach), corner(reach)];
        let [low, high] = travel.held;
        let mut loaded = true;
        for x in low.x..=high.x {
            for z in low.z..=high.z {
                loaded &= self.world.chunk(ChunkPos { x, z }).is_some();
            }
        }
        if !loaded {
            return false;
        }

        let gate = match found {
            Some(pos) => portal::Gate::around(|pos| self.world.block(pos), pos),
            None => {
                let (bottom, top) = (self.world.min_y(), self.world.max_y());
                let top = top.min(bottom + travel.to.logical_height() - 1);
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
                    travel.exit,
                    travel.axis,
                    (bottom, top),
                    surface,
                );
                site.map(|site| {
                    let mut level =
                        BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
                    let gate = portal::raise(&mut level, site, travel.axis);
                    let effects = level.effects;
                    self.apply_effects(effects);
                    gate
                })
            }
        };
        let Some(gate) = gate else {
            // Nowhere to come out: they stay where they are.
            return found.is_none();
        };

        let position = gate.position(travel.standing, body_height);
        let turn = if gate.axis == travel.axis { 0.0 } else { 90.0 };
        let Some(index) = self.locate(travel.conn) else {
            return true;
        };
        self.players[index].portal_cooldown = COOLDOWN;
        let index = self.change_dimension(index, travel.to, position, [yaw + turn, pitch]);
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
}
