//! A golem's hand is ordinary mob equipment. Only golems allocate a
//! weathering clock and a sorting job, and only visits allocate a history.

use super::*;
use crate::entity::mob::villager::{Place, read_place, write_place};
use crate::world::MenuBlock;

pub const NAME: &str = "minecraft:copper_golem";
pub const AGES: [&str; 4] = ["unaffected", "exposed", "weathered", "oxidized"];
const VISITS: &str = "minecraft:visited_block_positions";
pub const WAXED: i64 = -2;

#[derive(Clone, Copy)]
pub enum Job {
    Search(u16),
    Walk {
        pos: BlockPos,
        side: Option<glowberry_data::property::Direction>,
        remaining: u16,
    },
    Open {
        first: MenuBlock,
        second: Option<MenuBlock>,
        remaining: u8,
    },
}

#[derive(Clone)]
pub struct Golem {
    pub next: i64,
    pub job: Job,
    pub visited: Vec<Place>,
    other_memories: Option<Box<Compound>>,
    pub ttl: u16,
}

impl Mob {
    pub fn golem(&self) -> &Golem {
        self.data().expect("copper golem")
    }
    pub fn golem_mut(&mut self) -> &mut Golem {
        self.data_mut().expect("copper golem")
    }
}

pub(super) static GOLEM: MobType = MobType {
    attributes: &[],
    riding: &Riding::ANIMAL,
    translation: "entity.minecraft.copper_golem",
    max_health: 12.0,
    width: 0.49_f32 as f64,
    height: 0.98_f32 as f64,
    eye_height: 0.8125,
    speed: 0.2_f32 as f64,
    navigation: &navigation::Ground {
        costs: navigation::Costs::TIMID.with(&[navigation::Surface::HarmfulEdge], 16),
        ..navigation::GOLEM_GROUND
    },
    follow_range: 16.0,
    panic_speed: 0.0,
    tempt_speed: 0.0,
    breeding: None,
    hostile: None,
    natural_spawn: None,
    food: None,
    tempt_item: None,
    tracking_range: 160.0,
    descent_scale: None,
    appearance: None,
    voice: None,
    initial_state: [0; 5],
    sounds: &MobSounds {
        ambient: "",
        hurt: "minecraft:entity.copper_golem.hurt",
        death: "minecraft:entity.copper_golem.death",
        step: "minecraft:entity.copper_golem.step",
        footstep: Footstep::Own(1.),
        ..MobSounds::OWN
    },
    hooks: MobHooks {
        land_stroll: LandStroll::RoamLevel,
        stroll_interval: 20,
        route_range: 48.,
        partial_visits: true,
        belongings: Some(Mob::shed_kept),
        data: Some(|| {
            Box::new(Golem {
                next: -1,
                job: Job::Search(0),
                visited: Vec::new(),
                other_memories: None,
                ttl: 0,
            })
        }),
        metadata: Some(|mob, values| {
            values.push((16, EntityData::CopperWeather(mob.state[0])));
            values.push((17, EntityData::CopperGolemState(mob.state[1])));
        }),
        read_field: Some(read),
        write_fields: Some(write),
        interact: Some(interact),
        sound: Some(|mob, sound| match (mob.state[0], sound) {
            (2, MobSound::Step) => "minecraft:entity.copper_golem_weathered.step",
            (2, MobSound::Hurt) => "minecraft:entity.copper_golem_weathered.hurt",
            (2, MobSound::Death) => "minecraft:entity.copper_golem_weathered.death",
            (3, MobSound::Step) => "minecraft:entity.copper_golem_oxidized.step",
            (3, MobSound::Hurt) => "minecraft:entity.copper_golem_oxidized.hurt",
            (3, MobSound::Death) => "minecraft:entity.copper_golem_oxidized.death",
            _ => mob.ty.sounds.get(sound),
        }),
        experience: Some(|_, _| 0),
        ..MobHooks::DEFAULT
    },
};

fn read(mob: &mut Mob, key: &str, value: &Tag) -> bool {
    match key {
        "weather_state" => {
            mob.state[0] = AGES
                .iter()
                .position(|&s| Some(s) == value.as_str())
                .unwrap_or(0) as u8
        }
        "next_weather_age" => {
            mob.golem_mut().next = value
                .as_long()
                .or_else(|| value.as_int().map(i64::from))
                .unwrap_or(-1)
        }
        "Brain" => {
            let Some(memories) = value.as_compound().and_then(|b| b.compound("memories")) else {
                return false;
            };
            let data = mob.golem_mut();
            for (key, value) in memories.iter().filter(|(key, _)| *key != VISITS) {
                data.other_memories
                    .get_or_insert_with(Default::default)
                    .insert(key, value.clone());
            }
            let Some(entry) = memories.compound(VISITS) else {
                return true;
            };
            data.ttl = entry.long("ttl").unwrap_or(6000).clamp(0, 6000) as u16;
            data.visited.extend(
                entry
                    .list("value")
                    .unwrap_or_default()
                    .iter()
                    .filter_map(read_place)
                    .take(10),
            );
            if data.ttl == 0 {
                data.visited.clear();
            }
        }
        _ => return false,
    }
    true
}

fn write(mob: &Mob, nbt: &mut Compound) {
    nbt.insert("weather_state", AGES[usize::from(mob.state[0])]);
    nbt.insert("next_weather_age", mob.golem().next);
    let data = mob.golem();
    if let Some(memories) = nbt
        .compound_mut("Brain")
        .and_then(|b| b.compound_mut("memories"))
    {
        if let Some(other) = &data.other_memories {
            memories.clone_from(other);
        }
        if !data.visited.is_empty() {
            let list = data
                .visited
                .iter()
                .map(|&place| Tag::compound(write_place(place)))
                .collect::<Vec<_>>();
            memories.insert(
                VISITS,
                Compound::new()
                    .with("ttl", i64::from(data.ttl))
                    .with("value", list),
            );
        }
    }
}

fn interact(
    mob: &mut Mob,
    item: ItemId,
    _: &mut dyn crate::loot::InteractionRandom,
) -> Option<MobInteraction> {
    let waxed = mob.golem().next == WAXED;
    let wax = item.name() == "minecraft:honeycomb";
    let sound = if wax && !waxed {
        mob.golem_mut().next = WAXED;
        "minecraft:item.honeycomb.wax_on"
    } else if tags::item::AXES.contains(item.0) && (waxed || mob.state[0] > 0) {
        mob.golem_mut().next = -1;
        if waxed {
            "minecraft:item.axe.wax_off"
        } else {
            mob.state[0] -= 1;
            mob.sync.dirty = true;
            "minecraft:item.axe.scrape"
        }
    } else {
        return None;
    };
    Some(MobInteraction {
        shearing: None,
        drops: SmallVec::new(),
        sound,
        pitch: 1.0,
        tool_damage: u16::from(!wax),
        consume: wax,
    })
}
