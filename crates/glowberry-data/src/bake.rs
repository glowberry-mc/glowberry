//! The data image: the parts of Minecraft's data this crate reads from the
//! server jar's files at run time rather than holding in the binary.
//!
//! Record layouts live here and in `bake/`, because these files are what
//! the image's fingerprint covers. A layout change and its baker change land
//! together.

// Shared with the build script, which reads parts this doesn't.
#[allow(dead_code)]
mod book;
mod nbt;

use std::collections::HashMap;

use glowberry_bake::{Content, Error, Pod, Source, Span, Spec, View, Writer, Zeroable};

use crate::{StaticRegistry, SyncedRegistry};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct DataRoot {
    /// Every synced registry entry's contents as network NBT, for clients
    /// without vanilla's data pack: `SYNCED_REGISTRIES`' entries in order,
    /// one registry after another.
    pub registry_nbt: Span<Span<u8>>,
    /// The recipe book's displays, by display id.
    pub book_displays: Span<BookDisplay>,
}

/// Where one recipe book display's bytes sit in the data image.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct BookDisplay {
    /// Index in `BOOK_RECIPES`.
    pub recipe: u16,
    _padding: u16,
    pub(crate) entry: Span<u8>,
    pub(crate) display: Span<u8>,
}

/// The data image, for the server to open at startup.
pub const IMAGE: Spec = Spec {
    name: "data",
    fingerprint: glowberry_bake::fingerprint(env!("GLOWBERRY_BAKE_FINGERPRINT")),
    bake,
};

static CONTENT: Content<DataRoot> = Content::new(IMAGE);

pub(crate) fn content() -> View<DataRoot> {
    CONTENT.get()
}

fn bake(source: &dyn Source, out: &mut Writer) -> Result<(), Error> {
    let registry_nbt = registry_nbt(source, out)?;
    let book_displays = book_displays(source, out)?;
    out.root(&DataRoot {
        registry_nbt,
        book_displays,
    });
    Ok(())
}

fn registry_nbt(source: &dyn Source, out: &mut Writer) -> Result<Span<Span<u8>>, Error> {
    let mut spans = Vec::new();
    let mut nbt = Vec::new();
    for registry in crate::SYNCED_REGISTRIES {
        let dir = strip(registry.name);
        for entry in registry.entries {
            let json = source.json(&format!("data/minecraft/{dir}/{}.json", strip(entry)))?;
            nbt.clear();
            nbt::write_root(&json, &mut nbt);
            spans.push(out.slice(&nbt));
        }
    }
    Ok(out.slice(&spans))
}

fn book_displays(source: &dyn Source, out: &mut Writer) -> Result<Span<BookDisplay>, Error> {
    let registry = |name: &str| -> HashMap<&'static str, u32> {
        let registry = StaticRegistry::get(name).unwrap_or_else(|| panic!("no registry {name}"));
        registry
            .entries
            .iter()
            .zip(0..)
            .map(|(e, i)| (*e, i))
            .collect()
    };
    let trim_patterns: HashMap<String, u32> = SyncedRegistry::get("minecraft:trim_pattern")
        .expect("the trim pattern registry")
        .entries
        .iter()
        .zip(0..)
        .map(|(e, i)| ((*e).to_owned(), i))
        .collect();
    // The shared encoder panics on what it can't read, as the build script
    // does; `glowberry_bake::open` reports that as an error.
    let read = |path: &str| {
        source
            .json(&format!("data/minecraft/{path}"))
            .unwrap_or_else(|e| panic!("{e}"))
    };
    let ids = book::Ids {
        items: registry("minecraft:item"),
        slot_display: registry("minecraft:slot_display"),
        recipe_display: registry("minecraft:recipe_display"),
        category: registry("minecraft:recipe_book_category"),
        component: registry("minecraft:data_component_type"),
        mob_effect: registry("minecraft:mob_effect"),
        trim_pattern: &trim_patterns,
        read: &read,
    };
    // Brewing recipes live in a folder of their own and are never learnt.
    let names: Vec<String> = source
        .list("data/minecraft/recipe")
        .map_err(|e| Error::new(format!("listing recipes in {}: {e}", source.describe())))?
        .into_iter()
        .filter(|path| !path.contains('/'))
        .filter_map(|path| Some(format!("minecraft:{}", path.strip_suffix(".json")?)))
        .collect();
    let recipes = book::learnable_recipes(&ids, &names);
    let (blob, spans) = book::encode(&ids, &recipes);
    if spans.len() != crate::recipe_book::BOOK_DISPLAY_COUNT {
        return Err(Error::new(format!(
            "{} has {} recipe book displays where this build expects {}",
            source.describe(),
            spans.len(),
            crate::recipe_book::BOOK_DISPLAY_COUNT
        )));
    }
    let blob = out.slice(&blob);
    let at = |(start, end): (u32, u32)| -> Span<u8> {
        // Sub-spans of the blob just written.
        blob.part(start as usize..end as usize)
    };
    let displays: Vec<BookDisplay> = spans
        .iter()
        .map(|span| BookDisplay {
            recipe: span.recipe,
            _padding: 0,
            entry: at(span.entry),
            display: at(span.display),
        })
        .collect();
    Ok(out.slice(&displays))
}

/// `minecraft:wolf_variant` becomes `wolf_variant`.
fn strip(id: &str) -> &str {
    id.strip_prefix("minecraft:").unwrap_or(id)
}
