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
pub(crate) mod entries;
pub(crate) mod gameplay;
pub(crate) mod loot;
mod nbt;
pub(crate) mod recipe_book;
pub(crate) mod recipes;
pub mod transform;
pub(crate) mod voices;
pub(crate) mod workstations;

use std::sync::{Mutex, OnceLock};

use serde_json::Value;

use crate::{
    SyncedRegistry,
    generation::{BAKED, Generation},
};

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
    /// One section per registry in [`SyncedRegistry::all`] order.
    registry_nbt: Span<Section<RegistryNbt>>,
    /// Tags of packs that entries name: a registry, a tag and the file that
    /// names it.
    pub registry_tags: Span<[Str; 3]>,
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
    voices: Section<voices::Root>,
    trial_spawners: Section<Span<TrialSpawner>>,
    tests: Section<Span<TestEntry>>,
    test_timelines: Section<Span<[Str; 2]>>,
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
    let mut reader = entries::Reader::default();
    let (enchantments, enchantment_values) = out.try_section_pair(|records, values| {
        gameplay::enchantments::bake(source, &mut reader, records, values)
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
    let mut trade_index = std::collections::HashMap::new();
    let definitions = out.try_section(|out| definitions::bake(source, out))?;
    let (trades, trade_values) = out.try_section_pair(|records, values| {
        Ok((
            gameplay::villagers::bake_trades(source, &capture, records, values, &mut trade_index)?,
            0,
        ))
    })?;
    let sources = out.try_section(|out| bake_sources(capture, trade_index, out))?;
    let villager_schedule =
        out.try_section(|out| gameplay::villagers::bake_schedule(source, out))?;
    let spawning = gameplay::spawning::Sections::bake(source, &mut reader, out)?;
    let voices = out.try_section(|out| voices::bake(source, &mut reader, out))?;
    let test_timelines = out.try_section(|out| {
        let mut entries = Vec::new();
        let stock = SyncedRegistry::get("minecraft:timeline").unwrap();
        for file in source.resources("timeline")? {
            if stock.id_of(&file.id).is_none() {
                entries.push([
                    out.str(&file.id),
                    out.str(&source.json(&file.path)?.to_string()),
                ]);
            }
        }
        Ok(out.slice(&entries))
    })?;
    let tests = out.try_section(|out| bake_tests(source, out))?;
    let trial_spawners = out.try_section(|out| bake_trial_spawners(source, out))?;
    let archetypes = out.try_section(|out| archetypes::bake(source, out))?;
    let names = out.try_section(|out| bake_names(source, out))?;
    let registries = bake_registries(source, &mut reader, out)?;
    out.begin_index();
    let registry_nbt = out.slice(&registries.sections);
    let paintings = out.slice(&registries.paintings);
    let damage: Vec<_> = registries
        .damage
        .iter()
        .map(|json| damage_type(json, out))
        .collect();
    let timelines = bake_timelines(registries.timelines, out)?;
    let registry_tags: Vec<_> = reader
        .tags
        .iter()
        .map(|names| names.each_ref().map(|name| out.str(name)))
        .collect();
    let registry_tags = out.slice(&registry_tags);
    let damage = out.slice(&damage);
    let timelines = out.slice(&timelines);
    let compost = recipes::compost(source, out)?;
    let transform = transform::bake(source, out)?;
    out.root(&DataRoot {
        transform,
        registry_nbt,
        registry_tags,
        paintings,
        voices,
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
        tests,
        test_timelines,
        archetypes,
        names,
    });
    Ok(())
}

/// The browser build has no packs, so it doesn't carry the files.
fn bake_sources(
    capture: Capture<'_>,
    trade_index: std::collections::HashMap<String, u32>,
    out: &mut Writer,
) -> Result<Span<u8>, Error> {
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
    // Trade tags can refer to any stock offer. Keep just its index into
    // the baked records in the deflated sources, never a second copy.
    let mut files = capture.finish().into_files();
    for (name, index) in trade_index {
        files.insert(
            glowberry_bake::resource_path("villager_trade", &name),
            index.to_le_bytes().to_vec(),
        );
    }
    Ok(out.slice(&glowberry_bake::MemorySource::new(files).pack()))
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
    let files = source.resources("trial_spawner")?;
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

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct TestEntry {
    id: Str,
    structure: Str,
    environment: Str,
    settings: Str,
    dimension: Str,
    function: Str,
    setup: u32,
    limit: u32,
    required: u32,
}

fn bake_tests(source: &dyn Source, out: &mut Writer) -> Result<Span<TestEntry>, Error> {
    let mut entries = Vec::new();
    for file in source.resources("test_instance")? {
        let test = source.json(&file.path)?;
        let field = |key: &str| {
            test[key]
                .as_str()
                .ok_or_else(|| Error::new(format!("{} has no {key}", file.id)))
        };
        let resolve = |name: &str, origin: &str| -> Result<String, Error> {
            let (ns, path) = name.split_once(':').unwrap_or(("minecraft", name));
            let valid = |s: &str| {
                !matches!(s, "" | "." | "..")
                    && s.bytes().all(|b| {
                        b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b)
                    })
            };
            if name.len() > 512 || !valid(ns) || !path.split('/').all(valid) {
                return Err(Error::new(format!("{origin}: invalid id {name}")));
            }
            Ok(format!("{ns}:{path}"))
        };
        let full = |name: &str| resolve(name, &file.path);
        let environment = full(field("environment")?)?;
        let path = resource_path("test_environment", &environment);
        let settings = source.json(&path)?;
        // Interpret the environment only when someone asks to run its tests.
        let settings = if matches!(
            settings["type"].as_str(),
            Some("all_of" | "minecraft:all_of")
        ) && settings["definitions"]
            .as_array()
            .is_some_and(Vec::is_empty)
        {
            String::new()
        } else {
            settings.to_string()
        };
        let function = match full(field("type")?)?.as_str() {
            "minecraft:block_based" => String::new(),
            "minecraft:function" => full(field("function")?)?,
            kind => {
                return Err(Error::new(format!(
                    "{}: unknown test type {kind}",
                    file.path
                )));
            }
        };
        let ticks = |name: &str, default: Option<u64>, min: u64, max: u64| {
            test.get(name)
                .map_or(default, Value::as_u64)
                .filter(|n| (min..=max).contains(n))
                .map(|n| n as u32)
                .ok_or_else(|| {
                    Error::new(format!("{}: expected {name} in {min}..={max}", file.path))
                })
        };
        entries.push(TestEntry {
            id: out.str(&file.id),
            structure: out.str(&full(field("structure")?)?),
            environment: out.str(&environment),
            settings: out.str_shared(&settings),
            dimension: out.str(&full(
                test["dimension"].as_str().unwrap_or("minecraft:overworld"),
            )?),
            function: out.str(&function),
            setup: ticks("setup_ticks", Some(0), 0, 1200)?,
            limit: ticks("max_ticks", None, 1, 12000)?,
            required: u32::from(test["required"].as_bool().unwrap_or(true)),
        });
    }
    Ok(out.slice(&entries))
}

/// Test definitions are read only on first use of the editor or command.
#[derive(Clone, Copy)]
pub struct TestInfo {
    pub id: &'static str,
    pub setup: u32,
    pub limit: u32,
    pub required: bool,
    pub structure: &'static str,
    pub environment: &'static str,
    pub settings: &'static str,
    pub dimension: &'static str,
    pub function: Option<&'static str>,
}

/// Additional pack timelines, decoded only when a test requests one.
pub fn test_timeline(id: &str) -> Option<&'static str> {
    static TRACKS: OnceLock<View<Span<[Str; 2]>>> = OnceLock::new();
    let view = *TRACKS.get_or_init(|| section(|root| root.test_timelines));
    let entries = view.slice(*view);
    let index = entries.binary_search_by_key(&id, |e| view.str(e[0])).ok()?;
    Some(view.str(entries[index][1]))
}

