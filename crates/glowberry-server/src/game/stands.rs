//! Armour stands: placing, dressing, breaking and their turn in the entity
//! list. A stand that has settled only looks at the blocks around it.
use bytes::Bytes;
use glowberry_data::{
    Aabb, DamageKind, EntityTypeId, EquipmentSlot, StaticRegistry, block as blocks, game_event,
    property::Direction, tags::damage_type as harm,
};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{
    encode,
    item::{Component, ComponentType, ItemStack},
    packets::{
        block::{BlockHit, BlockPos, Hand},
        play::{self, AttributeModifier, EntityData, GameMode, PositionDelta, PositionPath},
    },
    text::Text,
};
use smallvec::SmallVec;

use super::{
    Game,
    bows::hand_slot,
    effects::Living,
    mobs::{
        distance_squared, distance_to_box,
        utility::{egg_data, name},
    },
    projectiles::HitSource,
};
use crate::{
    block::{BlockWorld, Placing, UseResult},
    enchantments,
    entity::{
        CARTS, Entities, STANDS, Slot,
        cart::Kind,
        current::Immersion,
        intersects,
        mob::block_at,
        physics,
        stand::{self, Flags, Stand},
    },
    vitals::Landing,
    world::chunk::ChunkPos,
};

/// A hit this many ticks after the last one still counts as the second.
const SECOND_HIT: u32 = 5;
/// Below this much health a burnt stand falls apart.
const SPENT: f32 = 0.5;
const NEUTRAL: i32 = 6;

fn stand_type() -> EntityTypeId {
    EntityTypeId::from_name(stand::NAME).expect("vanilla entity type")
}

fn title(stand: &Stand) -> Option<Text> {
    let name = stand.extra.as_ref()?.get("CustomName")?;
    Some(Text::from_nbt(name.clone()))
}

fn shared_flags(stand: &Stand) -> u8 {
    let effects = stand.effects.shared_flags();
    let burning = stand.fire > 0 || stand.extra_flag("HasVisualFire");
    let glowing = stand.glowing() || effects & 64 != 0;
    u8::from(burning) | u8::from(stand.is(Flags::INVISIBLE)) << 5 | u8::from(glowing) << 6
}

/// Everything a client can't assume, or what can change without a command.
/// Effects never show their swirls on a stand.
fn metadata(stand: &Stand, full: bool) -> Bytes {
    let title = title(stand);
    let mut values = SmallVec::<[(u8, EntityData); 16]>::new();
    let mut put = |slot, value, plain: bool| {
        if !full || !plain {
            values.push((slot, value));
        }
    };
    let flags = shared_flags(stand);
    put(
        play::ENTITY_SHARED_FLAGS,
        EntityData::Byte(flags),
        flags == 0,
    );
    put(
        play::ENTITY_AIR_SUPPLY,
        EntityData::VarInt(i32::from(stand.air)),
        stand.air == 300,
    );
    put(
        play::ENTITY_CUSTOM_NAME,
        EntityData::OptionalText(title.as_ref()),
        title.is_none(),
    );
    put(play::LIVING_HEALTH, EntityData::Float(stand.health), false);
    if full {
        for (slot, on) in [
            (
                play::ENTITY_CUSTOM_NAME_VISIBLE,
                stand.extra_flag("CustomNameVisible"),
            ),
            (play::ENTITY_SILENT, stand.is(Flags::SILENT)),
            (play::ENTITY_NO_GRAVITY, stand.is(Flags::NO_GRAVITY)),
        ] {
            put(slot, EntityData::Bool(on), !on);
        }
        put(
            play::ENTITY_TICKS_FROZEN,
            EntityData::VarInt(i32::from(stand.frozen_ticks)),
            stand.frozen_ticks == 0,
        );
        let flags = stand.client_flags();
        put(play::STAND_FLAGS, EntityData::Byte(flags), flags == 0);
        for (part, angles) in stand.turned() {
            put(
                play::STAND_POSE + part as u8,
                EntityData::Rotations(angles),
                false,
            );
        }
    }
    encode(&play::SetEntityData {
        entity_id: stand.id,
        values: &values,
    })
}

