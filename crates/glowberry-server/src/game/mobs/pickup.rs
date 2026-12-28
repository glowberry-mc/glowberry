//! General mob ground-item pickup, equipment comparison and persistence.

use glowberry_data::{EquipmentSlot, enchantments::Action, game_event, tags};
use glowberry_protocol::{
    encode,
    item::ItemStack,
    packets::play::{self, GameMode},
};
use smallvec::SmallVec;

use super::{Game, Mob, Slot, armour, melee_attribute};
use crate::{
    enchantments,
    entity::mob::EquipmentPickup,
    inventory::{
        ARMOUR,
        equipment::{self, Wearable},
        same_kind,
    },
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum SlotKind {
    Mainhand,
    Offhand,
    Armour(i32),
}

/// The name and network number of the slot a stack is worn in.
pub(in crate::game) fn worn_as(stack: &ItemStack) -> (&'static str, u8) {
    let (name, network, _) = slot_descriptor(crate::inventory::equipment_slot(stack));
    (name, network)
}

fn slot_descriptor(slot: Option<EquipmentSlot>) -> (&'static str, u8, SlotKind) {
    match slot {
        None | Some(EquipmentSlot::Mainhand | EquipmentSlot::Body | EquipmentSlot::Saddle) => {
            ("mainhand", 0, SlotKind::Mainhand)
        }
        Some(EquipmentSlot::Offhand) => ("offhand", 1, SlotKind::Offhand),
        Some(EquipmentSlot::Feet) => ("feet", 2, SlotKind::Armour(4)),
        Some(EquipmentSlot::Legs) => ("legs", 3, SlotKind::Armour(5)),
        Some(EquipmentSlot::Chest) => ("chest", 4, SlotKind::Armour(6)),
        Some(EquipmentSlot::Head) => ("head", 5, SlotKind::Armour(7)),
    }
}

/// What anybody listening makes of a slot that now holds `stack`. Only what
/// is made to be worn sounds put on, whichever slot it went in.
pub(in crate::game) fn change_event(stack: &ItemStack) -> u16 {
    match crate::inventory::equipment_slot(stack) {
        Some(_) if !stack.is_empty() => game_event::EQUIP,
        _ => game_event::UNEQUIP,
    }
}

impl Game {
    /// A mob has `stack` where it had `old`, in a hand or anywhere else. A
    /// different count goes unheard, and so does whatever it is given before
    /// its first tick. Returns whether anything was sent.
    pub(in crate::game) fn gear_event(
        &mut self,
        slot: Slot,
        old: &ItemStack,
        stack: &ItemStack,
    ) -> bool {
        let mob = self.entities.mob(slot);
        let heard = mob.ticks > 0 && !same_kind(old, stack);
        if heard {
            self.mob_event(slot, change_event(stack), mob.pos);
        }
        heard
    }

    /// A player has changed clothes since they had `before` on.
    pub(in crate::game) fn wardrobe_events(&mut self, index: usize, before: [ItemStack; 4]) {
        let player = &self.players[index];
        if player.age == 0 || player.game_mode == GameMode::Spectator {
            return;
        }
        for (old, slot) in before.iter().zip(ARMOUR) {
            let stack = player.inventory.slot(slot);
            if !same_kind(old, stack) {
                let (event, pos) = (change_event(stack), player.position);
                let (quiet, cause) = (player.sneaking, player.cause());
                self.world
                    .caused_event(&self.rules, event, pos, quiet, cause);
            }
        }
    }

    /// Scans ground items within vanilla's horizontal reach around `slot`,
    /// equipping any upgrades, dropping replaced gear and marking the mob
    /// persistent.
    pub(super) fn pick_up_equipment(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        let mode = mob.ty.hooks.equipment_pickup;
        if !self.entities.has_items()
            || matches!(mode, EquipmentPickup::None)
            || mob.health <= 0.0
            || !mob.picks_up_loot()
            || !self
                .world
                .game_rules()
                .get_bool("minecraft:mob_griefing", true)
        {
            return;
        }
        let mut bounds = mob.bbox();
        for axis in [0, 2] {
            bounds.min[axis] -= 1.0;
            bounds.max[axis] += 1.0;
        }
        let mut candidates = SmallVec::<[Slot; 8]>::new();
        self.entities
            .visit_items_in(&bounds, |item_slot| candidates.push(item_slot));
        for item_slot in candidates {
            let item = self.entities.item(item_slot);
            if item.removed || item.pickup_delay != 0 || item.stack.is_empty() {
                continue;
            }
            if let EquipmentPickup::By(take) = mode {
                take(self, slot, item_slot);
            } else {
                self.try_pick_up_item(slot, item_slot, mode);
            }
        }
    }

    pub(crate) fn pick_up_banner(&mut self, slot: Slot, item: Slot) {
        if tags::item::BANNERS.contains(self.entities.item(item).stack.item().0) {
            self.try_pick_up_item(slot, item, EquipmentPickup::Standard);
        }
    }

    fn try_pick_up_item(&mut self, slot: Slot, item_slot: Slot, mode: EquipmentPickup) {
        let item = self.entities.item(item_slot);
        if matches!(mode, EquipmentPickup::Piglin)
            && tags::item::PIGLIN_LOVED.contains(item.stack.item().0)
        {
            return;
        }
        let mob = self.entities.mob(slot);
        let wearable = equipment::wearable(&item.stack, mob.type_id);
        let preferred_slot = wearable
            .as_ref()
            .and_then(|_| crate::inventory::equipment_slot(&item.stack));
        let (mut name, mut network_slot, kind) = slot_descriptor(preferred_slot);
        let mut held = mob.equipment(name);
        let mut equip_sound = None;
        if can_replace(mob, mode, kind, &item.stack, &held) {
            if network_slot != 0 {
                equip_sound = Some(wearable_sound(wearable.as_ref()));
            }
        } else if !matches!(mode, EquipmentPickup::Piglin) && matches!(kind, SlotKind::Armour(_)) {
            // Rejected armour still goes into mainhand when it beats the held item.
            let main_held = mob.equipment("mainhand");
            if !can_replace(mob, mode, SlotKind::Mainhand, &item.stack, &main_held) {
                return;
            }
            name = "mainhand";
            network_slot = 0;
            held = main_held;
        } else {
            return;
        }

        let ground = &self.entities.item(item_slot).stack;
        let stack = if network_slot == 0 {
            ground.clone()
        } else {
            ground.with_count(1)
        };
        let drop_old = !held.is_empty()
            && (self.rng.next_f32() - 0.1).max(0.0) < mob.equipment_drop_chance(name);
        let at = mob.pos;
        let silent = mob.flags.silent();
        let source = mob.sound_source();

        if !silent && let Some(sound) = equip_sound {
            self.entity_sound_from(sound, at, 1.0, 1.0, source);
        }

        self.gear_event(slot, &held, &stack);
        let mob = self.entities.mob_mut(slot);
        mob.equip_loot(name, &stack);
        let id = mob.id;
        self.take_from_ground(slot, item_slot, &stack);
        self.broadcast_entity(
            id,
            encode(&play::SetEquipment {
                entity_id: id,
                slots: &[(network_slot, stack)],
            }),
        );
        if drop_old {
            self.mob_drop(at, held);
        }
    }

    /// Moves `stack` out of an item on the ground into the mob in `slot`,
    /// which has already put it away.
    pub(super) fn take_from_ground(&mut self, slot: Slot, item_slot: Slot, stack: &ItemStack) {
        let id = self.entities.mob(slot).id;
        let item = self.entities.item_mut(item_slot);
        let thrower = item.thrower;
        let remaining = item.stack.count() - stack.count();
        if remaining == 0 {
            item.removed = true;
        } else {
            item.stack = item.stack.with_count(remaining);
            item.sync.stack_changed = true;
        }
        let item_id = item.id;
        self.broadcast_entity(
            item_id,
            encode(&play::TakeItemEntity {
                item_entity_id: item_id,
                collector_entity_id: id,
                amount: stack.count(),
            }),
        );
        if let Some(index) = self
            .players
            .iter()
            .position(|p| Some(p.uuid.as_u128()) == thrower)
        {
            self.trigger(
                index,
                "minecraft:thrown_item_picked_up_by_entity",
                crate::game::advancements::Event {
                    mob: Some(slot),
                    item: Some(stack),
                    ..Default::default()
                },
            );
        }
    }
}

fn wearable_sound(wearable: Option<&Wearable>) -> &'static str {
    wearable
        .and_then(|w| w.sound)
        .map_or("minecraft:item.armor.equip_generic", |id| id.name())
}

