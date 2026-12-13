//! Item ids and their default fuel and compost providers come from the component report.
//! The providers' values are resolved separately from the jar at run time.

use std::{collections::BTreeMap, fmt::Write as _, fs, path::Path};

use serde_json::Value;

pub fn generate(out: &Path, components: &Path, registries: &Value) {
    println!("cargo:rerun-if-changed={}", components.display());
    let mut providers: BTreeMap<String, Vec<u16>> = BTreeMap::new();
    let mut compost: BTreeMap<String, Vec<u16>> = BTreeMap::new();
    let items = registries["minecraft:item"]["entries"].as_object().unwrap();
    for (name, entry) in items {
        let path = name.strip_prefix("minecraft:").unwrap();
        let report = super::read_json(&components.join(format!("{path}.json")));
        let id = u16::try_from(entry["protocol_id"].as_u64().unwrap()).unwrap();
        if let Some(component) = report["components"].get("minecraft:compostable") {
            let layers = component["layers"]
                .as_str()
                .expect("default compost provider");
            compost.entry(layers.to_owned()).or_default().push(id);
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
    fs::write(out.join("cooking_components.rs"), generated).unwrap();
}
