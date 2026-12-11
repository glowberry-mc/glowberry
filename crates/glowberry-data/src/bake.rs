//! The data image: the parts of Minecraft's data this crate reads from the
//! server jar's files at run time rather than holding in the binary.
//!
//! Record layouts live here and in `bake/`, because these files are what
//! the image's fingerprint covers. A layout change and its baker change land
//! together.

// Shared with the build script, which reads parts this doesn't.
#[allow(dead_code)]
mod book;
pub(crate) mod loot;
mod nbt;

use std::collections::HashMap;

use glowberry_bake::{
    Content, Error, Pod, Section, Source, Span, Spec, View, Writer, Zeroable, resource_path,
};

use crate::{StaticRegistry, SyncedRegistry, recipe_book::BOOK_RECIPES};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct DataRoot {
    /// Every synced registry entry's contents as network NBT, for clients
    /// without vanilla's data pack: `SYNCED_REGISTRIES`' entries in order,
    /// one registry after another.
    pub registry_nbt: Span<Span<u8>>,
    /// The recipe book's displays, by display id.
    pub book_displays: Span<BookDisplay>,
    pub(crate) loot: Section<loot::LootRoot>,
}

/// Where one recipe book display's bytes sit in the data image.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct BookDisplay {
    /// Index in `BOOK_RECIPES`.
    pub recipe: u16,
    _padding: u16,
    /// The full recipe book entry.
    pub(crate) entry: Span<u8>,
    /// The display bytes sent by `place_ghost_recipe`.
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
    let loot = out.section(|out| loot::bake(source, out).unwrap_or_else(|e| panic!("{e}")));
    out.begin_index();
    let registry_nbt = registry_nbt(source, out)?;
    let book_displays = book_displays(source, out)?;
    out.root(&DataRoot {
        registry_nbt,
        book_displays,
        loot,
    });
    Ok(())
}

fn registry_nbt(source: &dyn Source, out: &mut Writer) -> Result<Span<Span<u8>>, Error> {
    let mut spans = Vec::new();
    let mut nbt = Vec::new();
    for registry in crate::SYNCED_REGISTRIES {
        let kind = registry_dir(registry.name);
        for entry in registry.entries {
            let json = source.json(&resource_path(&kind, entry))?;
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
    // does; the bake reports that as an error.
    let read = |kind: &str, id: &str| {
        source
            .json(&resource_path(kind, id))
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
    // The book is the one this build compiled: placing and crafting a
    // recipe go by `BOOK_RECIPES`, so a recipe it doesn't list can't be
    // shown, and display ids must line up with it. The source gives each
    // listed recipe's displays, and has to agree on how many there are.
    let mut recipes = Vec::with_capacity(BOOK_RECIPES.len());
    for compiled in BOOK_RECIPES {
        let doc = source.json(&resource_path("recipe", compiled.id))?;
        let recipe = book::learnable(&ids, compiled.id, &doc)
            .filter(|recipe| recipe.displays.len() == usize::from(compiled.displays.1))
            .ok_or_else(|| {
                Error::new(format!(
                    "{}'s {} isn't the recipe this build's recipe book holds",
                    source.describe(),
                    compiled.id
                ))
            })?;
        recipes.push(recipe);
    }
    let (blob, spans) = book::encode(&ids, &recipes);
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

/// The folder a registry's entries live in under each namespace: its path
/// for vanilla's registries (`worldgen/biome`), and its namespace then its
/// path for any other (`mymod/gadget`), as Minecraft lays out data packs.
fn registry_dir(registry: &str) -> String {
    match registry.split_once(':') {
        None | Some(("minecraft", _)) => registry.trim_start_matches("minecraft:").to_owned(),
        Some((namespace, path)) => format!("{namespace}/{path}"),
    }
}
