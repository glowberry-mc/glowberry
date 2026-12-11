//! Reads template NBT for the feature and structure bakers.

use glowberry_bake::{Error, Resource, Source};
use glowberry_data::{BlockId, BlockState};
use glowberry_nbt::{Compound, Limits, read_disk_gzip};

/// All templates from these folders, across namespaces, in full id order.
pub fn resources<'a, T: Copy>(
    source: &dyn Source,
    folders: impl IntoIterator<Item = (&'a str, T)>,
) -> Result<Vec<(Resource, T)>, Error> {
    let mut templates = Vec::new();
    for (folder, value) in folders {
        for mut resource in source.resources_with_suffix(&format!("structure/{folder}"), ".nbt")? {
            let (namespace, name) = resource.id.split_once(':').unwrap();
            resource.id = format!("{namespace}:{folder}/{name}");
            templates.push((resource, value));
        }
    }
    templates.sort_unstable_by(|(a, _), (b, _)| a.id.cmp(&b.id));
    Ok(templates)
}

pub fn read(source: &dyn Source, resource: &Resource) -> Result<Compound, Error> {
    let path = &resource.path;
    let failed = |error: &dyn std::fmt::Display| {
        Error::new(format!("{path} in {}: {error}", source.describe()))
    };
    let bytes = source.read(path).map_err(|e| failed(&e))?;
    let (_, root) =
        read_disk_gzip(bytes.as_slice(), Limits::unlimited()).map_err(|e| failed(&e))?;
    root.into_compound()
        .ok_or_else(|| failed(&"a template must be a compound"))
}

pub fn state(entry: &Compound) -> BlockState {
    let name = entry
        .str("Name")
        .or_else(|| entry.str("id"))
        .expect("a palette block id");
    let block = BlockId::from_name(name).unwrap_or_else(|| panic!("no block {name}"));
    // The old tables took the first matching state in registry order.
    let mut state = BlockState(block.info().first_state);
    if let Some(properties) = entry
        .compound("Properties")
        .or_else(|| entry.compound("properties"))
    {
        for (key, value) in properties.iter() {
            let value = value.as_str().expect("a palette property value");
            state = state
                .with_str(key, value)
                .unwrap_or_else(|| panic!("no {name} state with {key}={value}"));
        }
    }
    state
}

pub fn position(tag: &Compound, key: &str) -> [u8; 3] {
    let mut values = tag.int_list(key).expect("a list of integers");
    std::array::from_fn(|_| {
        u8::try_from(values.next().expect("three integers")).expect("a template fits in a byte")
    })
}