pub(super) fn pairing(stand: &Stand) -> SmallVec<[Bytes; 3]> {
    let mut packets = smallvec::smallvec![
        encode(&play::AddEntity {
            entity_id: stand.id,
            uuid: uuid::Uuid::from_u128(stand.uuid),
            kind: i32::from(stand_type().0),
            position: stand.sent_pos,
            yaw: stand.yaw,
            pitch: stand.pitch,
            head_yaw: stand.yaw,
            data: 0,
            velocity: stand.sent_vel.map(f64::from),
        }),
        metadata(stand, true)
    ];
    if stand.scale() != 1.0 {
        let none: &[AttributeModifier] = &[];
        let scale = StaticRegistry::get("minecraft:attribute")
            .and_then(|registry| registry.id_of("minecraft:scale"))
            .expect("vanilla attribute");
        packets.push(encode(&play::UpdateAttributes {
            entity_id: stand.id,
            attributes: &[(scale as i32, f64::from(stand.scale()), none)],
        }));
    }
    let gear: SmallVec<[(u8, ItemStack); 8]> = stand
        .gear()
        .map(|(slot, stack)| (slot as u8, stack.clone()))
        .collect();
    if !gear.is_empty() {
        packets.push(encode(&play::SetEquipment {
            entity_id: stand.id,
            slots: &gear,
        }));
    }
    packets
}

/// The slot a stack goes on, or the main hand.
fn slot_for(stack: &ItemStack) -> usize {
    match crate::inventory::equipment_slot(stack) {
        Some(EquipmentSlot::Offhand) => stand::OFF_HAND,
        Some(EquipmentSlot::Feet) => stand::FEET,
        Some(EquipmentSlot::Legs) => stand::LEGS,
        Some(EquipmentSlot::Chest) => stand::CHEST,
        Some(EquipmentSlot::Head) => stand::HEAD,
        _ => stand::MAIN_HAND,
    }
}

/// The slot an empty hand reaches for at a height above the feet.
fn slot_at(stand: &Stand, height: f64) -> usize {
    let y = height / stand.body_scale();
    let small = stand.is(Flags::SMALL);
    let pick = |plain, small_too| if small { small_too } else { plain };
    let reaches = |slot, from, to| (from..to).contains(&y) && !stand.worn(slot).is_empty();
    if reaches(stand::FEET, 0.1, 0.1 + pick(0.45, 0.8)) {
        stand::FEET
    } else if reaches(stand::CHEST, 0.9 + pick(0.0, 0.3), 0.9 + pick(0.7, 1.0)) {
        stand::CHEST
    } else if reaches(stand::LEGS, 0.4, 0.4 + pick(0.8, 1.0)) {
        stand::LEGS
    } else if reaches(stand::HEAD, 1.6, f64::INFINITY) {
        stand::HEAD
    } else if stand.worn(stand::MAIN_HAND).is_empty() && !stand.worn(stand::OFF_HAND).is_empty() {
        stand::OFF_HAND
    } else {
        stand::MAIN_HAND
    }
}

/// Whether `DisabledSlots` holds a slot's bit in one of its three groups:
/// the slot itself, taking from it and filling it.
fn locked(stand: &Stand, slot: usize, group: u32) -> bool {
    let bit = match slot {
        stand::MAIN_HAND => 0,
        stand::OFF_HAND => 5,
        armour => armour as u32 - 1,
    };
    stand.disabled & 1 << (bit + 8 * group) != 0
}

fn drop_from(stand: &Stand) -> ItemStack {
    let item = glowberry_data::ItemId::from_name(stand::NAME).expect("vanilla item");
    let stack = ItemStack::new(item, 1, None);
    let name = stand.extra.as_ref().and_then(|nbt| nbt.get("CustomName"));
    match (ComponentType::from_name("minecraft:custom_name"), name) {
        (Some(kind), Some(name)) => stack.with_component(kind, Some(Component::Text(name.clone()))),
        _ => stack,
    }
}

impl Game {
    /// Handles a click with an armour stand on a block. Returns false if the
    /// player holds something else.
    pub(super) fn place_stand(&mut self, index: usize, hit: BlockHit, hand: Hand) -> bool {
        let player = &self.players[index];
        let held = player.inventory.slot(hand_slot(player, hand));
        if held.item().name() != stand::NAME {
            return false;
        }
        let state = self.world.block(hit.pos);
        let level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
        let actor = player.actor();
        let space = Placing::new(&level, &actor, held, hit);
        let (cell, fits) = (space.pos(), space.fits());
        if hit.face == Direction::Down
            || !fits
            || !player.can_place(&self.world, hit.pos, held)
            || !(self.world.min_y()..=self.world.max_y()).contains(&cell.y)
            || !self.world.has_entity_chunk(ChunkPos::of_block(cell))
            || !self.world.border().contains(cell)
        {
            return true;
        }
        let at = [
            f64::from(cell.x) + 0.5,
            f64::from(cell.y),
            f64::from(cell.z) + 0.5,
        ];
        let bounds = Stand::new(0, at, 0.0).bounds();
        if physics::is_stuck(&self.world, &bounds) || self.occupied(&bounds) {
            return true;
        }
        let held = held.clone();
        // It faces whoever placed it, to the nearest eighth of a turn.
        let turn = player.yaw.rem_euclid(360.0) - 180.0;
        let yaw = ((turn + 22.5) / 45.0).floor() * 45.0;
        // It settles from a block up, reaching a block below the cell.
        let mut raised = bounds;
        raised.min[1] += 1.0;
        raised.max[1] += 1.0;
        let drop = physics::collide(&self.world, &raised, [0.0, -2.0, 0.0]).delta[1];
        let at = [at[0], at[1] + 1.0 + drop, at[2]];
        let Some(slot) = self.stand_up(&held, at, yaw) else {
            return true;
        };
        let pos = self.entities.stand(slot).pos;
        self.world
            .game_event(&self.rules, game_event::ENTITY_PLACE, pos, false, None);
        self.stand_sound("place", pos, 4);
        if !self.players[index].inventory.creative() {
            self.players[index].inventory.consume(hand == Hand::Off, 1);
        }
        self.players[index].statistics.used(held.item());
        self.block_criteria(index, hit.pos, state, &held, UseResult::Consumed);
        true
    }

