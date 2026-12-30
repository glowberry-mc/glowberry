//! A bed's occupied bit is shared with villagers. The player's copy of the
//! head position lasts only until wake-up, independently of their spawn.

use glowberry_anvil::{PlayerData, player::RespawnPoint};
use glowberry_data::{
    Aabb, BlockState, block,
    property::{CHARGES, Direction, FACING, OCCUPIED, PART, Part},
};
use glowberry_protocol::{
    Text,
    packets::{
        block::BlockPos,
        play::{self, EntityData, GameMode},
    },
};

use super::{Game, Player, respawn::bed_exit};
use crate::{
    block::{DirectionExt, flags, relative},
    entity::{intersects, mob::vanilla::nether},
    world::{Dimension, sky},
};

#[derive(Default)]
pub(super) struct Sleep {
    pub bed: Option<BlockPos>,
    ticks: u8,
}

const DEEP_SLEEP: u8 = 100;

impl Sleep {
    pub(super) fn save(&self, data: &mut PlayerData) {
        if let Some(head) = self.bed {
            data.data
                .insert("sleeping_pos", vec![head.x, head.y, head.z]);
            data.data.insert("SleepTimer", i16::from(self.ticks));
        } else {
            data.data.remove("sleeping_pos");
            data.data.insert("SleepTimer", 0i16);
        }
    }

    fn saved_bed(data: &PlayerData) -> Option<BlockPos> {
        if data.data_version() != Some(glowberry_data::WORLD_VERSION)
            || Dimension::from_id(data.dimension()?)?.environment() != Dimension::Overworld
        {
            return None;
        }
        let &[x, y, z] = data.data.int_array("sleeping_pos")? else {
            return None;
        };
        [x, y, z]
            .into_iter()
            .all(|n| n.unsigned_abs() < 30_000_000)
            .then_some(BlockPos::new(x, y, z))
    }
}

impl Player {
    fn bed_message(&self, key: &'static str) {
        self.send(&play::SystemChat {
            text: &Text::translate(key, []),
            overlay: true,
        });
    }

    fn set_home(&mut self, dimension: Dimension, at: BlockPos) -> bool {
        let Some(data) = &mut self.data else {
            return false;
        };
        let pos = [at.x, at.y, at.z];
        let changed = !data
            .respawn()
            .is_some_and(|old| old.dimension == dimension.id() && old.pos == pos);
        // Using the same anchor leaves a forced point and its angles intact.
        // A bed always records the direction the player approached from.
        let [yaw, pitch] = if dimension.environment() == Dimension::Nether {
            if !changed {
                return false;
            }
            [0.0, 0.0]
        } else {
            [self.yaw, self.pitch]
        };
        data.set_respawn(Some(&RespawnPoint {
            pos,
            dimension: dimension.id().to_owned(),
            yaw,
            pitch,
            forced: false,
        }));
        if changed {
            self.send(&play::SystemChat {
                text: &Text::translate("block.minecraft.set_spawn", []),
                overlay: false,
            });
        }
        changed
    }
}

fn centre(pos: BlockPos) -> [f64; 3] {
    [pos.x, pos.y, pos.z].map(|v| f64::from(v) + 0.5)
}

