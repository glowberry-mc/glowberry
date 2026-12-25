//! Vanilla's predicates and number providers, as the text of their files.

use glowberry_bake::{Error, Pod, Source, Span, Str, Writer, Zeroable};

use crate::definitions::Kind;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct Stock {
    pub kind: u32,
    pub name: Str,
    pub text: Str,
}

/// Sorted by kind and name. Loot tables have records of their own.
pub(super) fn bake(source: &dyn Source, out: &mut Writer) -> Result<Span<Stock>, Error> {
    let mut entries = Vec::new();
    for kind in Kind::ALL
        .into_iter()
        .filter(|&kind| kind != Kind::LootTable)
    {
        // Vanilla ships no item modifiers, though a compiled mod can.
        let mut files = match kind {
            Kind::ItemModifier => source.any_resources(kind.dir(), ".json")?,
            _ => source.resources(kind.dir())?,
        };
        files.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        for file in files {
            entries.push(Stock {
                kind: kind as u32,
                name: out.str(&file.id),
                text: out.str(&source.json(&file.path)?.to_string()),
            });
        }
    }
    Ok(out.slice(&entries))
}
