//! Player item use, bows, crossbows and tridents.

use glowberry_data::enchantments::Sound as EnchantSound;
use glowberry_data::enchantments::ValueKind;
use glowberry_protocol::{
    encode,
    item::{Component, ComponentType, ComponentValue, ItemStack},
    packets::{
        block::{Hand, UseItem},
        play::{self, EntityData, GameMode},
    },
};

use super::{Game, Player, advancements::Event, projectiles::Shot};
use crate::{
    block::ItemAction,
    enchantments::{self as enchanting, Context as EnchantContext},
    entity::{
        arrow::{Pickup, plain_arrow},
        mob::{Noise, block_at},
        projectile,
    },
    inventory::{OFF_HAND, bundle, equipment, same_kind, same_stack},
    vitals::DamageKind,
};

type Contacts = smallvec::SmallVec<[(i32, u32); 4]>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum UseAction {
    Eat(u16),
    Bundle,
    Block,
    Spear,
    Spyglass,
    Horn(u16),
    Brush,
    Shoot,
}

pub(super) struct Draw {
    pub(super) hand: Hand,
    pub(super) slot: usize,
    pub(super) start: u64,
    pub(super) stack: ItemStack,
    /// Only allocated while a charging spear has recent contacts.
    pub(super) contacts: Option<Box<Contacts>>,
    /// Replacing the stack with air leaves the original item in use until the next tick.
    pub(super) replaced: bool,
    pub(super) action: UseAction,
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

const CHARGED: &str = "minecraft:charged_projectiles";
const INTANGIBLE: &str = "minecraft:intangible_projectile";
const CROSSBOW: &str = "minecraft:crossbow";
const TRIDENT: &str = "minecraft:trident";

struct Horn {
    sound: Box<str>,
    /// How far it carries, if the sound itself says.
    range: Option<f32>,
    volume: f32,
    /// In ticks.
    duration: u16,
}

fn horn(stack: &ItemStack) -> Option<Horn> {
    use glowberry_nbt::{Limits, read_network};
    let key = "minecraft:instrument";
    let registry = glowberry_data::SyncedRegistry::get(key)?;
    let id = match enchanting::component(stack, key) {
        Some(Some(Component::Other(ComponentValue::VarInt(id)))) => {
            usize::try_from(id.checked_sub(1)?).ok()?
        }
        None => registry.id_of(stack.item().default_component(key)?.as_str()?)? as usize,
        _ => return None,
    };
    registry.entries.get(id)?;
    let tag = read_network(&*registry.entry_nbt(id), Limits::network()).ok()?;
    let fields = tag.as_compound()?;
    // A pack can name a sound that only its resource pack has.
    let named = fields.compound("sound_event");
    Some(Horn {
        sound: match named {
            Some(sound) => sound.str("sound_id")?.into(),
            None => fields.str("sound_event")?.into(),
        },
        range: named.and_then(|sound| sound.float("range")),
        volume: fields.float("range")? / 16.,
        duration: (fields.float("use_duration")? * 20.) as u16,
    })
}

fn charged(stack: &ItemStack) -> &[ComponentValue] {
    match enchanting::component(stack, CHARGED) {
        Some(Some(Component::Other(ComponentValue::List(shots)))) => shots,
        _ => &[],
    }
}

pub(super) fn charge_ticks(stack: &ItemStack) -> u64 {
    (enchanting::projectile_value(stack, ValueKind::ChargeTime, 1.25) * 20.0) as u64
}

fn ammo_slot(player: &Player, crossbow: bool) -> Option<usize> {
    let main = hand_slot(player, Hand::Main);
    [OFF_HAND, main]
        .into_iter()
        .chain((36..45).chain(9..36).filter(|&slot| slot != main))
        .find(|&slot| {
            let item = player.inventory.slot(slot).item();
            glowberry_data::tags::item::ARROWS.contains(item.0)
                || crossbow
                    && (slot == main || slot == OFF_HAND)
                    && item.name() == projectile::ROCKET.name
        })
}

struct Ammunition {
    stack: ItemStack,
    shots: usize,
    free: bool,
}

fn take_ammo(
    player: &mut Player,
    weapon: &ItemStack,
    context: EnchantContext,
    shots: usize,
) -> Option<Ammunition> {
    let creative = player.game_mode == GameMode::Creative;
    let Some(slot) = ammo_slot(player, weapon.item().name() == CROSSBOW) else {
        return creative.then(|| Ammunition {
            stack: plain_arrow(),
            shots,
            free: true,
        });
    };
    let stack = player.inventory.slot(slot);
    let used = if creative {
        0
    } else {
        enchanting::ammo_use(weapon, stack, context)
    };
    let primary = (0..=stack.count()).contains(&used);
    // Multishot still makes its extra copies when the first shot fails.
    let shots = shots - usize::from(!primary);
    let ammo = stack.with_count(if primary { used.max(1) } else { 1 });
    // Negative costs can exceed the normal stack limit. Saves only accept up to 99.
    if used != 0
        && let Some(left) = stack.count().checked_sub(used)
        && (0..=99).contains(&left)
    {
        player.inventory.set_slot(slot, stack.with_count(left));
    }
    Some(Ammunition {
        stack: ammo,
        shots,
        free: !primary || used == 0,
    })
}

pub(super) fn load_shots(
    stack: &ItemStack,
    ammo: ItemStack,
    count: usize,
    free: bool,
) -> ItemStack {
    let copy = (count > 1 || free).then(|| copy_ammo(&ammo.with_count(1)));
    let shots = (0..count)
        .map(|i| {
            ComponentValue::Stack(if i == 0 && !free {
                ammo.clone()
            } else {
                copy.as_ref().unwrap().clone()
            })
        })
        .collect();
    stack.with_component(
        ComponentType::from_name(CHARGED).unwrap(),
        Some(Component::Other(ComponentValue::List(shots))),
    )
}

fn copy_ammo(ammo: &ItemStack) -> ItemStack {
    ammo.with_component(
        ComponentType::from_name(INTANGIBLE).unwrap(),
        Some(Component::Other(ComponentValue::Nbt(
            glowberry_nbt::Tag::compound(glowberry_nbt::Compound::new()),
        ))),
    )
}

impl Player {
    fn shot(
        &self,
        ammunition: ItemStack,
        weapon: ItemStack,
        speed: f32,
        critical: bool,
        angle: f32,
    ) -> Shot {
        let (sy, cy) = self.yaw.to_radians().sin_cos();
        let (sp, cp) = self.pitch.to_radians().sin_cos();
        let (side, forward) = angle.to_radians().sin_cos();
        let mut position = self.actor().eye_position();
        let rocket = ammunition.item().name() == projectile::ROCKET.name;
        position[1] -= if rocket { 0.15 } else { f64::from(0.1_f32) };
        let inherited = match (weapon.item().name(), self.known_movement) {
            (CROSSBOW, _) => [0.0; 3],
            (_, [x, _, z]) if self.on_ground => [x, 0.0, z],
            (_, motion) => motion,
        };
        Shot {
            owner: (self.entity_id, self.uuid.as_u128()),
            position,
            direction: [
                side * cy - forward * sy * cp,
                -forward * sp,
                side * sy + forward * cy * cp,
            ]
            .map(f64::from),
            inherited,
            speed,
            spread: 1.0,
            base_damage: 2.0,
            critical,
            pickup: if self.game_mode == GameMode::Creative
                || ammunition.has_unit_component(INTANGIBLE)
            {
                Pickup::Creative
            } else {
                Pickup::Allowed
            },
            // A rocket carries the whole charge, but only one arrow can be recovered.
            ammunition: if rocket || ammunition.count() == 1 {
                ammunition
            } else {
                ammunition.with_count(1)
            },
            weapon,
        }
    }
}

fn bow_power(ticks: u64) -> f32 {
    let pull = ticks.min(20) as f32 / 20.0;
    (pull * pull + 2.0 * pull) / 3.0
}

impl Player {
    // New bodies and splash bottles have no ignition delay. Dry turns,
    // death and environmental extinguishing restore the full delay.
    pub(super) const FRESH_FIRE: i16 = 0;