impl Game {
    pub(super) fn use_respawn_block(&mut self, index: usize, pos: BlockPos) {
        let player = &self.players[index];
        if player.sleep.bed.is_some()
            || player.vitals.is_dead()
            || player.game_mode == GameMode::Spectator
        {
            return;
        }
        let dimension = self.dimension();
        let state = self.world.block(pos);
        if state.block() == block::RESPAWN_ANCHOR.block() {
            if state.get(CHARGES) == Some(0) {
                return;
            }
            if dimension.environment() != Dimension::Nether {
                self.invalid_respawn(pos, state);
            } else if self.players[index].set_home(dimension, pos) {
                let mut level = blocks!(self);
                level.play_sound(
                    None,
                    pos,
                    "minecraft:block.respawn_anchor.set_spawn",
                    1.0,
                    1.0,
                );
                let effects = level.effects;
                self.apply_effects(effects);
            }
            return;
        }
        let Some(facing) = state.get(FACING) else {
            return;
        };
        let head = if state.get(PART) == Some(Part::Foot) {
            relative(pos, facing)
        } else {
            pos
        };
        let bed = self.world.block(head);
        if bed.block() != state.block() || bed.get(PART) != Some(Part::Head) {
            return;
        }
        if dimension.environment() != Dimension::Overworld {
            self.invalid_respawn(head, bed);
            return;
        }
        if bed.get(OCCUPIED) == Some(true) {
            // One moved out of it may still count it as its bed.
            let villager = self.entities.mob_slots().find(|&slot| {
                let mob = self.entities.mob(slot);
                crate::entity::mob::block_at(mob.pos) == head
                    && mob.villager().is_some_and(|v| v.sleeping == Some(head))
            });
            if let Some(slot) = villager {
                self.wake_villager(slot, self.world.game_time());
            } else {
                player.bed_message("block.minecraft.bed.occupied");
            }
            return;
        }
        let halves = [head, relative(head, facing.opposite())];
        if !halves.iter().any(|&half| {
            let target = centre(half);
            let [dx, dy, dz] = std::array::from_fn(|i| (player.position[i] - target[i]).abs());
            dx <= 3.0 && dy <= 2.0 && dz <= 3.0
        }) {
            player.bed_message("block.minecraft.bed.too_far_away");
            return;
        }
        if halves.iter().any(|&half| {
            self.world
                .block(relative(half, Direction::Up))
                .can_suffocate()
        }) {
            player.bed_message("block.minecraft.bed.obstructed");
            return;
        }
        let straw = bed.block() == block::STRAW_BED.block();
        if !straw {
            self.players[index].set_home(dimension, head);
        }
        if !self.can_sleep() {
            self.players[index].bed_message("block.minecraft.bed.no_sleep");
        } else if self.players[index].game_mode != GameMode::Creative
            && self.monsters_near(head, index)
        {
            self.players[index].bed_message("block.minecraft.bed.not_safe");
        } else {
            self.start_sleep(index, head, bed, straw);
        }
    }

    fn invalid_respawn(&mut self, pos: BlockPos, state: BlockState) {
        let blast = super::explosion::Explosion::respawn_block(&self.world, pos, state);
        let mut level = blocks!(self);
        level.set_block(pos, block::AIR, flags::DEFAULT | flags::NO_DROPS);
        if blast.is_none() {
            level.play_sound(None, pos, "minecraft:block.straw_bed.break_leave", 1.0, 1.0);
        }
        let effects = level.effects;
        self.apply_effects(effects);
        if let Some(blast) = blast {
            self.explode(blast);
        }
    }

    pub(super) fn deplete_anchor(&mut self, pos: BlockPos) {
        let state = self.world.block(pos);
        if state.block() == block::RESPAWN_ANCHOR.block()
            && let Some(charges) = state.get(CHARGES).and_then(|n| n.checked_sub(1))
        {
            let mut level = blocks!(self);
            level.set_block(pos, state.with(CHARGES, charges).unwrap(), flags::DEFAULT);
            level.play_sound(
                None,
                pos,
                "minecraft:block.respawn_anchor.deplete",
                1.0,
                1.0,
            );
            let effects = level.effects;
            self.apply_effects(effects);
        }
    }

    fn can_sleep(&self) -> bool {
        sky::darken(
            self.world.day_time(),
            self.world.rain_level(),
            self.world.thunder_level(),
        ) >= 4
    }

    fn monsters_near(&self, head: BlockPos, index: usize) -> bool {
        let [x, _, z] = centre(head);
        let y = f64::from(head.y);
        let area = Aabb {
            min: [x - 8.0, y - 5.0, z - 8.0],
            max: [x + 8.0, y + 5.0, z + 8.0],
        };
        let player = &self.players[index];
        self.entities.mob_slots().any(|slot| {
            let mob = self.entities.mob(slot);
            if mob.health <= 0.0 || mob.ty.hostile.is_none() || !intersects(&area, &mob.bbox()) {
                return false;
            }
            match mob.type_id.name() {
                nether::ZOMBIFIED => {
                    let universal = self
                        .world
                        .game_rules()
                        .get_bool("minecraft:universal_anger", false);
                    mob.goal_target == player.entity_id
                        || crate::entity::mob::anger(mob).is_some_and(|anger| {
                            anger.target == Some(player.uuid.as_u128())
                                || (anger.target.is_none() && universal)
                        })
                }
                nether::HOGLIN | "minecraft:slime" | "minecraft:magma_cube" | "minecraft:ghast" => {
                    false
                }
                _ => true,
            }
        })
    }

