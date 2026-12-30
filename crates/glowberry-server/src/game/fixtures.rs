//! What item frames, paintings and cushions share: taking on what their item
//! says, and coming off whatever holds them.
use super::{Game, ItemStack, mobs::utility};
use crate::{
    block::DirectionExt,
    enchantments,
    entity::{CUSHIONS, FRAMES, PAINTINGS, Slot, painting},
    world::vibrations::Cause,
};
use glowberry_data::{Aabb, EntityTypeId, ItemId, game_event, property::Direction};
use glowberry_nbt::Compound;
use glowberry_protocol::{
    item::{Component, ComponentType},
    packets::play,
};

const NEUTRAL: i32 = 6;

/// What comes at it, and so what can hold it off.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Force {
    /// Only takes the item out of a frame that shows one.
    Hit,
    /// A command's explosion damage, which breaks a frame with its item.
    Blast,
    /// An explosion, a piston or a lid pushes it off its wall.
    Shove,
    /// Nothing holds it up any more.
    Drop,
    /// Damage nothing is safe from.
    Fatal,
}

#[derive(Clone, Copy)]
pub(crate) struct Blow {
    pub force: Force,
    /// A creative player's hit gets through any protection. None of their
    /// blows drop anything.
    pub creative: bool,
    /// Only with the game rule can a mob break things.
    pub mob: bool,
    /// Who answers for a frame's change.
    pub cause: Cause,
}

impl Blow {
    pub(super) fn by_player(player: &super::Player, force: Force) -> Self {
        Self {
            creative: player.inventory.creative(),
            cause: player.cause(),
            ..Self::of(force)
        }
    }

    /// One that nobody answers for.
    pub fn of(force: Force) -> Self {
        Self {
            force,
            creative: false,
            mob: false,
            cause: Cause::default(),
        }
    }
}

/// What an item hands on to the entity of this kind that it turns into.
pub(super) fn item_data(item: &ItemStack, kind: &str) -> Compound {
    let mut data = Compound::new();
    if let Some(name) = utility::name(item) {
        data.insert("CustomName", name.clone());
    }
    if let Some(Some(Component::CustomData(custom))) =
        enchantments::component(item, "minecraft:custom_data")
    {
        data.insert("data", custom.as_compound().clone());
    }
    // Spawn eggs fold mob variants into the data. Paintings use a different
    // numbering and their explicit entity data takes precedence.
    if let Some(Some(Component::EntityData(entity))) =
        enchantments::component(item, "minecraft:entity_data")
        && EntityTypeId::from_name(kind).is_some_and(|id| i32::from(id.0) == entity.kind)
    {
        for (key, value) in entity.data.as_compound().iter() {
            if !["id", "UUID", "Pos", "Rotation", "Passengers"].contains(&key) {
                data.insert(key, value.clone());
            }
        }
    }
    data
}

impl Game {
    /// A blow from a player, a mob, anything else or nobody.
    pub(crate) fn blow_by(&self, id: Option<i32>, force: Force) -> Blow {
        let Some(id) = id else {
            return Blow::of(force);
        };
        if let Some(player) = self.players.iter().find(|p| p.entity_id == id) {
            return Blow::by_player(player, force);
        }
        self.entities
            .by_id(id)
            .map_or(Blow::of(force), |slot| Blow {
                mob: slot.is_mob(),
                cause: self.entity_cause(slot),
                ..Blow::of(force)
            })
    }

    /// A sound one of these makes, unless it is `Silent`.
    pub(super) fn fixture_sound(&mut self, slot: Slot, action: &str) {
        self.fixture_sound_at(slot, action, self.entities.identity(slot).2);
    }

    pub(super) fn fixture_sound_at(&mut self, slot: Slot, action: &str, pos: [f64; 3]) {
        let (kind, extra) = self.entities.saved_fields(slot);
        if extra.and_then(|data| data.bool("Silent")) == Some(true) {
            return;
        }
        let kind = kind.strip_prefix("minecraft:").unwrap_or(kind);
        let name = format!("minecraft:entity.{kind}.{action}");
        self.entity_sound_from(name.as_str(), pos, 1., 1., NEUTRAL);
    }