fn can_replace(
    mob: &Mob,
    mode: EquipmentPickup,
    kind: SlotKind,
    candidate: &ItemStack,
    held: &ItemStack,
) -> bool {
    if kind == SlotKind::Mainhand
        && mob
            .ty
            .hooks
            .disliked_weapons
            .is_some_and(|tag| tag.contains(candidate.item().0))
    {
        return false;
    }
    if held.is_empty() {
        return true;
    }
    if kind == SlotKind::Offhand {
        return false;
    }
    if matches!(mode, EquipmentPickup::Piglin)
        && tags::item::PIGLIN_LOVED.contains(held.item().0)
        && !mob
            .ty
            .hooks
            .preferred_weapons
            .is_some_and(|tag| tag.contains(candidate.item().0))
    {
        return false;
    }
    match kind {
        SlotKind::Mainhand => {
            if let Some(preferred) = mob.ty.hooks.preferred_weapons {
                let cand_pref = preferred.contains(candidate.item().0);
                let held_pref = preferred.contains(held.item().0);
                if cand_pref != held_pref {
                    return cand_pref;
                }
            }
            let cand_dmg = weapon_damage(candidate);
            let held_dmg = weapon_damage(held);
            if cand_dmg != held_dmg {
                return cand_dmg > held_dmg;
            }
            better_tiebreaker(candidate, held)
        }
        SlotKind::Armour(group) => {
            if enchantments::enabled(held, enchantments::ANY, Action::Binding) {
                return false;
            }
            let [cand_armour, cand_toughness] = armour(candidate, group);
            let [held_armour, held_toughness] = armour(held, group);
            if cand_armour != held_armour {
                return cand_armour > held_armour;
            }
            if cand_toughness != held_toughness {
                return cand_toughness > held_toughness;
            }
            better_tiebreaker(candidate, held)
        }
        SlotKind::Offhand => false,
    }
}

fn weapon_damage(stack: &ItemStack) -> f32 {
    melee_attribute(
        stack,
        "minecraft:attack_damage",
        0.0,
        stack.item().melee().damage - 1.0,
        2048.0,
    )
}

fn better_tiebreaker(candidate: &ItemStack, held: &ItemStack) -> bool {
    let cand_enchanted = !enchantments::list(candidate, false).is_empty();
    let held_enchanted = !enchantments::list(held, false).is_empty();
    if cand_enchanted != held_enchanted {
        return cand_enchanted;
    }
    let cand_damage = candidate.integer_component("minecraft:damage", Some(0));
    let held_damage = held.integer_component("minecraft:damage", Some(0));
    if cand_damage != held_damage {
        return cand_damage < held_damage;
    }
    has_custom_name(candidate) && !has_custom_name(held)
}

fn has_custom_name(stack: &ItemStack) -> bool {
    enchantments::component(stack, "minecraft:custom_name")
        .flatten()
        .is_some()
}

#[cfg(test)]
mod tests {
    use glowberry_anvil::{
        Difficulty,
        gamerules::{RuleValue, find_rule},
    };
    use glowberry_data::block;
    use glowberry_nbt::{Compound, Tag};
    use glowberry_protocol::{
        item::{Component, ComponentType, ComponentValue},
        packets::{
            block::{BlockPos, Sound},
            play::{self, GameMode},
        },
    };
    use uuid::Uuid;

    use super::*;
    use crate::{
        entity::{ITEMS, saved::StoredEntity},
        game::entity_chunks::tests::{TestWorld, join_probe, load, open_game},
        world::chunk::ChunkPos,
    };

    fn setup() -> (TestWorld, Game) {
        let dir =
            TestWorld(std::env::temp_dir().join(format!("glowberry-pickup-{}", Uuid::new_v4())));
        let mut game = open_game(&dir.0);
        game.world.set_difficulty(Difficulty::Normal);
        game.world
            .set_game_rule(find_rule("spawn_mobs").unwrap(), RuleValue::Bool(false));
        game.world.set_day_time(18_000);
        load(&mut game, ChunkPos { x: 0, z: 0 });
        for x in 0..=15 {
            for z in 0..=15 {
                game.world.set_block(BlockPos::new(x, 79, z), block::STONE);
            }
        }
        (dir, game)
    }

    fn item_nbt(id: &str, count: i32) -> Compound {
        Compound::new().with("id", id).with("count", count)
    }

    fn with_enchant(mut item: Compound, name: &str, level: i32) -> Compound {
        let mut comps = item
            .remove("components")
            .and_then(Tag::into_compound)
            .unwrap_or_default();
        let mut enchs = comps
            .remove("minecraft:enchantments")
            .and_then(Tag::into_compound)
            .unwrap_or_default();
        enchs.insert(name, level);
        comps.insert("minecraft:enchantments", enchs);
        item.insert("components", comps);
        item
    }

    fn with_damage(mut item: Compound, dmg: i32) -> Compound {
        let mut comps = item
            .remove("components")
            .and_then(Tag::into_compound)
            .unwrap_or_default();
        comps.insert("minecraft:damage", dmg);
        item.insert("components", comps);
        item
    }

    fn with_name(mut item: Compound, text: &str) -> Compound {
        let mut comps = item
            .remove("components")
            .and_then(Tag::into_compound)
            .unwrap_or_default();
        comps.insert("minecraft:custom_name", text);
        item.insert("components", comps);
        item
    }

    fn with_modifiers(mut item: Compound, modifiers: Vec<Tag>) -> Compound {
        let mut comps = item
            .remove("components")
            .and_then(Tag::into_compound)
            .unwrap_or_default();
        comps.insert("minecraft:attribute_modifiers", Tag::list(modifiers));
        item.insert("components", comps);
        item
    }

