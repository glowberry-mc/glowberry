//! The data image: the parts of Minecraft's data this crate reads from the
//! server jar's files at run time rather than holding in the binary.
//!
//! Record layouts live here and in `bake/`, because these files are what
//! the image's fingerprint covers. A layout change and its baker change land
//! together.

pub mod advancements;
pub mod archetypes;
mod book;
pub mod brewing;
pub(crate) mod definitions;
pub(crate) mod gameplay;
pub(crate) mod loot;
mod nbt;
pub(crate) mod recipe_book;
pub(crate) mod recipes;
pub mod transform;
pub(crate) mod workstations;

use std::sync::OnceLock;

use serde_json::Value;

use crate::generation::{BAKED, Generation};

use glowberry_bake::{
    Capture, Content, Error, Pod, Section, SectionData, Source, Span, Spec, Str, View, Writer,
    Zeroable, resource_path,
};

/// The recipes to bake and the tags their ingredients name.
#[derive(Clone, Copy)]
pub(crate) struct RecipeFiles<'a> {
    pub docs: &'a [(String, Value)],
    pub tags: &'a Generation<'a>,
}

/// The sections a pack's recipes replace together.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct RecipeSections {
    pub book: Section<recipe_book::BookRoot>,
    pub crafting: Section<recipes::CraftingRoot>,
    pub brewing: Section<brewing::Root>,
    pub cooking: Section<recipes::CookingRoot>,
}

/// The same sections, open.
#[derive(Clone, Copy)]
pub(crate) struct RecipeViews {
    pub book: View<recipe_book::BookRoot>,
    pub crafting: View<recipes::CraftingRoot>,
    pub brewing: View<brewing::Root>,
    pub cooking: View<recipes::CookingRoot>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct AdvancementSections {
    pub index: Section<advancements::Root>,
    pub details: Section<Span<advancements::Details>>,
}

#[derive(Clone, Copy)]
pub(crate) struct AdvancementViews {
    pub index: View<advancements::Root>,
    pub details: View<Span<advancements::Details>>,
}

/// Every recipe file with its id.
pub(crate) fn recipe_docs(source: &dyn Source) -> Result<Vec<(String, Value)>, Error> {
    let files = source.resources("recipe")?;
    files
        .into_iter()
        .map(|file| Ok((file.id, source.json(&file.path)?)))
        .collect()
}

/// Bakes the recipes and lists the ones a player can learn, by id.
pub(crate) fn bake_recipes<'a>(
    source: &dyn Source,
    files: RecipeFiles<'a>,
    out: &mut Writer,
) -> Result<(RecipeSections, Vec<&'a str>), Error> {
    let mut learnable = Vec::new();
    let sections = RecipeSections {
        crafting: out.try_section(|out| recipes::crafting(files, out))?,
        brewing: out.try_section(|out| brewing::bake(source, files, out))?,
        cooking: out.try_section(|out| recipes::cooking(source, files, out))?,
        book: out.try_section(|out| recipe_book::bake(files, out, &mut learnable))?,
    };
    Ok((sections, learnable))
}

