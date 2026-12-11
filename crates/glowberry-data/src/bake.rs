//! The data image: the parts of Minecraft's data this crate reads from the
//! server jar's files at run time rather than holding in the binary.
//!
//! Record layouts live here and in `bake/`, because these files are what
//! the image's fingerprint covers. A layout change and its baker change land
//! together.

// Shared with the build script, which reads parts this doesn't.
#[allow(dead_code)]
pub(crate) mod book;
pub(crate) mod loot;
mod nbt;
pub(crate) mod recipe_book;
pub(crate) mod recipes;

use serde_json::Value;

use glowberry_bake::{
    Content, Error, Pod, Section, Source, Span, Spec, View, Writer, Zeroable, resource_path,
};

type RecipeFiles = [(String, Value)];

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct DataRoot {
    /// Every synced registry entry's contents as network NBT, for clients
    /// without vanilla's data pack: `SYNCED_REGISTRIES`' entries in order,
    /// one registry after another.
    pub registry_nbt: Span<Span<u8>>,
    pub(crate) book: Section<recipe_book::BookRoot>,
    pub(crate) crafting: Section<recipes::CraftingRoot>,
    pub(crate) cooking: Section<recipes::CookingRoot>,
    pub(crate) loot: Section<loot::LootRoot>,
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
    let loot = out.try_section(|out| loot::bake(source, out))?;
    let files: Vec<_> = source
        .resources("recipe")?
        .into_iter()
        .map(|file| Ok((file.id, source.json(&file.path)?)))
        .collect::<Result<_, Error>>()?;
    let crafting = out.section(|out| recipes::crafting(&files, out));
    let cooking =
        out.section(|out| recipes::cooking(source, &files, out).unwrap_or_else(|e| panic!("{e}")));
    let book =
        out.section(|out| recipe_book::bake(source, &files, out).unwrap_or_else(|e| panic!("{e}")));
    out.begin_index();
    let registry_nbt = registry_nbt(source, out)?;
    out.root(&DataRoot {
        registry_nbt,
        loot,
        crafting,
        cooking,
        book,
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

/// The folder a registry's entries live in under each namespace: its path
/// for vanilla's registries (`worldgen/biome`), and its namespace then its
/// path for any other (`mymod/gadget`), as Minecraft lays out data packs.
fn registry_dir(registry: &str) -> String {
    match registry.split_once(':') {
        None | Some(("minecraft", _)) => registry.trim_start_matches("minecraft:").to_owned(),
        Some((namespace, path)) => format!("{namespace}/{path}"),
    }
}