    fn modifier_nbt(attr: &str, id: &str, amount: f64, slot: &str) -> Tag {
        Compound::new()
            .with("type", attr)
            .with("id", id)
            .with("amount", amount)
            .with("operation", "add_value")
            .with("slot", slot)
            .into()
    }

    fn with_lore(mut item: Compound, line: &str) -> Compound {
        let mut comps = item
            .remove("components")
            .and_then(Tag::into_compound)
            .unwrap_or_default();
        comps.insert("minecraft:lore", Tag::list(vec![line.into()]));
        item.insert("components", comps);
        item
    }

    fn with_unbreakable(mut item: Compound) -> Compound {
        let mut comps = item
            .remove("components")
            .and_then(Tag::into_compound)
            .unwrap_or_default();
        comps.insert("minecraft:unbreakable", Compound::new());
        item.insert("components", comps);
        item
    }

    fn spec_nbt(spec: &str) -> Compound {
        match spec {
            "dirt" => item_nbt("minecraft:dirt", 1),
            "dirt5" => item_nbt("minecraft:dirt", 5),
            "stone" => item_nbt("minecraft:stone", 1),
            "wood_sword" => item_nbt("minecraft:wooden_sword", 1),
            "stone_sword" => item_nbt("minecraft:stone_sword", 1),
            "iron_sword" => item_nbt("minecraft:iron_sword", 1),
            "gold_sword" => item_nbt("minecraft:golden_sword", 1),
            "diamond_sword" => item_nbt("minecraft:diamond_sword", 1),
            "netherite_sword" => item_nbt("minecraft:netherite_sword", 1),
            "iron_axe" => item_nbt("minecraft:iron_axe", 1),
            "iron_spear" => item_nbt("minecraft:iron_spear", 1),
            "gold_spear" => item_nbt("minecraft:golden_spear", 1),
            "gold_ingot" | "gold_nugget" | "gold_block" => {
                item_nbt(&format!("minecraft:{spec}"), 1)
            }
            "bow" => item_nbt("minecraft:bow", 1),
            "crossbow" => item_nbt("minecraft:crossbow", 1),
            "trident" => item_nbt("minecraft:trident", 1),
            "fishing_rod" => item_nbt("minecraft:fishing_rod", 1),
            "ice_ball4" => item_nbt("minecraft:ice_ball", 4),
            "shield" => item_nbt("minecraft:shield", 1),
            "totem" => item_nbt("minecraft:totem_of_undying", 1),
            "shell" => item_nbt("minecraft:nautilus_shell", 1),
            "shell5" => item_nbt("minecraft:nautilus_shell", 5),
            "pumpkin" => item_nbt("minecraft:carved_pumpkin", 1),
            "pumpkin5" => item_nbt("minecraft:carved_pumpkin", 5),
            "zombie_head" => item_nbt("minecraft:zombie_head", 1),
            "leather_helm" => item_nbt("minecraft:leather_helmet", 1),
            "copper_helm" => item_nbt("minecraft:copper_helmet", 1),
            "gold_helm" => item_nbt("minecraft:golden_helmet", 1),
            "chain_helm" => item_nbt("minecraft:chainmail_helmet", 1),
            "iron_helm" => item_nbt("minecraft:iron_helmet", 1),
            "diamond_helm" => item_nbt("minecraft:diamond_helmet", 1),
            "netherite_helm" => item_nbt("minecraft:netherite_helmet", 1),
            "turtle_helm" => item_nbt("minecraft:turtle_helmet", 1),
            "leather_chest" => item_nbt("minecraft:leather_chestplate", 1),
            "diamond_chest" => item_nbt("minecraft:diamond_chestplate", 1),
            "netherite_chest" => item_nbt("minecraft:netherite_chestplate", 1),
            "elytra" => item_nbt("minecraft:elytra", 1),
            "diamond_sword_dmg500" => with_damage(item_nbt("minecraft:diamond_sword", 1), 500),
            "diamond_sword_dmg100" => with_damage(item_nbt("minecraft:diamond_sword", 1), 100),
            "diamond_sword_unb" => with_enchant(
                item_nbt("minecraft:diamond_sword", 1),
                "minecraft:unbreaking",
                1,
            ),
            "diamond_sword_dmg500_sharp1" => with_enchant(
                with_damage(item_nbt("minecraft:diamond_sword", 1), 500),
                "minecraft:sharpness",
                1,
            ),
            "diamond_sword_named" => with_name(item_nbt("minecraft:diamond_sword", 1), "Blade"),
            "iron_sword_sharp5" => with_enchant(
                item_nbt("minecraft:iron_sword", 1),
                "minecraft:sharpness",
                5,
            ),
            "iron_sword_sharp1" => with_enchant(
                item_nbt("minecraft:iron_sword", 1),
                "minecraft:sharpness",
                1,
            ),
            "iron_sword_unb1" => with_enchant(
                item_nbt("minecraft:iron_sword", 1),
                "minecraft:unbreaking",
                1,
            ),
            "iron_sword_vanish" => with_enchant(
                item_nbt("minecraft:iron_sword", 1),
                "minecraft:vanishing_curse",
                1,
            ),
            "iron_helm_prot4" => with_enchant(
                item_nbt("minecraft:iron_helmet", 1),
                "minecraft:protection",
                4,
            ),
            "iron_helm_unb1" => with_enchant(
                item_nbt("minecraft:iron_helmet", 1),
                "minecraft:unbreaking",
                1,
            ),
            "iron_helm_binding" => with_enchant(
                item_nbt("minecraft:iron_helmet", 1),
                "minecraft:binding_curse",
                1,
            ),
            "iron_helm_dmg50" => with_damage(item_nbt("minecraft:iron_helmet", 1), 50),
            "diamond_helm_dmg50_unb1" => with_enchant(
                with_damage(item_nbt("minecraft:diamond_helmet", 1), 50),
                "minecraft:unbreaking",
                1,
            ),
            "bow_power2" => with_enchant(item_nbt("minecraft:bow", 1), "minecraft:power", 2),
            "bow_dmg50" => with_damage(item_nbt("minecraft:bow", 1), 50),
            "shield_dmg50" => with_damage(item_nbt("minecraft:shield", 1), 50),
            "shield_unb1" => {
                with_enchant(item_nbt("minecraft:shield", 1), "minecraft:unbreaking", 1)
            }
            "undmg" | "sword" => item_nbt("minecraft:diamond_sword", 1),
            "named_dmg" => with_name(
                with_damage(item_nbt("minecraft:diamond_sword", 1), 500),
                "Worn",
            ),
            "unb" => with_enchant(
                item_nbt("minecraft:diamond_sword", 1),
                "minecraft:unbreaking",
                1,
            ),
            "named" => with_name(item_nbt("minecraft:diamond_sword", 1), "Blade"),
            "named_dirt" => with_name(item_nbt("minecraft:dirt", 1), "Special"),
            "netherite" => item_nbt("minecraft:netherite_sword", 1),
            "custom_stick" => with_modifiers(
                item_nbt("minecraft:stick", 1),
                vec![modifier_nbt(
                    "minecraft:attack_damage",
                    "test:bonk",
                    20.0,
                    "mainhand",
                )],
            ),
            "diamond_pickaxe" => item_nbt("minecraft:diamond_pickaxe", 1),
            "mace" => item_nbt("minecraft:mace", 1),
            "netherite_boots" => item_nbt("minecraft:netherite_boots", 1),
            "diamond_boots" => item_nbt("minecraft:diamond_boots", 1),
            "lore_sword" => with_lore(item_nbt("minecraft:diamond_sword", 1), "Lore"),
            "unbreak_sword" => with_unbreakable(item_nbt("minecraft:diamond_sword", 1)),
            "custom_helm" => with_modifiers(
                item_nbt("minecraft:leather_helmet", 1),
                vec![modifier_nbt("minecraft:armor", "test:helm", 10.0, "head")],
            ),
            "kb_chest" => with_modifiers(
                item_nbt("minecraft:diamond_chestplate", 1),
                vec![
                    modifier_nbt("minecraft:armor", "test:a", 8.0, "chest"),
                    modifier_nbt("minecraft:armor_toughness", "test:t", 2.0, "chest"),
                    modifier_nbt("minecraft:knockback_resistance", "test:k", 0.5, "chest"),
                ],
            ),
            other => panic!("unknown item spec {other}"),
        }
    }

