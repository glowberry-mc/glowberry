//! The data image: the parts of Minecraft's data this crate reads from the
//! server jar's files at run time rather than holding in the binary.
//!
//! Record layouts live here and in `bake/`, because these files are what
//! the image's fingerprint covers. A layout change and its baker change land
//! together.

pub mod advancements;
mod book;
pub mod brewing;
pub(crate) mod gameplay;
pub(crate) mod loot;
mod nbt;
pub(crate) mod recipe_book;
pub(crate) mod recipes;
pub mod transform;
pub(crate) mod workstations;

use std::sync::OnceLock;

use serde_json::Value;

use glowberry_bake::{
    Content, Error, Pod, Section, SectionData, Source, Span, Spec, Str, View, Writer, Zeroable,
    resource_path,
};

type RecipeFiles = [(String, Value)];

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct DataRoot {
    transform: transform::Root,
    pub damage: Span<Damage>,
    pub paintings: Span<[u8; 2]>,
    /// Every synced registry entry's contents as network NBT, for clients
    /// without vanilla's data pack: `SYNCED_REGISTRIES`' entries in order,
    /// one registry after another.
    pub registry_nbt: Span<Span<u8>>,
    advancements: Section<advancements::Root>,
    advancement_details: Section<Span<advancements::Details>>,
    pub(crate) book: Section<recipe_book::BookRoot>,
    pub(crate) crafting: Section<recipes::CraftingRoot>,
    brewing: Section<brewing::Root>,
    compost: Span<f32>,
    pub(crate) cooking: Section<recipes::CookingRoot>,
    pub(crate) loot: Section<loot::LootRoot>,
    enchantments: Section<gameplay::enchantments::Root>,
    enchanting_table: Section<Span<u32>>,
    trades: Section<gameplay::villagers::TradeRoot>,
    trade_values: Section<u8>,
    villager_schedule: Section<gameplay::villagers::ScheduleRoot>,
    spawning: gameplay::spawning::Sections,
    names: Section<Span<[Str; 2]>>,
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

pub(crate) fn section<T: Pod>(select: impl FnOnce(&DataRoot) -> Section<T>) -> View<T> {
    CONTENT.section(select)
}

pub(crate) fn section_data<T: Pod>(select: impl FnOnce(&DataRoot) -> Section<T>) -> SectionData<T> {
    CONTENT.section_data(select)
}

#[cold]
fn bake(source: &dyn Source, out: &mut Writer) -> Result<(), Error> {
    // Validate the enchantment definitions before loot reads them for its options.
    let (enchantments, enchanting_table) = out.try_section_pair(|records, values| {
        gameplay::enchantments::bake(source, records, values)
    })?;
    let loot = out.try_section(|out| loot::bake(source, out))?;
    let files: Vec<_> = source
        .resources("recipe")?
        .into_iter()
        .map(|file| Ok((file.id, source.json(&file.path)?)))
        .collect::<Result<_, Error>>()?;
    let crafting = out.try_section(|out| recipes::crafting(&files, out))?;
    let brewing = out.try_section(|out| brewing::bake(source, &files, out))?;
    let cooking = out.try_section(|out| recipes::cooking(source, &files, out))?;
    let mut recipe_ids = Vec::new();
    let book = out.try_section(|out| recipe_book::bake(&files, out, &mut recipe_ids))?;
    let (advancements, advancement_details) = out.try_section_pair(|index, details| {
        advancements::bake(source, &recipe_ids, index, details)
    })?;
    let (trades, trade_values) = out.try_section_pair(|records, values| {
        Ok((
            gameplay::villagers::bake_trades(source, records, values)?,
            0,
        ))
    })?;
    let villager_schedule =
        out.try_section(|out| gameplay::villagers::bake_schedule(source, out))?;
    let spawning = gameplay::spawning::Sections::bake(source, out)?;
    let names = out.try_section(|out| bake_names(source, out))?;
    out.begin_index();
    let mut damage = Vec::new();
    let mut paintings = Vec::new();
    let registry_nbt = registry_nbt(source, out, &mut damage, &mut paintings)?;
    let paintings = out.slice(&paintings);
    let damage = out.slice(&damage);
    let compost = recipes::compost(source, out)?;
    let transform = transform::bake(source, out)?;
    out.root(&DataRoot {
        transform,
        registry_nbt,
        paintings,
        damage,
        compost,
        loot,
        crafting,
        brewing,
        cooking,
        book,
        advancements,
        advancement_details,
        enchantments,
        enchanting_table,
        trades,
        trade_values,
        villager_schedule,
        spawning,
        names,
    });
    Ok(())
}

fn bake_names(source: &dyn Source, out: &mut Writer) -> Result<Span<[Str; 2]>, Error> {
    let language = source.json("assets/minecraft/lang/en_us.json")?;
    let mut names: Vec<_> = language
        .as_object()
        .ok_or_else(|| Error::new("expected an object in en_us.json"))?
        .iter()
        .filter(|(key, _)| {
            matches!(
                key.split('.').next(),
                Some(
                    "entity"
                        | "item"
                        | "block"
                        | "commands"
                        | "options"
                        | "advancements"
                        | "command"
                        | "argument"
                        | "arguments"
                        | "permissions"
                        | "chat"
                        | "parsing"
                        | "gameMode"
                        | "multiplayer"
                        | "pack"
                        | "effect"
                        | "enchantment"
                        | "gamerule"
                        | "death"
                        | "team"
                )
            )
        })
        .filter_map(|(key, value)| Some((key, value.as_str()?)))
        .collect();
    names.sort_unstable_by_key(|&(key, _)| key);
    let pairs: Vec<_> = names
        .into_iter()
        .map(|(key, value)| [out.str(key), out.str(value)])
        .collect();
    Ok(out.slice(&pairs))
}

/// English text for selector matching and command output.
pub fn name_translation(key: &str) -> Option<&'static str> {
    static NAMES: OnceLock<View<Span<[Str; 2]>>> = OnceLock::new();
    let view = *NAMES.get_or_init(|| section(|root| root.names));
    let names = view.slice(*view);
    let index = names
        .binary_search_by_key(&key, |pair| view.str(pair[0]))
        .ok()?;
    Some(view.str(names[index][1]))
}