    /// Breaks one of these, or takes the item out of a frame. Returns whether
    /// that did anything.
    pub(crate) fn knock(&mut self, slot: Slot, blow: Blow) -> bool {
        if self.entities.removed(slot) {
            return false;
        }
        let (id, _, pos) = self.entities.identity(slot);
        if self.entities.is_knot(slot) {
            return self.break_knot(id);
        }
        let extra = self.entities.saved_fields(slot).1;
        let invulnerable = extra.and_then(|data| data.bool("Invulnerable")) == Some(true);
        let name = extra.and_then(|data| data.get("CustomName")).cloned();
        let frame = (slot.pool() == FRAMES).then(|| self.entities.frame(slot));
        let fixed = frame.is_some_and(|frame| frame.fixed);
        let full = frame.is_some_and(|frame| !frame.item.is_empty());
        let rules = self.world.game_rules();
        let held = match blow.force {
            Force::Hit | Force::Blast => !blow.creative && (fixed || invulnerable),
            Force::Shove | Force::Drop => fixed,
            Force::Fatal => false,
        };
        if held || blow.mob && !full && !rules.get_bool("minecraft:mob_griefing", true) {
            return false;
        }
        let drops = !blow.creative && !fixed && rules.get_bool("minecraft:entity_drops", true);
        let breaks = !full || fixed || !matches!(blow.force, Force::Hit | Force::Fatal);

        let (item, face) = match slot.pool() {
            PAINTINGS => {
                let painting = self.entities.painting_mut(slot);
                painting.removed = true;
                (painting::NAME, painting.face)
            }
            CUSHIONS => {
                self.clear_seat(slot);
                (self.entities.cushion(slot).item().name(), Direction::Up)
            }
            _ => {
                let frame = self.entities.frame_mut(slot);
                frame.removed = breaks;
                (frame.name(), frame.face)
            }
        };
        if breaks && blow.force != Force::Drop {
            let cause = self.entity_cause(slot);
            self.world
                .caused_event(&self.rules, game_event::ENTITY_DIE, pos, false, cause);
        }
        let mut shown = ItemStack::EMPTY;
        let mut chance = 0.;
        if slot.pool() == FRAMES {
            self.world.caused_event(
                &self.rules,
                game_event::BLOCK_CHANGE,
                pos,
                false,
                blow.cause,
            );
            let frame = self.entities.frame_mut(slot);
            self.world.maps().remove_frame(frame);
            shown = std::mem::take(&mut frame.item);
            chance = frame.chance;
            if !breaks {
                let packet = super::frames::metadata(frame);
                self.broadcast_entity(id, packet);
            }
            self.frame_changed(slot);
        }
        if breaks {
            self.release_root(slot);
            self.fixture_sound(slot, "break");
        }
        if slot.pool() == CUSHIONS {
            self.shed_wool(slot);
        }
        let [x, y, z] = face.step().map(f64::from);
        // The item would otherwise start out inside the wall.
        let out = f64::from(0.15_f32);
        let at = [
            pos[0] + x * out,
            pos[1] + y.min(0.) * 0.25,
            pos[2] + z * out,
        ];
        if breaks && drops {
            let mut stack = ItemStack::new(ItemId::from_name(item).unwrap(), 1, None);
            if let (Some(kind), Some(name)) =
                (ComponentType::from_name("minecraft:custom_name"), name)
            {
                stack = stack.with_component(kind, Some(Component::Text(name)));
            }
            self.mob_drop(at, stack);
        }
        if drops && !shown.is_empty() && self.rng.next_f32() < chance {
            self.mob_drop(at, shown);
        }
        if !breaks {
            self.fixture_sound(slot, "remove_item");
        }
        true
    }

    /// A cushion bursts into tufts of its wool.
    fn shed_wool(&mut self, slot: Slot) {
        let cushion = self.entities.cushion(slot);
        let [x, y, z] = cushion.pos;
        self.send_block_particles(play::BlockParticles {
            state: cushion.wool().default_state().0.into(),
            position: [x, y + crate::entity::cushion::HEIGHT * (2.0 / 3.0), z],
            delta: [0.25, 0.0625, 0.25],
            speed: 0.05,
            count: 10,
        });
    }

    /// Whether a box runs into another entity of one of these pools.
    pub(super) fn overlaps_fixture(
        &self,
        bounds: &Aabb,
        except: Option<Slot>,
        pools: &[usize],
    ) -> bool {
        let mut overlap = false;
        self.entities.visit_sections(bounds, |slot| {
            overlap |= Some(slot) != except
                && pools.contains(&slot.pool())
                && self
                    .entities
                    .bounds(slot)
                    .is_some_and(|b| crate::entity::intersects(&b, bounds));
        });
        overlap
    }
}