    fn short_item(stack: &ItemStack) -> String {
        if stack.is_empty() {
            "airx0".into()
        } else {
            let name = stack
                .item()
                .name()
                .strip_prefix("minecraft:")
                .unwrap_or(stack.item().name());
            format!("{name}x{}", stack.count())
        }
    }

    #[test]
    fn mob_pickup_matches_vanilla_probe() {
        let Ok(path) = std::env::var("GLOWBERRY_MOB_PICKUP_TRACE") else {
            return;
        };
        let trace = std::fs::read_to_string(path).unwrap();
        let mut checked = 0usize;

        for line in trace.lines() {
            let parts: Vec<_> = line.split_whitespace().collect();
            if parts.is_empty() {
                continue;
            }
            let kv = |key: &str| {
                parts
                    .iter()
                    .find_map(|p| p.strip_prefix(key).and_then(|rest| rest.strip_prefix('=')))
                    .unwrap_or_else(|| panic!("missing {key} in {line}"))
            };
            match parts[0] {
                "species" => {
                    let kind = format!("minecraft:{}", parts[1]);
                    let (_dir, mut game) = setup();
                    let ty = game
                        .world
                        .mob_registry()
                        .get(glowberry_data::EntityTypeId::from_name(&kind).unwrap())
                        .unwrap();
                    let fresh = Mob::new(ty, 1, [8.5, 80.0, 8.5]);
                    assert_eq!(
                        fresh.picks_up_loot(),
                        kv("defaultPickup") == "true",
                        "defaultPickup for {line}"
                    );
                    let slot = game
                        .summon(
                            &kind,
                            [8.5, 80.0, 8.5],
                            Compound::new()
                                .with("CanPickUpLoot", true)
                                .with("equipment", Compound::new()),
                        )
                        .unwrap();
                    game.summon(
                        "minecraft:item",
                        [8.5, 80.0, 8.5],
                        Compound::new().with("Item", item_nbt("minecraft:diamond_helmet", 1)),
                    )
                    .unwrap();
                    game.summon(
                        "minecraft:item",
                        [8.5, 80.0, 8.5],
                        Compound::new().with("Item", item_nbt("minecraft:iron_sword", 1)),
                    )
                    .unwrap();
                    game.pick_up_equipment(slot);
                    let mob = game.entities.mob(slot);
                    let main = mob.equipment("mainhand");
                    let head = mob.equipment("head");
                    let main_name = if main.is_empty() {
                        "air"
                    } else {
                        main.item().name().strip_prefix("minecraft:").unwrap()
                    };
                    let head_name = if head.is_empty() {
                        "air"
                    } else {
                        head.item().name().strip_prefix("minecraft:").unwrap()
                    };
                    assert_eq!(main_name, kv("main"), "{line}");
                    assert_eq!(head_name, kv("head"), "{line}");
                    let saved = StoredEntity::Mob(mob.clone()).into_nbt().unwrap();
                    assert_eq!(
                        saved.bool("PersistenceRequired") == Some(true),
                        kv("persist") == "true",
                        "{line}"
                    );
                    if kv("persist") == "true" {
                        let chances = saved.compound("drop_chances").unwrap();
                        assert_eq!(chances.float("head"), Some(2.0), "{line}");
                        assert_eq!(chances.float("mainhand"), Some(2.0), "{line}");
                    }
                    game.world.shutdown();
                    checked += 1;
                }
                "cmp" => {
                    let kind = format!("minecraft:{}", parts[1]);
                    let slot_name = parts[2];
                    let (held_spec, cand_spec) = parts[3].split_once("->").unwrap();
                    let (_dir, mut game) = setup();
                    let mut equip = Compound::new();
                    if held_spec != "empty" {
                        equip.insert(slot_name, spec_nbt(held_spec));
                    }
                    let mob_slot = game
                        .summon(
                            &kind,
                            [8.5, 80.0, 8.5],
                            Compound::new()
                                .with("CanPickUpLoot", true)
                                .with("equipment", equip),
                        )
                        .unwrap();
                    let item_slot = game
                        .summon(
                            "minecraft:item",
                            [8.5, 80.0, 8.5],
                            Compound::new().with("Item", spec_nbt(cand_spec)),
                        )
                        .unwrap();
                    let before_count = game.entities.item(item_slot).stack.count();
                    game.tick_entities();
                    let item = game.entities.item(item_slot);
                    let rem = if item.removed { 0 } else { item.stack.count() };
                    let picked = item.removed || rem < before_count;
                    let mob = game.entities.mob(mob_slot);
                    assert_eq!(picked, kv("picked") == "true", "{line}");
                    assert_eq!(rem, kv("rem").parse::<i32>().unwrap(), "{line}");
                    assert_eq!(short_item(&mob.equipment(slot_name)), kv("slot"), "{line}");
                    assert_eq!(short_item(&mob.equipment("mainhand")), kv("main"), "{line}");
                    assert_eq!(short_item(&mob.equipment("offhand")), kv("off"), "{line}");
                    let saved = StoredEntity::Mob(mob.clone()).into_nbt().unwrap();
                    assert_eq!(
                        saved.bool("PersistenceRequired") == Some(true),
                        kv("persist") == "true",
                        "{line}"
                    );
                    game.world.shutdown();
                    checked += 1;
                }
                "armour-fullhand" => {
                    let (held_spec, cand_spec) = parts[1].split_once("->").unwrap();
                    let slot_name = if held_spec.contains("chest") {
                        "chest"
                    } else {
                        "head"
                    };
                    let (_dir, mut game) = setup();
                    let equip = Compound::new()
                        .with("mainhand", item_nbt("minecraft:netherite_sword", 1))
                        .with(slot_name, spec_nbt(held_spec));
                    let mob_slot = game
                        .summon(
                            "minecraft:zombie",
                            [8.5, 80.0, 8.5],
                            Compound::new()
                                .with("CanPickUpLoot", true)
                                .with("equipment", equip),
                        )
                        .unwrap();
                    let item_slot = game
                        .summon(
                            "minecraft:item",
                            [8.5, 80.0, 8.5],
                            Compound::new().with("Item", spec_nbt(cand_spec)),
                        )
                        .unwrap();
                    game.pick_up_equipment(mob_slot);
                    assert_eq!(
                        game.entities.item(item_slot).removed,
                        kv("picked") == "true",
                        "{line}"
                    );
                    let now = game.entities.mob(mob_slot).equipment(slot_name);
                    assert_eq!(
                        now.item().name().strip_prefix("minecraft:").unwrap(),
                        kv("slot"),
                        "{line}"
                    );
                    game.world.shutdown();
                    checked += 1;
                }
                "reach" => {
                    let coords: Vec<f64> = parts[1]
                        .split(',')
                        .map(|v| v.parse::<f64>().unwrap())
                        .collect();
                    let (_dir, mut game) = setup();
                    let mob_slot = game
                        .summon(
                            "minecraft:zombie",
                            [8.5, 80.0, 8.5],
                            Compound::new()
                                .with("CanPickUpLoot", true)
                                .with("NoGravity", true)
                                .with("equipment", Compound::new()),
                        )
                        .unwrap();
                    game.summon(
                        "minecraft:item",
                        [8.5 + coords[0], 80.0 + coords[1], 8.5 + coords[2]],
                        Compound::new()
                            .with("NoGravity", true)
                            .with("Item", item_nbt("minecraft:iron_sword", 1)),
                    )
                    .unwrap();
                    game.pick_up_equipment(mob_slot);
                    assert_eq!(
                        !game.entities.mob(mob_slot).equipment("mainhand").is_empty(),
                        kv("picked") == "true",
                        "{line}"
                    );
                    game.world.shutdown();
                    checked += 1;
                }
                "replace-drop" => {
                    let chance: f32 = kv("chance").parse().unwrap();
                    let mut dropped = 0u32;
                    let (_dir, mut game) = setup();
                    for trial in 0..200u64 {
                        game.rng = crate::rng::Rng::seeded(1000 + trial);
                        game.entities.remove_where(|_, _| true);
                        let mob_slot = game
                            .summon(
                                "minecraft:zombie",
                                [8.5, 80.0, 8.5],
                                Compound::new()
                                    .with("CanPickUpLoot", true)
                                    .with(
                                        "equipment",
                                        Compound::new().with(
                                            "mainhand",
                                            with_damage(item_nbt("minecraft:iron_sword", 1), 10),
                                        ),
                                    )
                                    .with("drop_chances", Compound::new().with("mainhand", chance)),
                            )
                            .unwrap();
                        game.summon(
                            "minecraft:item",
                            [8.5, 80.0, 8.5],
                            Compound::new().with("Item", item_nbt("minecraft:diamond_sword", 1)),
                        )
                        .unwrap();
                        game.pick_up_equipment(mob_slot);
                        for s in game.entities.all_slots() {
                            if s.pool() == ITEMS {
                                let ie = game.entities.item(s);
                                if !ie.removed && ie.stack.item().name() == "minecraft:iron_sword" {
                                    dropped += 1;
                                    assert_eq!(
                                        ie.stack.integer_component("minecraft:damage", Some(0)),
                                        Some(10),
                                        "{line}"
                                    );
                                }
                            }
                        }
                    }
                    let expected_rate = if chance == 0.0 {
                        0.0
                    } else {
                        (chance + 0.1).min(1.0)
                    };
                    let expected = expected_rate * 200.0;
                    assert!(
                        (dropped as f32 - expected).abs() <= 25.0,
                        "{line}: got {dropped}/200, expected ~{expected}"
                    );
                    if chance == 0.0 {
                        assert_eq!(dropped, 0, "{line}");
                    } else if chance >= 1.0 {
                        assert_eq!(dropped, 200, "{line}");
                    }
                    game.world.shutdown();
                    checked += 1;
                }
                "replace-vanish" => {
                    let (_dir, mut game) = setup();
                    let mob_slot = game
                        .summon(
                            "minecraft:zombie",
                            [8.5, 80.0, 8.5],
                            Compound::new()
                                .with("CanPickUpLoot", true)
                                .with(
                                    "equipment",
                                    Compound::new().with("mainhand", spec_nbt("iron_sword_vanish")),
                                )
                                .with("drop_chances", Compound::new().with("mainhand", 2.0_f32)),
                        )
                        .unwrap();
                    game.summon(
                        "minecraft:item",
                        [8.5, 80.0, 8.5],
                        Compound::new().with("Item", item_nbt("minecraft:diamond_sword", 1)),
                    )
                    .unwrap();
                    game.pick_up_equipment(mob_slot);
                    let dropped = game
                        .entities
                        .all_slots()
                        .filter(|s| {
                            s.pool() == ITEMS
                                && !game.entities.item(*s).removed
                                && game.entities.item(*s).stack.item().name()
                                    == "minecraft:iron_sword"
                        })
                        .count();
                    assert_eq!(dropped, kv("dropped").parse::<usize>().unwrap(), "{line}");
                    game.world.shutdown();
                    checked += 1;
                }
                "despawn-normal" => {
                    let (_dir, mut game) = setup();
                    join_probe(&mut game, [148.5, 80.0, 8.5]);
                    game.players[0].game_mode = GameMode::Survival;
                    let z1 = game
                        .summon(
                            "minecraft:zombie",
                            [8.5, 80.0, 8.5],
                            Compound::new().with("CanPickUpLoot", true),
                        )
                        .unwrap();
                    let z2 = game
                        .summon(
                            "minecraft:zombie",
                            [8.5, 80.0, 8.5],
                            Compound::new().with("CanPickUpLoot", false),
                        )
                        .unwrap();
                    game.summon(
                        "minecraft:item",
                        [8.5, 80.0, 8.5],
                        Compound::new().with("Item", item_nbt("minecraft:iron_sword", 1)),
                    )
                    .unwrap();
                    game.pick_up_equipment(z1);
                    let d1 = game.check_despawn(z1, 0);
                    let d2 = game.check_despawn(z2, 0);
                    assert_eq!(!d1, kv("pickedAlive") == "true", "{line}");
                    assert_eq!(!d2, kv("plainAlive") == "true", "{line}");
                    game.world.set_difficulty(Difficulty::Peaceful);
                    assert!(
                        game.check_despawn(z1, 0),
                        "persistent zombie despawns on Peaceful"
                    );
                    game.world.shutdown();
                    checked += 1;
                }
                "despawn-peaceful" => {
                    let (_dir, mut game) = setup();
                    join_probe(&mut game, [148.5, 80.0, 8.5]);
                    game.players[0].game_mode = GameMode::Survival;
                    let z1 = game
                        .summon(
                            "minecraft:zombie",
                            [8.5, 80.0, 8.5],
                            Compound::new().with("CanPickUpLoot", true),
                        )
                        .unwrap();
                    game.summon(
                        "minecraft:item",
                        [8.5, 80.0, 8.5],
                        Compound::new().with("Item", item_nbt("minecraft:iron_sword", 1)),
                    )
                    .unwrap();
                    game.pick_up_equipment(z1);
                    game.world.set_difficulty(Difficulty::Peaceful);
                    let despawned = game.check_despawn(z1, 0);
                    assert_eq!(!despawned, kv("pickedAlive") == "true", "{line}");
                    game.world.shutdown();
                    checked += 1;
                }
                "tie" => {
                    let (held_spec, cand_spec) = parts[1].split_once("->").unwrap();
                    let slot_name = if parts[1].contains("boots") {
                        "feet"
                    } else {
                        "mainhand"
                    };
                    let (_dir, mut game) = setup();
                    let mut equip = Compound::new().with(slot_name, spec_nbt(held_spec));
                    if slot_name != "mainhand" {
                        equip.insert("mainhand", item_nbt("minecraft:netherite_sword", 1));
                    }
                    let mob_slot = game
                        .summon(
                            "minecraft:zombie",
                            [8.5, 80.0, 8.5],
                            Compound::new()
                                .with("CanPickUpLoot", true)
                                .with("equipment", equip),
                        )
                        .unwrap();
                    let item_slot = game
                        .summon(
                            "minecraft:item",
                            [8.5, 80.0, 8.5],
                            Compound::new().with("Item", spec_nbt(cand_spec)),
                        )
                        .unwrap();
                    game.pick_up_equipment(mob_slot);
                    assert_eq!(
                        game.entities.item(item_slot).removed,
                        kv("picked") == "true",
                        "{line}"
                    );
                    game.world.shutdown();
                    checked += 1;
                }
                "micro" => {
                    let case = parts[1];
                    let (_dir, mut game) = setup();
                    if let Some((held_spec, cand_spec)) = case.split_once("->") {
                        if held_spec == "dirt_plus_helm" {
                            let equip = Compound::new()
                                .with("mainhand", item_nbt("minecraft:dirt", 1))
                                .with("head", item_nbt("minecraft:iron_helmet", 1));
                            let mob_slot = game
                                .summon(
                                    "minecraft:zombie",
                                    [8.5, 80.0, 8.5],
                                    Compound::new()
                                        .with("CanPickUpLoot", true)
                                        .with("equipment", equip),
                                )
                                .unwrap();
                            let item_slot = game
                                .summon(
                                    "minecraft:item",
                                    [8.5, 80.0, 8.5],
                                    Compound::new().with("Item", spec_nbt(cand_spec)),
                                )
                                .unwrap();
                            game.pick_up_equipment(mob_slot);
                            assert_eq!(
                                game.entities.item(item_slot).removed,
                                kv("picked") == "true",
                                "{line}"
                            );
                            let mob = game.entities.mob(mob_slot);
                            let main = mob.equipment("mainhand");
                            let head = mob.equipment("head");
                            assert_eq!(
                                main.item().name().strip_prefix("minecraft:").unwrap(),
                                kv("main"),
                                "{line}"
                            );
                            assert_eq!(
                                head.item().name().strip_prefix("minecraft:").unwrap(),
                                kv("head"),
                                "{line}"
                            );
                        } else {
                            let slot_name = if held_spec.contains("helm") {
                                "head"
                            } else if held_spec.contains("chest") {
                                "chest"
                            } else {
                                "mainhand"
                            };
                            let mut equip = Compound::new().with(slot_name, spec_nbt(held_spec));
                            if slot_name != "mainhand" {
                                equip.insert("mainhand", item_nbt("minecraft:netherite_sword", 1));
                            }
                            let mob_slot = game
                                .summon(
                                    "minecraft:zombie",
                                    [8.5, 80.0, 8.5],
                                    Compound::new()
                                        .with("CanPickUpLoot", true)
                                        .with("equipment", equip),
                                )
                                .unwrap();
                            let item_slot = game
                                .summon(
                                    "minecraft:item",
                                    [8.5, 80.0, 8.5],
                                    Compound::new().with("Item", spec_nbt(cand_spec)),
                                )
                                .unwrap();
                            game.pick_up_equipment(mob_slot);
                            assert_eq!(
                                game.entities.item(item_slot).removed,
                                kv("picked") == "true",
                                "{line}"
                            );
                        }
                    } else if case == "dead" {
                        let mob_slot = game
                            .summon(
                                "minecraft:zombie",
                                [8.5, 80.0, 8.5],
                                Compound::new().with("CanPickUpLoot", true),
                            )
                            .unwrap();
                        game.damage_mob(mob_slot, 100.0, "minecraft:generic_kill", None, 0, true);
                        let item_slot = game
                            .summon(
                                "minecraft:item",
                                [8.5, 80.0, 8.5],
                                Compound::new().with("Item", item_nbt("minecraft:iron_sword", 1)),
                            )
                            .unwrap();
                        game.tick_entities();
                        assert_eq!(
                            game.entities.item(item_slot).removed,
                            kv("picked") == "true",
                            "{line}"
                        );
                    } else if case == "passenger" {
                        let passenger = Compound::new()
                            .with("id", "minecraft:zombie")
                            .with("IsBaby", true)
                            .with("CanPickUpLoot", true);
                        game.summon(
                            "minecraft:chicken",
                            [8.5, 80.0, 8.5],
                            Compound::new().with("Passengers", Tag::list(vec![passenger.into()])),
                        )
                        .unwrap();
                        let item_slot = game
                            .summon(
                                "minecraft:item",
                                [8.5, 80.0, 8.5],
                                Compound::new()
                                    .with("NoGravity", true)
                                    .with("Item", item_nbt("minecraft:iron_sword", 1)),
                            )
                            .unwrap();
                        game.tick_entities();
                        assert_eq!(
                            game.entities.item(item_slot).removed,
                            kv("picked") == "true",
                            "{line}"
                        );
                    } else if let Some(species) = case.strip_prefix("species_") {
                        let kind = format!("minecraft:{species}");
                        let mob_slot = game
                            .summon(
                                &kind,
                                [8.5, 80.0, 8.5],
                                Compound::new().with("CanPickUpLoot", true),
                            )
                            .unwrap();
                        let item_slot = game
                            .summon(
                                "minecraft:item",
                                [8.5, 80.0, 8.5],
                                Compound::new().with("Item", item_nbt("minecraft:iron_sword", 1)),
                            )
                            .unwrap();
                        game.pick_up_equipment(mob_slot);
                        assert_eq!(
                            game.entities.item(item_slot).removed,
                            kv("picked") == "true",
                            "{line}"
                        );
                        let main = game.entities.mob(mob_slot).equipment("mainhand");
                        let main_name = if main.is_empty() {
                            "air"
                        } else {
                            main.item().name().strip_prefix("minecraft:").unwrap()
                        };
                        assert_eq!(main_name, kv("main"), "{line}");
                    } else {
                        panic!("unhandled micro case {line}");
                    }
                    game.world.shutdown();
                    checked += 1;
                }
                "gate" => {
                    let gate = parts[1];
                    let (_dir, mut game) = setup();
                    join_probe(&mut game, [8.5, 81.0, 10.5]);
                    let (out, mut packets) = crate::net::play_channel();
                    game.players[0].out = out;
                    let rule = find_rule("mob_griefing").unwrap();
                    game.world
                        .set_game_rule(rule, RuleValue::Bool(gate != "no_grief"));
                    let mob_slot = game
                        .summon(
                            "minecraft:zombie",
                            [8.5, 80.0, 8.5],
                            Compound::new()
                                .with("CanPickUpLoot", gate != "flag_false")
                                .with("NoAI", gate == "no_ai")
                                .with("IsBaby", gate == "baby_zombie"),
                        )
                        .unwrap();
                    let item_id = match gate {
                        "sound_pumpkin" => "minecraft:carved_pumpkin",
                        "sound_iron_helm" => "minecraft:iron_helmet",
                        "sound_shield" => "minecraft:shield",
                        _ => "minecraft:iron_sword",
                    };
                    let item_slot = game
                        .summon(
                            "minecraft:item",
                            [8.5, 80.0, 8.5],
                            Compound::new()
                                .with("PickupDelay", if gate == "delay_1" { 2_i16 } else { 0_i16 })
                                .with("Item", item_nbt(item_id, 1)),
                        )
                        .unwrap();
                    let mob_id = game.entities.mob(mob_slot).id;
                    let item_eid = game.entities.item(item_slot).id;
                    game.players[0].tracking.extend([mob_id, item_eid]);
                    game.pick_up_equipment(mob_slot);
                    assert_eq!(
                        game.entities.item(item_slot).removed,
                        kv("picked") == "true",
                        "{line}"
                    );
                    let sent: Vec<_> = std::iter::from_fn(|| packets.try_recv().ok()).collect();
                    let take = encode(&play::TakeItemEntity {
                        item_entity_id: item_eid,
                        collector_entity_id: mob_id,
                        amount: 1,
                    });
                    assert_eq!(sent.contains(&take), kv("picked") == "true", "{line}");
                    if let Some(expected_sound) = match gate {
                        "sound_pumpkin" | "sound_shield" => {
                            Some("minecraft:item.armor.equip_generic")
                        }
                        "sound_iron_helm" => Some("minecraft:item.armor.equip_iron"),
                        _ => None,
                    } {
                        let sound_id =
                            glowberry_data::SoundEventId::from_name(expected_sound).unwrap();
                        let has_sound = sent.iter().any(|bytes| {
                            let prefix = encode(&Sound {
                                sound: sound_id,
                                source: 5,
                                position: [8.5, 80.0, 8.5],
                                volume: 1.0,
                                pitch: 1.0,
                                seed: 0,
                            });
                            bytes.len() == prefix.len()
                                && bytes[..bytes.len() - 8] == prefix[..prefix.len() - 8]
                        });
                        assert!(has_sound, "expected {expected_sound} for {line}");
                    }
                    game.world.shutdown();
                    checked += 1;
                }
                other => panic!("unhandled pickup trace tag {other:?} in {line}"),
            }
        }
        assert!(
            checked >= 162,
            "expected >= 162 pickup probe checks, ran {checked}"
        );
    }

