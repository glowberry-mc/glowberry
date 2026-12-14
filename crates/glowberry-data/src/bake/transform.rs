//! Ordered transformer actions. Most rules only name one block and a
//! replacement state. Keep tag references live for the soil predicates.
use glowberry_bake::{Error, Pod, Source, Span, Str, Writer, Zeroable, resource_path};
use serde_json::Value;

use crate::{
    BlockId, BlockState, ItemId, SoundEventId, SyncedRegistry, TagKey, property::Direction,
};

pub const KEY: &str = "minecraft:block_transformer";

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct Root {
    defaults: Span<[u16; 2]>,
    entries: Span<Span<Action>>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Action {
    rules: Span<Rule>,
    loot: Str,
    sound: SoundEventId,
    event: u16,
    damage: u16,
    blocked: u8,
    flags: u8,
}

const RESHAPE: u8 = 1;
const PAIR: u8 = 2;
const CONSUME: u8 = 4;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Rule {
    target: BlockState,
    source: u16,
    above: u16,
    tag: u8,
    copy: u8,
}

fn tag(value: &Value) -> Option<u16> {
    TagKey::lookup("minecraft:block", value["tag"].as_str()?).map(|key| key.index)
}

fn rule(value: &Value) -> Option<Rule> {
    let mut test = &value["if_true"];
    let mut above = u16::MAX;
    if test["type"] == "minecraft:all_of" {
        let [base, top] = test["predicates"].as_array()?.as_slice() else {
            return None;
        };
        if top["type"] != "minecraft:matching_block_tag"
            || top["offset"] != serde_json::json!([0, 1, 0])
        {
            return None;
        }
        above = tag(top)?;
        test = base;
    }
    if test.get("offset").is_some() {
        return None;
    }
    let (source, tag) = match test["type"].as_str()? {
        "minecraft:matching_blocks" => (BlockId::from_name(test["blocks"].as_str()?)?.0, 0),
        "minecraft:matching_block_tag" => (tag(test)?, 1),
        _ => return None,
    };
    let provider = &value["then"];
    let copy = provider["type"] == "minecraft:copy_properties";
    let state = if copy { &provider["source"] } else { provider };
    let mut target = BlockId::from_name(state["id"].as_str()?)?.default_state();
    if let Some(properties) = state.get("properties") {
        for (name, value) in properties.as_object()? {
            target = target.with_str(name, value.as_str()?)?;
        }
    }
    Some(Rule {
        source,
        tag,
        above,
        target,
        copy: copy.into(),
    })
}

fn action(value: &Value, out: &mut Writer) -> Option<Action> {
    let provider = &value["block_state_provider"];
    if provider["type"] != "minecraft:rule_based" {
        return None;
    }
    let rules = provider["rules"]
        .as_array()?
        .iter()
        .map(rule)
        .collect::<Option<Vec<_>>>()?;
    let mut blocked = 0;
    if let Some(faces) = value.get("disallowed_faces") {
        for face in faces.as_array()? {
            let direction = match face.as_str()? {
                "down" => Direction::Down,
                "up" => Direction::Up,
                "north" => Direction::North,
                "south" => Direction::South,
                "west" => Direction::West,
                "east" => Direction::East,
                _ => return None,
            };
            blocked |= 1 << direction as u8;
        }
    }
    let event = match value["particle"].as_str() {
        None => 0,
        Some("wax_on") => 3003,
        Some("wax_off") => 3004,
        Some("scrape") => 3005,
        _ => return None,
    };
    let mut flags = 0;
    if value["update_from_neighbors"] != false {
        flags |= RESHAPE;
    }
    if value["transform_type"] == "copper_chest" {
        flags |= PAIR;
    }
    if value["consume_on_use"] != false {
        flags |= CONSUME;
    }
    let loot = value["loot"].as_str().unwrap_or_default();
    if !loot.is_empty() && value["drop_strategy"] != "clicked_face" {
        return None;
    }
    Some(Action {
        rules: out.slice(&rules),
        loot: out.str(loot),
        sound: SoundEventId::from_name(value["sound"].as_str()?)?,
        damage: value["item_damage_per_use"].as_u64()?.try_into().ok()?,
        event,
        blocked,
        flags,
    })
}

pub(super) fn bake(source: &dyn Source, out: &mut Writer) -> Result<Root, Error> {
    let registry = SyncedRegistry::get(KEY).unwrap();
    let mut entries = Vec::new();
    for name in registry.entries {
        let file = source.json(&resource_path("block_transformer", name))?;
        let actions = file
            .as_array()
            .and_then(|list| {
                list.iter()
                    .map(|v| action(v, out))
                    .collect::<Option<Vec<_>>>()
            })
            .ok_or_else(|| Error::new(format!("unsupported block transformer {name}")))?;
        entries.push(out.slice(&actions));
    }
    let mut defaults = Vec::new();
    for id in 0..ItemId::COUNT as u16 {
        let item = ItemId(id);
        let Some(value) = item.default_component(KEY) else {
            continue;
        };
        let index = value
            .as_str()
            .and_then(|name| registry.id_of(name))
            .and_then(|i| u16::try_from(i).ok())
            .ok_or_else(|| Error::new(format!("unknown transformer for {}", item.name())))?;
        defaults.push([id, index]);
    }
    Ok(Root {
        defaults: out.slice(&defaults),
        entries: out.slice(&entries),
    })
}

pub fn default_id(item: ItemId) -> Option<u32> {
    let data = super::content();
    let items = data.slice(data.transform.defaults);
    let index = items.binary_search_by_key(&item.0, |row| row[0]).ok()?;
    Some(items[index][1].into())
}

pub struct Transformation {
    pub state: BlockState,
    pub sound: SoundEventId,
    pub event: u16,
    pub damage: u16,
    pub consume: bool,
    pub reshape: bool,
    pub pair: bool,
    pub loot: &'static str,
}

pub fn find(
    id: u32,
    state: BlockState,
    face: Direction,
    above: impl Fn() -> BlockState,
) -> Option<Transformation> {
    let data = super::content();
    let entries = data.slice(data.transform.entries);
    let block_tag = |index| TagKey::new(crate::tags::block::AIR.registry, index);
    for action in data.slice(*entries.get(id as usize)?) {
        if action.blocked & (1 << face as u8) != 0 {
            continue;
        }
        for rule in data.slice(action.rules) {
            let matches = if rule.tag == 0 {
                state.block().0 == rule.source
            } else {
                block_tag(rule.source).contains(state.block().0)
            };
            if !matches
                || (rule.above != u16::MAX && !block_tag(rule.above).contains(above().block().0))
            {
                continue;
            }
            let mut next = rule.target;
            if rule.copy != 0 {
                for (name, value) in state.properties() {
                    next = next.with_str(name, value).unwrap_or(next);
                }
            }
            return Some(Transformation {
                state: next,
                sound: action.sound,
                event: action.event,
                damage: action.damage,
                consume: action.flags & CONSUME != 0,
                reshape: action.flags & RESHAPE != 0,
                pair: action.flags & PAIR != 0,
                loot: data.str(action.loot),
            });
        }
    }
    None
}
