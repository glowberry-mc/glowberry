//! The join packet and server agree on recipe order for each input.
//! Keep the ingredients once, in the book, including gaps in smithing recipes.

use std::collections::BTreeSet;

use glowberry_bake::{Error, Pod, Span, Writer, Zeroable};
use serde_json::Value;

use super::book::{Ids, ns, string, varint};
use crate::{ItemId, generation::Generation};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct Stations {
    pub cuts_by_item: u32,
    pub cuts: Span<Output>,
    pub smithing: Span<Output>,
    pub update: Span<u8>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct Output {
    /// Book index, or the input item id for cuts sorted by item.
    pub key: u16,
    /// A count of zero denotes a trim pattern instead of a fixed result.
    pub id: u16,
    pub count: u16,
}

#[derive(Default)]
pub(super) struct Builder {
    cuts: Vec<Output>,
    literal_inputs: Vec<ItemId>,
    smithing: Vec<Output>,
    sets: [BTreeSet<ItemId>; 3],
    displays: Vec<u8>,
}

fn items(tags: &Generation, value: &Value) -> Option<Vec<ItemId>> {
    let items = match value {
        Value::String(s) if s.starts_with('#') => {
            let tag = tags.lookup("minecraft:item", &ns(&s[1..]))?;
            Some(tags.ids(tag).iter().copied().map(ItemId).collect())
        }
        Value::String(s) => Some(vec![ItemId::from_name(s)?]),
        Value::Array(values) => values
            .iter()
            .map(|v| ItemId::from_name(v.as_str()?))
            .collect(),
        _ => None,
    }?;
    (!items.is_empty() && !items.contains(&ItemId(0))).then_some(items)
}

impl Builder {
    pub(super) fn add(
        &mut self,
        ids: &Ids<'_>,
        index: usize,
        name: &str,
        doc: &Value,
    ) -> Result<(), Error> {
        let kind = doc["type"].as_str().unwrap_or_default();
        let invalid = || Error::new(format!("invalid {kind} recipe {name}"));
        let stone = match kind {
            "minecraft:stonecutting" => true,
            "minecraft:smithing_transform" | "minecraft:smithing_trim" => false,
            _ => return Ok(()),
        };
        let recipe = u16::try_from(index).map_err(|_| invalid())?;
        let result = &doc["result"];
        let (id, count) = if kind == "minecraft:smithing_trim" {
            let pattern = ns(doc["pattern"].as_str().ok_or_else(invalid)?);
            (
                *ids.trim_pattern.get(&pattern).ok_or_else(invalid)? as u16,
                0,
            )
        } else {
            if let Some(components) = result.get("components")
                && !components.as_object().is_some_and(|patch| patch.is_empty())
            {
                return Err(Error::new(format!(
                    "{kind} recipe {name} sets unsupported result components"
                )));
            }
            let item = result
                .as_str()
                .or_else(|| result["id"].as_str())
                .and_then(ItemId::from_name)
                .ok_or_else(invalid)?;
            let count = result
                .get("count")
                .map_or(Some(1), Value::as_u64)
                .ok_or_else(invalid)?;
            if item.0 == 0 || !(1..=99).contains(&count) {
                return Err(invalid());
            }
            (item.0, count as u16)
        };
        let output = Output {
            key: recipe,
            id,
            count,
        };
        if stone {
            let input = &doc["ingredient"];
            let inputs = items(ids.tags, input).ok_or_else(invalid)?;
            if input.as_str().is_some_and(|name| !name.starts_with('#')) {
                self.literal_inputs.push(inputs[0]);
            }
            ids.write_ingredient_selection(&mut self.displays, input);
            ids.result_display(&mut self.displays, result)
                .ok_or_else(invalid)?;
            self.cuts.push(output);
        } else {
            for (slot, key) in ["template", "base", "addition"].into_iter().enumerate() {
                let optional = key == "template"
                    || key == "addition" && kind == "minecraft:smithing_transform";
                if optional && doc[key].is_null() {
                    continue;
                }
                self.sets[slot].extend(items(ids.tags, &doc[key]).ok_or_else(invalid)?);
            }
            self.smithing.push(output);
        }
        Ok(())
    }

    pub(super) fn finish(mut self, out: &mut Writer) -> Stations {
        let mut update = Vec::new();
        varint(&mut update, self.sets.len() as u32);
        for (key, set) in [
            "minecraft:smithing_template",
            "minecraft:smithing_base",
            "minecraft:smithing_addition",
        ]
        .into_iter()
        .zip(self.sets)
        {
            string(&mut update, key);
            varint(&mut update, set.len() as u32);
            for item in set {
                varint(&mut update, item.0.into());
            }
        }
        varint(&mut update, self.cuts.len() as u32);
        update.extend_from_slice(&self.displays);
        // Tags and lists can overlap other inputs, so keep the whole book in
        // display order in that case. Otherwise a stable sort preserves button ids.
        let cuts_by_item = self.literal_inputs.len() == self.cuts.len();
        if cuts_by_item {
            for (cut, input) in self.cuts.iter_mut().zip(self.literal_inputs) {
                cut.key = input.0;
            }
            self.cuts.sort_by_key(|cut| cut.key);
        }
        Stations {
            cuts_by_item: cuts_by_item.into(),
            cuts: out.slice(&self.cuts),
            smithing: out.slice(&self.smithing),
            update: out.slice(&update),
        }
    }
}
