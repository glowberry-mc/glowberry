//! The fight on the End's main island: who sees the dragon's bar, the exit
//! and gateways its death opens, and the four crystals that bring it back.
//!
//! `world/dragon_fight.rs` keeps what is saved. This was written against the
//! recordings of `tools/dragon-probe`.

use glowberry_data::{Aabb, block};
use glowberry_features::end::{self, Spike};
use glowberry_nbt::Compound;
use glowberry_protocol::{
    encode,
    packets::{
        block::BlockPos,
        scoreboard::{BossChange, BossEvent},
    },
    text::Text,
};

use super::{
    Game,
    advancements::Event,
    commands,
    explosion::{Explosion, Interaction, Source},
    mobs::{custom_name, distance_squared},
};
use crate::{
    block::flags,
    entity::{CRYSTALS, Slot, intersects, mob::vanilla::dragon},
    world::{Aftermath, Fight, Stage, chunk::ChunkPos, gateway_at},
};

/// Where a dragon appears and the crystals' beams meet.
const SUMMIT: BlockPos = BlockPos::new(0, 128, 0);
/// The chunk at the middle of the island.
const MIDDLE: ChunkPos = ChunkPos { x: 0, z: 0 };
/// How near to it somebody has to be to take part.
const REACH: f64 = 192.;
/// Ticks between looks for who that is.
const LOOK: u32 = 20;
/// Ticks between counts of the crystals, though losing one counts them too.
const COUNT: u32 = 100;
/// Ticks without its dragon before it settles for another.
const PATIENCE: u32 = 1200;
/// Ticks each spike takes to be rebuilt.
const REBUILD: i32 = 40;
/// How far from its top a rebuilt spike clears everything away.
const CLEARING: i32 = 10;

const SUMMONING: i32 = 3001;
const GATEWAY_OPENS: i32 = 3000;

impl Game {
    pub(super) fn tick_fight(&mut self) {
        let Some(fight) = &mut self.world.fight else {
            return;
        };
        let look = fight.ticks.is_multiple_of(LOOK);
        fight.ticks = fight.ticks.wrapping_add(1);
        if look {
            self.gather_fighters();
        }
        self.show_bar(!self.battle().record.killed && !self.battle().barred);
        self.leave_aftermath();
        self.drive_fight();
        let fight = self.battle_mut();
        let holds = fight.holds();
        fight.settled &= !fight.viewers.is_empty();
        if std::mem::replace(&mut fight.held, holds) != holds {
            self.views_changed = true;
        }
    }

    pub(super) fn battle(&self) -> &Fight {
        self.world.fight.as_ref().unwrap()
    }

    pub(super) fn battle_mut(&mut self) -> &mut Fight {
        self.world.fight.as_mut().unwrap()
    }

    fn drive_fight(&mut self) {
        if self.battle().barred || self.battle().viewers.is_empty() {
            return;
        }
        if !self.battle().settled {
            match self.world.load_arena() {
                Ok(false) => return,
                Ok(true) => self.battle_mut().settled = true,
                Err(pos) => {
                    tracing::warn!(
                        ?pos,
                        "suspending the dragon fight until the End reopens, unreadable arena chunk"
                    );
                    self.battle_mut().barred = true;
                    self.show_bar(false);
                    return;
                }
            }
        }
        if self.battle().record.unseen {
            self.survey_island();
        }
        if let Some(stage) = self.battle().record.stage {
            self.advance_return(stage);
        }
        let fight = self.battle_mut();
        if fight.record.killed {
            return;
        }
        fight.missing += 1;
        if fight.record.dragon == 0 || fight.missing >= PATIENCE {
            self.find_dragon();
        }
        let fight = self.battle_mut();
        fight.counted += 1;
        if fight.counted >= COUNT {
            self.count_crystals();
        }
    }

    /// Works out how things stand the first time anybody comes. An exit that
    /// is already open means that a dragon has died here before.
    fn survey_island(&mut self) {
        let open = self.world.open_exit().is_some();
        if !open {
            self.build_exit(false);
        }
        let stray = self.loose_dragon();
        let uuid = stray.map_or(0, |slot| self.entities.mob(slot).uuid.as_u128());
        let record = &mut self.battle_mut().record;
        record.unseen = false;
        record.killed_before = open;
        record.killed = open && stray.is_none();
        if open {
            record.dragon = uuid;
        } else if let Some(slot) = stray {
            // Nothing should be here yet. A second one is taken on below.
            let gone = self.entities.remove_where(|_, other| other == slot);
            self.untrack_entities(&gone);
        }
    }