    /// Whether anything but a spectator is in a box.
    fn occupied(&self, bounds: &Aabb) -> bool {
        if self
            .players
            .iter()
            .any(|p| p.game_mode != GameMode::Spectator && intersects(bounds, &p.hitbox()))
        {
            return true;
        }
        let mut found = false;
        self.entities.visit_sections(bounds, |slot| {
            found = found
                || self
                    .entities
                    .bounds(slot)
                    .is_some_and(|other| intersects(bounds, &other));
        });
        found
    }

    /// Adds the stand an item describes.
    fn stand_up(&mut self, item: &ItemStack, at: [f64; 3], yaw: f32) -> Option<Slot> {
        let mut data = Compound::new();
        if let Some(name) = name(item) {
            data.insert("CustomName", name.clone());
        }
        if let Some(Some(Component::CustomData(custom))) =
            enchantments::component(item, "minecraft:custom_data")
        {
            data.insert("data", custom.as_compound().clone());
        }
        if let Some((kind, entity)) = egg_data(item)
            && kind == stand_type()
        {
            for (key, value) in entity.iter() {
                if !["id", "UUID", "Pos", "Rotation", "Passengers"].contains(&key) {
                    data.insert(key, value.clone());
                }
            }
        }
        data.insert("Rotation", vec![Tag::Float(yaw), Tag::Float(0.0)]);
        self.summon(stand::NAME, at, data).ok()
    }

    /// A dispenser stands one in front of itself without checking for room.
    pub(super) fn dispense_stand(&mut self, item: &ItemStack, at: [f64; 3], yaw: f32) {
        if self.stand_up(item, at, yaw).is_some() {
            self.stand_sound("place", at, 4);
        }
    }

    fn stand_sound(&mut self, action: &str, pos: [f64; 3], source: i32) {
        let (volume, pitch) = if action == "place" {
            (0.75, 0.8)
        } else {
            (1.0, 1.0)
        };
        self.entity_sound_from(
            &format!("minecraft:entity.armor_stand.{action}"),
            pos,
            volume,
            pitch,
            source,
        );
    }

    /// Handles a click on a stand. Returns false if `id` isn't one.
    pub(super) fn use_stand(
        &mut self,
        index: usize,
        id: i32,
        hand: Hand,
        location: [f64; 3],
    ) -> bool {
        let Some(slot) = self.entities.by_id(id).filter(|s| s.pool() == STANDS) else {
            return false;
        };
        let player = &self.players[index];
        let stand = self.entities.stand(slot);
        if stand.removed()
            || stand.health <= 0.0
            || stand.is(Flags::MARKER)
            || player.game_mode == GameMode::Spectator
            || player.vitals.is_dead()
            || !player.tracking.contains(&id)
            || distance_to_box(player.actor().eye_position(), stand.bounds()) >= 36.0
        {
            return true;
        }
        let from = hand_slot(player, hand);
        let held = player.inventory.slot(from).clone();
        if self.rules.item_action(held.item()) == Some(crate::block::ItemAction::NameTag) {
            self.name_stand(index, slot, hand, &held);
            return true;
        }
        let mut to = if held.is_empty() {
            slot_at(stand, location[1])
        } else {
            slot_for(&held)
        };
        if locked(stand, to, 0) {
            to = stand::MAIN_HAND;
        }
        let hands = to <= stand::OFF_HAND;
        if locked(stand, to, 0) || !held.is_empty() && hands && !stand.is(Flags::ARMS) {
            return true;
        }
        let worn = stand.worn(to).clone();
        if locked(stand, to, if worn.is_empty() { 2 } else { 1 }) {
            return true;
        }
        let player = &mut self.players[index];
        if worn.is_empty() && !held.is_empty() {
            if !player.inventory.creative() {
                player.inventory.consume(hand == Hand::Off, 1);
            }
            self.dress_stand(slot, to, held.with_count(1));
        } else if held.count() <= 1 && !(worn.is_empty() && held.is_empty()) {
            player.inventory.set_slot(from, worn);
            self.dress_stand(slot, to, held);
        }
        true
    }

