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

// Tag names without a namespace are vanilla's, as in recipes.
fn tag(name: &str) -> Result<u16, &'static str> {
    let full;
    let name = if name.contains(':') {
        name
    } else {
        full = format!("minecraft:{name}");
        &full
    };
    TagKey::lookup("minecraft:block", name)
        .map(|key| key.index)
        .ok_or("tag")
}

// A fallback is an unconditional final rule. Expanding lists here keeps the
// hot path and the size of vanilla's tables independent of pack syntax.
fn replacement(provider: &Value) -> Option<Rule> {
    let copy = match provider.get("type") {
        None => false,
        Some(kind) if kind == "minecraft:copy_properties" => true,
        _ => return None,
    };
    let state = if copy { &provider["source"] } else { provider };
    let mut target = BlockId::from_name(state["id"].as_str()?)?.default_state();
    if let Some(properties) = state.get("properties") {
        for (name, value) in properties.as_object()? {
            target = target.with_str(name, value.as_str()?)?;
        }
    }
    Some(Rule {
        source: u16::MAX,
        tag: 0,
        above: u16::MAX,
        target,
        copy: copy.into(),
    })
}

fn rule(value: &Value, rules: &mut Vec<Rule>) -> Result<(), &'static str> {
    let mut test = &value["if_true"];
    let mut rule = replacement(&value["then"]).ok_or("then")?;
    if test["type"] == "minecraft:all_of" {
        let [base, top] = test["predicates"]
            .as_array()
            .ok_or("predicates")?
            .as_slice()
        else {
            return Err("predicates");
        };
        if top["type"] != "minecraft:matching_block_tag"
            || top["offset"] != serde_json::json!([0, 1, 0])
        {
            return Err("predicates[1].type or offset");
        }
        rule.above = tag(top["tag"].as_str().ok_or("tag")?)?;
        test = base;
    }
    if test.get("offset").is_some() {
        return Err("offset");
    }
    match test["type"].as_str() {
        Some("minecraft:matching_blocks") => {
            let blocks = &test["blocks"];
            if let Some(name) = blocks.as_str().and_then(|s| s.strip_prefix('#')) {
                rule.source = tag(name).map_err(|_| "blocks")?;
                rule.tag = 1;
            } else {
                let names = blocks
                    .as_array()
                    .map_or(std::slice::from_ref(blocks), Vec::as_slice);
                for name in names {
                    let block = name.as_str().and_then(BlockId::from_name).ok_or("blocks")?;
                    rules.push(Rule {
                        source: block.0,
                        ..rule
                    });
                }
                return Ok(());
            }
        }
        Some("minecraft:matching_block_tag") => {
            rule.source = tag(test["tag"].as_str().ok_or("tag")?)?;
            rule.tag = 1;
        }
        _ => return Err("if_true.type"),
    }
    rules.push(rule);
    Ok(())
}

fn action(value: &Value, out: &mut Writer) -> Result<Action, String> {
    let provider = &value["block_state_provider"];
    if provider["type"] != "minecraft:rule_based" {
        return Err("block_state_provider.type".into());
    }
    let mut rules = Vec::new();
    for (index, entry) in provider["rules"]
        .as_array()
        .ok_or("block_state_provider.rules")?
        .iter()
        .enumerate()
    {
        rule(entry, &mut rules)
            .map_err(|field| format!("block_state_provider.rules[{index}].{field}"))?;
    }
    if let Some(fallback) = provider.get("fallback") {
        rules.push(replacement(fallback).ok_or("block_state_provider.fallback")?);
    }
    let mut blocked = 0;
    if let Some(faces) = value.get("disallowed_faces") {
        for face in faces.as_array().ok_or("disallowed_faces")? {
            let direction = match face.as_str().ok_or("disallowed_faces")? {
                "down" => Direction::Down,
                "up" => Direction::Up,
                "north" => Direction::North,
                "south" => Direction::South,
                "west" => Direction::West,
                "east" => Direction::East,
                _ => return Err("disallowed_faces".into()),
            };
            blocked |= 1 << direction as u8;
        }
    }
    let event = match value["particle"].as_str() {
        None => 0,
        Some("wax_on") => 3003,
        Some("wax_off") => 3004,
        Some("scrape") => 3005,
        _ => return Err("particle".into()),
    };
    let mut flags = 0;
    if value["update_from_neighbors"] != false {
        flags |= RESHAPE;
    }
    match value.get("transform_type") {
        None => {}
        Some(kind) if kind == "copper_chest" => flags |= PAIR,
        Some(kind) => return Err(format!("transform_type {kind}")),
    }
    if value["consume_on_use"] != false {
        flags |= CONSUME;
    }
    let loot = value["loot"].as_str().unwrap_or_default();
    if !loot.is_empty() && value["drop_strategy"] != "clicked_face" {
        return Err("drop_strategy".into());
    }
    Ok(Action {
        rules: out.slice(&rules),
        loot: out.str(loot),
        sound: value["sound"]
            .as_str()
            .and_then(SoundEventId::from_name)
            .ok_or("sound")?,
        damage: value["item_damage_per_use"]
            .as_u64()
            .and_then(|n| n.try_into().ok())
            .ok_or("item_damage_per_use")?,
        event,
        blocked,
        flags,
    })
}

fn actions(file: &Value, out: &mut Writer) -> Result<Vec<Action>, String> {
    file.as_array()
        .ok_or("expected an action list")?
        .iter()
        .enumerate()
        .map(|(index, value)| {
            action(value, out).map_err(|field| format!("action[{index}].{field}"))
        })
        .collect()
}

/// Check a replacement while the pack that supplied it is still known.
pub fn validate(bytes: &[u8]) -> Result<(), String> {
    let file = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    actions(&file, &mut Writer::new()).map(|_| ())
}

pub(super) fn bake(source: &dyn Source, out: &mut Writer) -> Result<Root, Error> {
    let registry = SyncedRegistry::get(KEY).unwrap();
    let mut entries = Vec::new();
    for name in registry.entries {
        let file = source.json(&resource_path("block_transformer", name))?;
        let actions = actions(&file, out).map_err(|field| {
            Error::new(format!(
                "unsupported block transformer {name} in {}: {field}",
                source.describe()
            ))
        })?;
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
    let block_tag = |index| TagKey::new(crate::tags::block::REGISTRY, index);
    for action in data.slice(*entries.get(id as usize)?) {
        if action.blocked & (1 << face as u8) != 0 {
            continue;
        }
        for rule in data.slice(action.rules) {
            let matches = if rule.tag == 0 {
                rule.source == u16::MAX || state.block().0 == rule.source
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