    fn loose_dragon(&self) -> Option<Slot> {
        self.entities.all_slots().find(|&slot| {
            slot.is_mob()
                && !self.entities.removed(slot)
                && self.entities.mob(slot).type_id.name() == dragon::NAME
        })
    }

    fn find_dragon(&mut self) {
        let slot = self.loose_dragon().or_else(|| self.make_dragon());
        let uuid = slot.map_or(0, |slot| self.entities.mob(slot).uuid.as_u128());
        let fight = self.battle_mut();
        fight.record.dragon = uuid;
        fight.missing = 0;
    }

    fn make_dragon(&mut self) -> Option<Slot> {
        let [yaw, head_yaw] = [(); 2].map(|_| self.rng.next_f32() * 360.);
        let phase = Compound::new().with("DragonPhase", dragon::Phase::Circling as i32);
        let pos = [SUMMIT.x, SUMMIT.y, SUMMIT.z].map(f64::from);
        let slot = self.summon_command(dragon::NAME, pos, Some(phase)).ok()?;
        let mob = self.entities.mob_mut(slot);
        (mob.yaw, mob.head_yaw) = (yaw, head_yaw);
        Some(slot)
    }

    pub(super) fn fight_dragon(&self) -> Option<Slot> {
        let uuid = self.world.fight.as_ref()?.record.dragon;
        self.entities.find_mob_by_uuid(uuid).filter(|_| uuid != 0)
    }

    /// How many crystals its dragon can count on.
    pub(super) fn spike_crystals(&self) -> u32 {
        self.world.fight.as_ref().map_or(0, |fight| fight.crystals)
    }

    // The bar.

    fn gather_fighters(&mut self) {
        let middle = [SUMMIT.x, SUMMIT.y, SUMMIT.z].map(f64::from);
        let near = self.players.iter().filter(|player| {
            !player.vitals.is_dead() && distance_squared(player.position, middle) < REACH * REACH
        });
        let viewers: Vec<_> = near.map(|player| player.entity_id).collect();
        let fight = self.battle();
        if fight.viewers == viewers {
            return;
        }
        if fight.shown {
            let gone = encode(&BossEvent(fight.bar, BossChange::Remove));
            let shown = self.whole_bar();
            for player in self.all_players() {
                let id = player.entity_id;
                match (fight.viewers.contains(&id), viewers.contains(&id)) {
                    (true, false) => player.send_bytes(gone.clone()),
                    (false, true) => player.send_bytes(shown.clone()),
                    _ => {}
                }
            }
        }
        self.battle_mut().viewers = viewers;
    }

    fn whole_bar(&self) -> bytes::Bytes {
        let fight = self.battle();
        let usual = || Text::translate("entity.minecraft.ender_dragon", []).to_nbt();
        encode(&BossEvent(
            fight.bar,
            BossChange::Add {
                title: &fight.title.clone().unwrap_or_else(usual),
                progress: fight.progress,
                colour: 0,
                overlay: 0,
                // It plays the boss music and brings in the fog.
                flags: 0b110,
            },
        ))
    }

    fn send_bar(&self, packet: bytes::Bytes) {
        let fight = self.battle();
        let near = |id| fight.viewers.contains(&id);
        for player in self.all_players().filter(|it| near(it.entity_id)) {
            player.send_bytes(packet.clone());
        }
    }

    fn show_bar(&mut self, show: bool) {
        if std::mem::replace(&mut self.battle_mut().shown, show) != show {
            self.send_bar(match show {
                true => self.whole_bar(),
                false => encode(&BossEvent(self.battle().bar, BossChange::Remove)),
            });
        }
    }