    fn name_stand(&mut self, index: usize, slot: Slot, hand: Hand, tag: &ItemStack) {
        let Some(name) = name(tag) else { return };
        let stand = self.entities.stand_mut(slot);
        let extra = std::sync::Arc::make_mut(stand.extra.get_or_insert_with(Default::default));
        extra.insert("CustomName", name.clone());
        stand.set(Flags::DIRTY, true);
        let pos = stand.pos;
        self.world
            .game_event(&self.rules, game_event::ENTITY_INTERACT, pos, false, None);
        let player = &mut self.players[index];
        if !player.inventory.creative() {
            player.inventory.consume(hand == Hand::Off, 1);
        }
        player.statistics.used(tag.item());
    }

    /// Puts a stack on a stand and tells everyone.
    pub(super) fn dress_stand(&mut self, slot: Slot, to: usize, stack: ItemStack) {
        let stand = self.entities.stand_mut(slot);
        let before = stand.wear(to, stack.clone());
        if before.is_empty() && stack.is_empty() {
            return;
        }
        let (id, pos, silent) = (stand.id, stand.pos, stand.is(Flags::SILENT));
        // One summoned in its gear, or dressed before its first tick, is quiet.
        if stand.ticks > 0 {
            let fits = !stack.is_empty()
                && to != stand::MAIN_HAND
                && crate::inventory::equipment_slot(&stack).is_some()
                && slot_for(&stack) == to;
            let sound = crate::inventory::equipment::wearable(&stack, stand_type())
                .and_then(|wearable| wearable.sound);
            if fits
                && !silent
                && let Some(sound) = sound
            {
                self.entity_sound_from(sound.name(), pos, 1.0, 1.0, NEUTRAL);
            }
            let event = if fits {
                game_event::EQUIP
            } else {
                game_event::UNEQUIP
            };
            self.world.game_event(&self.rules, event, pos, false, None);
        }
        self.send_gear(id, to, stack);
    }

    fn send_gear(&self, entity_id: i32, slot: usize, stack: ItemStack) {
        self.broadcast_entity(
            entity_id,
            encode(&play::SetEquipment {
                entity_id,
                slots: &[(slot as u8, stack)],
            }),
        );
    }

    /// Whether a dispenser could put this stack on a stand.
    pub(super) fn stand_takes(&self, slot: Slot, stack: &ItemStack) -> Option<usize> {
        let stand = self.entities.stand(slot);
        let to = slot_for(stack);
        let open = !stand.removed()
            && stand.health > 0.0
            && !stand.is(Flags::MARKER)
            && !locked(stand, to, 0)
            && (to > stand::OFF_HAND || stand.is(Flags::ARMS))
            && stand.worn(to).is_empty();
        open.then_some(to)
    }

    /// Applies a hit. Returns whether it did anything.
    pub(super) fn damage_stand(
        &mut self,
        slot: Slot,
        amount: f32,
        kind: DamageKind,
        source: HitSource,
    ) -> bool {
        let stand = self.entities.stand(slot);
        if stand.removed() || stand.health <= 0.0 {
            return false;
        }
        if kind.has(harm::BYPASSES_INVULNERABILITY) {
            self.fell_stand(slot);
            return false;
        }
        let striker = source
            .cause
            .and_then(|(id, _)| self.players.iter().find(|p| p.entity_id == id))
            .map(|player| player.game_mode);
        let creative = striker == Some(GameMode::Creative);
        if stand.is(Flags::MARKER)
            || stand.is(Flags::INVISIBLE)
            || stand.is(Flags::INVULNERABLE) && !creative
        {
            return false;
        }
        if kind.has(harm::IS_EXPLOSION) {
            self.break_stand(slot, false);
            return false;
        }
        if kind.has(harm::IGNITES_ARMOR_STANDS) {
            if stand.fire > 0 {
                self.scorch_stand(slot, 0.15);
            } else {
                self.entities.stand_mut(slot).ignite(100);
            }
            return false;
        }
        if kind.has(harm::BURNS_ARMOR_STANDS) {
            self.scorch_stand(slot, 4.0);
            return false;
        }
        let outright = kind.has(harm::ALWAYS_KILLS_ARMOR_STANDS);
        if !outright && !kind.has(harm::CAN_BREAK_ARMOR_STAND)
            || matches!(striker, Some(GameMode::Adventure | GameMode::Spectator))
            || amount < 0.0
        {
            return false;
        }
        if creative {
            let pos = stand.pos;
            self.stand_sound("break", pos, NEUTRAL);
            self.stand_splinters(slot);
            self.fell_stand(slot);
            return true;
        }
        let now = self.world.game_time() as u32;
        let stand = self.entities.stand_mut(slot);
        if outright || now.wrapping_sub(stand.hit_tick) <= SECOND_HIT {
            self.break_stand(slot, true);
            return true;
        }
        stand.hit_tick = now;
        let (entity_id, pos) = (stand.id, stand.pos);
        self.broadcast_entity(
            entity_id,
            encode(&play::EntityEvent {
                entity_id,
                event: 32,
            }),
        );
        self.world
            .game_event(&self.rules, game_event::ENTITY_DAMAGE, pos, false, None);
        true
    }

