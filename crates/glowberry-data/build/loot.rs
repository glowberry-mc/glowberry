//! Turns vanilla's block and chest loot tables into static data: nested enums and
//! slices in rodata, indexed by block id. Anything Glowberry can't evaluate
//! yet becomes an `Unsupported` node that drops nothing, and is reported as a
//! build warning so a data bump that adds new kinds gets noticed.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fmt::Write as _,
    fs,
    path::Path,
};

use serde_json::Value;

struct Ids<'a> {
    blocks: &'a HashMap<String, u32>,
    items: &'a HashMap<String, u32>,
    predicates: HashMap<String, Value>,
    data_root: &'a Path,
    unsupported: BTreeSet<String>,
}

pub fn generate(out_dir: &Path, data_root: &Path, registries: &Value) {
    let ids_of = |registry: &str| -> HashMap<String, u32> {
        registries[registry]["entries"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(name, entry)| (name.clone(), entry["protocol_id"].as_u64().unwrap() as u32))
            .collect()
    };
    let blocks = ids_of("minecraft:block");
    let items = ids_of("minecraft:item");

    let mut predicates = HashMap::new();
    let predicate_dir = data_root.join("predicate");
    let mut names = Vec::new();
    if predicate_dir.exists() {
        super::collect_json_ids(&predicate_dir, &predicate_dir, &mut names);
    }
    for name in names {
        let path = predicate_dir.join(format!("{}.json", name.strip_prefix("minecraft:").unwrap()));
        predicates.insert(name, super::read_json(&path));
    }

    let mut ids = Ids {
        blocks: &blocks,
        items: &items,
        predicates,
        data_root,
        unsupported: BTreeSet::new(),
    };

    let table_dir = data_root.join("loot_table/blocks");
    println!("cargo:rerun-if-changed={}", table_dir.display());
    let mut by_block: BTreeMap<u32, String> = BTreeMap::new();
    let mut out = String::new();
    out.push_str("// Generated from vanilla's block loot tables.\n");
    let mut blocks_sorted: Vec<_> = blocks.iter().collect();
    blocks_sorted.sort_by_key(|(_, id)| **id);
    for (name, &id) in blocks_sorted {
        let path = name.strip_prefix("minecraft:").unwrap();
        // Wall forms (torches, signs, banners, heads, coral fans) drop
        // what their standing form drops.
        let file = [path.to_owned(), path.replacen("wall_", "", 1)]
            .into_iter()
            .map(|p| table_dir.join(format!("{p}.json")))
            .find(|file| file.exists());
        let Some(file) = file else { continue };
        let table = super::read_json(&file);
        let expr = ids.table(&table);
        let constant = format!("LOOT_{id}");
        writeln!(out, "static {constant}: LootTable = {expr};").unwrap();
        by_block.insert(id, constant);
    }
    out.push_str("/// Each block's loot table, by block id.\npub(crate) static BLOCK_LOOT: &[Option<&LootTable>] = &[\n");
    for id in 0..blocks.len() as u32 {
        match by_block.get(&id) {
            Some(constant) => writeln!(out, "Some(&{constant}),").unwrap(),
            None => out.push_str("None,\n"),
        }
    }
    out.push_str("];\n");
    let chest_dir = data_root.join("loot_table/chests");
    println!("cargo:rerun-if-changed={}", chest_dir.display());
    let mut names = Vec::new();
    super::collect_json_ids(&chest_dir, &chest_dir, &mut names);
    names.sort_unstable();
    out.push_str("pub(crate) static CHEST_LOOT: &[(&str, &LootTable)] = &[\n");
    for name in names {
        let path = name.strip_prefix("minecraft:").unwrap();
        let table = super::read_json(&chest_dir.join(format!("{path}.json")));
        writeln!(
            out,
            "({:?}, &{}),",
            format!("minecraft:chests/{path}"),
            ids.table(&table)
        )
        .unwrap();
    }
    out.push_str("];\n");
    let barter = data_root.join("loot_table/gameplay/piglin_bartering.json");
    println!("cargo:rerun-if-changed={}", barter.display());
    writeln!(
        out,
        "pub static PIGLIN_BARTERING: LootTable = {};",
        ids.table(&super::read_json(&barter))
    )
    .unwrap();
    for kind in &ids.unsupported {
        println!("cargo:warning=loot tables: {kind} is not supported yet");
    }
    fs::write(out_dir.join("loot.rs"), out).unwrap();
}