    pub(super) fn extinguish(&mut self) {
        self.projectile_fire = -20;
    }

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
        u8::from(self.motion.flames())
            | (u8::from(self.sneaking) << 1)
            | (u8::from(self.sprinting) << 3)
            | (u8::from(self.motion.swimming()) << 4)
            | (u8::from(self.gliding()) << 7)
            | (u8::from(self.game_mode == play::GameMode::Spectator) << 5)
            | self.effects.shared_flags()
    }

    fn take_draw(&mut self) -> Option<Draw> {
        let draw = self.draw.take()?;
        // Lowering the item clears the use bit but keeps the hand until the next use.
        self.combat.last_use_offhand = draw.hand == Hand::Off;
        Some(draw)
    }

    pub(super) fn hands_metadata(&self) -> [(u8, EntityData<'static>); 5] {
        let offhand = self
            .draw
            .as_ref()
            .map_or(self.combat.last_use_offhand, |draw| draw.hand == Hand::Off);
        let hands = u8::from(self.draw.is_some())
            | (u8::from(offhand) << 1)
            | (u8::from(self.combat.spin.is_some()) << 2);
        [
            (
                play::ENTITY_TICKS_FROZEN,
                EntityData::VarInt(i32::from(self.frozen_ticks)),
            ),
            (play::LIVING_HAND_STATES, EntityData::Byte(hands)),
            (play::ENTITY_POSE, EntityData::Pose(self.pose())),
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
        let player = &mut self.players[index];
        let slot = hand_slot(player, packet.hand);
        // The client's aim can change between movement reports, even if use does nothing.
        if !player.inventory.slot(slot).is_empty()
            && player.awaiting_teleport.is_none()
            && packet.yaw.is_finite()
            && packet.pitch.is_finite()
        {
            player.turn(packet.yaw % 360., packet.pitch);
        }
        let bow = player.inventory.slot(slot);
        if player.game_mode == GameMode::Spectator || player.cooldowns.blocks(bow) {
            self.acknowledge(index, packet.sequence);
            return;
        }
        if matches!(
            bow.item().name(),
            "minecraft:carrot_on_a_stick" | "minecraft:warped_fungus_on_a_stick"
        ) {
            self.acknowledge(index, packet.sequence);
            self.boost(index, packet.hand, slot);
            return;
        }
        if bow.item().name() == "minecraft:map" {
            self.acknowledge(index, packet.sequence);
            self.start_map(index, slot);
            return;
        }
        if bow.item().name() == "minecraft:written_book" {
            self.acknowledge(index, packet.sequence);
            self.open_book(index, slot, packet.hand);
            return;
        }
        if bow.item().name() == projectile::ROCKET.name {
            self.acknowledge(index, packet.sequence);
            let player = &mut self.players[index];
            if player.gliding() && packet.yaw.is_finite() && packet.pitch.is_finite() {
                self.use_rocket(index, packet.hand, None);
            }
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
        let held = bow.item();
        let item = held.name();
        let can_use = player.game_mode != GameMode::Spectator
            && !player.vitals.is_dead()
            && player.awaiting_teleport.is_none()
            && packet.yaw.is_finite()
            && packet.pitch.is_finite();
        let can_start = can_use && player.draw.is_none();
        let utility = self.rules.item_action(held);
        if utility == Some(ItemAction::KnowledgeBook) {
            if can_start {
                self.read_recipes(index, packet.hand);
            }
            self.acknowledge(index, packet.sequence);
            return;
        }
        let action = if bundle::contents(bow).is_some() {
            UseAction::Bundle
        } else if utility == Some(ItemAction::Horn) {
            let Some(horn) = horn(bow).filter(|_| can_start) else {
                self.acknowledge(index, packet.sequence);
                return;
            };
            let player = &mut self.players[index];
            let pos = player.position;
            player.statistics.used(held);
            player.start_cooldown(item, horn.duration);
            let entity_id = player.entity_id;
            let source = play::SoundSource::Records as i32;
            if let Some(sound) = glowberry_data::SoundEventId::from_name(&horn.sound)
                .filter(|_| horn.range.is_none())
            {
                self.broadcast_entity_sound(
                    pos,
                    super::mobs::earshot(horn.volume),
                    Some(index),
                    |seed| {
                        encode(&glowberry_protocol::packets::block::EntitySound {
                            sound,
                            source,
                            entity_id,
                            volume: horn.volume,
                            pitch: 1.,
                            seed,
                        })
                    },
                );
            } else {
                self.body_sound(
                    Noise {
                        name: &horn.sound,
                        range: horn.range,
                    },
                    pos,
                    horn.volume,
                    1.,
                    source,
                    Some(index),
                );
            }
            UseAction::Horn(horn.duration)
        } else if utility == Some(ItemAction::Spyglass) {
            if can_start {
                self.players[index].statistics.used(held);
            }
            UseAction::Spyglass
        } else if matches!(item, "minecraft:bow" | CROSSBOW | TRIDENT) {
            UseAction::Shoot
        } else {
            if self.start_eating(index, packet.hand, slot) {
                self.acknowledge(index, packet.sequence);
                return;
            }
            let player = &mut self.players[index];
            let stack = player.inventory.slot(slot);
            if let Some(wearable) = equipment::player_wearable(stack).filter(|w| w.swappable) {
                let before = player.inventory.worn();
                if can_start && player.inventory.equip(slot) {
                    player.statistics.used(held);
                    // Equipment changes are silent until the player's first tick.
                    if player.age != 0
                        && let Some(sound) = wearable.sound
                    {
                        let pos = player.position;
                        self.entity_sound_from(sound.name(), pos, 1., 1., 7);
                    }
                    self.wardrobe_events(index, before);
                    self.throw_from_inventory(index);
                }
                self.acknowledge(index, packet.sequence);
                return;
            }
            if super::combat::can_block(stack) {
                UseAction::Block
            } else if super::combat::weapon::kinetic(stack).is_some() {
                UseAction::Spear
            } else {
                self.use_raycast_item(index, packet);
                return;
            }
        };
        self.acknowledge(index, packet.sequence);
        let bow = self.players[index].inventory.slot(slot);
        let loaded = item == CROSSBOW && !charged(bow).is_empty();
        let trident = item == TRIDENT;
        let usable = !trident || self.can_use_trident(index, bow);
        let player = &mut self.players[index];
        let firing = can_use
            && loaded
            && player.draw.as_ref().is_some_and(|draw| {
                draw.slot == slot && draw.action == UseAction::Shoot && draw.still_held(player)
            });
        if !(can_start || firing)
            || !usable
            || action == UseAction::Shoot
                && !trident
                && !loaded
                && player.game_mode != GameMode::Creative
                && ammo_slot(player, item == CROSSBOW).is_none()
        {
            return;
        }
        if loaded {
            if firing {
                self.players[index].take_draw();
                self.sync_player_use(index);
            }
            self.fire_crossbow(index, packet.hand, slot);
            return;
        }
        let draw = Draw {
            hand: packet.hand,
            slot,
            start: self.ticks,
            contacts: None,
            replaced: false,
            stack: player.inventory.slot(slot).clone(),
            action,
        };
        self.begin_use(index, draw);
        if action == UseAction::Spear
            && let Some(sound) =
                super::combat::weapon::kinetic(self.players[index].inventory.slot(slot))
                    .and_then(|k| k.sound)
        {
            self.combat_sound_except(index, sound);
        }
        if action == UseAction::Spyglass {
            self.combat_sound_except(index, "minecraft:item.spyglass.use");
        }
        self.sync_hands(index, Some(packet.hand));
        self.sync_player_use(index);
    }

    pub(super) fn begin_use(&mut self, index: usize, draw: Draw) {
        self.use_event(
            index,
            &draw.stack,
            glowberry_data::game_event::ITEM_INTERACT_START,
        );
        let player = &mut self.players[index];
        if matches!(draw.action, UseAction::Horn(_)) {
            self.world.caused_event(
                &self.rules,
                glowberry_data::game_event::INSTRUMENT_PLAY,
                player.position,
                false,
                player.cause(),
            );
        }
        player.draw = Some(draw);
    }

    fn use_event(&mut self, index: usize, stack: &ItemStack, event: u16) {
        let player = &self.players[index];
        if self.world.listening() && player.game_mode != GameMode::Spectator {
            let key = "minecraft:use_effects";
            let vibrates = match enchanting::component(stack, key) {
                Some(Some(Component::Other(ComponentValue::Record(values)))) => {
                    !matches!(values.get(1), Some(ComponentValue::Bool(false)))
                }
                None => stack
                    .item()
                    .default_component(key)
                    .is_none_or(|data| data["interact_vibrations"] != false),
                _ => true,
            };
            if vibrates {
                self.world.caused_event(
                    &self.rules,
                    event,
                    player.position,
                    player.sneaking,
                    player.cause(),
                );
            }
        }
    }

    fn stop_using(&mut self, index: usize) -> Option<Draw> {
        let player = &mut self.players[index];
        let draw = player.take_draw()?;
        // Nobody hears of an item that is used up, thrown away or cleared.
        if draw.replaced || !player.inventory.slot(draw.slot).is_empty() {
            self.use_event(
                index,
                &draw.stack,
                glowberry_data::game_event::ITEM_INTERACT_FINISH,
            );
        }
        self.sync_player_use(index);
        Some(draw)
    }

    pub(super) fn cancel_bow(&mut self, index: usize) {
        self.stop_using(index);
    }

    pub(super) fn release_bow(&mut self, index: usize) {
        // Changing slots or swapping hands cancels the view silently.
        if self.players[index]
            .draw
            .as_ref()
            .is_some_and(|draw| draw.action == UseAction::Spyglass)
        {
            self.combat_sound_except(index, "minecraft:item.spyglass.stop_using");
        }
        let Some(draw) = self.stop_using(index) else {
            return;
        };
        let ticks = self.ticks.saturating_sub(draw.start);
        let player = &mut self.players[index];
        if draw.action != UseAction::Shoot
            || !draw.still_held(player)
            || player.awaiting_teleport.is_some()
        {
            return;
        }
        match draw.stack.item().name() {
            CROSSBOW if charged(&draw.stack).is_empty() && ticks >= charge_ticks(&draw.stack) => {
                self.load_crossbow(index, draw.slot, draw.stack)
            }
            TRIDENT if ticks >= 10 => self.release_trident(index, draw),
            "minecraft:bow" => {
                let power = bow_power(ticks);
                if power < 0.1 {
                    return;
                }
                let context = player.enchantment_context(&self.world);
                let Some(ammo) = take_ammo(player, &draw.stack, context, 1) else {
                    return;
                };
                player.statistics.used(draw.stack.item());
                let pos = player.position;
                if ammo.shots != 0 {
                    let mut shot =
                        player.shot(ammo.stack, draw.stack, power * 3.0, power == 1.0, 0.0);
                    if ammo.free {
                        shot.pickup = Pickup::Creative;
                    }
                    self.launch_projectile(&projectile::ARROW, shot);
                    self.damage_held_item(index, draw.hand == Hand::Off, 1);
                }
                let pitch = 1.0 / (self.rng.next_f32() * 0.4 + 1.2) + power * 0.5;
                self.entity_sound_from("minecraft:entity.arrow.shoot", pos, 1.0, pitch, 7);
            }
            _ => {}
        }
    }

    fn load_crossbow(&mut self, index: usize, slot: usize, stack: ItemStack) {
        let player = &mut self.players[index];
        let context = player.enchantment_context(&self.world);
        let count = enchanting::modify(
            &stack,
            enchanting::ANY,
            ValueKind::ProjectileCount,
            1.0,
            context,
            None,
        )
        .clamp(1.0, 1024.0) as usize;
        let Some(ammo) = take_ammo(player, &stack, context, count) else {
            return;
        };
        if ammo.shots == 0 {
            return;
        }
        let loaded = load_shots(&stack, ammo.stack, ammo.shots, ammo.free);
        if let Some(active) = &mut player.draw {
            active.stack = loaded.clone();
        }
        player.inventory.set_slot(slot, loaded);
        let pos = player.position;
        let pitch = 1.0 / (self.rng.next_f32() * 0.5 + 1.0) + 0.2;
        if let Some(sound) = enchanting::sound(
            &stack,
            EnchantSound::ChargeEnd,
            "minecraft:item.crossbow.loading_end",
        ) {
            self.entity_sound_from(sound, pos, 1.0, pitch, 7);
        }
    }

    fn fire_crossbow(&mut self, index: usize, hand: Hand, slot: usize) {
        let player = &mut self.players[index];
        let loaded = player.inventory.slot(slot).clone();
        let shots = charged(&loaded);
        let weapon = loaded.with_component(ComponentType::from_name(CHARGED).unwrap(), None);
        let spread = enchanting::modify(
            &weapon,
            enchanting::ANY,
            ValueKind::ProjectileSpread,
            0.0,
            player.enchantment_context(&self.world),
            None,
        );
        let step = 2.0 * spread / (shots.len().saturating_sub(1).max(1) as f32);
        let offset = if shots.len().is_multiple_of(2) {
            0.5
        } else {
            0.0
        };
        let speed = if shots.iter().any(
            |v| matches!(v, ComponentValue::Stack(s) if s.item().name() == projectile::ROCKET.name),
        ) {
            1.6
        } else {
            3.15
        };
        let pos = player.position;
        player.statistics.used(loaded.item());
        player.inventory.set_slot(slot, weapon);
        let high = self.rng.below(2) == 0;
        for (i, ammo) in shots.iter().enumerate() {
            let ComponentValue::Stack(ammo) = ammo else {
                continue;
            };
            let player = &self.players[index];
            let weapon = player.inventory.slot(slot);
            if weapon.is_empty() {
                break;
            }
            // Work outwards from the centre, alternating left and right.
            let side = if i.is_multiple_of(2) {
                (i / 2) as f32
            } else {
                -(i.div_ceil(2) as f32)
            };
            let angle = (offset + side) * step;
            let rocket = ammo.item().name() == projectile::ROCKET.name;
            let shot = player.shot(ammo.clone(), weapon.clone(), speed, true, angle);
            self.launch_projectile(
                if rocket {
                    &projectile::ROCKET
                } else {
                    &projectile::ARROW
                },
                shot,
            );
            self.damage_held_item(index, hand == Hand::Off, if rocket { 3 } else { 1 });
            let pitch = if i == 0 {
                1.0
            } else {
                1.0 / (self.rng.next_f32() * 0.5 + 1.8)
                    + if high == (i % 2 == 1) { 0.63 } else { 0.43 }
            };
            self.entity_sound_from("minecraft:item.crossbow.shoot", pos, 1.0, pitch, 7);
        }
        let fired = self.players[index].inventory.slot(slot).clone();
        self.trigger(
            index,
            "minecraft:shot_crossbow",
            Event {
                item: Some(&fired),
                ..Default::default()
            },
        );
        self.sync_hands(index, None);
    }

    fn tick_crossbow(&mut self, index: usize) {
        let player = &self.players[index];
        let Some(draw) = player
            .draw
            .as_ref()
            .filter(|draw| draw.stack.item().name() == CROSSBOW && charged(&draw.stack).is_empty())
        else {
            return;
        };
        let elapsed = self.ticks.saturating_sub(draw.start);
        let duration = charge_ticks(&draw.stack);
        if elapsed > duration {
            // Charging leaves the hand raised. Only an explicit release ends use audibly.
            if player.awaiting_teleport.is_none() {
                self.load_crossbow(index, draw.slot, draw.stack.clone());
            }
            return;
        }
        let sound = if elapsed == duration.div_ceil(5) + 1 {
            enchanting::sound(
                &draw.stack,
                EnchantSound::ChargeStart,
                "minecraft:item.crossbow.loading_start",
            )
        } else if elapsed == (duration / 2) + 2 {
            enchanting::sound(
                &draw.stack,
                EnchantSound::ChargeMiddle,
                "minecraft:item.crossbow.loading_middle",
            )
        } else {
            None
        };
        if let Some(sound) = sound {
            self.entity_sound_from(sound, player.position, 0.5, 1.0, 7);
        }
    }

    fn can_use_trident(&self, index: usize, stack: &ItemStack) -> bool {
        if super::survival::tool_damage(stack).is_some_and(|(damage, max)| damage >= max - 1) {
            return false;
        }
        let player = &self.players[index];
        enchanting::projectile_value(stack, ValueKind::SpinStrength, 0.0) <= 0.0
            || projectile::touches_water(&self.world, player.hitbox())
            || player.in_rain(&self.world)
    }

    fn release_trident(&mut self, index: usize, draw: Draw) {
        if !self.can_use_trident(index, &draw.stack) {
            return;
        }
        self.players[index].statistics.used(draw.stack.item());
        self.damage_held_item(index, draw.hand == Hand::Off, 1);
        let player = &mut self.players[index];
        let stack = player.inventory.slot(draw.slot).clone();
        let strength = enchanting::projectile_value(&stack, ValueKind::SpinStrength, 0.0);
        if strength > 0.0 {
            self.start_spin(index, stack, strength);
            return;
        }
        let shot = player.shot(stack.with_count(1), ItemStack::EMPTY, 2.5, false, 0.0);
        if player.game_mode != GameMode::Creative {
            player
                .inventory
                .set_slot(draw.slot, stack.with_count(stack.count() - 1));
        }
        let pos = shot.position;
        let slot = self.launch_projectile(&projectile::TRIDENT, shot);
        let entity_id = self.entities.arrow(slot).id;
        self.pair_visible(
            slot,
            entity_id,
            self.shared.config.entity_broadcast_range.get(),
        );
        let sound =
            glowberry_data::SoundEventId::from_name("minecraft:item.trident.throw").unwrap();
        self.broadcast_entity_sound(pos, 16., None, |seed| {
            encode(&glowberry_protocol::packets::block::EntitySound {
                sound,
                source: play::SoundSource::Players as i32,
                entity_id,
                volume: 1.,
                pitch: 1.,
                seed,
            })
        });
    }

    pub(super) fn tick_player_use(&mut self, index: usize) {
        let player = &mut self.players[index];
        player.age = player.age.wrapping_add(1);
        let changed = block_at(player.last_tick_position) != block_at(player.position);
        player.known_movement = std::array::from_fn(|axis| {
            (player.position[axis] - player.last_tick_position[axis]).clamp(-10.0, 10.0)
        });
        player.last_tick_position = player.position;
        if let Some(draw) = &mut player.draw
            && draw.action == UseAction::Bundle
            && let held = player.inventory.slot(draw.slot)
            && held.item() == draw.stack.item()
            && !same_kind(held, &draw.stack)
        {
            draw.stack = held.clone();
        }
        if player.draw.as_ref().is_some_and(|draw| {
            let limit = match draw.action {
                UseAction::Brush | UseAction::Bundle => 200,
                UseAction::Spyglass => 1_200,
                UseAction::Horn(duration) => u64::from(duration),
                _ => 72_000,
            };
            !draw.still_held(player) || self.ticks.saturating_sub(draw.start) >= limit
        }) {
            self.cancel_bow(index);
        }
        if let Some(draw) = &self.players[index].draw
            && draw.action == UseAction::Brush
        {
            self.tick_brush(index, draw.hand, self.ticks.saturating_sub(draw.start));
        }
        if self.players[index].draw.is_some() {
            self.using_item_criteria(index);
        }
        if let Some(draw) = &self.players[index].draw
            && let UseAction::Eat(ticks) = draw.action
        {
            let elapsed = self.ticks.saturating_sub(draw.start);
            let left = u64::from(ticks).saturating_sub(elapsed);
            if left == 0 {
                let player = &mut self.players[index];
                let draw = player.take_draw().unwrap();
                // More of it may have come or gone since the first bite.
                let some_left = player.game_mode == GameMode::Creative
                    || player.inventory.slot(draw.slot).count() > 1;
                self.finish_eating(index, draw.hand, draw.slot, &draw.stack);
                if some_left {
                    self.use_event(
                        index,
                        &draw.stack,
                        glowberry_data::game_event::ITEM_INTERACT_FINISH,
                    );
                }
                self.sync_player_use(index);
            } else if left % 4 == 3 && elapsed > 1 + u64::from(ticks) * 7 / 32 {
                self.food_sound(
                    super::effects::Living::Player(index),
                    &draw.stack.clone(),
                    false,
                );
            }
        }
        if let Some(draw) = &mut self.players[index].draw
            && draw.action == UseAction::Bundle
        {
            let elapsed = self.ticks.saturating_sub(draw.start);
            if (elapsed == 1 || elapsed >= 13 && (elapsed - 13).is_multiple_of(2))
                && let Some(drop) = bundle::remove(&mut draw.stack, 0, ItemStack::count)
            {
                let (slot, stack) = (draw.slot, draw.stack.clone());
                let player = &mut self.players[index];
                player.statistics.used(stack.item());
                player.inventory.set_slot(slot, stack);
                self.drop_from_player(index, drop, false);
                self.bundle_sound(index, "minecraft:item.bundle.remove_one");
                self.bundle_sound(index, "minecraft:item.bundle.drop_contents");
            }
        }
        self.players[index].tick_cooldowns();
        self.tick_crossbow(index);
        self.sync_hands(index, None);
        self.tick_boots(index, changed);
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
            && !player.cooldowns.blocks(stack)
            && (meal.food.is_none_or(|food| food.always)
                || player.vitals.food < crate::vitals::MAX_FOOD
                || player.game_mode == GameMode::Creative)
        {
            if meal.ticks == 0 {
                let stack = stack.clone();
                self.finish_eating(index, hand, slot, &stack);
                return true;
            }
            let draw = Draw {
                hand,
                slot,
                start: self.ticks,
                contacts: None,
                replaced: false,
                stack: stack.clone(),
                action: UseAction::Eat(meal.ticks),
            };
            self.begin_use(index, draw);
            self.sync_hands(index, Some(hand));
            self.sync_player_use(index);
        }
        true
    }

    fn sync_hands(&mut self, index: usize, raised: Option<Hand>) {
        let raised = raised.map(|hand| u8::from(hand == Hand::Off));
        let player = &mut self.players[index];
        let mut equipment = smallvec::SmallVec::<[_; 6]>::new();
        let mut swapped = false;
        for (slot, stack) in player.equipment() {
            let previous = &player.sent_equipment[usize::from(slot)];
            let changed = !same_stack(&stack, previous);
            if changed {
                if slot == 0 {
                    swapped = same_stack(&stack, &player.sent_equipment[1])
                        && same_stack(player.inventory.off_hand(), previous);
                }
                if slot == 2 {
                    player.boots_changed = true;
                }
                player.gear_changed(usize::from(slot), &stack);
                player.statistics.scores_changed = true;
                player.sent_equipment[usize::from(slot)] = stack.clone();
                player.beacon.ranges = None;
            }
            // The client needs the held stack before the use pose, even if it hasn't changed.
            if raised == Some(slot) || changed && (!swapped || slot >= 2) {
                equipment.push((slot, stack));
            }
        }
        let retuned = std::mem::take(&mut player.pending_attributes);
        if !swapped && equipment.is_empty() && retuned.is_empty() {
            return;
        }

        let entity_id = player.entity_id;
        // Vanilla signals the exchange separately from any armour changed this tick.
        let swap = swapped.then(|| {
            encode(&play::EntityEvent {
                entity_id,
                event: 55,
            })
        });
        let gear = (!equipment.is_empty()).then(|| {
            encode(&play::SetEquipment {
                entity_id,
                slots: &equipment,
            })
        });
        for observer in self.players.iter().filter(|p| p.peers.contains(&entity_id)) {
            for body in swap.iter().chain(&gear) {
                observer.send_bytes(body.clone());
            }
        }
        self.send_player_attributes(index, retuned);
    }

    pub(super) fn sync_player_use(&mut self, index: usize) {
        if let Some(stream) = &mut self.players[index].stream {
            stream.metadata_changed();
        }
        let player = &self.players[index];
        self.broadcast_player(
            player.entity_id,
            encode(&play::SetEntityData {
                entity_id: player.entity_id,
                values: &player.hands_metadata(),
            }),
        );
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
        let duration = (f64::from(ticks) * (1.0 + reduction).max(0.0)).ceil() as i16;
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
        // Observers see the flag sampled before this turn's block contact.
        let lit = player.projectile_fire > 0 && player.game_mode != GameMode::Creative;
        let mut changed = player.motion.flames() != lit;
        player.motion.set_flames(lit);
        let burn = lit && player.projectile_fire % 20 == 0 && !player.game_mode.is_invulnerable();
        if player.game_mode == GameMode::Spectator && player.projectile_fire > 1 {
            player.projectile_fire = 1;
        } else if player.projectile_fire > 0 {
            player.projectile_fire -= 1;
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
        // Lava deals its own hit. Splitting it into a burn and the
        // remaining lava damage changes armour mitigation.
        if burn
            && crate::entity::physics::fluid_over(&self.world, self.players[index].position)
                != Some(false)
        {
            self.hurt(index, DamageKind::OnFire, 1.0);
        }
    }
}

#[cfg(test)]
pub(super) mod tests;