    #[test]
    fn a_piglin_stays_for_gold_it_keeps_but_not_for_a_trade() {
        let (_dir, mut game) = setup();
        let pos = [8.5, 80., 8.5];
        for (gold, stays) in [
            ("minecraft:golden_spear", true),
            ("minecraft:gold_ingot", false),
        ] {
            game.entities.remove_where(|_, _| true);
            let piglin = game
                .summon(
                    "minecraft:piglin",
                    pos,
                    Compound::new().with("CanPickUpLoot", true),
                )
                .unwrap();
            assert!(!game.entities.excluded_from_spawn_caps(piglin));
            game.summon(
                "minecraft:item",
                pos,
                Compound::new().with("Item", item_nbt(gold, 1)),
            )
            .unwrap();
            game.tick_entities();
            let mob = game.entities.mob(piglin);
            assert_eq!(mob.equipment("offhand").item().name(), gold);
            assert_eq!(game.entities.excluded_from_spawn_caps(piglin), stays);
            let saved = StoredEntity::Mob(mob.clone()).into_nbt().unwrap();
            assert_eq!(saved.bool("PersistenceRequired") == Some(true), stays);
        }
        game.world.shutdown();
    }

    #[test]
    fn pickup_through_mob_tick_and_piglin_loved_guard() {
        // End-to-end mob tick: live zombie, NoAI zombie, passenger baby zombie,
        // dead zombie, and piglins keeping #piglin_loved out of the gear path.
        let (_dir, mut game) = setup();

        // 1. Live zombie picks up iron sword via tick_entities.
        let zombie = game
            .summon(
                "minecraft:zombie",
                [8.5, 80.0, 8.5],
                Compound::new().with("CanPickUpLoot", true),
            )
            .unwrap();
        let sword = game
            .summon(
                "minecraft:item",
                [8.5, 80.0, 8.5],
                Compound::new().with("Item", item_nbt("minecraft:iron_sword", 1)),
            )
            .unwrap();
        game.tick_entities();
        game.sweep_entities();
        assert_eq!(
            game.entities
                .mob(zombie)
                .equipment("mainhand")
                .item()
                .name(),
            "minecraft:iron_sword"
        );
        assert!(game.entities.by_id(game.entities.mob(zombie).id).is_some());
        let _ = sword;
        game.entities.remove_where(|_, _| true);

        // 2. NoAI zombie still picks up equipment via tick_entities (matching vanilla).
        let no_ai = game
            .summon(
                "minecraft:zombie",
                [8.5, 80.0, 8.5],
                Compound::new()
                    .with("CanPickUpLoot", true)
                    .with("NoAI", true),
            )
            .unwrap();
        game.summon(
            "minecraft:item",
            [8.5, 80.0, 8.5],
            Compound::new().with("Item", item_nbt("minecraft:iron_sword", 1)),
        )
        .unwrap();
        game.tick_entities();
        game.sweep_entities();
        assert_eq!(
            game.entities.mob(no_ai).equipment("mainhand").item().name(),
            "minecraft:iron_sword"
        );
        game.entities.remove_where(|_, _| true);

        // The first pickup uses the summon position. On the next turn
        // the rider is too high to reach a second item on the floor.
        let passenger_nbt = Compound::new()
            .with("id", "minecraft:zombie")
            .with("IsBaby", true)
            .with("CanPickUpLoot", true);
        let chicken = game
            .summon(
                "minecraft:chicken",
                [8.5, 80.0, 8.5],
                Compound::new().with("Passengers", Tag::list(vec![passenger_nbt.into()])),
            )
            .unwrap();
        let rider_id = game
            .entities
            .links
            .riders(game.entities.mob(chicken).id)
            .next()
            .unwrap();
        let rider = game.entities.by_id(rider_id).unwrap();
        game.summon(
            "minecraft:item",
            [8.5, 80.0, 8.5],
            Compound::new()
                .with("NoGravity", true)
                .with("Item", item_nbt("minecraft:iron_sword", 1)),
        )
        .unwrap();
        game.tick_entities();
        game.sweep_entities();
        assert_eq!(
            game.entities.mob(rider).equipment("mainhand").item().name(),
            "minecraft:iron_sword"
        );
        assert!((game.entities.mob(rider).pos[1] - 80.5125).abs() < 1e-6);
        let helmet = game
            .summon(
                "minecraft:item",
                [8.5, 80., 8.5],
                Compound::new().with("Item", item_nbt("minecraft:iron_helmet", 1)),
            )
            .unwrap();
        game.tick_entities();
        assert!(!game.entities.item(helmet).removed);
        assert!(game.entities.mob(rider).equipment("head").is_empty());
        game.entities.remove_where(|_, _| true);

        // 4. Dead zombie does not pick up equipment via tick_entities.
        let dead = game
            .summon(
                "minecraft:zombie",
                [8.5, 80.0, 8.5],
                Compound::new().with("CanPickUpLoot", true),
            )
            .unwrap();
        game.damage_mob(dead, 100.0, "minecraft:generic_kill", None, 0, true);
        let item = game
            .summon(
                "minecraft:item",
                [8.5, 80.0, 8.5],
                Compound::new().with("Item", item_nbt("minecraft:iron_sword", 1)),
            )
            .unwrap();
        game.tick_entities();
        assert!(!game.entities.item(item).removed);
        game.entities.remove_where(|_, _| true);

        // 5. Piglin admiring gold in offhand refuses another loved item (golden_sword
        //    or gold_ingot) through the full mob tick, keeping #piglin_loved out of
        //    pick_up_equipment even when piglin_items returns early.
        let piglin = game
            .summon(
                "minecraft:piglin",
                [8.5, 80.0, 8.5],
                Compound::new()
                    .with("IsImmuneToZombification", true)
                    .with("CanPickUpLoot", true)
                    .with(
                        "equipment",
                        Compound::new().with("offhand", item_nbt("minecraft:gold_ingot", 1)),
                    ),
            )
            .unwrap();
        crate::entity::mob::nether::remember(
            game.entities.mob_mut(piglin),
            crate::entity::mob::nether::ADMIRES,
            Tag::Byte(1),
            Some(120),
        );
        let gold_sword = game
            .summon(
                "minecraft:item",
                [8.5, 80.0, 8.5],
                Compound::new().with("Item", item_nbt("minecraft:golden_sword", 1)),
            )
            .unwrap();
        let gold_helm = game
            .summon(
                "minecraft:item",
                [8.5, 80.0, 8.5],
                Compound::new().with("Item", item_nbt("minecraft:golden_helmet", 1)),
            )
            .unwrap();
        game.tick_entities();
        assert!(
            !game.entities.item(gold_sword).removed,
            "admiring piglin must not equip loved golden_sword through gear pickup"
        );
        assert!(
            !game.entities.item(gold_helm).removed,
            "admiring piglin must not equip loved golden_helmet through gear pickup"
        );
        assert!(game.entities.mob(piglin).equipment("mainhand").is_empty());
        assert!(game.entities.mob(piglin).equipment("head").is_empty());

        // Non-loved gear still equips on the same admiring piglin via tick_entities.
        let iron_sword = game
            .summon(
                "minecraft:item",
                [8.5, 80.0, 8.5],
                Compound::new().with("Item", item_nbt("minecraft:iron_sword", 1)),
            )
            .unwrap();
        game.tick_entities();
        assert!(game.entities.item(iron_sword).removed);
        assert_eq!(
            game.entities
                .mob(piglin)
                .equipment("mainhand")
                .item()
                .name(),
            "minecraft:iron_sword"
        );
        game.world.shutdown();
    }