/// `learnable` is what [`bake_recipes`] lists.
pub(crate) fn bake_advancements(
    source: &dyn Source,
    learnable: &[&str],
    out: &mut Writer,
) -> Result<AdvancementSections, Error> {
    let (index, details) = out
        .try_section_pair(|index, details| advancements::bake(source, learnable, index, details))?;
    Ok(AdvancementSections { index, details })
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct DataRoot {
    transform: transform::Root,
    pub damage: Span<Damage>,
    pub paintings: Span<[u8; 2]>,
    pub timelines: Span<Timeline>,
    /// Every synced registry entry's contents as network NBT, for clients
    /// without vanilla's data pack: `SYNCED_REGISTRIES`' entries in order,
    /// one registry after another.
    pub registry_nbt: Span<Span<u8>>,
    advancements: AdvancementSections,
    pub(crate) recipes: RecipeSections,
    /// The files a reload bakes the two above from again, and every tag file
    /// of a synced registry, deflated. Only read when a pack changes some.
    pub(crate) sources: Section<Span<u8>>,
    /// Vanilla's predicates and number providers.
    pub(crate) definitions: Section<Span<definitions::Stock>>,
    compost: Span<f32>,
    pub(crate) loot: Section<loot::LootRoot>,
    enchantments: Section<gameplay::enchantments::Root>,
    enchantment_values: Section<u8>,
    trades: Section<gameplay::villagers::TradeRoot>,
    trade_values: Section<u8>,
    villager_schedule: Section<gameplay::villagers::ScheduleRoot>,
    spawning: gameplay::spawning::Sections,
    trial_spawners: Section<Span<TrialSpawner>>,
    archetypes: archetypes::Root,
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
    let (enchantments, enchantment_values) = out.try_section_pair(|records, values| {
        gameplay::enchantments::bake(source, records, values)
    })?;
    let loot = out.try_section(|out| loot::bake(source, out))?;
    let capture = Capture::new(source);
    let docs = recipe_docs(&capture)?;
    let files = RecipeFiles {
        docs: &docs,
        tags: &BAKED,
    };
    let (recipes, learnable) = bake_recipes(&capture, files, out)?;
    let advancements = bake_advancements(&capture, &learnable, out)?;
    let sources = out.try_section(|out| bake_sources(capture, out))?;
    let definitions = out.try_section(|out| definitions::bake(source, out))?;
    let (trades, trade_values) = out.try_section_pair(|records, values| {
        Ok((
            gameplay::villagers::bake_trades(source, records, values)?,
            0,
        ))
    })?;
    let villager_schedule =
        out.try_section(|out| gameplay::villagers::bake_schedule(source, out))?;
    let spawning = gameplay::spawning::Sections::bake(source, out)?;
    let trial_spawners = out.try_section(|out| bake_trial_spawners(source, out))?;
    let archetypes = out.try_section(|out| archetypes::bake(source, out))?;
    let names = out.try_section(|out| bake_names(source, out))?;
    out.begin_index();
    let mut damage = Vec::new();
    let mut paintings = Vec::new();
    let mut timelines = Vec::new();
    let registry_nbt = registry_nbt(source, out, &mut damage, &mut paintings, &mut timelines)?;
    let paintings = out.slice(&paintings);
    let damage = out.slice(&damage);
    let timelines = out.slice(&timelines);
    let compost = recipes::compost(source, out)?;
    let transform = transform::bake(source, out)?;
    out.root(&DataRoot {
        transform,
        registry_nbt,
        paintings,
        damage,
        timelines,
        compost,
        loot,
        recipes,
        advancements,
        sources,
        definitions,
        enchantments,
        enchantment_values,
        trades,
        trade_values,
        villager_schedule,
        spawning,
        trial_spawners,
        archetypes,
        names,
    });
    Ok(())
}

/// The browser build has no packs, so it doesn't carry the files.
fn bake_sources(capture: Capture<'_>, out: &mut Writer) -> Result<Span<u8>, Error> {
    if cfg!(target_arch = "wasm32") {
        return Ok(out.slice(&[]));
    }
    let failed = |e| Error::new(format!("listing tags: {e}"));
    for namespace in capture.namespaces().map_err(failed)? {
        for tags in &BAKED.tags {
            let dir = format!("data/{namespace}/{}", tag_dir(tags.registry));
            let files = match capture.list(&dir) {
                Ok(files) => files,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(failed(e)),
            };
            for file in files.iter().filter(|file| file.ends_with(".json")) {
                capture.read(&format!("{dir}/{file}")).map_err(failed)?;
            }
        }
    }
    Ok(out.slice(&capture.finish().pack()))
}

/// Where a registry's tag files are, under each namespace.
pub(crate) fn tag_dir(registry: &str) -> String {
    format!("tags/{}", registry_dir(registry))
}

/// A named configuration, as network NBT so that it reads like one written
/// out in a block's own data.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct TrialSpawner {
    id: Str,
    nbt: Span<u8>,
}

fn bake_trial_spawners(source: &dyn Source, out: &mut Writer) -> Result<Span<TrialSpawner>, Error> {
    let mut files = source.resources("trial_spawner")?;
    files.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    let mut entries = Vec::new();
    let mut nbt = Vec::new();
    for file in files {
        nbt.clear();
        nbt::write_root(&source.json(&file.path)?, &mut nbt)
            .ok_or_else(|| Error::new(format!("invalid trial spawner {}", file.id)))?;
        entries.push(TrialSpawner {
            id: out.str(&file.id),
            nbt: out.slice(&nbt),
        });
    }
    Ok(out.slice(&entries))
}