/// A JSON field that may hold one value or a list of them.
fn many(value: Option<&Value>) -> Vec<&Value> {
    match value {
        None => Vec::new(),
        Some(Value::Array(values)) => values.iter().collect(),
        Some(value) => vec![value],
    }
}

fn slice(items: impl IntoIterator<Item = String>) -> String {
    let items: Vec<String> = items.into_iter().collect();
    format!("&[{}]", items.join(", "))
}

impl Ids<'_> {
    fn table(&mut self, table: &Value) -> String {
        let pools = many(table.get("pools"))
            .into_iter()
            .map(|pool| self.pool(pool))
            .collect::<Vec<_>>();
        let modifiers = self.modifiers(table.get("modifier"));
        format!(
            "LootTable {{ pools: {}, modifiers: {modifiers} }}",
            slice(pools)
        )
    }

    fn pool(&mut self, pool: &Value) -> String {
        let rolls = self.number(&pool["rolls"]);
        let bonus = pool.get("bonus_rolls").map_or_else(
            || "LootNumber::Constant(0.0)".to_owned(),
            |value| self.number(value),
        );
        let conditions = self.conditions(pool.get("condition"));
        let entries = many(pool.get("entries"))
            .into_iter()
            .map(|entry| self.entry(entry))
            .collect::<Vec<_>>();
        let modifiers = self.modifiers(pool.get("modifier"));
        format!(
            "LootPool {{ rolls: {rolls}, bonus: {bonus}, conditions: {conditions}, entries: {}, modifiers: {modifiers} }}",
            slice(entries)
        )
    }

    fn entry(&mut self, entry: &Value) -> String {
        let conditions = self.conditions(entry.get("condition"));
        let kind = entry["type"].as_str().unwrap();
        match kind {
            "minecraft:item" => {
                let name = entry["name"].as_str().unwrap();
                let item = self.items[name];
                let weight = entry.get("weight").and_then(Value::as_u64).unwrap_or(1);
                let quality = entry.get("quality").and_then(Value::as_i64).unwrap_or(0);
                let modifiers = self.modifiers(entry.get("modifier"));
                format!(
                    "LootEntry::Item {{ item: ItemId({item}), weight: {weight}, quality: {quality}, conditions: {conditions}, modifiers: {modifiers} }}"
                )
            }
            "minecraft:empty" | "minecraft:loot_table" => {
                let weight = entry.get("weight").and_then(Value::as_u64).unwrap_or(1);
                let quality = entry.get("quality").and_then(Value::as_i64).unwrap_or(0);
                let table = entry["value"]
                    .as_str()
                    .map_or("None".to_owned(), |name| format!("Some({name:?})"));
                let modifiers = self.modifiers(entry.get("modifier"));
                format!(
                    "LootEntry::Table {{ table: {table}, weight: {weight}, quality: {quality}, conditions: {conditions}, modifiers: {modifiers} }}"
                )
            }
            "minecraft:alternatives" => {
                let children = many(entry.get("children"))
                    .into_iter()
                    .map(|child| self.entry(child))
                    .collect::<Vec<_>>();
                format!(
                    "LootEntry::Alternatives {{ children: {}, conditions: {conditions} }}",
                    slice(children)
                )
            }
            // A decorated pot's contents: its block entity's, which Glowberry
            // doesn't have yet.
            "minecraft:dynamic" => format!("LootEntry::Dynamic {{ conditions: {conditions} }}"),
            other => {
                self.unsupported.insert(format!("entry {other}"));
                "LootEntry::Unsupported".to_owned()
            }
        }
    }

    fn conditions(&mut self, value: Option<&Value>) -> String {
        let conditions = many(value)
            .into_iter()
            .map(|condition| self.condition(condition))
            .collect::<Vec<_>>();
        slice(conditions)
    }

    fn condition(&mut self, condition: &Value) -> String {
        // A bare string names a predicate file.
        if let Value::String(name) = condition {
            let predicate = self.predicates.get(name.as_str()).cloned();
            return match predicate {
                Some(predicate) => self.condition(&predicate),
                None => {
                    self.unsupported.insert(format!("predicate {name}"));
                    "LootCondition::Unsupported".to_owned()
                }
            };
        }
        let kind = condition["type"].as_str().unwrap();
        let terms = |ids: &mut Self| {
            let terms = many(condition.get("terms"))
                .into_iter()
                .map(|term| ids.condition(term))
                .collect::<Vec<_>>();
            slice(terms)
        };
        match kind {
            "minecraft:survives_explosion" => "LootCondition::SurvivesExplosion".to_owned(),
            "minecraft:any_of" => format!("LootCondition::AnyOf({})", terms(self)),
            "minecraft:all_of" => format!("LootCondition::AllOf({})", terms(self)),
            "minecraft:inverted" => {
                format!(
                    "LootCondition::Inverted(&{})",
                    self.condition(&condition["term"])
                )
            }
            "minecraft:random_chance" => {
                let chance = condition["chance"].as_f64().unwrap();
                format!("LootCondition::RandomChance({:?})", chance as f32)
            }
            "minecraft:table_bonus" => {
                let enchantment = condition["enchantment"].as_str().unwrap();
                let chances: Vec<String> = condition["chances"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|c| format!("{:?}", c.as_f64().unwrap() as f32))
                    .collect();
                format!(
                    "LootCondition::TableBonus {{ enchantment: {enchantment:?}, chances: {} }}",
                    slice(chances)
                )
            }
            "minecraft:match_block" => {
                let block = self.blocks[condition["blocks"].as_str().unwrap()];
                let state = self.state(condition.get("state"));
                format!(
                    "LootCondition::MatchBlock(BlockMatch {{ block: BlockId({block}), state: {state} }})"
                )
            }
            "minecraft:location_check" => {
                let offset = ["offsetX", "offsetY", "offsetZ"]
                    .map(|key| condition.get(key).and_then(Value::as_i64).unwrap_or(0));
                let predicate = &condition["predicate"];
                let block = &predicate["block"];
                let only_block = predicate.as_object().is_some_and(|p| p.len() == 1)
                    && block["blocks"].is_string()
                    && block
                        .as_object()
                        .is_some_and(|b| b.keys().all(|k| k == "blocks" || k == "state"));
                if !only_block {
                    self.unsupported
                        .insert("location_check beyond a block".to_owned());
                    return "LootCondition::Unsupported".to_owned();
                }
                let id = self.blocks[block["blocks"].as_str().unwrap()];
                let state = self.state(block.get("state"));
                format!(
                    "LootCondition::LocationCheck {{ offset: {offset:?}, block: BlockMatch {{ block: BlockId({id}), state: {state} }} }}"
                )
            }
            "minecraft:entity_properties" => {
                let empty = condition["predicate"]
                    .as_object()
                    .is_some_and(|p| p.is_empty());
                if condition["entity"] == "this" && empty {
                    "LootCondition::EntityPresent".to_owned()
                } else {
                    self.unsupported
                        .insert("entity_properties with a predicate".to_owned());
                    "LootCondition::Unsupported".to_owned()
                }
            }
            "minecraft:match_tool" => self.match_tool(&condition["predicate"]),
            other => {
                self.unsupported.insert(format!("condition {other}"));
                "LootCondition::Unsupported".to_owned()
            }
        }
    }

    fn match_tool(&mut self, predicate: &Value) -> String {
        let items = match predicate.get("items") {
            None => "ItemSet::Any".to_owned(),
            Some(Value::String(tag)) if tag.starts_with('#') => {
                format!("ItemSet::Tag({})", super::tag_key("minecraft:item", tag))
            }
            Some(value) => {
                let ids = many(Some(value))
                    .into_iter()
                    .map(|name| format!("ItemId({})", self.items[name.as_str().unwrap()]))
                    .collect::<Vec<_>>();
                format!("ItemSet::Items({})", slice(ids))
            }
        };
        let mut enchantments = Vec::new();
        if let Some(predicates) = predicate.get("predicates") {
            for (key, value) in predicates.as_object().unwrap() {
                if key != "minecraft:enchantments" {
                    self.unsupported
                        .insert(format!("match_tool predicate {key}"));
                    return "LootCondition::Unsupported".to_owned();
                }
                for wanted in value.as_array().unwrap() {
                    let name = wanted["enchantments"].as_str().unwrap();
                    let min = wanted["levels"]["min"].as_u64().unwrap_or(1);
                    enchantments.push(format!("({name:?}, {min})"));
                }
            }
        }
        if predicate
            .as_object()
            .is_some_and(|p| p.keys().any(|k| k != "items" && k != "predicates"))
        {
            self.unsupported
                .insert("match_tool beyond items and enchantments".to_owned());
            return "LootCondition::Unsupported".to_owned();
        }
        format!(
            "LootCondition::MatchTool(ToolMatch {{ items: {items}, enchantments: {} }})",
            slice(enchantments)
        )
    }

    /// Exact property values. Ranges never appear in block loot tables.
    fn state(&mut self, state: Option<&Value>) -> String {
        let Some(state) = state.and_then(Value::as_object) else {
            return "&[]".to_owned();
        };
        let pairs = state
            .iter()
            .map(|(name, value)| match value.as_str() {
                Some(value) => format!("({name:?}, {value:?})"),
                None => {
                    self.unsupported.insert("state ranges".to_owned());
                    format!("({name:?}, \"\")")
                }
            })
            .collect::<Vec<_>>();
        slice(pairs)
    }

    fn number(&mut self, value: &Value) -> String {
        if let Some(n) = value.as_f64() {
            return format!("LootNumber::Constant({:?})", n as f32);
        }
        match value["type"].as_str().unwrap_or("minecraft:constant") {
            "minecraft:constant" => {
                format!(
                    "LootNumber::Constant({:?})",
                    value["value"].as_f64().unwrap() as f32
                )
            }
            "minecraft:uniform" => format!(
                "LootNumber::Uniform({:?}, {:?})",
                value["min"].as_f64().unwrap() as f32,
                value["max"].as_f64().unwrap() as f32
            ),
            "minecraft:binomial" => format!(
                "LootNumber::Binomial({}, {:?})",
                value["n"].as_i64().unwrap(),
                value["p"].as_f64().unwrap() as f32
            ),
            other => {
                self.unsupported.insert(format!("number {other}"));
                "LootNumber::Constant(0.0)".to_owned()
            }
        }
    }

    fn modifiers(&mut self, value: Option<&Value>) -> String {
        let modifiers = many(value)
            .into_iter()
            .map(|modifier| self.modifier(modifier))
            .collect::<Vec<_>>();
        slice(modifiers)
    }

    fn enchantment_names(&self, options: &Value, out: &mut Vec<String>) {
        if options.is_null() {
            let dir = self.data_root.join("enchantment");
            super::collect_json_ids(&dir, &dir, out);
            out.sort_unstable();
        }
        for entry in many(Some(options)).into_iter().filter_map(Value::as_str) {
            if let Some(tag) = entry.strip_prefix("#minecraft:") {
                let dir = self.data_root.join("tags/enchantment");
                let tag = super::read_json(&dir.join(format!("{tag}.json")));
                self.enchantment_names(&tag["values"], out);
            } else if !out.iter().any(|name| name == entry) {
                out.push(entry.to_owned());
            }
        }
    }

    fn modifier(&mut self, modifier: &Value) -> String {
        let conditions = self.conditions(modifier.get("condition"));
        let kind = modifier["type"].as_str().unwrap();
        let function = match kind {
            "minecraft:set_count" => format!(
                "LootFunctionKind::SetCount {{ count: {}, add: {} }}",
                self.number(&modifier["count"]),
                modifier["add"].as_bool().unwrap_or(false)
            ),
            "minecraft:set_potion" => format!(
                "LootFunctionKind::SetPotion({:?})",
                modifier["id"].as_str().unwrap()
            ),
            "minecraft:enchant_randomly" => {
                let mut options = Vec::new();
                self.enchantment_names(&modifier["options"], &mut options);
                let options = slice(options.into_iter().map(|name| {
                    let id = name.strip_prefix("minecraft:").unwrap();
                    let definition = super::read_json(&self.data_root.join(format!("enchantment/{id}.json")));
                    let max_level = definition["max_level"].as_u64().unwrap();
                    let item = &definition["supported_items"];
                    let supported = match item.as_str().and_then(|name| name.strip_prefix('#')) {
                        Some(tag) => format!("ItemSet::Tag({})", super::tag_key("minecraft:item", tag)),
                        None => format!("ItemSet::Items({})", slice(
                            many(Some(item)).into_iter().map(|item| format!("ItemId({})", self.items[item.as_str().unwrap()]))
                        )),
                    };
                    format!("LootEnchantment {{ name: {name:?}, max_level: {max_level}, supported: {supported} }}")
                }));
                let only_compatible = modifier["only_compatible"].as_bool().unwrap_or(true);
                format!(
                    "LootFunctionKind::EnchantRandomly {{ options: {options}, only_compatible: {only_compatible} }}"
                )
            }
            "minecraft:explosion_decay" => "LootFunctionKind::ExplosionDecay".to_owned(),
            "minecraft:limit_count" => {
                let limit = &modifier["limit"];
                let bound = |key: &str| match limit.get(key).and_then(Value::as_i64) {
                    Some(n) => format!("Some({n})"),
                    None => "None".to_owned(),
                };
                format!(
                    "LootFunctionKind::LimitCount {{ min: {}, max: {} }}",
                    bound("min"),
                    bound("max")
                )
            }
            "minecraft:apply_bonus" => {
                let enchantment = modifier["enchantment"].as_str().unwrap();
                let parameters = &modifier["parameters"];
                let formula = match modifier["formula"].as_str().unwrap() {
                    "minecraft:ore_drops" => "BonusFormula::OreDrops".to_owned(),
                    "minecraft:uniform_bonus_count" => format!(
                        "BonusFormula::UniformBonusCount {{ multiplier: {} }}",
                        parameters["bonusMultiplier"].as_i64().unwrap()
                    ),
                    "minecraft:binomial_with_bonus_count" => format!(
                        "BonusFormula::BinomialWithBonusCount {{ extra: {}, probability: {:?} }}",
                        parameters["extra"].as_i64().unwrap(),
                        parameters["probability"].as_f64().unwrap() as f32
                    ),
                    other => {
                        self.unsupported.insert(format!("bonus formula {other}"));
                        return "LootFunction { conditions: &[], kind: LootFunctionKind::Unsupported }".to_owned();
                    }
                };
                format!(
                    "LootFunctionKind::ApplyBonus {{ enchantment: {enchantment:?}, formula: {formula} }}"
                )
            }
            "minecraft:copy_state" => {
                let block = self.blocks[modifier["block"].as_str().unwrap()];
                let properties: Vec<String> = modifier["properties"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|p| format!("{:?}", p.as_str().unwrap()))
                    .collect();
                format!(
                    "LootFunctionKind::CopyState {{ block: BlockId({block}), properties: {} }}",
                    slice(properties)
                )
            }
            // Copies from the block entity, which Glowberry doesn't have yet.
            "minecraft:copy_components" => "LootFunctionKind::CopyBlockEntityComponents".to_owned(),
            other => {
                self.unsupported.insert(format!("function {other}"));
                "LootFunctionKind::Unsupported".to_owned()
            }
        };
        format!("LootFunction {{ conditions: {conditions}, kind: {function} }}")
    }
}