    #[test]
    fn custom_attributes_and_tiebreakers_match_vanilla() {
        let (_dir, mut game) = setup();
        let make_custom_stick = || {
            let attr_id = glowberry_data::SyncedRegistry::get("minecraft:attribute")
                .and_then(|r| r.id_of("minecraft:attack_damage"))
                .or_else(|| {
                    glowberry_data::StaticRegistry::get("minecraft:attribute")
                        .and_then(|r| r.id_of("minecraft:attack_damage"))
                })
                .unwrap() as i32;
            let ty = ComponentType::from_name("minecraft:attribute_modifiers").unwrap();
            let entry = ComponentValue::Record(Box::new([
                ComponentValue::VarInt(attr_id),
                ComponentValue::String("test:bonk".into()),
                ComponentValue::Double(20.0_f64.to_bits()),
                ComponentValue::VarInt(0),
                ComponentValue::VarInt(1),
                ComponentValue::VarInt(0),
            ]));
            ItemStack::new(
                glowberry_data::ItemId::from_name("minecraft:stick").unwrap(),
                1,
                None,
            )
            .with_component(
                ty,
                Some(Component::Other(ComponentValue::List(Box::new([entry])))),
            )
        };
        let mob_slot = game
            .summon(
                "minecraft:zombie",
                [8.5, 80.0, 8.5],
                Compound::new().with("CanPickUpLoot", true).with(
                    "equipment",
                    Compound::new().with("mainhand", item_nbt("minecraft:netherite_sword", 1)),
                ),
            )
            .unwrap();
        let mob = game.entities.mob(mob_slot);
        let netherite = mob.equipment("mainhand");
        assert!(can_replace(
            mob,
            EquipmentPickup::Standard,
            SlotKind::Mainhand,
            &make_custom_stick(),
            &netherite,
        ));
        // Custom name beats unnamed on tie, but undamaged beats damaged+named and enchanted beats named.
        let plain = ItemStack::from_nbt(&spec_nbt("diamond_sword")).unwrap();
        let named = ItemStack::from_nbt(&spec_nbt("diamond_sword_named")).unwrap();
        let unb = ItemStack::from_nbt(&spec_nbt("diamond_sword_unb")).unwrap();
        let dmg_named =
            ItemStack::from_nbt(&with_name(spec_nbt("diamond_sword_dmg500"), "Worn")).unwrap();
        assert!(better_tiebreaker(&named, &plain));
        assert!(!better_tiebreaker(&dmg_named, &plain));
        assert!(better_tiebreaker(&plain, &dmg_named));
        assert!(better_tiebreaker(&unb, &named));
        assert!(!better_tiebreaker(&named, &unb));
        // Binding curse blocks armour upgrade, and Protection IV does not beat higher base armour.
        let binding_helm = ItemStack::from_nbt(&spec_nbt("iron_helm_binding")).unwrap();
        let prot4_helm = ItemStack::from_nbt(&spec_nbt("iron_helm_prot4")).unwrap();
        let diamond_helm = ItemStack::from_nbt(&spec_nbt("diamond_helm")).unwrap();
        assert!(!can_replace(
            mob,
            EquipmentPickup::Standard,
            SlotKind::Armour(7),
            &diamond_helm,
            &binding_helm,
        ));
        assert!(can_replace(
            mob,
            EquipmentPickup::Standard,
            SlotKind::Armour(7),
            &diamond_helm,
            &prot4_helm,
        ));
        game.world.shutdown();
    }
}
