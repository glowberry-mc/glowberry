//! Player item use and firing a bow.

use glowberry_protocol::{
    encode,
    item::ItemStack,
    packets::{
        block::{Hand, UseItem},
        play::{self, EntityData, GameMode},
    },
};

use super::{Game, Player, projectiles::Shot};
use crate::{
    enchantments::{self as enchanting, Context as EnchantContext},
    entity::{
        arrow::{Pickup, plain_arrow},
        mob::block_at,
        physics, projectile,
    },
    inventory::{OFF_HAND, same_kind, same_stack},
    vitals::DamageKind,
};

type Contacts = smallvec::SmallVec<[(i32, u16); 4]>;

pub(super) struct Draw {
    pub(super) hand: Hand,
    pub(super) slot: usize,
    pub(super) start: u64,
    pub(super) stack: ItemStack,
    /// Only allocated while a charging spear has recent contacts.
    pub(super) contacts: Option<Box<Contacts>>,
    eat_ticks: Option<u16>,
}

impl Draw {
    pub(super) fn main_hand(&self) -> bool {
        self.hand == Hand::Main
    }

    pub(super) fn still_held(&self, player: &Player) -> bool {
        player.game_mode != GameMode::Spectator
            && !player.vitals.is_dead()
            && self.slot == hand_slot(player, self.hand)
            && same_kind(player.inventory.slot(self.slot), &self.stack)
    }
}

pub(super) fn hand_slot(player: &Player, hand: Hand) -> usize {
    match hand {
        Hand::Main => 36 + player.inventory.selected(),
        Hand::Off => OFF_HAND,
    }
}

fn ammo_slot(player: &Player) -> Option<usize> {
    let main = hand_slot(player, Hand::Main);
    [OFF_HAND, main]
        .into_iter()
        .chain((36..45).chain(9..36).filter(|&slot| slot != main))
        .find(|&slot| {
            matches!(
                player.inventory.slot(slot).item().name(),
                "minecraft:arrow" | "minecraft:tipped_arrow"
            )
        })
}

fn bow_power(ticks: u64) -> f32 {
    let pull = ticks.min(20) as f32 / 20.0;
    (pull * pull + 2.0 * pull) / 3.0
}

impl Player {
    pub(super) fn equipment(&self) -> [(u8, ItemStack); 6] {
        [
            (0, self.inventory.main_hand().clone()),
            (1, self.inventory.off_hand().clone()),
            (2, self.inventory.slot(8).clone()),
            (3, self.inventory.slot(7).clone()),
            (4, self.inventory.slot(6).clone()),
            (5, self.inventory.slot(5).clone()),
        ]
    }

    pub(super) fn shared_flags(&self) -> u8 {
        u8::from(self.projectile_fire > 0)
            | (u8::from(self.sprinting) << 3)
            | self.effects.shared_flags()
    }

    pub(super) fn hands_metadata(&self) -> [(u8, EntityData<'static>); 4] {
        let hands = self
            .draw
            .as_ref()
            .map_or(0, |draw| 1 | (u8::from(draw.hand == Hand::Off) << 1));
        [
            (
                play::ENTITY_TICKS_FROZEN,
                EntityData::VarInt(i32::from(self.frozen_ticks)),
            ),
            (play::LIVING_HAND_STATES, EntityData::Byte(hands)),
            (
                play::ENTITY_SHARED_FLAGS,
                EntityData::Byte(self.shared_flags()),
            ),
            (
                play::LIVING_ARROW_COUNT,
                EntityData::VarInt(i32::from(self.arrows_stuck)),
            ),
        ]
    }
}

impl Game {
    pub(super) fn use_equipped_item(&mut self, index: usize, packet: UseItem) {
        if packet.sequence < 0 {
            self.acknowledge(index, packet.sequence);
            return;
        }
        let player = &self.players[index];
        let slot = hand_slot(player, packet.hand);
        let bow = player.inventory.slot(slot);
        if matches!(
            bow.item().name(),
            "minecraft:carrot_on_a_stick" | "minecraft:warped_fungus_on_a_stick"
        ) {
            self.acknowledge(index, packet.sequence);
            self.boost(index, packet.hand, slot);
            return;
        }
        if bow.item().name() == "minecraft:written_book" {
            self.acknowledge(index, packet.sequence);
            self.open_book(index, slot, packet.hand);
            return;
        }
        if bow.item().name() == "minecraft:fishing_rod" {
            self.use_rod(index, packet, slot);
            return;
        }
        if bow.item().name() == "minecraft:ender_eye" {
            self.use_ender_eye(index, packet, slot);
            return;
        }
        if let Some(kind) = crate::entity::projectile::Thrown::from_item(bow.item()) {
            self.use_throwable(index, packet, slot, kind);
            return;
        }
        let shield = super::combat::can_block(bow);
        let spear = bow.item().spear();
        if !shield && spear.is_none() && bow.item().name() != "minecraft:bow" {
            if self.start_eating(index, packet.hand, slot) {
                self.acknowledge(index, packet.sequence);
            } else {
                self.use_raycast_item(index, packet);
            }
            return;
        }
        self.acknowledge(index, packet.sequence);
        if packet.sequence < 0 {
            return;
        }
        let player = &mut self.players[index];
        if player.draw.is_some()
            || player.game_mode == GameMode::Spectator
            || player.vitals.is_dead()
            || player.awaiting_teleport.is_some()
            || !packet.yaw.is_finite()
            || !packet.pitch.is_finite()
            || shield
                && player
                    .combat
                    .disabled
                    .is_some_and(|(item, _)| item == player.inventory.slot(slot).item())
            || spear.is_some() && packet.hand != Hand::Main
            || !shield
                && spear.is_none()
                && player.game_mode != GameMode::Creative
                && ammo_slot(player).is_none()
        {
            return;
        }
        player.yaw = packet.yaw % 360.0;
        player.pitch = packet.pitch.clamp(-90.0, 90.0);
        player.draw = Some(Draw {
            hand: packet.hand,
            slot,
            start: self.ticks,
            contacts: None,
            stack: player.inventory.slot(slot).clone(),
            eat_ticks: None,
        });
        if let Some(spear) = spear {
            self.combat_sound_except(index, spear.charge_sound);
        }
        self.sync_hands(index);
        self.sync_player_use(index);
    }