    fn start_sleep(&mut self, index: usize, head: BlockPos, bed: BlockState, straw: bool) {
        self.cancel_bow(index);
        self.close_open_container(index, false);
        let mut level = blocks!(self);
        level.set_block(head, bed.with(OCCUPIED, true).unwrap(), flags::DEFAULT);
        let effects = level.effects;
        self.apply_effects(effects);
        let [x, _, z] = centre(head);
        let height = if straw { 0.375 } else { 0.6875 };
        let player = &self.players[index];
        let rotation = [player.yaw, player.pitch];
        self.teleport_player(
            index,
            [x, f64::from(head.y) + height, z],
            rotation,
            [false; 5],
        );
        let player = &mut self.players[index];
        player.vitals.fall_distance = 0.0;
        player.sleep.bed = Some(head);
        player.sleep.ticks = 0;
        player
            .statistics
            .reset(glowberry_data::custom_stat::TIME_SINCE_REST);
        player.statistics.custom(if straw {
            glowberry_data::custom_stat::SLEEP_IN_STRAW_BED
        } else {
            glowberry_data::custom_stat::SLEEP_IN_BED
        });
        self.trigger(index, "minecraft:slept_in_bed", Default::default());
        self.send_sleep(index);
        self.sleep_progress(false);
    }

    fn send_sleep(&self, index: usize) {
        let player = &self.players[index];
        self.broadcast_player(
            player.entity_id,
            glowberry_protocol::encode(&play::SetEntityData {
                entity_id: player.entity_id,
                values: &[
                    (play::ENTITY_POSE, EntityData::Pose(player.pose())),
                    (
                        play::LIVING_SLEEPING_POS,
                        EntityData::OptionalBlockPos(player.sleep.bed),
                    ),
                ],
            }),
        );
    }

    pub(super) fn wake_player(&mut self, index: usize) {
        if self.wake_without_progress(index) {
            self.sleep_progress(true);
        }
    }

    /// A disconnect or game mode change updates both counts together.
    pub(super) fn wake_without_progress(&mut self, index: usize) -> bool {
        if self.players[index].sleep.bed.is_none() {
            return false;
        }
        if let Some((pos, rotation)) = self.leave_bed(index) {
            self.teleport_player(index, pos, rotation, [false; 5]);
        }
        true
    }

    /// A teleport or dimension change supplies its own destination.
    pub(super) fn leave_bed(&mut self, index: usize) -> Option<([f64; 3], [f32; 2])> {
        let head = self.players[index].sleep.bed.take()?;
        let player = &self.players[index];
        let rotation = [player.yaw, player.pitch];
        self.broadcast_player(
            player.entity_id,
            glowberry_protocol::encode(&play::Animate {
                entity_id: player.entity_id,
                action: play::EntityAnimation::WakeUp,
            }),
        );
        self.send_sleep(index);
        self.free_bed(head, rotation)
    }

    /// The two-block exit search never reaches beyond neighbouring chunks.
    /// The deferred file owns this view until admission or disconnect.
    pub(super) fn sleeping_joins(&self) -> impl Iterator<Item = crate::world::View> {
        let here = self.dimension().id();
        self.world
            .deferred_players()
            .filter(move |data| data.dimension() == Some(here))
            .filter_map(Sleep::saved_bed)
            .map(|head| crate::world::View {
                center: crate::world::chunk::ChunkPos::of_block(head),
                radius: 1,
            })
    }

    /// A hard stop can leave a sleeper on disk. Wait for the bed and its
    /// exits before sending the first position, even across a chunk edge.
    pub(super) fn wake_on_login(&mut self, data: &mut PlayerData) -> bool {
        let Some(head) = Sleep::saved_bed(data) else {
            return true;
        };
        self.enter(
            data.dimension()
                .and_then(Dimension::from_id)
                .expect("checked sleeping dimension"),
        );
        let mut area = [crate::world::chunk::ChunkPos::of_block(head); 2];
        if !super::portals::load_exit(&mut self.world, &mut area, head, 2) {
            // The exit read can be the first view after a restart. It
            // keeps terrain resident but grants no ticks before admission.
            self.views_changed = true;
            return false;
        }
        if let Some((pos, rotation)) = self.free_bed(head, data.rotation().unwrap_or_default()) {
            data.set_pos(pos);
            data.set_rotation(rotation);
        }
        data.data.remove("sleeping_pos");
        data.data.remove("SleepTimer");
        true
    }

