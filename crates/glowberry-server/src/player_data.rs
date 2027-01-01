//! What Glowberry keeps of a player between sessions, in vanilla's player
//! file (`glowberry_anvil::player`): position, rotation, game modes,
//! abilities, health, hunger, experience, the selected slot and the inventory.
//! Everything else in the file is carried along untouched.

pub(crate) mod statistics;
pub use statistics::Statistics;

use glowberry_anvil::{
    PlayerData,
    player::{Abilities, SavedRecipeBook, Survival},
};
use glowberry_data::WORLD_VERSION;
use glowberry_protocol::{item::ItemStack, nbt::Compound, packets::play::GameMode};
use tracing::warn;

use crate::{
    block_entity::STORAGE_SLOTS,
    experience::Experience,
    inventory::{Inventory, OFF_HAND},
    vitals::Vitals,
    world::Dimension,
};

/// The dimension of the world spawn, and of players whose own is unknown.
pub const OVERWORLD: &str = "minecraft:overworld";

/// Keys of the saved `equipment` map and the window slots they fill.
const EQUIPMENT: [(&str, usize); 5] = [
    ("head", 5),
    ("chest", 6),
    ("legs", 7),
    ("feet", 8),
    ("offhand", OFF_HAND),
];

/// The window slot for a slot of the saved `Inventory` list, which numbers
/// the hotbar 0 to 8 and the rest 9 to 35.
fn window_slot(saved: u8) -> Option<usize> {
    match saved {
        0..=8 => Some(36 + usize::from(saved)),
        9..=35 => Some(usize::from(saved)),
        _ => None,
    }
}

/// The player's state as their file has it.
pub struct Restored {
    /// `None` puts them at world spawn: nothing saved yet, or a position in
    /// a dimension Glowberry doesn't have.
    pub position: Option<[f64; 3]>,
    /// The dimension `position` is in.
    pub dimension: Dimension,
    /// Yaw then pitch.
    pub rotation: [f32; 2],
    pub abilities: Abilities,
    /// `None` for a new player, who gets the server's default.
    pub game_mode: Option<GameMode>,
    pub previous_game_mode: Option<GameMode>,
    pub vitals: Vitals,
    pub death_time: i16,
    pub experience: Experience,
    pub selected: usize,
    pub items: Vec<(usize, ItemStack)>,
    pub recipe_book: Option<SavedRecipeBook>,
}

/// Reads what Glowberry uses out of a player's file. `name` is for logs.
pub fn restore(data: &PlayerData, name: &str) -> Restored {
    let saved = data.dimension().unwrap_or(OVERWORLD);
    let dimension = Dimension::from_id(saved);
    let position = data
        .pos()
        .filter(|pos| pos.iter().all(|v| v.is_finite()))
        .filter(|_| dimension.is_some());
    if data.pos().is_some() && position.is_none() {
        warn!(
            name,
            dimension = saved,
            "can't place a player saved in another dimension; using world spawn"
        );
    }
    let dimension = dimension.unwrap_or(Dimension::Overworld);
    let rotation = data
        .rotation()
        .filter(|r| r.iter().all(|v| v.is_finite()))
        .unwrap_or_default();

    let mut items = Vec::new();
    let mut read = |slot: usize, nbt| match ItemStack::from_nbt(nbt) {
        Ok(stack) => items.push((slot, stack)),
        // Kept in the file until the slot is used; see `store`.
        Err(e) => warn!(name, slot, "can't read a saved item: {e}"),
    };
    for (saved, nbt) in data.inventory() {
        if let Some(slot) = window_slot(saved) {
            read(slot, nbt);
        }
    }
    for (key, nbt) in data.equipment() {
        if let Some(&(_, slot)) = EQUIPMENT.iter().find(|(k, _)| *k == key) {
            read(slot, nbt);
        }
    }

    let survival = data.survival();
    Restored {
        position,
        dimension,
        rotation,
        abilities: data.abilities(),
        game_mode: data.game_mode().and_then(GameMode::from_id),
        previous_game_mode: data.previous_game_mode().and_then(GameMode::from_id),
        death_time: if survival.health <= 0.0 {
            survival.death_time
        } else {
            0
        },
        vitals: vitals(survival),
        experience: Experience::load(data),
        selected: data
            .selected_slot()
            .map_or(0, |slot| slot.clamp(0, 8) as usize),
        items,
        recipe_book: data.recipe_book(),
    }
}

/// Leave a never-opened inventory in its original NBT, including unknown items.
pub fn open_ender(inventory: &mut Inventory, data: Option<&PlayerData>) {
    inventory.ender.get_or_insert_with(|| {
        let mut slots = Box::new(std::array::from_fn(|_| ItemStack::EMPTY));
        if let Some(data) = data {
            for (slot, item) in data.ender_items() {
                if let Some(target) = slots.get_mut(usize::from(slot))
                    && let Ok(stack) = ItemStack::from_nbt(item)
                {
                    *target = stack;
                }
            }
        }
        slots
    });
}