    fn scorch_stand(&mut self, slot: Slot, amount: f32) {
        let stand = self.entities.stand_mut(slot);
        let left = stand.health - amount;
        if left <= SPENT {
            self.break_stand(slot, false);
            return;
        }
        stand.health = left;
        stand.set(Flags::DIRTY, true);
        stand.wake();
        let pos = stand.pos;
        self.world
            .game_event(&self.rules, game_event::ENTITY_DAMAGE, pos, false, None);
    }

    /// Leaves the gear behind, and the stand itself if it was knocked over
    /// rather than burnt or blown up.
    fn break_stand(&mut self, slot: Slot, whole: bool) {
        let stand = self.entities.stand(slot);
        let pos = stand.pos;
        let cell = block_at(pos);
        if whole {
            let stack = drop_from(stand);
            self.spawn_block_drop(cell, stack);
            self.stand_splinters(slot);
        }
        self.stand_sound("break", pos, NEUTRAL);
        for to in 0..stand::SLOTS.len() {
            let stand = self.entities.stand_mut(slot);
            let stack = stand.wear(to, ItemStack::EMPTY);
            if crate::loot::enchantment_level(&stack, "minecraft:vanishing_curse") == 0 {
                self.spawn_block_drop(BlockPos::new(cell.x, cell.y + 1, cell.z), stack);
            }
        }
        self.fell_stand(slot);
    }

    fn stand_splinters(&self, slot: Slot) {
        let stand = self.entities.stand(slot);
        let [width, height] = stand.dimensions();
        let [x, y, z] = stand.pos;
        self.send_block_particles(play::BlockParticles {
            state: blocks::OAK_PLANKS.0.into(),
            position: [x, y + height * (2.0 / 3.0), z],
            delta: [width / 4.0, height / 4.0, width / 4.0].map(|v| v as f32),
            speed: 0.05,
            count: 10,
        });
    }

    fn send_block_particles(&self, burst: play::BlockParticles) {
        let body = encode(&burst);
        for player in &self.players {
            if distance_squared(burst.position, player.position) < 1024.0 {
                player.send_bytes(body.clone());
            }
        }
    }

    /// Takes a stand out of the world. Returns false if it was already going.
    pub(super) fn fell_stand(&mut self, slot: Slot) -> bool {
        let stand = self.entities.stand_mut(slot);
        // One that is already dying carries on to its end.
        if stand.removed() || stand.health <= 0.0 {
            return false;
        }
        stand.set(Flags::REMOVED, true);
        let pos = stand.pos;
        self.release_effects(Living::Stand(slot));
        self.world
            .game_event(&self.rules, game_event::ENTITY_DIE, pos, false, None);
        true
    }

    /// Puts out the stands within four blocks of a water bottle's splash.
    pub(super) fn douse_stands(&mut self, area: &Aabb, from: [f64; 3]) {
        let mut burning = SmallVec::<[Slot; 4]>::new();
        self.entities.visit_sections(area, |slot| {
            if slot.pool() == STANDS {
                let stand = self.entities.stand(slot);
                let near = distance_squared(stand.pos, from) < 16.0;
                if stand.fire > 0 && near && intersects(area, &stand.bounds()) {
                    burning.push(slot);
                }
            }
        });
        for slot in burning {
            let stand = self.entities.stand_mut(slot);
            stand.set_fire(0);
            let pos = stand.pos;
            self.cauldron_extinguish_sound(pos, NEUTRAL);
        }
    }

    pub(super) fn tick_armor_stand(&mut self, slot: Slot) {
        let stand = self.entities.stand_mut(slot);
        let before = (stand.pos, stand.vel);
        let [x, _, z] = stand.pos;
        if stand.removed() || !self.world.has_entity_chunk(ChunkPos::containing(x, z)) {
            return;
        }
        let first = stand.ticks == 0;
        stand.ticks = stand.ticks.wrapping_add(1).max(1);
        if stand.undisturbed(&self.world) {
            self.shove_carts(slot);
            return;
        }
        self.live_stand(slot, first);
        if self.entities.stand(slot).removed() {
            return;
        }
        self.move_stand(slot, before.0);
        let stand = self.entities.stand_mut(slot);
        if !stand.removed() {
            stand.settle(&self.world, before);
            self.shove_carts(slot);
        }
    }