    pub(super) fn cancel_bow(&mut self, index: usize) {
        if self.players[index].draw.take().is_some() {
            self.sync_player_use(index);
        }
    }

    pub(super) fn release_bow(&mut self, index: usize) {
        let Some(draw) = self.players[index].draw.take() else {
            return;
        };
        self.sync_player_use(index);
        let player = &mut self.players[index];
        if draw.stack.item().name() != "minecraft:bow"
            || draw.eat_ticks.is_some()
            || !draw.still_held(player)
            || player.awaiting_teleport.is_some()
        {
            return;
        }
        let power = bow_power(self.ticks.saturating_sub(draw.start));
        if power < 0.1 {
            return;
        }
        let creative = player.game_mode == GameMode::Creative;
        let ammo = ammo_slot(player);
        if ammo.is_none() && !creative {
            return;
        }
        let ammunition = ammo.map_or_else(plain_arrow, |slot| {
            player.inventory.slot(slot).with_count(1)
        });
        let ammunition_used = enchanting::modify(
            &draw.stack,
            enchanting::MAIN,
            glowberry_data::enchantments::ValueKind::AmmoUse,
            1.0,
            EnchantContext {
                item: Some(ammunition.item()),
                ..EnchantContext::default()
            },
            None,
        )
        .max(0.0) as i32;
        let infinity = ammunition_used == 0;
        let intangible = ammunition.has_unit_component("minecraft:intangible_projectile");
        let pickup = if creative || infinity || intangible {
            Pickup::Creative
        } else {
            Pickup::Allowed
        };
        if let Some(slot) = ammo.filter(|_| !creative && !infinity) {
            let stack = player.inventory.slot(slot);
            player
                .inventory
                .set_slot(slot, stack.with_count(stack.count() - ammunition_used));
        }
        let (sin_yaw, cos_yaw) = player.yaw.to_radians().sin_cos();
        let (sin_pitch, cos_pitch) = player.pitch.to_radians().sin_cos();
        let mut position = player.actor().eye_position();
        position[1] -= f64::from(0.1_f32);
        let sound_position = player.position;
        let mut inherited = player.known_movement;
        if player.on_ground {
            inherited[1] = 0.0;
        }
        let owner = (player.entity_id, player.uuid.as_u128());
        self.launch_projectile(
            &projectile::ARROW,
            Shot {
                owner,
                position,
                direction: [
                    f64::from(-sin_yaw * cos_pitch),
                    f64::from(-sin_pitch),
                    f64::from(cos_yaw * cos_pitch),
                ],
                inherited,
                speed: power * 3.0,
                spread: 1.0,
                base_damage: 2.0,
                critical: power == 1.0,
                pickup,
                ammunition,
                weapon: draw.stack,
            },
        );
        self.damage_held_item(index, draw.hand == Hand::Off, 1);
        let pitch = 1.0 / (self.rng.next_f32() * 0.4 + 1.2) + power * 0.5;
        self.entity_sound_from(
            "minecraft:entity.arrow.shoot",
            sound_position,
            1.0,
            pitch,
            7,
        );
    }