pub fn test_info(id: &str) -> Option<TestInfo> {
    game_tests().find(|test| test.id == id)
}

pub fn game_tests() -> impl Iterator<Item = TestInfo> {
    static TESTS: OnceLock<View<Span<TestEntry>>> = OnceLock::new();
    let view = *TESTS.get_or_init(|| section(|root| root.tests));
    view.slice(*view).iter().map(move |test| {
        let function = view.str(test.function);
        TestInfo {
            id: view.str(test.id),
            setup: test.setup,
            limit: test.limit,
            required: test.required != 0,
            structure: view.str(test.structure),
            environment: view.str(test.environment),
            settings: view.str(test.settings),
            dimension: view.str(test.dimension),
            function: (!function.is_empty()).then_some(function),
        }
    })
}

#[test]
fn test_instance_dimension_comes_from_the_definition() {
    use glowberry_bake::{MemorySource, bake_loose};
    let source = MemorySource::new([
        (resource_path("test_environment", "minecraft:default"), br#"{"type":"all_of","definitions":[]}"#.to_vec()),
        (resource_path("test_instance", "minecraft:example"),
         br#"{"type":"block_based","environment":"minecraft:default","structure":"minecraft:empty","dimension":"minecraft:the_nether","max_ticks":40}"#.to_vec()),
    ]);
    let view = bake_loose("tests", |out| bake_tests(&source, out))
        .unwrap()
        .keep();
    assert_eq!(
        view.str(view.slice(*view)[0].dimension),
        "minecraft:the_nether"
    );
    assert_eq!(
        test_info("minecraft:always_pass").unwrap().dimension,
        "minecraft:overworld"
    );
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
                        | "test"
                        | "test_block"
                        | "options"
                        | "advancements"
                        | "command"
                        | "argument"
                        | "arguments"
                        | "particle"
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
        .filter_map(|(key, value)| {
            // The wire key still names the old wording. The server uses
            // the replacement that counts effects as well as targets.
            let value = if key.starts_with("commands.effect.") {
                language.get(format!("{key}.new")).unwrap_or(value)
            } else {
                value
            };
            Some((key, value.as_str()?))
        })
        .collect();
    names.sort_unstable_by_key(|&(key, _)| key);
    let pairs: Vec<_> = names
        .into_iter()
        .map(|(key, value)| [out.str(key), out.str(value)])
        .collect();
    Ok(out.slice(&pairs))
}

/// English text for selector matching and command output.
/// Reads an English translation from the deferred names section without keeping
/// the whole 700 KiB language table pinned in memory, caching recent keys.
pub fn name_translation(key: &str) -> Option<String> {
    const CACHE_CAP: usize = 64;
    static CACHE: OnceLock<Mutex<Vec<(Box<str>, Option<Box<str>>)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(Vec::new()));
    if let Some((_, value)) = cache
        .lock()
        .expect("translation cache poisoned")
        .iter()
        .find(|(k, _)| &**k == key)
    {
        return value.as_deref().map(str::to_owned);
    }
    let data = section_data(|root| root.names);
    let names = data.slice(*data.root());
    let text = |s: Str| std::str::from_utf8(data.slice(s.bytes())).expect("baked utf-8");
    let found = names
        .binary_search_by_key(&key, |pair| text(pair[0]))
        .ok()
        .map(|index| text(names[index][1]).to_owned());
    let mut guard = cache.lock().expect("translation cache poisoned");
    if guard.len() >= CACHE_CAP {
        guard.remove(0);
    }
    guard.push((key.into(), found.as_deref().map(Into::into)));
    found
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

/// What files call each [`DeathMessage`] and each [`Scaling`].
const DEATH_MESSAGES: [&str; 3] = ["default", "fall_variants", "intentional_game_design"];
const DEATH_MESSAGE_KINDS: [DeathMessage; 3] = [
    DeathMessage::Default,
    DeathMessage::FallVariants,
    DeathMessage::IntentionalGameDesign,
];
const SCALINGS: [&str; 3] = ["never", "always", "when_caused_by_living_non_player"];
const SCALING_KINDS: [Scaling; 3] = [
    Scaling::Never,
    Scaling::Always,
    Scaling::WhenCausedByLivingNonPlayer,
];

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

/// The most that packs' entries of one registry can come to on the wire. A
/// packet holds 8 MiB at the most, and 2 MiB once compressed.
const MAX_ADDED: usize = 1 << 20;

/// Reads everything a pack's entries go into, and gives the tags they name.
#[cfg(test)]
fn try_entries(source: &dyn Source) -> Result<std::collections::BTreeSet<[String; 3]>, Error> {
    let mut reader = entries::Reader::default();
    let out = &mut Writer::new();
    gameplay::enchantments::bake(source, &mut reader, out, &mut Writer::new())?;
    gameplay::spawning::Sections::bake(source, &mut reader, out)?;
    voices::bake(source, &mut reader, out)?;
    let registries = bake_registries(source, &mut reader, out)?;
    out.begin_index();
    bake_timelines(registries.timelines, out)?;
    Ok(reader.tags)
}

type RegistryNbt = Span<Span<u8>>;

/// One synced registry's network NBT section, read on demand and dropped when
/// finished so joining clients do not pin ~1.2 MiB of registry data forever.
pub struct RegistryNbtSection(SectionData<RegistryNbt>);

impl RegistryNbtSection {
    pub fn entry(&self, index: usize) -> &[u8] {
        let entries = self.0.slice(*self.0.root());
        self.0.slice(entries[index])
    }
}

pub(crate) fn registry_nbt(registry: usize) -> RegistryNbtSection {
    let data = content();
    let section = data.slice(data.registry_nbt)[registry];
    RegistryNbtSection(data.image().section_data(section))
}

pub(crate) fn entry_nbt(registry: usize, index: usize) -> Box<[u8]> {
    registry_nbt(registry).entry(index).into()
}

/// Strings and marker lists need offsets in the resident index. Keep their
/// source records until all the deferred sections have been written.
#[derive(Default)]
struct Registries {
    sections: Vec<Section<RegistryNbt>>,
    paintings: Vec<[u8; 2]>,
    damage: Vec<Value>,
    timelines: Vec<(&'static str, Value)>,
}

fn bake_registries(
    source: &dyn Source,
    reader: &mut entries::Reader,
    out: &mut Writer,
) -> Result<Registries, Error> {
    let mut data = Registries::default();
    let mut nbt = Vec::new();
    for registry in SyncedRegistry::all() {
        let kind = registry_dir(registry.name);
        let section = out.try_section(|out| {
            let mut added = 0;
            let mut spans = Vec::with_capacity(registry.entries.len());
            for (id, &entry) in registry.entries.iter().enumerate() {
                let mut json = entries::read(reader, source, registry.name, entry)?;
                entries::for_client(&mut json);
                nbt.clear();
                let write = if entries::is_open(&kind) {
                    nbt::write_floats
                } else {
                    nbt::write_root
                };
                write(&json, &mut nbt).ok_or_else(|| {
                    Error::new(format!(
                        "{}: invalid network NBT",
                        glowberry_bake::resource_path(&kind, entry)
                    ))
                })?;
                if !registry.is_vanilla(id) {
                    // The name has a VarInt length and the NBT a presence flag.
                    let length_bytes = 1 + entry.len().ilog2() as usize / 7;
                    added += length_bytes + entry.len() + 1 + nbt.len();
                }
                if added > MAX_ADDED {
                    return Err(Error::new(format!(
                        "the data packs' {kind} files come to more than a client can be sent"
                    )));
                }
                spans.push(out.slice(&nbt));
                match kind.as_str() {
                    "painting_variant" => {
                        // Read as a number from 1 to 16.
                        let side = |key: &str| json[key].as_u64().unwrap_or(1) as u8;
                        data.paintings.push([side("width"), side("height")]);
                    }
                    "damage_type" => data.damage.push(json),
                    "timeline" => data.timelines.push((entry, json)),
                    _ => {}
                }
            }
            Ok(out.slice(&spans))
        })?;
        data.sections.push(section);
    }
    Ok(data)
}

fn damage_type(json: &Value, out: &mut Writer) -> Damage {
    // Each word has been checked, and a usual one is left out.
    let index = |words: &[&str], key: &str| {
        let word = json[key].as_str().unwrap_or(words[0]);
        words.iter().position(|&known| known == word).unwrap_or(0)
    };
    Damage {
        exhaustion: json["exhaustion"].as_f64().unwrap_or(0.0) as f32,
        message: out.str(json["message_id"].as_str().unwrap_or_default()),
        variant: DEATH_MESSAGE_KINDS[index(&DEATH_MESSAGES, "death_message_type")] as u8,
        scaling: SCALING_KINDS[index(&SCALINGS, "scaling")] as u8,
        effect: index(&HURT_EFFECTS, "effects") as u8,
        padding: 0,
    }
}

fn bake_timelines(entries: Vec<(&str, Value)>, out: &mut Writer) -> Result<Vec<Timeline>, Error> {
    let clocks = SyncedRegistry::get("minecraft:world_clock")
        .ok_or_else(|| Error::new("missing minecraft:world_clock registry"))?;
    let mut timelines = Vec::with_capacity(entries.len());
    for (entry, json) in entries {
        let invalid = || Error::new(format!("invalid timeline {entry}"));
        let clock_name = json["clock"].as_str().ok_or_else(invalid)?;
        let clock = clocks.id_of(clock_name).ok_or_else(invalid)?;
        let period_ticks = match json.get("period_ticks") {
            None => 0,
            Some(v) => u32::try_from(v.as_u64().ok_or_else(invalid)?).map_err(|_| invalid())?,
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
    Ok(timelines)
}

/// The folder a registry's entries live in under each namespace: its path
/// for vanilla's registries (`worldgen/biome`), and its namespace then its
/// path for any other (`mymod/gadget`), as Minecraft lays out data packs.
pub(crate) fn registry_dir(registry: &str) -> String {
    match registry.split_once(':') {
        None | Some(("minecraft", _)) => registry.trim_start_matches("minecraft:").to_owned(),
        Some((namespace, path)) => format!("{namespace}/{path}"),
    }
}

#[test]
fn registry_budget_includes_the_name_length_and_presence_flag() {
    use glowberry_bake::{LayeredSource, MemorySource, resource_path};
    let entry = serde_json::json!({"message_id":"test","scaling":"never","exhaustion":0.0});
    let mut nbt = Vec::new();
    nbt::write_floats(&entry, &mut nbt).unwrap();
    // Each entry uses a two-byte VarInt and one byte for the contents flag.
    let width = 1024 - nbt.len() - 3;
    let mut ids: Vec<_> = (0..1024)
        .map(|i| format!("t:{i:0w$}", w = width - 2))
        .collect();
    let bake = |ids: &[String]| {
        let files = ids.iter().map(|id| {
            (
                resource_path("damage_type", id),
                entry.to_string().into_bytes(),
            )
        });
        let source = LayeredSource {
            base: crate::tests::files(),
            overlay: MemorySource::new(files),
        };
        crate::registries::trial::run(ids.iter().map(|id| ("damage_type", id.as_str())), || {
            bake_registries(&source, &mut entries::Reader::default(), &mut Writer::new())
        })
        .unwrap()
    };
    bake(&ids).unwrap();
    ids[0].push('x');
    assert!(bake(&ids).is_err());
}