    /// Water, fire, breath, death and status effects, before it moves.
    fn live_stand(&mut self, slot: Slot, first: bool) {
        let stand = self.entities.stand_mut(slot);
        let wet = Immersion::still(&self.world, stand.bounds())
            .water()
            .is_some();
        let was_wet = stand.is(Flags::WET);
        stand.set(Flags::WET, wet);
        let (pos, [vx, vy, vz], silent) = (stand.pos, stand.vel, stand.is(Flags::SILENT));
        let doused = stand.fire > 0
            && (wet
                || self.world.rains_at(block_at(pos))
                || self.world.rains_at(block_at(stand.eye())));
        if doused {
            stand.set_fire(0);
        }
        if stand.air < 300 {
            stand.air = (stand.air + 4).min(300);
            stand.set(Flags::DIRTY, true);
        }
        let burn = stand.fire > 0
            && stand.fire % 20 == 0
            && physics::fluid_over(&self.world, pos) != Some(false);
        if wet && !was_wet && !first {
            let speed = (vx * vx * 0.2 + vy * vy + vz * vz * 0.2).sqrt() as f32;
            if !silent {
                let pitch = 1.0 + (self.rng.next_f32() - self.rng.next_f32()) * 0.4;
                self.entity_sound_from(
                    "minecraft:entity.generic.splash",
                    pos,
                    (speed * 0.2).min(1.0),
                    pitch,
                    NEUTRAL,
                );
            }
            self.world
                .game_event(&self.rules, game_event::SPLASH, pos, false, None);
        }
        if burn {
            self.damage_stand(slot, 1.0, DamageKind::OnFire, HitSource::default());
        }
        let stand = self.entities.stand_mut(slot);
        if stand.removed() {
            return;
        }
        if stand.fire > 0 {
            stand.set_fire(stand.fire - 1);
        }
        if stand.pos[1] < f64::from(self.world.min_y() - 64) {
            self.damage_stand(slot, 4.0, DamageKind::OutOfWorld, HitSource::default());
            return;
        }
        let (id, ticks) = (stand.id, stand.ticks);
        if stand.health <= 0.0 {
            stand.death_ticks += 1;
            if stand.death_ticks >= 20 {
                self.broadcast_entity(
                    id,
                    encode(&play::EntityEvent {
                        entity_id: id,
                        event: 60,
                    }),
                );
                self.release_effects(Living::Stand(slot));
                self.entities.stand_mut(slot).set(Flags::REMOVED, true);
                return;
            }
        }
        if self.entities.stand(slot).effects.iter().next().is_some() {
            self.tick_effects(Living::Stand(slot), ticks.into(), false);
        }
    }

    fn move_stand(&mut self, slot: Slot, before: [f64; 3]) {
        if self.entities.stand(slot).is(Flags::BOOTS_CHANGED) {
            self.stand_boots(slot, before);
        }
        let world = &self.world;
        let stand = self.entities.stand_mut(slot);
        let mut moved = stand::Moved::default();
        if stand.vehicle != 0 {
            // Gravity pulls at it all the same.
            stand.vel = [0.0, -stand.pull(), 0.0];
            stand.set(Flags::GROUNDED, false);
        } else {
            let around = Immersion::of(world, stand.bounds());
            if stand.stays_put() {
                // It gathers speed for when it is let go.
                around.carry(&mut stand.vel);
            } else {
                moved = stand.advance(world, &around, |pos| super::push::is_climbable(world, pos));
            }
        }
        let (pos, id, bounds) = (stand.pos, stand.id, stand.bounds());
        let [width, _] = stand.dimensions();
        self.entities.refile(slot, before);
        if moved.bounced {
            self.world
                .game_event(&self.rules, game_event::BOUNCE, pos, false, None);
        }
        if let Some(landing) = moved.landing {
            self.land_stand(slot, landing, before);
        }
        if moved.stepped {
            let floor = self.world.step_floor(pos, before, width * 0.5);
            let group = floor.block().data().sound_group();
            if !self.entities.stand(slot).is(Flags::SILENT)
                && let Some(sound) = group.step_sound
            {
                self.entity_sound(sound.name(), pos, group.volume * 0.15, group.pitch);
            }
            self.world.foot_event(
                &self.rules,
                game_event::STEP,
                pos,
                before,
                width * 0.5,
                false,
            );
        }
        self.bubble_particles(moved.bubbles);
        let powder = super::effects::in_powder_snow(&self.world, bounds);
        self.tick_stand_freezing(slot, powder);
        if self.entities.stand(slot).grounded() {
            self.step_on_block(pos, Living::Stand(slot));
        }
        self.stand_boots(slot, before);
        self.tick_stand_contact(slot);
        debug_assert_eq!(self.entities.stand(slot).id, id);
    }