/// The player's current state, to write into their file.
pub struct Current<'a> {
    pub dimension: Dimension,
    pub position: [f64; 3],
    pub rotation: [f32; 2],
    pub game_mode: GameMode,
    pub previous_game_mode: Option<GameMode>,
    pub flying: bool,
    pub vitals: &'a Vitals,
    pub death_time: i16,
    pub experience: Experience,
    pub inventory: &'a Inventory,
}

/// Writes the player's current state over what their file had. An item
/// Glowberry couldn't read stays saved while its slot is still empty.
pub fn store(data: &mut PlayerData, current: Current<'_>, name: &str) {
    data.set_data_version(WORLD_VERSION);
    current.experience.save(data);
    data.set_pos(current.position);
    data.set_rotation(current.rotation);
    data.set_dimension(current.dimension.id());
    data.set_game_mode(current.game_mode as i32);
    data.set_previous_game_mode(current.previous_game_mode.map(|mode| mode as i32));
    let vitals = current.vitals;
    data.set_survival(Survival {
        health: vitals.health,
        food: vitals.food,
        saturation: vitals.saturation,
        exhaustion: vitals.exhaustion,
        food_timer: vitals.food_timer,
        fall_distance: vitals.fall_distance,
        death_time: current.death_time,
    });
    // Speeds aren't changed by anything in Glowberry, so the file's stand.
    let saved = data.abilities();
    let creative = current.game_mode == GameMode::Creative;
    let spectator = current.game_mode == GameMode::Spectator;
    data.set_abilities(Abilities {
        invulnerable: creative || spectator,
        flying: current.flying,
        may_fly: creative || spectator,
        instabuild: creative,
        may_build: current.game_mode != GameMode::Adventure && !spectator,
        ..saved
    });
    data.set_selected_slot(current.inventory.selected() as i32);
    data.set_recipe_book(&current.inventory.recipe_book().save());

    let save = |slot: usize, stack: &ItemStack, previous: Option<&Compound>| {
        if stack.is_empty() {
            return previous
                .filter(|nbt| ItemStack::from_nbt(nbt).is_err())
                .cloned();
        }
        stack.to_nbt(|ty| {
            warn!(
                name,
                slot,
                component = ty.name(),
                "can't save an item component; leaving it out"
            );
        })
    };
    if let Some(slots) = &current.inventory.ender {
        let items: Vec<_> = (0..STORAGE_SLOTS)
            .filter_map(|slot| {
                let before = data
                    .ender_items()
                    .find(|(s, _)| usize::from(*s) == slot)
                    .map(|(_, item)| item);
                Some((slot as u8, save(slot, &slots[slot], before)?))
            })
            .collect();
        data.set_ender_items(items);
    } else if !data.data.contains("EnderItems") {
        data.set_ender_items(std::iter::empty());
    }
    let previous: Vec<(u8, _)> = data
        .inventory()
        .map(|(slot, nbt)| (slot, nbt.clone()))
        .collect();
    let inventory: Vec<_> = (0..36u8)
        .filter_map(|saved| {
            let slot = window_slot(saved)?;
            let before = previous
                .iter()
                .find(|(s, _)| *s == saved)
                .map(|(_, nbt)| nbt);
            let mut nbt = save(slot, current.inventory.slot(slot), before)?;
            nbt.remove("Slot");
            Some((saved, nbt))
        })
        .collect();
    // Body and saddle slots, and anything unknown, aren't in the window.
    let previous: Vec<(String, _)> = data
        .equipment()
        .map(|(key, nbt)| (key.to_owned(), nbt.clone()))
        .collect();
    let mut equipment: Vec<(&str, _)> = EQUIPMENT
        .iter()
        .filter_map(|&(key, slot)| {
            let before = previous.iter().find(|(k, _)| k == key).map(|(_, nbt)| nbt);
            Some((key, save(slot, current.inventory.slot(slot), before)?))
        })
        .collect();
    equipment.extend(
        previous
            .iter()
            .filter(|(key, _)| !EQUIPMENT.iter().any(|(k, _)| k == key))
            .map(|(key, nbt)| (key.as_str(), nbt.clone())),
    );
    data.set_inventory(inventory);
    data.set_equipment(equipment);
}

