//! A vibration arrives in the block entity phase. Scheduled block ticks
//! end the pulse and then the silent period during which nothing is heard.
use super::super::{schedule_water, set, waterlog};
use crate::block::{
    Behaviour, BlockWorld, DirectionExt, Host, flags,
    redstone::{POWER_ORDER, Wires},
    relative,
};
use glowberry_data::{
    BlockState, block, game_event as event,
    property::{
        Direction, FACING, POWER, SCULK_SENSOR_PHASE, SculkListeningPhase as Phase, WATERLOGGED,
    },
    tags,
};
use glowberry_protocol::packets::block::BlockPos;

pub fn range(state: BlockState) -> u8 {
    if state.block() == block::CALIBRATED_SCULK_SENSOR.block() {
        16
    } else {
        8
    }
}

fn output(state: BlockState, towards: Direction) -> u8 {
    if state.get(FACING) == Some(towards.opposite()) {
        0
    } else {
        state.get(POWER).unwrap_or(0)
    }
}

impl<W: Host> Behaviour<W> {
    pub const SENSOR: Self = Behaviour {
        placement: |context, block| {
            Some(waterlog(
                context,
                set(block.default_state(), FACING, context.look_horizontal()),
            ))
        },
        schedule_neighbour_ticks: schedule_water,
        power: |_, _, state, towards| output(state, towards),
        strong_power: |_, _, state, towards| {
            if towards == Direction::Down {
                output(state, towards)
            } else {
                0
            }
        },
        scheduled_tick: |level, pos, state| match state.get(SCULK_SENSOR_PHASE) {
            Some(Phase::Active) => {
                change(level, pos, state, Phase::Cooldown, 0);
                level.schedule_tick(pos, 10);
            }
            Some(Phase::Cooldown) => {
                level.set_block(
                    pos,
                    set(state, SCULK_SENSOR_PHASE, Phase::Inactive),
                    flags::DEFAULT,
                );
                click(
                    level,
                    pos,
                    state,
                    "minecraft:block.sculk_sensor.clicking_stop",
                );
            }
            _ => {}
        },
        ..Self::DEFAULT
    };
}

fn click<W: Host>(level: &mut BlockWorld<'_, W>, pos: BlockPos, state: BlockState, sound: &str) {
    if state.get(WATERLOGGED) != Some(true) {
        let pitch = level
            .world_mut()
            .map_or(1.0, |w| 0.8 + w.sound_pitch_draw() * 0.2);
        level.play_sound(None, pos, sound, 1.0, pitch);
    }
}

fn change<W: Host>(
    level: &mut BlockWorld<'_, W>,
    pos: BlockPos,
    state: BlockState,
    phase: Phase,
    power: u8,
) {
    let next = set(set(state, SCULK_SENSOR_PHASE, phase), POWER, power);
    level.set_block(pos, next, flags::DEFAULT);
    if level.rules.experimental {
        level.notify_neighbours(pos, state.block());
    }
    level.notify_neighbours(relative(pos, Direction::Down), state.block());
}

const RESONANCE: [u16; 15] = [
    event::RESONATE_1,
    event::RESONATE_2,
    event::RESONATE_3,
    event::RESONATE_4,
    event::RESONATE_5,
    event::RESONATE_6,
    event::RESONATE_7,
    event::RESONATE_8,
    event::RESONATE_9,
    event::RESONATE_10,
    event::RESONATE_11,
    event::RESONATE_12,
    event::RESONATE_13,
    event::RESONATE_14,
    event::RESONATE_15,
];

impl<W: Host> BlockWorld<'_, W> {
    pub fn emit_game_event(&mut self, pos: BlockPos, event: u16, state: BlockState) {
        let rules = self.rules;
        if let Some(world) = self.world_mut() {
            world.block_event_source(rules, pos, event, Some(state), true);
        }
    }

    /// Sends an event that nobody answers for, even while a player clicks.
    pub fn emit_machine_event(&mut self, pos: BlockPos, event: u16) {
        let rules = self.rules;
        if let Some(world) = self.world_mut() {
            world.block_event_source(rules, pos, event, None, false);
        }
    }

    /// Support loss and commands have no culprit. Wool still damps its own break.
    pub fn emit_break(&mut self, pos: BlockPos, state: BlockState) {
        let rules = self.rules;
        if let Some(world) = self.world_mut() {
            world.block_event_source(rules, pos, event::BLOCK_DESTROY, Some(state), false);
        }
    }

    pub fn sensor_filter(&self, pos: BlockPos, state: BlockState) -> u8 {
        state.get(FACING).map_or(0, |face| {
            self.power_from(relative(pos, face.opposite()), face, Wires::Count)
        })
    }

    pub fn activate_sensor(
        &mut self,
        pos: BlockPos,
        state: BlockState,
        distance: f32,
        frequency: u8,
    ) {
        let radius = range(state);
        let power = 15u8
            .saturating_sub((15.0 * distance / f32::from(radius)) as u8)
            .max(1);
        change(self, pos, state, Phase::Active, power);
        self.schedule_tick(pos, if radius == 16 { 10 } else { 30 });
        for direction in POWER_ORDER {
            let at = relative(pos, direction);
            let adjacent = self.block(at);
            if tags::block::VIBRATION_RESONATORS.contains(adjacent.block().0) {
                self.emit_game_event(at, RESONANCE[usize::from(frequency - 1)], adjacent);
                let pitch = 2f32.powf((f32::from(frequency) - 8.0) / 12.0);
                self.play_sound(
                    None,
                    at,
                    "minecraft:block.amethyst_block.resonate",
                    1.0,
                    pitch,
                );
            }
        }
        self.emit_game_event(pos, event::SCULK_SENSOR_TENDRILS_CLICKING, state);
        click(self, pos, state, "minecraft:block.sculk_sensor.clicking");
    }
}