    /// Keeps the bar in step with the fight's own dragon.
    pub(super) fn show_dragon(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        let Some(fight) = &mut self.world.fight else {
            return;
        };
        if fight.record.dragon != mob.uuid.as_u128() {
            return;
        }
        fight.missing = 0;
        let progress = mob.health / mob.max_health();
        let title = custom_name(mob).map(|name| name.to_nbt());
        let filled = std::mem::replace(&mut fight.progress, progress) != progress;
        let named = fight.title != title;
        fight.title = title;
        let (bar, shown) = (fight.bar, fight.shown);
        if shown && filled {
            self.send_bar(encode(&BossEvent(bar, BossChange::Progress(progress))));
        }
        if shown && named {
            let usual = || Text::translate("entity.minecraft.ender_dragon", []).to_nbt();
            let title = self.battle().title.clone().unwrap_or_else(usual);
            self.send_bar(encode(&BossEvent(bar, BossChange::Title(&title))));
        }
    }

    // What a death leaves.

    /// The fight's own dragon is dead for good.
    pub(super) fn dragon_fell(&mut self, slot: Slot) {
        let uuid = self.entities.mob(slot).uuid.as_u128();
        let Some(fight) = &self.world.fight else {
            return;
        };
        if fight.record.dragon != uuid || fight.record.killed {
            return;
        }
        self.show_dragon(slot);
        self.show_bar(false);
        let record = &mut self.battle_mut().record;
        record.killed = true;
        record.aftermath = Some(Aftermath::Exit);
        self.leave_aftermath();
    }

    /// Puts down as much of the aftermath as there are chunks for. The rest
    /// has another go each tick, whoever is still about.
    fn leave_aftermath(&mut self) {
        while let Some(part) = self.battle().record.aftermath {
            let Some(view) = self.battle().aftermath_view() else {
                // Every gateway is open already.
                self.battle_mut().record.aftermath = None;
                return;
            };
            if self.battle().barred || !self.world.load_view(view) {
                return;
            }
            if view.chunks().any(|pos| self.world.failed_to_load(pos)) {
                tracing::warn!(
                    "what the dragon leaves has to wait: a chunk it goes into can't be read"
                );
                self.battle_mut().barred = true;
                return;
            }
            let next = match part {
                Aftermath::Exit => {
                    self.build_exit(true);
                    if self.battle().record.killed_before {
                        Some(Aftermath::Gateway)
                    } else {
                        Some(Aftermath::Egg)
                    }
                }
                Aftermath::Egg => {
                    self.lay_egg();
                    self.battle_mut().record.killed_before = true;
                    Some(Aftermath::Gateway)
                }
                Aftermath::Gateway => {
                    if let Some(gateway) = self.battle_mut().record.gateways.pop() {
                        self.open_gateway(gateway);
                    }
                    None
                }
            };
            self.battle_mut().record.aftermath = next;
        }
    }

    fn lay_egg(&mut self) {
        let middle = self.world.loaded(MIDDLE).expect("its view is in");
        let at = BlockPos::new(0, middle.height(2, 0, 0), 0);
        self.edit_blocks(|level| level.set_block(at, block::DRAGON_EGG, flags::DEFAULT));
    }

    fn open_gateway(&mut self, gateway: u8) {
        let at = gateway_at(gateway);
        self.dragon_event(GATEWAY_OPENS, at, 0);
        commands::draw(self, false, |canvas, _| {
            end::gateway(canvas, [at.x, at.y, at.z], None, false)
        });
    }

    /// Where the exit stands, or would. Nobody can tell before the middle of
    /// the island has loaded.
    fn way_out(&mut self) -> Option<BlockPos> {
        if let Some(exit) = self.battle().record.exit {
            return Some(exit);
        }
        let middle = self.world.loaded(MIDDLE)?;
        if self.world.failed_to_load(MIDDLE) {
            return None;
        }
        let top = middle.height(3, 0, 0);
        let y = self.world.open_exit().unwrap_or_else(|| {
            let mut y = top - 1;
            while y > 63 && self.world.block(BlockPos::new(0, y, 0)) == block::BEDROCK {
                y -= 1;
            }
            y.max(self.world.min_y() + 1)
        });
        let exit = BlockPos::new(0, y, 0);
        self.battle_mut().record.exit = Some(exit);
        Some(exit)
    }

    fn build_exit(&mut self, active: bool) {
        let Some(BlockPos { x, y, z }) = self.way_out() else {
            return;
        };
        self.edit_blocks(|level| {
            end::podium([x, y, z], active, |[x, y, z], state| {
                let at = BlockPos::new(x, y, z);
                // Shutting it, like putting its pillar back, breaks nothing.
                let there = level.block(at);
                if active && there != block::END_PORTAL && there.block() != state.block() {
                    level.break_unsupported(at);
                }
                level.set_block(at, state, flags::DEFAULT);
            });
        });
    }

