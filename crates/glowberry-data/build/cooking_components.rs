//! Item ids and their default providers come from the component report.
//! The providers' values are resolved separately from the jar at run time.

use std::{collections::BTreeMap, fmt::Write as _, fs, path::Path};

use serde_json::Value;

pub fn generate(out: &Path, components: &Path, registries: &Value) {
    println!("cargo:rerun-if-changed={}", components.display());
    let mut providers: BTreeMap<String, Vec<u16>> = BTreeMap::new();
    let mut compost: BTreeMap<String, Vec<u16>> = BTreeMap::new();
    let mut brewing = Vec::new();
    let mut scales = BTreeMap::new();
    let mut station = BTreeMap::<&str, BTreeMap<u16, String>>::new();
    let items = registries["minecraft:item"]["entries"].as_object().unwrap();
    for (name, entry) in items {
        let path = name.strip_prefix("minecraft:").unwrap();
        let report = super::read_json(&components.join(format!("{path}.json")));
        let id = u16::try_from(entry["protocol_id"].as_u64().unwrap()).unwrap();
        for (method, key) in [
            ("dye", "minecraft:dye"),
            ("trim_material", "minecraft:provides_trim_material"),
            ("banner_patterns", "minecraft:provides_banner_patterns"),
        ] {
            if let Some(value) = report["components"][key].as_str() {
                station
                    .entry(method)
                    .or_default()
                    .insert(id, value.to_owned());
            }
        }
        if let Some(component) = report["components"].get("minecraft:compostable") {
            let layers = component["layers"]
                .as_str()
                .expect("default compost provider");
            compost.entry(layers.to_owned()).or_default().push(id);
        }
        if let Some(scale) = report["components"]["minecraft:potion_duration_scale"].as_f64() {
            scales.insert(id, scale as f32);
        }
        if let Some(fuel) = report["components"].get("minecraft:brewing_fuel") {
            brewing.push((
                id,
                fuel["uses"].as_str().unwrap().to_owned(),
                fuel["speed_multiplier"].as_str().unwrap().to_owned(),
            ));
        }
        let fuel = &report["components"]["minecraft:cooking_fuel"];
        let Some(provider) = fuel["burn_time"].as_str() else {
            assert!(fuel.is_null(), "{name}: unsupported default fuel");
            continue;
        };
        assert_eq!(fuel["speed_multiplier"], "minecraft:cooking/speed_default");
        providers.entry(provider.to_owned()).or_default().push(id);
    }
    let mut generated = String::new();
    for (name, groups) in [("FUEL", providers), ("COMPOST", compost)] {
        writeln!(
            generated,
            "const DEFAULT_{name}_PROVIDERS: &[(&str, &[u16])] = &["
        )
        .unwrap();
        for (provider, mut items) in groups {
            items.sort_unstable();
            writeln!(generated, "    ({provider:?}, &{items:?}),").unwrap();
        }
        generated.push_str("];\n");
    }
    brewing.sort_unstable();
    writeln!(
        generated,
        "pub(super) const BREWING_FUELS: &[(u16, &str, &str)] = &{brewing:?};"
    )
    .unwrap();
    generated.push_str("impl ItemId {\n");
    generated.push_str("pub fn potion_duration_scale(self) -> f32 { match self.0 {");
    for (id, scale) in scales {
        writeln!(generated, "{id} => {scale:?},").unwrap();
    }
    generated.push_str("_ => 1.0, } }\n");
    for (method, values) in station {
        writeln!(
            generated,
            "pub fn {method}(self) -> Option<&'static str> {{ match self.0 {{"
        )
        .unwrap();
        for (id, value) in values {
            writeln!(generated, "{id} => Some({value:?}),").unwrap();
        }
        generated.push_str("_ => None, } }\n");
    }
    generated.push_str("}\n");
    fs::write(out.join("cooking_components.rs"), generated).unwrap();
}