fn vitals(saved: Survival) -> Vitals {
    let finite = |v: f32, default: f32| if v.is_finite() { v } else { default };
    Vitals {
        health: finite(saved.health, crate::vitals::MAX_HEALTH).clamp(0.0, 1024.0),
        food: saved.food.clamp(0, crate::vitals::MAX_FOOD),
        saturation: finite(saved.saturation, 5.0).max(0.0),
        exhaustion: finite(saved.exhaustion, 0.0).clamp(0.0, 40.0),
        food_timer: saved.food_timer,
        fall_distance: if saved.fall_distance.is_finite() {
            saved.fall_distance
        } else {
            0.0
        },
        ..Vitals::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UUID: u128 = 0x40f5db53_a47a_33ee_b1f6_db0e20deded4;

    fn item(id: &str, count: i32) -> Compound {
        Compound::new().with("id", id).with("count", count)
    }

    fn round_trip(data: &PlayerData) -> PlayerData {
        let restored = restore(data, "test");
        let mut inventory = Inventory::new();
        inventory.restore(restored.items, restored.selected);
        let mut stored = data.clone();
        store(
            &mut stored,
            Current {
                dimension: restored.dimension,
                position: restored.position.unwrap(),
                rotation: restored.rotation,
                game_mode: GameMode::Creative,
                previous_game_mode: restored.previous_game_mode,
                flying: restored.abilities.flying,
                vitals: &restored.vitals,
                death_time: restored.death_time,
                experience: restored.experience,
                inventory: &inventory,
            },
            "test",
        );
        stored
    }

    #[test]
    fn slots_are_numbered_as_vanilla_saves_them() {
        let mut data = PlayerData::new(UUID, WORLD_VERSION);
        data.set_pos([0.5, -60.0, 0.5]);
        data.set_inventory([
            (0, item("minecraft:stone", 64)),
            (35, item("minecraft:dirt", 1)),
        ]);
        data.set_equipment([
            ("head", item("minecraft:diamond_helmet", 1)),
            ("offhand", item("minecraft:shield", 1)),
        ]);
        data.set_selected_slot(4);
        let restored = restore(&data, "test");
        let mut inventory = Inventory::new();
        inventory.restore(restored.items, restored.selected);
        let name = |slot| {
            let stack: &ItemStack = inventory.slot(slot);
            stack
                .to_nbt(|_| ())
                .and_then(|nbt| nbt.str("id").map(str::to_owned))
        };
        // Hotbar first in the file, last in the window.
        assert_eq!(name(36).as_deref(), Some("minecraft:stone"));
        assert_eq!(name(35).as_deref(), Some("minecraft:dirt"));
        assert_eq!(name(5).as_deref(), Some("minecraft:diamond_helmet"));
        assert_eq!(name(OFF_HAND).as_deref(), Some("minecraft:shield"));
        assert_eq!(inventory.selected(), 4);
    }

    #[test]
    fn unreadable_items_stay_until_their_slot_is_used() {
        let mut data = PlayerData::new(UUID, WORLD_VERSION);
        data.set_pos([0.5, -60.0, 0.5]);
        let modded = item("somemod:widget", 3);
        data.set_inventory([(2, modded.clone())]);
        data.set_equipment([("body", item("minecraft:saddle", 1))]);
        let stored = round_trip(&data);
        let (slot, kept) = stored.inventory().next().unwrap();
        assert_eq!(
            (slot, kept.clone().with("Slot", 2i8)),
            (2, modded.with("Slot", 2i8))
        );
        // Slots players don't have in their inventory screen are kept too.
        assert_eq!(stored.equipment().next().map(|(key, _)| key), Some("body"));
    }

    #[test]
    fn players_in_missing_dimensions_start_at_spawn() {
        let mut data = PlayerData::new(UUID, WORLD_VERSION);
        data.set_pos([100.5, 70.0, 0.5]);
        data.set_dimension("example:missing");
        let restored = restore(&data, "test");
        assert_eq!(restored.position, None);
        assert_eq!(restored.dimension, Dimension::Overworld);

        for dimension in Dimension::ALL {
            data.set_dimension(dimension.id());
            let restored = restore(&data, "test");
            assert_eq!(restored.position, data.pos());
            assert_eq!(restored.dimension, dimension);
        }
    }

    /// A player file vanilla 26.3 wrote comes back unchanged after Glowberry
    /// loads the player and saves them again, inventory included. Set
    /// `GLOWBERRY_VANILLA_PLAYER` to the `.dat` of a creative player in the
    /// overworld.
    #[test]
    fn vanilla_player_survives_glowberry() {
        let Ok(path) = std::env::var("GLOWBERRY_VANILLA_PLAYER") else {
            eprintln!("skipped: GLOWBERRY_VANILLA_PLAYER is not set");
            return;
        };
        let file = std::fs::File::open(path).unwrap();
        let (_, root) = glowberry_nbt::read_disk_gzip(
            std::io::BufReader::new(file),
            glowberry_nbt::Limits::unlimited(),
        )
        .unwrap();
        let data = PlayerData {
            data: root.into_compound().unwrap(),
        };
        let restored = restore(&data, "test");
        assert!(!restored.items.is_empty());
        assert_eq!(round_trip(&data), data);
    }
}