    fn land_stand(&mut self, slot: Slot, landing: Landing, before: [f64; 3]) {
        let stand = self.entities.stand(slot);
        let (id, pos, bounds, silent) =
            (stand.id, stand.pos, stand.bounds(), stand.is(Flags::SILENT));
        let half = stand.dimensions()[0] * 0.5;
        let (_, damage) = landing.damage(stand.effects.level("minecraft:jump_boost"), false);
        let floor = self.world.block(block_at([pos[0], pos[1] - 0.2, pos[2]]));
        self.world.foot_event(
            &self.rules,
            game_event::HIT_GROUND,
            pos,
            before,
            half,
            false,
        );
        if damage > 0.0 && floor != blocks::AIR {
            self.send_block_particles(play::BlockParticles {
                state: floor.0.into(),
                position: pos,
                delta: [0.0; 3],
                speed: 0.15,
                count: (150.0 * (0.2 + damage / 15.0).min(2.5)) as i32,
            });
            if !silent {
                self.stand_sound("fall", pos, NEUTRAL);
                let group = floor.block().data().sound_group();
                if let Some(sound) = group.fall_sound {
                    self.entity_sound_from(
                        sound.name(),
                        pos,
                        group.volume * 0.5,
                        group.pitch * 0.75,
                        NEUTRAL,
                    );
                }
            }
        }
        if landing.distance > 0.5 {
            self.land_on_block(bounds, landing.distance, false);
            let feet = block_at([pos[0], pos[1] - 0.000_001, pos[2]]);
            self.tread_on_eggs(feet, Living::Stand(slot), true);
        }
        self.passenger_fall(id, landing);
    }

    fn stand_boots(&mut self, slot: Slot, before: [f64; 3]) {
        let stand = self.entities.stand_mut(slot);
        let replaced = stand.take(Flags::BOOTS_CHANGED);
        let boots = stand.worn(stand::FEET);
        if enchantments::list(boots, false).is_empty() {
            if replaced {
                stand.effects.set_location(0, 0.0, 0.0);
            }
            return;
        }
        let boots = boots.clone();
        let changed = block_at(stand.pos) != block_at(before);
        let movement = std::array::from_fn(|i| stand.pos[i] - before[i]);
        self.boot_effects(Living::Stand(slot), boots, movement, changed, replaced);
    }

    /// Wears a piece of gear and reports whether it broke.
    pub(super) fn wear_stand_gear(&mut self, slot: Slot, piece: usize, cost: u16) -> bool {
        let stand = self.entities.stand_mut(slot);
        let stack = stand.worn(piece);
        let Some(max) = stack.integer_component(
            "minecraft:max_damage",
            stack.item().max_damage().map(i32::from),
        ) else {
            return false;
        };
        if stack.has_unit_component("minecraft:unbreakable") {
            return false;
        }
        let wear = enchantments::durability(stack, cost, &mut self.rng);
        if wear == 0 {
            return false;
        }
        let damage = stack
            .integer_component("minecraft:damage", Some(0))
            .unwrap_or(0)
            .saturating_add(wear);
        let broken = damage >= max;
        let left = if broken {
            ItemStack::EMPTY
        } else {
            let kind = ComponentType::from_name("minecraft:damage").expect("vanilla component");
            stack.with_component(kind, Some(Component::Integer(damage)))
        };
        let entity_id = stand.id;
        stand.wear(piece, left.clone());
        if broken && let Some(&event) = [47, 48, 52, 51, 50, 49].get(piece) {
            self.broadcast_entity(entity_id, encode(&play::EntityEvent { entity_id, event }));
        }
        self.send_gear(entity_id, piece, left);
        broken
    }

    /// Thorns and the like on what a stand wears.
    pub(super) fn stand_thorns(&mut self, slot: Slot, attacker: usize) {
        if self.entities.stand(slot).gear().next().is_none() {
            return;
        }
        let context = Living::Stand(slot).enchantment_context(self);
        for piece in 0..stand::SLOTS.len() {
            let stand = self.entities.stand(slot);
            let hurts =
                enchantments::retaliation(stand.worn(piece), 1 << piece, context, &mut self.rng);
            let from = Some((stand.id, stand.pos));
            for (damage, wear) in hurts {
                self.hurt_from(attacker, DamageKind::Thorns, damage, from);
                self.wear_stand_gear(slot, piece, wear);
            }
        }
    }

