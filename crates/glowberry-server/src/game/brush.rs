use super::{
    Game,
    bows::{Draw, UseAction},
    ray::Ray,
};
use crate::game::tables::{Cast, Stage, Who};
use crate::{
    block::{flags, relative},
    block_entity::BlockEntityData,
    loot,
};
use glowberry_data::{block, property::Direction};
use glowberry_protocol::{
    item::ItemStack,
    packets::block::{BlockPos, Hand},
};

impl Game {
    fn brush_target(&self, index: usize) -> Option<(BlockPos, Direction)> {
        let player = &self.players[index];
        Ray::from_actor(&player.actor())
            .aimed_block(self, index)
            .filter(|(pos, _)| !self.spawn_protects(index, *pos))
    }

    pub(super) fn start_brush(&mut self, index: usize, hand: Hand, slot: usize) {
        if self.brush_target(index).is_none() {
            return;
        }
        let player = &mut self.players[index];
        let stack = player.inventory.slot(slot);
        if player.draw.is_some() || player.vitals.is_dead() || player.cooldowns.blocks(stack) {
            return;
        }
        let draw = Draw {
            hand,
            slot,
            start: self.ticks,
            contacts: None,
            replaced: false,
            stack: stack.clone(),
            action: UseAction::Brush,
        };
        self.begin_use(index, draw);
        self.sync_player_use(index);
    }

    pub(super) fn tick_brush(&mut self, index: usize, hand: Hand, elapsed: u64) {
        let Some((pos, face)) = self.brush_target(index) else {
            self.cancel_bow(index);
            return;
        };
        if elapsed % 10 != 5 {
            return;
        }
        let state = self.world.block(pos);
        let (sound, replacement) = match state.block() {
            id if id == block::SUSPICIOUS_SAND.block() => {
                ("minecraft:item.brush.brushing.sand", block::SAND)
            }
            id if id == block::SUSPICIOUS_GRAVEL.block() => {
                ("minecraft:item.brush.brushing.gravel", block::GRAVEL)
            }
            _ => ("minecraft:item.brush.brushing.generic", block::AIR),
        };
        let mut level = blocks!(self);
        level.play_sound(Some(self.players[index].entity_id), pos, sound, 1., 1.);
        let effects = level.effects;
        self.apply_effects(effects);
        if replacement == block::AIR {
            return;
        }
        let now = self.world.game_time();
        let Some(BlockEntityData::Brush(brush)) = self.world.block_entity(pos).map(|be| &be.data)
        else {
            return;
        };
        if brush.strokes > 0 && now < brush.decay - 30 {
            return;
        }
        let pending = brush
            .data
            .str("LootTable")
            .map(|id| (id.to_owned(), brush.data.long("LootTableSeed").unwrap_or(0)));
        let rolled = pending.map(|(id, seed)| {
            let player = &self.players[index];
            let stage = Stage::when(|| {
                let cast = Cast::around(&self.players, &self.entities);
                Stage::new(cast.by(Who::Player(player)))
                    .at(super::survival::block_centre(pos))
                    .with(player.inventory.main_hand())
            });
            loot::single_stack(&mut self.world, &id, seed, player.luck(), stage)
        });
        // Nothing comes off while its table is stopped, so nothing is lost.
        let Ok(rolled) = rolled.transpose() else {
            return;
        };
        let BlockEntityData::Brush(brush) = &mut self.world.block_entity_mut(pos).unwrap().data
        else {
            unreachable!()
        };
        if let Some(item) = rolled {
            brush.data.remove("LootTable");
            brush.data.remove("LootTableSeed");
            if let Some(stack) = item.to_nbt(|_| {}) {
                brush.data.insert("item", stack);
            }
        }
        let exit = relative(pos, *brush.face.get_or_insert(face));
        brush.strokes += 1;
        brush.decay = now + 40;
        if brush.strokes < 10 {
            let next = brush.state(state);
            let reveal = brush.strokes == 1;
            if reveal || next != state {
                self.world.brush_previews.push(pos);
            }
            let mut level = blocks!(self);
            if next != state {
                level.set_block(pos, next, flags::NOTIFY);
            }
            level.schedule_tick(pos, 2);
            let effects = level.effects;
            self.apply_effects(effects);
            return;
        }
        if let Some(item) = brush
            .data
            .compound("item")
            .and_then(|v| ItemStack::from_nbt(v).ok())
        {
            let at = [
                f64::from(exit.x) + 0.5,
                f64::from(exit.y) + 0.625,
                f64::from(exit.z) + 0.5,
            ];
            self.spawn_item(at, [0.; 3], item, 0, None);
        }
        let mut level = blocks!(self);
        level.level_event(None, 3008, pos, i32::from(state.id()));
        level.set_block(pos, replacement, flags::DEFAULT);
        let effects = level.effects;
        self.apply_effects(effects);
        self.damage_held_item(index, hand == Hand::Off, 1);
        let player = &mut self.players[index];
        if let Some(draw) = &mut player.draw {
            let stack = player.inventory.slot(draw.slot);
            if stack.is_empty() {
                self.cancel_bow(index);
            } else {
                draw.stack = stack.clone();
            }
        }
    }
}
