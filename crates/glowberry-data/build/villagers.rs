//! Villager trades and the villager schedule, from the data generator's
//! `trade_set`, `villager_trade` and `timeline` folders.

use std::{collections::HashMap, fmt::Write, fs, path::Path};

use serde_json::Value;

use super::enchantments::ordered_tag;

/// The professions with trades, in the trade set folders' names.
const PROFESSIONS: [&str; 13] = [
    "armorer",
    "butcher",
    "cartographer",
    "cleric",
    "farmer",
    "fisherman",
    "fletcher",
    "leatherworker",
    "librarian",
    "mason",
    "shepherd",
    "toolsmith",
    "weaponsmith",
];

pub(super) fn generate(
    out_dir: &Path,
    data: &Path,
    registries: &Value,
    enchantments: &HashMap<String, u32>,
) {
    for folder in [
        "trade_set",
        "villager_trade",
        "tags/villager_trade",
        "timeline",
    ] {
        println!("cargo:rerun-if-changed={}", data.join(folder).display());
    }
    let items = super::block_data::registry_entries(registries, "minecraft:item");
    let item = |name: &str| {
        items[name]["protocol_id"]
            .as_u64()
            .unwrap_or_else(|| panic!("no item {name}"))
    };
    let mut out = String::new();
    let mut trades = Vec::<String>::new();
    let mut index = HashMap::<String, usize>::new();
    let mut sets = String::from("pub static TRADE_SETS: &[(&str, [TradeSet; 5])] = &[\n");
    for profession in PROFESSIONS {
        write!(sets, "    (\"minecraft:{profession}\", [").unwrap();
        for level in 1..=5 {
            let set =
                super::read_json(&data.join(format!("trade_set/{profession}/level_{level}.json")));
            let amount = set["amount"].as_u64().expect("a constant trade count");
            let tag = set["trades"].as_str().unwrap().strip_prefix('#').unwrap();
            let mut names = Vec::new();
            ordered_tag(&data.join("tags/villager_trade"), tag, &mut names);
            let mut members = Vec::new();
            for name in names {
                let id = *index.entry(name.clone()).or_insert_with(|| {
                    let path = name.strip_prefix("minecraft:").unwrap();
                    let json = super::read_json(&data.join(format!("villager_trade/{path}.json")));
                    trades.push(trade(&json, &item, data, enchantments));
                    trades.len() - 1
                });
                members.push(format!("&TRADES[{id}]"));
            }
            write!(
                sets,
                "TradeSet {{ amount: {amount}, trades: &[{}] }}, ",
                members.join(", ")
            )
            .unwrap();
        }
        sets.push_str("]),\n");
    }
    sets.push_str("];\n");
    out.push_str("static TRADES: &[Trade] = &[\n");
    for trade in trades {
        writeln!(out, "    {trade},").unwrap();
    }
    out.push_str("];\n");
    out.push_str(&sets);

    let schedule = super::read_json(&data.join("timeline/villager_schedule.json"));
    for (name, track) in [
        ("SCHEDULE", "minecraft:gameplay/villager_activity"),
        ("BABY_SCHEDULE", "minecraft:gameplay/baby_villager_activity"),
    ] {
        let keyframes = schedule["tracks"][track]["keyframes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|frame| {
                let activity = match frame["value"].as_str().unwrap() {
                    "minecraft:idle" => "Idle",
                    "minecraft:work" => "Work",
                    "minecraft:meet" => "Meet",
                    "minecraft:rest" => "Rest",
                    "minecraft:play" => "Play",
                    other => panic!("unknown villager activity {other}"),
                };
                format!(
                    "({}, Activity::{activity})",
                    frame["ticks"].as_u64().unwrap()
                )
            })
            .collect::<Vec<_>>();
        writeln!(
            out,
            "pub static {name}: &[(u32, Activity)] = &[{}];",
            keyframes.join(", ")
        )
        .unwrap();
    }
    writeln!(
        out,
        "pub const SCHEDULE_PERIOD: u32 = {};",
        schedule["period_ticks"].as_u64().unwrap()
    )
    .unwrap();
    fs::write(out_dir.join("villagers.rs"), out).unwrap();
}

