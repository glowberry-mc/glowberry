//! Item defaults refer to the synced behaviour registry. Decode the short
//! action lists once, sharing them across dimensions and dispenser ticks.
use super::{Component, Feedback, ItemStack};
use crate::rng::Rng;
use glowberry_data::{ItemId, SyncedRegistry};
use glowberry_nbt::{Compound, Limits, Tag, read_network};
use glowberry_protocol::item::ComponentValue;
use std::sync::LazyLock;

const KEY: &str = "minecraft:dispense_behavior";

#[derive(Clone, Copy, Debug)]
pub(super) enum Action<'a> {
    Drop,
    Insert,
    Shoot(&'a Compound),
    Boat,
    Stand,
    Cart,
    Spawn,
    Tnt,
    Pour,
    Scoop,
    Bottle,
    Mud,
    Shear,
    Brush,
    Grow,
    Equip,
    Swallow,
    Pumpkin,
    Wither,
    Place,
    Ignite,
    Transform(u32),
    Charge,
    // The target entity isn't registered yet. Continue to the next action.
    Unavailable,
}

impl<'a> Action<'a> {
    fn parse(tag: &'a Tag) -> Option<Self> {
        let data = tag.as_compound()?;
        Some(match data.str("type")?.strip_prefix("minecraft:")? {
            "drop_item" => Self::Drop,
            "insert_into_container" => Self::Insert,
            "shoot_projectile" => Self::Shoot(data),
            "place_boat" => Self::Boat,
            "place_armor_stand" => Self::Stand,
            "place_minecart" => Self::Cart,
            "spawn_mob" => Self::Spawn,
            "spawn_tnt" => Self::Tnt,
            "empty_bucket" => Self::Pour,
            "fill_bucket" => Self::Scoop,
            "fill_bottle" => Self::Bottle,
            "convert_to_mud" => Self::Mud,
            "shear" => Self::Shear,
            "grow_plant" => Self::Grow,
            "equip" => Self::Equip,
            "spawn_golem_from_carved_pumpkin" => Self::Pumpkin,
            "place_block" => Self::Place,
            "ignite" => Self::Ignite,
            "transform_block" => Self::Transform(
                SyncedRegistry::get(glowberry_data::transform::KEY)?
                    .id_of(data.str("transformer")?)?,
            ),
            "charge_respawn_anchor" => Self::Charge,
            "equip_sulfur_cube" => Self::Swallow,
            "brush_armadillo" => Self::Brush,
            "equip_chest" => Self::Unavailable,
            "spawn_wither_from_wither_skeleton_skull" => Self::Wither,
            _ => return None,
        })
    }
}

struct Registry {
    by_item: [u8; ItemId::COUNT],
    lists: Box<[Tag]>,
    names: &'static SyncedRegistry,
}

static ACTIONS: LazyLock<Registry> = LazyLock::new(|| {
    let names = SyncedRegistry::get(KEY).unwrap();
    let lists = (0..names.entries.len())
        .map(|id| read_network(names.entry_nbt(id), Limits::network()).unwrap())
        .collect();
    let by_item = std::array::from_fn(|i| {
        let behaviour = ItemId(i as u16).default_component(KEY);
        let name = behaviour
            .as_ref()
            .and_then(|v| v.as_str())
            .unwrap_or("minecraft:default");
        u8::try_from(names.id_of(name).expect("item dispenser behaviour")).unwrap()
    });
    Registry {
        by_item,
        lists,
        names,
    }
});

#[test]
fn every_vanilla_action_parses() {
    for list in &ACTIONS.lists {
        for entry in list.as_list().unwrap() {
            assert!(
                Action::parse(entry).is_some(),
                "unknown dispenser action {entry:?}"
            );
        }
    }
}

pub(super) fn actions(stack: &ItemStack) -> impl Iterator<Item = Action<'_>> {
    let list = match crate::enchantments::component(stack, KEY) {
        Some(Some(Component::Other(ComponentValue::Nbt(tag)))) => match tag.as_str() {
            Some(name) => ACTIONS
                .names
                .id_of(name)
                .map(|id| &ACTIONS.lists[id as usize]),
            None => Some(tag),
        },
        Some(_) => None,
        None => Some(&ACTIONS.lists[usize::from(ACTIONS.by_item[usize::from(stack.item().0)])]),
    };
    // A failed target leaves the world unchanged. Trying it again cannot
    // help, and inline lists must not nest an unbounded number of callbacks.
    let mut tried = [false; 6];
    list.and_then(Tag::as_list)
        .unwrap_or_default()
        .iter()
        .filter_map(Action::parse)
        .filter(move |action| {
            let index = match action {
                Action::Equip => 0,
                Action::Spawn => 1,
                Action::Shear => 2,
                Action::Swallow => 3,
                Action::Ignite => 4,
                Action::Brush => 5,
                _ => return true,
            };
            !std::mem::replace(&mut tried[index], true)
        })
}

pub(crate) struct Launch {
    pub offset: [f64; 3],
    pub scale: f64,
    pub power: f32,
    pub uncertainty: f32,
}

pub(crate) fn launch(stack: &ItemStack) -> Option<Launch> {
    actions(stack).find_map(|action| {
        let Action::Shoot(data) = action else {
            return None;
        };
        let [x, y, z] = data.list("offset")? else {
            return None;
        };
        Some(Launch {
            offset: [x.as_double()?, y.as_double()?, z.as_double()?],
            scale: data.double("scale")?,
            power: data.float("power")?,
            uncertainty: data.float("uncertainty")?,
        })
    })
}

pub(super) fn sound(data: &Compound, rng: &mut Rng) -> Feedback {
    let Some(sound) = data.compound("sound") else {
        return Feedback::Face("minecraft:block.dispenser.launch", 1., 1.2);
    };
    let name = sound
        .str("sound")
        .or_else(|| sound.compound("sound")?.str("sound_id"));
    let Some(id) = name.and_then(glowberry_data::SoundEventId::from_name) else {
        return Feedback::Click;
    };
    let volume = sound
        .get("volume")
        .and_then(|tag| sample(tag, rng))
        .unwrap_or(1.);
    let pitch = sound
        .get("pitch")
        .and_then(|tag| sample(tag, rng))
        .unwrap_or(1.);
    Feedback::Face(id.name(), volume, pitch)
}

fn sample(tag: &Tag, rng: &mut Rng) -> Option<f32> {
    if let Some(value) = tag.as_float() {
        return Some(value);
    }
    let data = tag.as_compound()?;
    match data.str("type")? {
        "minecraft:uniform" => {
            let min = data.float("min_inclusive")?;
            Some(min + (data.float("max_exclusive")? - min) * rng.next_f32())
        }
        "minecraft:trapezoid" => {
            let min = data.float("min")?;
            let span = data.float("max")? - min;
            let slope = (span - data.float("plateau")?) * 0.5;
            Some(min + (span - slope) * rng.next_f32() + slope * rng.next_f32())
        }
        _ => None,
    }
}