    pub(super) fn tick_player_use(&mut self, index: usize) {
        let player = &mut self.players[index];
        player.known_movement = std::array::from_fn(|axis| {
            (player.position[axis] - player.last_tick_position[axis]).clamp(-10.0, 10.0)
        });
        player.last_tick_position = player.position;
        if player.draw.as_ref().is_some_and(|draw| {
            !draw.still_held(player) || self.ticks.saturating_sub(draw.start) >= 72000
        }) {
            self.cancel_bow(index);
        }
        if self.players[index].draw.as_ref().is_some_and(|draw| {
            draw.eat_ticks
                .is_some_and(|ticks| self.ticks.saturating_sub(draw.start) >= u64::from(ticks))
        }) && let Some(draw) = self.players[index].draw.take()
        {
            self.finish_eating(index, draw.hand, draw.slot, &draw.stack);
            self.sync_player_use(index);
        }
        self.sync_hands(index);
        self.players[index].sync_enchantment_attributes();
    }

    pub(super) fn start_eating(&mut self, index: usize, hand: Hand, slot: usize) -> bool {
        let Some(player) = self.players.get_mut(index) else {
            return false;
        };
        let stack = player.inventory.slot(slot);
        let Some(meal) = super::food::meal(stack) else {
            return false;
        };
        if player.draw.is_none()
            && player.game_mode != GameMode::Spectator
            && !player.vitals.is_dead()
            && player.awaiting_teleport.is_none()
            && (meal.always
                || player.vitals.food < crate::vitals::MAX_FOOD
                || player.game_mode == GameMode::Creative)
        {
            player.draw = Some(Draw {
                hand,
                slot,
                start: self.ticks,
                contacts: None,
                stack: stack.clone(),
                eat_ticks: Some(meal.ticks),
            });
            self.sync_player_use(index);
        }
        true
    }

    fn sync_hands(&mut self, index: usize) {
        let player = &mut self.players[index];
        let mut equipment = smallvec::SmallVec::<[_; 6]>::new();
        for (slot, stack) in player.equipment() {
            let previous = &mut player.sent_equipment[usize::from(slot)];
            if !same_stack(&stack, previous) {
                *previous = stack.clone();
                equipment.push((slot, stack));
            }
        }
        if equipment.is_empty() {
            return;
        }

        let body = encode(&play::SetEquipment {
            entity_id: player.entity_id,
            slots: &equipment,
        });
        for observer in self
            .players
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != index)
            .map(|(_, p)| p)
        {
            observer.send_bytes(body.clone());
        }
    }

    pub(super) fn sync_player_use(&self, index: usize) {
        let player = &self.players[index];
        self.broadcast(&play::SetEntityData {
            entity_id: player.entity_id,
            values: &player.hands_metadata(),
        });
    }

    pub(super) fn arrow_stuck_in_player(&mut self, index: usize, stuck: bool, burning: bool) {
        let player = &mut self.players[index];
        if player.vitals.is_dead() {
            return;
        }
        player.arrows_stuck = player.arrows_stuck.saturating_add(u8::from(stuck));
        if burning {
            self.set_player_alight(index, 100);
        }
        self.sync_player_use(index);
    }

    /// Burns the player for `ticks`, shortened by fire protection on their armour.
    pub(super) fn set_player_alight(&mut self, index: usize, ticks: i16) {
        let player = &mut self.players[index];
        let reduction = crate::inventory::ARMOUR
            .map(|slot| {
                enchanting::attribute_value(
                    player.inventory.slot(slot),
                    enchanting::armour_mask(slot),
                    "minecraft:burning_time",
                    1.0,
                ) - 1.0
            })
            .sum::<f64>();
        let duration = (f64::from(ticks) * (1.0 + reduction).max(0.0)) as i16;
        player.projectile_fire = player.projectile_fire.max(duration);
    }

    pub(super) fn tick_player_projectiles(&mut self, index: usize) {
        let player = &mut self.players[index];
        if player.wind_origin.is_some() {
            player.wind_grace = player.wind_grace.saturating_sub(1);
            if player.wind_grace == 0 && player.on_ground {
                player.wind_origin = None;
            }
        }
        let mut changed = false;
        let mut burn = false;
        if player.projectile_fire > 0 {
            let position = player.position;
            if self.world.rains_at(block_at(position))
                || physics::in_water(&self.world, [position[0], position[1] + 0.05, position[2]])
            {
                player.projectile_fire = 0;
            } else {
                burn = player.projectile_fire % 20 == 0;
                player.projectile_fire -= 1;
            }
            changed = player.projectile_fire == 0;
        }
        if player.arrows_stuck > 0 {
            if player.arrow_decay == 0 {
                player.arrow_decay =
                    20 * u16::from(30_u8.saturating_sub(player.arrows_stuck).max(1));
            }
            player.arrow_decay -= 1;
            if player.arrow_decay == 0 {
                player.arrows_stuck -= 1;
                changed = true;
            }
        }
        if changed {
            self.sync_player_use(index);
        }
        if burn {
            self.hurt(index, DamageKind::OnFire, 1.0);
        }
    }
}