fn trade(
    json: &Value,
    item: &impl Fn(&str) -> u64,
    data: &Path,
    enchantments: &HashMap<String, u32>,
) -> String {
    let cost = |cost: &Value| {
        assert!(
            cost.get("components").is_none(),
            "trade costs with components"
        );
        format!(
            "Cost {{ item: ItemId({}), count: {} }}",
            item(cost["id"].as_str().unwrap()),
            cost["count"].as_u64().unwrap_or(1)
        )
    };
    let gives = &json["gives"];
    assert!(
        gives.get("components").is_none(),
        "trade results with components"
    );
    let kinds = json
        .get("merchant_predicate")
        .map(|predicate| {
            let kinds =
                &predicate["predicate"]["minecraft:predicates"]["minecraft:villager/variant"];
            let names = match kinds {
                Value::String(name) => vec![name.clone()],
                Value::Array(names) => names
                    .iter()
                    .map(|n| n.as_str().unwrap().to_owned())
                    .collect(),
                other => panic!("unknown merchant predicate {other}"),
            };
            format!("&{names:?}")
        })
        .unwrap_or_else(|| "&[]".to_owned());
    let modifiers = match json.get("given_item_modifier") {
        None => Vec::new(),
        Some(Value::Array(list)) => list.iter().collect(),
        Some(one) => vec![one],
    };
    let mut modifier = "Modifier::None".to_owned();
    for entry in modifiers {
        let order = |options: &Value| {
            let mut names = Vec::new();
            let tag = options.as_str().unwrap().strip_prefix('#').unwrap();
            ordered_tag(&data.join("tags/enchantment"), tag, &mut names);
            format!(
                "&{:?}",
                names
                    .iter()
                    .map(|name| enchantments[name])
                    .collect::<Vec<_>>()
            )
        };
        let extra_cost = entry["include_additional_cost_component"]
            .as_bool()
            .unwrap_or(false);
        modifier = match entry["type"].as_str().unwrap() {
            "minecraft:enchant_with_levels" => {
                let levels = &entry["levels"];
                assert_eq!(levels["type"], "minecraft:uniform");
                format!(
                    "Modifier::EnchantWithLevels {{ min: {}, max: {}, options: {}, extra_cost: {extra_cost} }}",
                    levels["min"],
                    levels["max"],
                    order(&entry["options"])
                )
            }
            "minecraft:enchant_randomly" => format!(
                "Modifier::EnchantRandomly {{ options: {}, only_compatible: {}, extra_cost: {extra_cost} }}",
                order(&entry["options"]),
                entry["only_compatible"].as_bool().unwrap_or(true)
            ),
            "minecraft:set_random_dyes" => {
                let count = &entry["number_of_dyes"];
                assert_eq!(count["type"], "minecraft:add");
                let [base, binomial] = count["inputs"].as_array().unwrap().as_slice() else {
                    panic!("dye count shape");
                };
                format!(
                    "Modifier::RandomDyes {{ base: {base}, n: {}, p: {:?} }}",
                    binomial["n"],
                    binomial["p"].as_f64().unwrap() as f32
                )
            }
            "minecraft:set_stew_effect" => {
                let effects = entry["effects"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|effect| {
                        format!(
                            "({:?}, {})",
                            effect["type"].as_str().unwrap(),
                            effect["duration"]
                        )
                    })
                    .collect::<Vec<_>>();
                format!("Modifier::StewEffect(&[{}])", effects.join(", "))
            }
            "minecraft:set_random_potion" => {
                let mut names = Vec::new();
                let tag = entry["options"]
                    .as_str()
                    .unwrap()
                    .strip_prefix('#')
                    .unwrap();
                ordered_tag(&data.join("tags/potion"), tag, &mut names);
                format!("Modifier::RandomPotion(&{names:?})")
            }
            "minecraft:exploration_map" => "Modifier::ExplorationMap".to_owned(),
            // The filters only throw away results the modifiers above failed
            // to change, which the server checks for itself.
            "minecraft:filtered" => continue,
            other => panic!("unknown trade modifier {other}"),
        };
    }
    format!(
        "Trade {{ wants: {}, additional: {}, gives: Cost {{ item: ItemId({}), count: {} }}, max_uses: {}, xp: {}, discount: {:?}, kinds: {kinds}, modifier: {modifier}, double_price: {} }}",
        cost(&json["wants"]),
        json.get("additional_wants")
            .map_or_else(|| "None".to_owned(), |c| format!("Some({})", cost(c))),
        item(gives["id"].as_str().unwrap()),
        gives["count"].as_u64().unwrap_or(1),
        json["max_uses"].as_u64().unwrap_or(4),
        json["xp"].as_u64().unwrap_or(1),
        json["reputation_discount"].as_f64().unwrap_or(0.0) as f32,
        json.get("double_trade_price_enchantments").is_some(),
    )
}