    /// A stand gives a bare minecart in its space a nudge and takes a
    /// quarter of it back. Nothing else moves one.
    fn shove_carts(&mut self, slot: Slot) {
        if !self.entities.has_carts() {
            return;
        }
        let stand = self.entities.stand(slot);
        if stand.is(Flags::MARKER) || stand.vehicle != 0 {
            return;
        }
        let (pos, bounds, id) = (stand.pos, stand.bounds(), stand.id);
        let mut carts = SmallVec::<[Slot; 4]>::new();
        self.entities.visit_sections(&bounds, |other| {
            if other.pool() == CARTS && !self.entities.removed(other) {
                let cart = self.entities.cart(other);
                if cart.kind == Kind::Rideable
                    && cart.vehicle != id
                    && intersects(&bounds, &cart.bounds())
                {
                    carts.push(other);
                }
            }
        });
        for other in carts {
            if !self.entities_may_push(slot, other) {
                continue;
            }
            let cart = self.entities.cart_mut(other);
            if distance_squared(cart.pos, pos) > 0.2 {
                continue;
            }
            let Some([x, z]) = super::push::cart_impulse(cart.pos, pos) else {
                continue;
            };
            cart.velocity[0] -= x;
            cart.velocity[2] -= z;
            cart.sync.impulse = true;
            let stand = self.entities.stand_mut(slot);
            stand.vel[0] += x * 0.25;
            stand.vel[2] += z * 0.25;
            stand.set(Flags::URGENT, true);
            stand.wake();
        }
    }

    pub(super) fn sync_stand(&mut self, slot: Slot, has_viewers: bool) {
        let stand = self.entities.stand_mut(slot);
        let urgent = stand.is(Flags::URGENT);
        let dirty = stand.take(Flags::DIRTY);
        let angles = [stand.yaw, stand.pitch].map(play::pack_angle);
        let ground = stand.grounded();
        let landed = ground != stand.is(Flags::SENT_GROUNDED);
        // The client moves a rider with its vehicle.
        let velocity = if stand.vehicle == 0 {
            stand.vel
        } else {
            [0.0; 3]
        };
        let nudged = distance_squared(stand.sent_vel.map(f64::from), velocity) > 1.0e-7;
        if !dirty && !urgent && !landed && !nudged && angles == stand.sent_angles && stand.resting()
        {
            return;
        }
        let (id, pos) = (stand.id, stand.pos);
        let mut updates = SmallVec::<[Bytes; 3]>::new();
        if dirty && has_viewers {
            updates.push(metadata(stand, false));
        }
        if urgent || dirty || stand.ticks.saturating_sub(1).is_multiple_of(3) || !has_viewers {
            let moving = distance_squared(stand.sent_pos, pos) >= 7.629_394_5e-6;
            let turning = angles != stand.sent_angles;
            let (yaw, pitch) = (stand.yaw, stand.pitch);
            let delta = std::array::from_fn(|i| {
                let to = (pos[i] * 4096.0).round() as i64;
                i16::try_from(to - (stand.sent_pos[i] * 4096.0).round() as i64)
            });
            let movement = match delta {
                [Ok(dx), Ok(dy), Ok(dz)] if !landed => {
                    let delta = PositionDelta::Linear([dx, dy, dz]);
                    match (moving, turning) {
                        (true, true) => Some(encode(&play::MoveEntityPosRot {
                            entity_id: id,
                            delta,
                            yaw,
                            pitch,
                            on_ground: ground,
                        })),
                        (true, false) => Some(encode(&play::MoveEntityPos {
                            entity_id: id,
                            delta,
                            on_ground: ground,
                        })),
                        (false, true) => Some(encode(&play::MoveEntityRot {
                            entity_id: id,
                            yaw,
                            pitch,
                            on_ground: ground,
                        })),
                        (false, false) => None,
                    }
                }
                _ => Some(encode(&play::EntityPositionSync {
                    entity_id: id,
                    path: PositionPath::Linear(pos),
                    yaw,
                    pitch,
                    head_yaw: yaw,
                    on_ground: ground,
                })),
            };
            if has_viewers {
                updates.extend(movement);
            }
            if urgent || !has_viewers || nudged {
                stand.sent_vel = velocity.map(|v| v as f32);
                if has_viewers {
                    updates.push(encode(&play::SetEntityMotion {
                        entity_id: id,
                        velocity,
                    }));
                }
            }
            if moving || landed || !has_viewers {
                stand.sent_pos = pos;
            }
            stand.sent_angles = angles;
            stand.set(Flags::SENT_GROUNDED, ground);
            stand.set(Flags::URGENT, false);
        }
        for body in updates {
            self.broadcast_entity(id, body);
        }
    }
}

pub(super) fn visible(entities: &Entities, slot: Slot, player: &super::Player, range: f64) -> bool {
    let stand = entities.stand(slot);
    let range = range.min(160.0);
    !stand.removed()
        && (stand.pos[0] - player.position[0]).abs() <= range
        && (stand.pos[2] - player.position[2]).abs() <= range
}
