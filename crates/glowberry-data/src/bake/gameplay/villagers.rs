use std::{
    collections::{BTreeSet, HashMap},
    sync::OnceLock,
};

use glowberry_bake::{Error, Pod, Source, Span, Str, Writer, Zeroable};
use serde_json::Value;

use super::{Decoded, File, OrderedTags};
use crate::{
    ItemId, SyncedRegistry,
    villagers::{Activity, Cost, MapTarget, Modifier, Trade, TradeSet},
};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct TradeRoot {
    sets: Span<Profession>,
    trades: Span<TradeRecord>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Profession {
    name: Str,
    sets: [SetRecord; 5],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SetRecord {
    sequence: Str,
    trades: Span<u32>,
    amount: u8,
    padding: [u8; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct TradeRecord {
    counts: [i32; 3],
    items: [ItemId; 3],
    // Bit 0 adds a second cost. Bit 1 requires water in the first bottle.
    cost_flags: u8,
    double_price: u8,
    max_uses: i32,
    xp: i32,
    discount: f32,
    kinds: Span<Str>,
    modifier: ModifierRecord,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ModifierRecord {
    names: Span<Str>,
    effects: Span<StewEffect>,
    enchantments: Span<u32>,
    bounds: [i32; 2],
    probability: f32,
    kind: u8,
    only_compatible: u8,
    extra_cost: u8,
    skip_known: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct StewEffect {
    name: Str,
    duration: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct ScheduleRoot {
    adult: Span<Frame>,
    baby: Span<Frame>,
    period: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Frame {
    tick: u32,
    activity: u32,
}

const ACTIVITIES: [(&str, Activity); 5] = [
    ("minecraft:idle", Activity::Idle),
    ("minecraft:work", Activity::Work),
    ("minecraft:meet", Activity::Meet),
    ("minecraft:rest", Activity::Rest),
    ("minecraft:play", Activity::Play),
];

type TradeSets = [(&'static str, [TradeSet; 5])];

pub(crate) fn trade_data() -> &'static TradeSets {
    static DATA: OnceLock<&TradeSets> = OnceLock::new();
    DATA.get_or_init(|| {
        let data = crate::bake::section_data(|root| root.trades);
        let values = crate::bake::section(|root| root.trade_values);
        let root = data.root();
        let mut names = Decoded::default();
        let mut effects = Decoded::default();
        let trades = data
            .slice(root.trades)
            .iter()
            .map(|r| {
                let cost = |i: usize| Cost {
                    item: r.items[i],
                    water: i == 0 && r.cost_flags & 2 != 0,
                    count: r.counts[i],
                };
                let m = &r.modifier;
                let [min, max] = m.bounds;
                let extra_cost = m.extra_cost != 0;
                Trade {
                    wants: cost(0),
                    additional: (r.cost_flags & 1 != 0).then(|| cost(1)),
                    gives: cost(2),
                    max_uses: r.max_uses,
                    xp: r.xp,
                    discount: r.discount,
                    kinds: names.get(r.kinds, data.slice(r.kinds), |name| values.str(*name)),
                    modifier: match m.kind {
                        0 => Modifier::None,
                        1 => Modifier::EnchantWithLevels {
                            min,
                            max,
                            options: values.slice(m.enchantments),
                            extra_cost,
                        },
                        2 => Modifier::EnchantRandomly {
                            options: values.slice(m.enchantments),
                            only_compatible: m.only_compatible != 0,
                            extra_cost,
                        },
                        3 => Modifier::RandomDyes {
                            base: min,
                            n: max,
                            p: m.probability,
                        },
                        4 => Modifier::StewEffect(effects.get(
                            m.effects,
                            data.slice(m.effects),
                            |effect| (values.str(effect.name), effect.duration),
                        )),
                        7 => Modifier::Potion(values.str(data.slice(m.names)[0])),
                        5 => Modifier::RandomPotion(names.get(
                            m.names,
                            data.slice(m.names),
                            |name| values.str(*name),
                        )),
                        6 => {
                            let (decoration, structures) = names
                                .get(m.names, data.slice(m.names), |name| values.str(*name))
                                .split_first()
                                .expect("baked decoration");
                            Modifier::ExplorationMap(MapTarget {
                                decoration,
                                structures,
                                radius: min,
                                zoom: max as u8,
                                skip_known: m.skip_known != 0,
                            })
                        }
                        _ => unreachable!("invalid baked trade modifier"),
                    },
                    double_price: r.double_price != 0,
                }
            })
            .collect::<Vec<_>>()
            .leak();
        let mut sets = Decoded::default();
        data.slice(root.sets)
            .iter()
            .map(|r| {
                (
                    values.str(r.name),
                    r.sets.map(|set| TradeSet {
                        sequence: match values.str(set.sequence) {
                            "" => None,
                            id => Some(id),
                        },
                        amount: set.amount,
                        trades: sets.get(set.trades, data.slice(set.trades), |&id| {
                            &trades[id as usize]
                        }),
                    }),
                )
            })
            .collect::<Vec<_>>()
            .leak()
    })
}

pub(crate) struct Schedule {
    pub adult: &'static [(u32, Activity)],
    pub baby: &'static [(u32, Activity)],
    pub period: u32,
}

pub(crate) fn schedule_data() -> &'static Schedule {
    static DATA: OnceLock<Schedule> = OnceLock::new();
    DATA.get_or_init(|| {
        let data = crate::bake::section_data(|root| root.villager_schedule);
        let root = data.root();
        let frames = |span| -> &'static [(u32, Activity)] {
            data.slice(span)
                .iter()
                .map(|r: &Frame| (r.tick, ACTIVITIES[r.activity as usize].1))
                .collect::<Vec<_>>()
                .leak()
        };
        Schedule {
            adult: frames(root.adult),
            baby: frames(root.baby),
            period: root.period,
        }
    })
}

pub(in crate::bake) fn bake_trades(
    source: &dyn Source,
    out: &mut Writer,
    values: &mut Writer,
) -> Result<TradeRoot, Error> {
    let mut tags = OrderedTags::default();
    let mut modifier_tags = OrderedTags::default();
    let mut index = HashMap::new();
    let mut trades = Vec::new();
    let mut professions = Vec::new();
    let resources = source.resources("trade_set")?;
    // Wandering trader sets have names such as `common`, not profession levels.
    let profession_names: BTreeSet<_> = resources
        .iter()
        .filter_map(|resource| {
            let (profession, level) = resource.id.rsplit_once("/level_")?;
            matches!(level, "1" | "2" | "3" | "4" | "5").then_some(profession)
        })
        .collect();
    for profession in profession_names
        .into_iter()
        .chain(["minecraft:wandering_trader"])
    {
        let mut sets = [SetRecord::zeroed(); 5];
        for (level, set) in sets.iter_mut().enumerate() {
            let suffix = if profession == "minecraft:wandering_trader" {
                let Some(name) = ["buying", "uncommon", "common"].get(level).copied() else {
                    set.sequence = values.str_shared("");
                    set.trades = out.slice_shared(&[] as &[u32]);
                    continue;
                };
                name.to_owned()
            } else {
                format!("level_{}", level + 1)
            };
            let file = File::resource("trade_set", &format!("{profession}/{suffix}"));
            let doc = file.read(source)?;
            let tag = tag_name(&file, &doc["trades"], "trades")?;
            let mut members = Vec::new();
            for name in tags.entries(source, "villager_trade", tag)? {
                let id = match index.entry(name.clone()) {
                    std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        let file = File::resource("villager_trade", name);
                        let doc = file.read(source)?;
                        let id = u32::try_from(trades.len()).map_err(|e| file.invalid(e))?;
                        trades.push(trade(source, out, values, &mut modifier_tags, &file, &doc)?);
                        *entry.insert(id)
                    }
                };
                members.push(id);
            }
            *set = SetRecord {
                sequence: values.str_shared(
                    doc.get("random_sequence")
                        .map_or(Ok(""), |name| file.text(name, "random sequence"))?,
                ),
                amount: file.integer(&doc["amount"], "trade set amount")?,
                trades: out.slice_shared(&members),
                padding: [0; 3],
            };
        }
        professions.push(Profession {
            name: values.str_shared(profession),
            sets,
        });
    }
    Ok(TradeRoot {
        sets: out.slice(&professions),
        trades: out.slice(&trades),
    })
}

fn tag_name<'a>(file: &File, value: &'a Value, name: &str) -> Result<&'a str, Error> {
    file.text(value, name)?
        .strip_prefix('#')
        .ok_or_else(|| file.invalid(format!("expected a tag for {name}")))
}

fn trade(
    source: &dyn Source,
    out: &mut Writer,
    values: &mut Writer,
    tags: &mut OrderedTags,
    file: &File,
    json: &Value,
) -> Result<TradeRecord, Error> {
    let mut record = TradeRecord::zeroed();
    let costs = [
        json.get("wants"),
        json.get("additional_wants"),
        json.get("gives"),
    ];
    for (index, cost) in costs.into_iter().enumerate() {
        let cost = match cost {
            Some(cost) => cost,
            None if index == 1 => continue,
            None => return Err(file.invalid("trade needs wants and gives")),
        };
        if index == 0
            && cost.get("components")
                == Some(
                    &serde_json::json!({"minecraft:potion_contents":{"potion":"minecraft:water"}}),
                )
        {
            record.cost_flags |= 2;
        } else if cost.get("components").is_some() {
            return Err(file.invalid("trade costs and results with components are unsupported"));
        }
        let name = file.text(&cost["id"], "item id")?;
        record.items[index] =
            ItemId::from_name(name).ok_or_else(|| file.invalid(format!("unknown item {name}")))?;
        record.counts[index] = cost
            .get("count")
            .map_or(Ok(1), |n| file.integer(n, "item count"))?;
    }
    record.cost_flags |= u8::from(costs[1].is_some());
    if let Some(predicate) = json.get("merchant_predicate") {
        let kinds = &predicate["predicate"]["minecraft:predicates"]["minecraft:villager/variant"];
        let names = match kinds.as_array() {
            Some(list) => list
                .iter()
                .map(|kind| file.text(kind, "villager variant"))
                .collect::<Result<Vec<_>, _>>()?,
            None => vec![file.text(kinds, "villager variant")?],
        };
        let names: Vec<_> = names.iter().map(|name| values.str_shared(name)).collect();
        record.kinds = out.slice_shared(&names);
    }

    let modifiers = match json.get("given_item_modifier") {
        None => &[],
        Some(Value::Array(list)) => list.as_slice(),
        Some(one) => std::slice::from_ref(one),
    };
    for entry in modifiers {
        if let Some(modifier) = modifier(source, out, values, tags, file, entry)? {
            record.modifier = modifier;
        }
    }
    record.max_uses = json
        .get("max_uses")
        .map_or(Ok(4), |n| file.integer(n, "max_uses"))?;
    record.xp = json.get("xp").map_or(Ok(1), |n| file.integer(n, "xp"))?;
    record.discount = json
        .get("reputation_discount")
        .map_or(Ok(0.0), |n| file.float(n, "reputation_discount"))?;
    record.double_price = u8::from(json.get("double_trade_price_enchantments").is_some());
    Ok(record)
}

fn modifier(
    source: &dyn Source,
    out: &mut Writer,
    values: &mut Writer,
    tags: &mut OrderedTags,
    file: &File,
    entry: &Value,
) -> Result<Option<ModifierRecord>, Error> {
    let mut raw = ModifierRecord::zeroed();
    let kind = file.text(&entry["type"], "modifier type")?;
    raw.kind = match kind {
        "minecraft:enchant_with_levels" | "minecraft:enchant_randomly" => {
            let tag = tag_name(file, &entry["options"], "enchantment options")?;
            let registry =
                SyncedRegistry::get("minecraft:enchantment").expect("enchantment registry");
            let options = tags
                .entries(source, "enchantment", tag)?
                .iter()
                .map(|name| {
                    registry.id_of(name).ok_or_else(|| {
                        File::resource("tags/enchantment", tag)
                            .invalid(format!("unknown enchantment {name}"))
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
            raw.enchantments = values.slice_shared(&options);
            raw.extra_cost = u8::from(
                entry["include_additional_cost_component"]
                    .as_bool()
                    .unwrap_or(false),
            );
            if kind == "minecraft:enchant_with_levels" {
                let levels = &entry["levels"];
                if levels["type"] != "minecraft:uniform" {
                    return Err(file.invalid("expected uniform enchantment levels"));
                }
                raw.bounds = [
                    file.integer(&levels["min"], "minimum level")?,
                    file.integer(&levels["max"], "maximum level")?,
                ];
                1
            } else {
                raw.only_compatible = u8::from(entry["only_compatible"].as_bool().unwrap_or(true));
                2
            }
        }
        "minecraft:set_random_dyes" => {
            let count = &entry["number_of_dyes"];
            if count["type"] != "minecraft:add" {
                return Err(file.invalid("expected additive dye count"));
            }
            let [base, binomial] = file.array(&count["inputs"], "dye inputs")? else {
                return Err(file.invalid("expected a constant and binomial dye count"));
            };
            raw.bounds = [
                file.integer(base, "base dyes")?,
                file.integer(&binomial["n"], "dye trials")?,
            ];
            raw.probability = file.float(&binomial["p"], "dye probability")?;
            3
        }
        "minecraft:set_stew_effect" => {
            let effects = file
                .array(&entry["effects"], "stew effects")?
                .iter()
                .map(|effect| {
                    Ok(StewEffect {
                        name: values.str_shared(file.text(&effect["type"], "effect type")?),
                        duration: file.integer(&effect["duration"], "effect duration")?,
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
            raw.effects = out.slice_shared(&effects);
            4
        }
        "minecraft:set_potion" => {
            raw.names = out.slice_shared(&[values.str_shared(file.text(&entry["id"], "potion")?)]);
            7
        }
        "minecraft:set_random_potion" => {
            let tag = tag_name(file, &entry["options"], "potion options")?;
            let names: Vec<_> = tags
                .entries(source, "potion", tag)?
                .iter()
                .map(|name| values.str_shared(name))
                .collect();
            raw.names = out.slice_shared(&names);
            5
        }
        "minecraft:exploration_map" => {
            let target = tag_name(file, &entry["destination"], "map destination")?;
            let mut names = vec![
                values.str_shared(
                    entry
                        .get("decoration")
                        .map_or(Ok("minecraft:mansion"), |name| {
                            file.text(name, "map decoration")
                        })?,
                ),
            ];
            for structure in tags.entries(source, "worldgen/structure", target)? {
                names.push(values.str_shared(structure));
            }
            raw.names = out.slice_shared(&names);
            let radius = entry
                .get("search_radius")
                .map_or(Ok(50), |n| file.integer(n, "search radius"))?;
            let zoom = entry
                .get("zoom")
                .map_or(Ok(2), |n| file.integer(n, "map zoom"))?;
            if !(0..=100).contains(&radius) || !(0..=4).contains(&zoom) {
                return Err(file.invalid("map radius or zoom outside supported range"));
            }
            raw.bounds = [radius, zoom];
            raw.skip_known = u8::from(entry["skip_existing_chunks"].as_bool().unwrap_or(true));
            6
        }
        // These filters reject results that a modifier left unchanged.
        "minecraft:filtered" => return Ok(None),
        other => return Err(file.invalid(format!("unknown trade modifier {other}"))),
    };
    Ok(Some(raw))
}

pub(in crate::bake) fn bake_schedule(
    source: &dyn Source,
    out: &mut Writer,
) -> Result<ScheduleRoot, Error> {
    let file = File::resource("timeline", "villager_schedule");
    let doc = file.read(source)?;
    let frames = |out: &mut Writer, track: &str| {
        let frames = file
            .array(&doc["tracks"][track]["keyframes"], track)?
            .iter()
            .map(|r| {
                let name = file.text(&r["value"], "activity")?;
                let activity = ACTIVITIES
                    .iter()
                    .position(|(id, _)| *id == name)
                    .ok_or_else(|| file.invalid(format!("unknown villager activity {name}")))?;
                Ok(Frame {
                    tick: file.integer(&r["ticks"], "ticks")?,
                    activity: activity as u32,
                })
            })
            .collect::<Result<Vec<_>, Error>>()?;
        Ok(out.slice_shared(&frames))
    };
    let period = file.integer(&doc["period_ticks"], "period_ticks")?;
    if period == 0 {
        return Err(file.invalid("schedule period must be positive"));
    }
    Ok(ScheduleRoot {
        adult: frames(out, "minecraft:gameplay/villager_activity")?,
        baby: frames(out, "minecraft:gameplay/baby_villager_activity")?,
        period,
    })
}