/// The network NBT of the trial spawner configuration `id`.
pub fn trial_spawner(id: &str) -> Option<&'static [u8]> {
    static CONFIGS: OnceLock<View<Span<TrialSpawner>>> = OnceLock::new();
    let view = *CONFIGS.get_or_init(|| section(|root| root.trial_spawners));
    let configs = view.slice(*view);
    let index = configs
        .binary_search_by_key(&id, |config| view.str(config.id))
        .ok()?;
    Some(view.slice(configs[index].nbt))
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

/// What a hurt player sounds like, in the order of [`HURT_SOUNDS`].
pub(crate) const HURT_EFFECTS: [&str; 6] = [
    "hurt", "thorns", "drowning", "burning", "poking", "freezing",
];
pub(crate) const HURT_SOUNDS: [&str; 6] = [
    "minecraft:entity.player.hurt",
    "minecraft:entity.player.hurt",
    "minecraft:entity.player.hurt_drown",
    "minecraft:entity.player.hurt_on_fire",
    "minecraft:entity.player.hurt_sweet_berry_bush",
    "minecraft:entity.player.hurt_freeze",
];

/// Damage type properties in registry order. The image stores enum discriminants.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Damage {
    pub exhaustion: f32,
    pub message: Str,
    pub variant: u8,
    pub scaling: u8,
    /// Index in [`HURT_SOUNDS`].
    pub effect: u8,
    padding: u8,
}

/// Timeline metadata in `minecraft:timeline` registry order.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Timeline {
    pub clock: u32,
    pub period_ticks: u32,
    pub markers: Span<TimeMarker>,
}

/// A named time marker declared on a timeline.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct TimeMarker {
    pub id: Str,
    pub ticks: u32,
    pub show_in_commands: u8,
    padding: [u8; 3],
}

fn registry_nbt(
    source: &dyn Source,
    out: &mut Writer,
    damage: &mut Vec<Damage>,
    paintings: &mut Vec<[u8; 2]>,
    timelines: &mut Vec<Timeline>,
) -> Result<Span<Span<u8>>, Error> {
    let clocks = crate::SyncedRegistry::get("minecraft:world_clock")
        .ok_or_else(|| Error::new("missing minecraft:world_clock registry"))?;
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
            if kind == "timeline" {
                let invalid = || Error::new(format!("invalid timeline {entry}"));
                let clock_name = json["clock"].as_str().ok_or_else(invalid)?;
                let clock = clocks.id_of(clock_name).ok_or_else(invalid)?;
                let period_ticks = match json.get("period_ticks") {
                    None => 0,
                    Some(v) => {
                        u32::try_from(v.as_u64().ok_or_else(invalid)?).map_err(|_| invalid())?
                    }
                };
                let mut markers = Vec::new();
                if let Some(obj) = json.get("time_markers").and_then(Value::as_object) {
                    let mut pairs: Vec<_> = obj.iter().collect();
                    pairs.sort_unstable_by_key(|&(k, _)| k.as_str());
                    for (marker_id, val) in pairs {
                        let (ticks, show_in_commands) = if let Some(n) = val.as_u64() {
                            (u32::try_from(n).map_err(|_| invalid())?, 0u8)
                        } else if let Some(obj) = val.as_object() {
                            let n = obj
                                .get("ticks")
                                .and_then(Value::as_u64)
                                .ok_or_else(invalid)?;
                            let show = obj
                                .get("show_in_commands")
                                .and_then(Value::as_bool)
                                .unwrap_or(false);
                            (u32::try_from(n).map_err(|_| invalid())?, u8::from(show))
                        } else {
                            return Err(invalid());
                        };
                        markers.push(TimeMarker {
                            id: out.str(marker_id),
                            ticks,
                            show_in_commands,
                            padding: [0; 3],
                        });
                    }
                }
                let markers = out.slice(&markers);
                timelines.push(Timeline {
                    clock,
                    period_ticks,
                    markers,
                });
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
                    effect: {
                        let effect = json["effects"].as_str().unwrap_or(HURT_EFFECTS[0]);
                        let index = HURT_EFFECTS.iter().position(|&name| name == effect);
                        index.ok_or_else(invalid)? as u8
                    },
                    padding: 0,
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