    /// Find the exit while the bed still exists. Straw beds break on waking.
    pub(super) fn free_bed(
        &mut self,
        head: BlockPos,
        rotation: [f32; 2],
    ) -> Option<([f64; 3], [f32; 2])> {
        let state = self.world.block(head);
        let facing = state
            .get(FACING)
            .filter(|_| state.get(PART) == Some(Part::Head))?;
        let exit = bed_exit(&self.world, head, facing, rotation[0]).unwrap_or_else(|| {
            let [x, _, z] = centre(head);
            ([x, f64::from(head.y) + 1.1, z], rotation)
        });
        if state.get(OCCUPIED) == Some(true) {
            let mut level = blocks!(self);
            if state.block() == block::STRAW_BED.block() {
                level.set_block(head, block::AIR, flags::DEFAULT | flags::NO_DROPS);
                level.play_sound(
                    None,
                    head,
                    "minecraft:block.straw_bed.break_leave",
                    1.0,
                    1.0,
                );
            } else if let Some(free) = state.with(OCCUPIED, false) {
                level.set_block(head, free, flags::DEFAULT);
            }
            let effects = level.effects;
            self.apply_effects(effects);
        }
        Some(exit)
    }

    pub(super) fn tick_sleep(&mut self, index: usize) {
        let player = &mut self.players[index];
        if let Some(head) = player.sleep.bed {
            player.sleep.ticks = player.sleep.ticks.saturating_add(1);
            if self.world.block(head).get(OCCUPIED) != Some(true) || !self.can_sleep() {
                self.wake_player(index);
            }
        } else if !player.vitals.is_dead() {
            player
                .statistics
                .custom(glowberry_data::custom_stat::TIME_SINCE_REST);
        }
    }

    fn needed_sleepers(&self) -> usize {
        let percent = self
            .world
            .game_rules()
            .get_int("minecraft:players_sleeping_percentage", 100);
        let active = self
            .players
            .iter()
            .filter(|p| p.game_mode != GameMode::Spectator)
            .count();
        (active.saturating_mul(percent.max(0) as usize))
            .div_ceil(100)
            .max(1)
    }

    /// Only show zero when the last sleeper leaves, never on an ordinary join.
    pub(super) fn sleep_progress(&self, was_sleeping: bool) {
        let sleeping = self
            .players
            .iter()
            .filter(|p| p.sleep.bed.is_some())
            .count();
        if sleeping == 0 && !was_sleeping {
            return;
        }
        let needed = self.needed_sleepers();
        let text = if self
            .world
            .game_rules()
            .get_int("minecraft:players_sleeping_percentage", 100)
            > 100
        {
            Text::translate("sleep.not_possible", [])
        } else if sleeping >= needed {
            Text::translate("sleep.skipping_night", [])
        } else {
            Text::translate(
                "sleep.players_sleeping",
                [(sleeping as i32).into(), (needed as i32).into()],
            )
        };
        self.broadcast_in(
            self.dimension(),
            &play::SystemChat {
                text: &text,
                overlay: true,
            },
        );
    }

    pub(super) fn skip_night(&mut self) {
        let deep = self
            .players
            .iter()
            .filter(|p| {
                p.sleep.bed.is_some_and(|at| {
                    p.sleep.ticks >= DEEP_SLEEP && self.world.block(at).get(OCCUPIED) == Some(true)
                })
            })
            .count();
        if deep == 0 || deep < self.needed_sleepers() {
            return;
        }
        if self.world.game_rules().advance_time()
            && let Some(clock_id) = Dimension::Overworld.default_clock_id()
        {
            let current = self.world.clock(clock_id).total_ticks;
            let remaining = 24_000 - current.rem_euclid(24_000);
            self.world
                .set_clock_ticks(clock_id, current.saturating_add(remaining));
            // The wake packet pairs the new clock with the game time at tick start.
            let start = self.world.game_time() - i64::from(!self.pace.is_still());
            self.broadcast_clock_at(clock_id, start);
        }
        for index in 0..self.players.len() {
            if self.players[index].sleep.ticks >= DEEP_SLEEP {
                self.cat_gift(index);
            }
            self.wake_without_progress(index);
        }
        if self.world.game_rules().advance_weather() && self.world.is_raining() {
            self.world.set_weather(0, 0, false, false);
        }
        // The morning's sky shows on the tick everyone wakes.
        self.world.settle_sky();
    }
}

#[cfg(test)]
mod tests;