#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq, bytemuck::CheckedBitPattern)]
pub enum DeathMessage {
    Default,
    FallVariants,
    IntentionalGameDesign,
}

#[repr(u8)]
#[derive(Clone, Copy, bytemuck::CheckedBitPattern)]
pub(crate) enum Scaling {
    Never,
    Always,
    WhenCausedByLivingNonPlayer,
}

/// Damage type properties in registry order. The image stores enum discriminants.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Damage {
    pub exhaustion: f32,
    pub message: Str,
    pub variant: u8,
    pub scaling: u8,
    padding: [u8; 2],
}

fn registry_nbt(
    source: &dyn Source,
    out: &mut Writer,
    damage: &mut Vec<Damage>,
    paintings: &mut Vec<[u8; 2]>,
) -> Result<Span<Span<u8>>, Error> {
    let mut spans = Vec::new();
    let mut nbt = Vec::new();
    for registry in crate::SYNCED_REGISTRIES {
        let kind = registry_dir(registry.name);
        for entry in registry.entries {
            let json = source.json(&resource_path(&kind, entry))?;
            if kind == "painting_variant" {
                let dimension = |key: &str| {
                    json[key]
                        .as_u64()
                        .filter(|n| (1..=16).contains(n))
                        .map(|n| n as u8)
                        .ok_or_else(|| Error::new(format!("invalid {key} for painting {entry}")))
                };
                paintings.push([dimension("width")?, dimension("height")?]);
            }
            if kind == "damage_type" {
                let invalid = || Error::new(format!("invalid damage type {entry}"));
                damage.push(Damage {
                    exhaustion: json["exhaustion"].as_f64().ok_or_else(invalid)? as f32,
                    message: out.str(json["message_id"].as_str().ok_or_else(invalid)?),
                    variant: match json.get("death_message_type") {
                        None => DeathMessage::Default,
                        Some(value) => match value.as_str() {
                            Some("default") => DeathMessage::Default,
                            Some("fall_variants") => DeathMessage::FallVariants,
                            Some("intentional_game_design") => DeathMessage::IntentionalGameDesign,
                            _ => return Err(invalid()),
                        },
                    } as u8,
                    scaling: match json["scaling"].as_str() {
                        Some("never") => Scaling::Never,
                        Some("always") => Scaling::Always,
                        Some("when_caused_by_living_non_player") => {
                            Scaling::WhenCausedByLivingNonPlayer
                        }
                        _ => return Err(invalid()),
                    } as u8,
                    padding: [0; 2],
                });
            }
            nbt.clear();
            nbt::write_root(&json, &mut nbt)
                .ok_or_else(|| Error::new(format!("invalid network NBT for {entry}")))?;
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