    // The crystals.

    fn count_crystals(&mut self) {
        let spikes = end::ring(self.world.seed());
        let near = |bounds: &Aabb, spike: &Spike| {
            let [x, z] = [spike.x, spike.z].map(f64::from);
            let radius = f64::from(spike.radius);
            let column = Aabb {
                min: [x - radius, f64::NEG_INFINITY, z - radius],
                max: [x + radius, f64::INFINITY, z + radius],
            };
            intersects(&column, bounds)
        };
        let slots = self.crystals();
        let counted = slots.filter(|&slot| {
            let bounds = self.entities.bounds(slot);
            bounds.is_some_and(|bounds| spikes.iter().any(|spike| near(&bounds, spike)))
        });
        let count = counted.count() as u32;
        let fight = self.battle_mut();
        fight.crystals = count;
        fight.counted = 0;
    }

    pub(super) fn crystals(&self) -> impl Iterator<Item = Slot> + '_ {
        self.entities
            .all_slots()
            .filter(|&slot| slot.pool() == CRYSTALS && !self.entities.removed(slot))
    }

    /// Points a crystal's beam somewhere else, or puts it out.
    fn aim(&mut self, slot: Slot, beam: Option<BlockPos>) {
        let crystal = self.entities.crystal_mut(slot);
        if std::mem::replace(&mut crystal.beam, beam) != beam {
            let (id, packet) = (crystal.id, super::crystals::beam(crystal));
            for player in self.players.iter().filter(|it| it.tracking.contains(&id)) {
                player.send_bytes(packet.clone());
            }
        }
    }

    fn aim_rim(&mut self, beam: BlockPos) {
        for slot in self.rim() {
            self.aim(slot, Some(beam));
        }
    }

    /// Those of the four crystals that are still there.
    fn rim(&self) -> Vec<Slot> {
        let uuids = &self.battle().record.crystals;
        let find = |&uuid: &u128| {
            let mut slots = self.crystals();
            slots.find(|&slot| self.entities.crystal(slot).uuid == uuid)
        };
        uuids.iter().filter_map(find).collect()
    }

    /// Somebody has put a crystal down. One on each side of the exit's rim
    /// brings the dragon back.
    pub(super) fn crystal_placed(&mut self) {
        let Some(fight) = &self.world.fight else {
            return;
        };
        let record = &fight.record;
        if !record.killed || record.stage.is_some() || record.aftermath.is_some() {
            return;
        }
        let Some(exit) = self.way_out() else {
            return;
        };
        let mut four = Vec::with_capacity(4);
        for [dx, dz] in [[0, -3], [3, 0], [0, 3], [-3, 0]] {
            let min = [exit.x + dx, exit.y + 1, exit.z + dz].map(f64::from);
            let place = Aabb {
                min,
                max: min.map(|v| v + 1.),
            };
            let found = four.len();
            four.extend(self.crystals().filter_map(|slot| {
                let there = intersects(&place, &self.entities.bounds(slot)?);
                there.then(|| self.entities.crystal(slot).uuid)
            }));
            if four.len() == found {
                return;
            }
        }
        let record = &mut self.battle_mut().record;
        record.crystals = four;
        record.stage = Some(Stage::Start);
        record.time = 0;
        self.build_exit(false);
    }

    /// Hears that a crystal is gone, unless it was only taken away.
    pub(super) fn crystal_lost(&mut self, slot: Slot, cause: Option<i32>) {
        let Some(fight) = &mut self.world.fight else {
            return;
        };
        let crystal = self.entities.crystal(slot);
        let (id, uuid, pos) = (crystal.id, crystal.uuid, crystal.pos);
        let record = &mut fight.record;
        if record.stage.is_some() && record.crystals.contains(&uuid) {
            record.stage = None;
            record.time = 0;
            self.release_spikes();
            self.build_exit(true);
            return;
        }
        self.count_crystals();
        if let Some(dragon) = self.fight_dragon() {
            self.dragon_loses(dragon, id, pos, cause);
        }
    }

    fn spike_crystal(&self, spike: &Spike) -> Option<Slot> {
        let pos = [spike.x, spike.top + 1, spike.z].map(f64::from);
        let pos = [pos[0] + 0.5, pos[1], pos[2] + 0.5];
        let mut slots = self.crystals();
        slots.find(|&slot| self.entities.crystal(slot).pos == pos)
    }

    fn release_spikes(&mut self) {
        for spike in end::ring(self.world.seed()) {
            if let Some(slot) = self.spike_crystal(&spike) {
                let crystal = self.entities.crystal_mut(slot);
                crystal.saved.set_invulnerable(false);
                self.aim(slot, None);
            }
        }
    }

    // Bringing it back.

    fn advance_return(&mut self, stage: Stage) {
        let time = self.battle().record.time;
        let next = match stage {
            Stage::Start => {
                self.aim_rim(SUMMIT);
                Some(Stage::Preparing)
            }
            Stage::Preparing => {
                if matches!(time, 0 | 50..=52 | 95..=99) {
                    self.dragon_event(SUMMONING, SUMMIT, 0);
                }
                (time >= 100).then_some(Stage::Pillars)
            }
            Stage::Pillars => {
                let spikes = end::ring(self.world.seed());
                let spike = spikes.get((time / REBUILD) as usize);
                if let Some(spike) = spike {
                    if time % REBUILD == 0 {
                        self.aim_rim(BlockPos::new(spike.x, spike.top + 1, spike.z));
                    } else if time % REBUILD == REBUILD - 1 {
                        self.rebuild_spike(spike);
                    }
                }
                spike.is_none().then_some(Stage::Dragon)
            }
            Stage::Dragon if time >= 100 => return self.return_dragon(),
            Stage::Dragon => {
                if time == 0 {
                    self.aim_rim(SUMMIT);
                } else if matches!(time, 1..=4 | 80..) {
                    self.dragon_event(SUMMONING, SUMMIT, 0);
                }
                None
            }
        };
        let record = &mut self.battle_mut().record;
        match next {
            Some(next) => {
                record.stage = Some(next);
                record.time = 0;
            }
            None => record.time += 1,
        }
    }

    /// Clears a spike's top away, whatever has been built there, and puts it
    /// back with a crystal that nothing can harm for now.
    fn rebuild_spike(&mut self, spike: &Spike) {
        self.edit_blocks(|level| {
            for z in spike.z - CLEARING..=spike.z + CLEARING {
                for y in spike.top - CLEARING..=spike.top + CLEARING {
                    for x in spike.x - CLEARING..=spike.x + CLEARING {
                        level.set_block(BlockPos::new(x, y, z), block::AIR, flags::DEFAULT);
                    }
                }
            }
        });
        let [x, y, z] = [spike.x, spike.top, spike.z].map(f64::from);
        self.explode(Explosion {
            centre: [x + 0.5, y, z + 0.5],
            power: 5.,
            fire: false,
            interaction: Interaction::Keep,
            source: None,
        });
        commands::draw(self, false, |canvas, random| spike.place(canvas, random));
        if let Some(slot) = self.spike_crystal(spike) {
            let crystal = self.entities.crystal_mut(slot);
            crystal.saved.set_invulnerable(true);
            crystal.beam = Some(SUMMIT);
        }
    }

    fn return_dragon(&mut self) {
        let rim = self.rim();
        let record = &mut self.battle_mut().record;
        record.stage = None;
        record.time = 0;
        record.killed = false;
        self.release_spikes();
        self.battle_mut().missing = 0;
        let made = self.make_dragon();
        if let Some(slot) = made {
            self.battle_mut().record.dragon = self.entities.mob(slot).uuid.as_u128();
            for index in 0..self.players.len() {
                if self
                    .battle()
                    .viewers
                    .contains(&self.players[index].entity_id)
                {
                    let event = Event {
                        mob: Some(slot),
                        ..Event::default()
                    };
                    self.trigger(index, "minecraft:summoned_entity", event);
                }
            }
        }
        // The first blast takes the other three, and the dragon hears it.
        for slot in rim {
            let crystal = self.entities.crystal(slot);
            let (entity_id, centre) = (crystal.id, crystal.pos);
            self.explode(Explosion {
                centre,
                power: 6.,
                fire: false,
                interaction: Interaction::Keep,
                source: Some(Source {
                    entity_id,
                    cause_id: None,
                    silent: false,
                }),
            });
            self.entities.crystal_mut(slot).removed = true;
        }
    }
}

#[cfg(test)]
pub(super) mod tests;
