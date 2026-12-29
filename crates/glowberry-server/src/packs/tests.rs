mod registries;
mod zip;

use glowberry_anvil::{LevelData, level::Spawn};
use glowberry_data::{DATA_PACK_VERSION, WORLD_VERSION};

use super::{report::Kind, *};
use crate::{
    config::{Config, LevelType},
    world::World,
};

/// A server folder with a world in it, removed when dropped.
pub(crate) struct Server(pub(crate) PathBuf);

impl Server {
    pub(crate) fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("glowberry-packs-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("world/datapacks")).unwrap();
        Self(dir)
    }

    /// Writes a directory pack for this version holding `files`.
    pub(crate) fn pack(&self, folder: &str, files: &[(&str, &str)]) {
        Self::write(&self.0.join(folder), files);
    }

    pub(crate) fn write(root: &Path, files: &[(&str, &str)]) {
        for (path, contents) in files.iter().chain(&[("pack.mcmeta", meta("").as_str())]) {
            let file = root.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            if !file.exists() {
                fs::write(file, contents).unwrap();
            }
        }
    }

    fn folders(&self) -> Folders {
        Folders {
            mods: self.0.join("mods"),
            world: self.0.join("world"),
        }
    }

    pub(super) fn open(&self, level: Option<&LevelData>) -> Result<(Packs, Option<Lists>), String> {
        open(&self.folders(), level, &Config::default()).map(|opened| (opened.packs, opened.lists))
    }

    pub(crate) fn config(&self) -> Config {
        Config {
            world: self.0.join("world"),
            level_type: LevelType::Flat,
            seed: Some(42),
            ..Config::default()
        }
    }

    fn save_selection(&self, enabled: &[&str], disabled: &[&str]) -> Config {
        let config = self.config();
        World::open(&config).unwrap().shutdown();
        let mut saved = LevelData::read(&config.world).unwrap().unwrap();
        let lists = level(enabled, disabled).data.remove("DataPacks").unwrap();
        saved.data.insert("DataPacks", lists);
        saved.write(&config.world).unwrap();
        config
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn meta(extra: &str) -> String {
    let (major, _) = DATA_PACK_VERSION;
    format!(
        r#"{{"pack": {{"description": "", "min_format": {major}, "max_format": {major}}}{extra}}}"#
    )
}

fn level(enabled: &[&str], disabled: &[&str]) -> LevelData {
    let spawn = Spawn {
        pos: [0, 64, 0],
        yaw: 0.0,
        pitch: 0.0,
    };
    let mut level = LevelData::new("world", "test", WORLD_VERSION, spawn);
    let owned = |ids: &[&str]| -> Vec<String> { ids.iter().map(|id| (*id).to_owned()).collect() };
    level.set_data_packs(&owned(enabled), &owned(disabled));
    level
}

/// Runs the calling test in a process of its own, for one that changes the
/// tables every test in this one reads. Returns whether this is that process.
pub(crate) fn alone() -> bool {
    const CHILD: &str = "GLOWBERRY_TEST_ALONE";
    if std::env::var_os(CHILD).is_some() {
        return true;
    }
    child(CHILD, "1");
    false
}

pub(crate) fn child(key: &str, value: &str) {
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "--nocapture"])
        .arg(std::thread::current().name().unwrap())
        .env(key, value)
        .output()
        .unwrap();
    let output = String::from_utf8_lossy(&result.stdout);
    assert!(
        result.status.success() && output.contains("1 passed"),
        "{output}\n{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

fn ids<'a>(packs: impl Iterator<Item = &'a Listed>) -> Vec<&'a str> {
    packs.map(|pack| &*pack.id).collect()
}

#[test]
fn a_stock_world_has_no_packs_and_keeps_its_level_dat() {
    let server = Server::new("stock");
    let (packs, lists) = server.open(None).unwrap();
    assert_eq!(packs, Packs::default());
    assert_eq!(lists, None, "nothing to add to level.dat");
    // A stock server retains no heap for this.
    assert_eq!(packs.listed.capacity(), 0);
}

/// Vanilla's data pack paths, against the generator's own list of
/// what a pack may hold.
#[test]
fn files_are_sorted_into_vanilla_kinds() {
    assert_eq!(classify("recipe/tnt.json"), Kind::Element("recipe"));
    assert_eq!(classify("structure/.nbt"), Kind::Other);
    assert_eq!(
        classify("worldgen/biome/plains.json"),
        Kind::Element("worldgen/biome")
    );
    assert_eq!(
        classify("worldgen/structure/village.json"),
        Kind::Element("worldgen/structure")
    );
    assert_eq!(
        classify("structure/igloo/top.nbt"),
        Kind::Element("structure")
    );
    assert_eq!(
        classify("function/tick.mcfunction"),
        Kind::Element("function")
    );
    assert_eq!(classify("tags/block/logs.json"), Kind::Tags("block"));
    assert_eq!(classify("tags/function/tick.json"), Kind::Tags("function"));
    assert_eq!(
        classify("tags/worldgen/biome/is_forest.json"),
        Kind::Tags("worldgen/biome")
    );
    // The names 1.20 used are no longer read.
    assert_eq!(classify("recipes/tnt.json"), Kind::Legacy("recipes"));
    assert_eq!(
        classify("tags/blocks/logs.json"),
        Kind::Legacy("tags/blocks")
    );
    // Wrong extension, or not a registry at all.
    assert_eq!(classify("recipe/readme.txt"), Kind::Other);
    assert_eq!(classify("function/tick.json"), Kind::Other);
    assert_eq!(classify("made_up/thing.json"), Kind::Other);
    assert_eq!(
        classify("block/stone.json"),
        Kind::Other,
        "blocks aren't data"
    );
}

fn classify(rest: &str) -> Kind<'_> {
    report::classify(rest)
}

fn scan(server: &Server, folder: &str, id: &str) -> Report {
    let found = discover(&server.0.join(folder), id, true, &[]).unwrap();
    assert_eq!(found.len(), 1, "one pack in {folder}");
    Report::scan(&found[0], &mut report::ROOM.clone()).unwrap()
}

#[test]
fn a_pack_is_reported_by_what_it_would_change() {
    let server = Server::new("report");
    server.pack(
        "world/datapacks/tweaks",
        &[
            ("data/minecraft/tags/item/logs.json", r#"{"values": []}"#),
            ("data/minecraft/loot_table/blocks/dirt.json", "{}"),
            // Vanilla has this one, so not applying it changes the game.
            ("data/minecraft/enchantment/mending.json", "{}"),
            // New things, inert without the systems that read them.
            ("data/minecraft/tags/function/tick.json", "{}"),
            ("data/tweaks/function/tick.mcfunction", ""),
            ("data/tweaks/function/load.mcfunction", ""),
            ("data/tweaks/predicate/root.json", "{}"),
            ("data/tweaks/structure/hut.nbt", ""),
            ("data/tweaks/recipes/old.json", "{}"),
            ("data/Tweaks/recipe/bad_namespace.json", "{}"),
            ("assets/tweaks/lang/en_us.json", "{}"),
            ("readme.txt", ""),
        ],
    );
    let report = scan(&server, "world/datapacks", "file");
    assert!(report.files.keys().eq([
        "data/minecraft/loot_table/blocks/dirt.json",
        "data/minecraft/tags/item/logs.json",
        "data/tweaks/predicate/root.json",
    ]));
    assert!(report.overrides.is_empty());
    assert!(
        report
            .registries
            .keys()
            .eq(["data/minecraft/enchantment/mending.json"])
    );
    assert!(report.ignored.is_empty());
    assert!(report.templates.keys().eq(["tweaks:hut"]));
    assert!(report.functions.keys().eq(["tweaks:load", "tweaks:tick"]));
    assert!(report.function_tags.keys().eq(["minecraft:tick"]));
    assert_eq!(report.legacy.iter().collect::<Vec<_>>(), ["recipes"]);
    assert!(report.refused.is_empty());

    let (packs, lists) = server.open(None).unwrap();
    assert_eq!(ids(packs.enabled()), ["vanilla", "file/tweaks"]);
    let lists = lists.unwrap();
    assert_eq!(lists.enabled, ["vanilla", "file/tweaks"]);
    // Vanilla's experiments are listed as off, as vanilla writes them.
    assert!(lists.disabled.iter().any(|id| id == "trade_rebalance"));
}

#[test]
fn world_generation_packs_stop_the_world_opening() {
    for (name, file) in [
        ("biome", "data/terra/worldgen/biome/alps.json"),
        (
            "noise",
            "data/minecraft/worldgen/noise_settings/overworld.json",
        ),
        ("dimension", "data/minecraft/dimension/overworld.json"),
        (
            "dimension-type",
            "data/minecraft/dimension_type/overworld.json",
        ),
        ("template", "data/minecraft/structure/igloo/top.nbt"),
    ] {
        let server = Server::new(name);
        server.pack("world/datapacks/terrain.zip.d", &[(file, "{}")]);
        let error = server.open(None).unwrap_err();
        assert!(error.contains("file/terrain.zip.d"), "{error}");
    }
    // The same pack for every world is refused too.
    let server = Server::new("global-worldgen");
    server.pack(
        "mods/terrain",
        &[("data/terra/worldgen/biome/alps.json", "{}")],
    );
    assert!(server.open(None).unwrap_err().contains("mods/terrain"));
    // And a world vanilla made with an experiment on.
    let server = Server::new("experiment");
    let mut world = level(&["vanilla"], &[]);
    world.data.insert(
        "enabled_features",
        vec![
            glowberry_nbt::Tag::string("minecraft:vanilla"),
            glowberry_nbt::Tag::string("minecraft:unknown_experiment"),
        ],
    );
    assert!(
        server
            .open(Some(&world))
            .unwrap_err()
            .contains("unknown_experiment")
    );
}

/// Vanilla's startup selection: the saved order, then new packs by id, with
/// disabled packs left off and both lists written back.
#[test]
fn selection_follows_level_dat() {
    let server = Server::new("selection");
    for name in ["a", "b", "c", "d"] {
        server.pack(&format!("world/datapacks/{name}"), &[]);
    }
    server.pack("mods/global", &[]);
    fs::write(server.0.join("world/datapacks/notes.txt"), "").unwrap();
    fs::create_dir_all(server.0.join("mods/some-crate/src")).unwrap();

    let saved = level(
        &["vanilla", "file/c", "file/gone", "file/a"],
        &["file/b", "trade_rebalance"],
    );
    let (packs, lists) = server.open(Some(&saved)).unwrap();
    // Packs for every world sit below the world's own; `d` is new.
    assert_eq!(
        ids(packs.enabled()),
        ["vanilla", "mods/global", "file/c", "file/a", "file/d"]
    );
    assert_eq!(ids(packs.available()), ["file/b"]);
    let lists = lists.unwrap();
    // `mods/` packs never reach level.dat: vanilla wouldn't know them.
    assert_eq!(lists.enabled, ["vanilla", "file/c", "file/a", "file/d"]);
    assert_eq!(
        lists.disabled,
        [
            "file/b",
            "minecart_improvements",
            "redstone_experiments",
            "trade_rebalance"
        ]
    );

    // Vanilla's own can sit above others. It goes on top if nothing says.
    let off = ["file/b", "file/c", "file/d"];
    for enabled in [&["file/a", "vanilla"][..], &["file/a"]] {
        let (packs, lists) = server.open(Some(&level(enabled, &off))).unwrap();
        assert_eq!(
            ids(packs.enabled()),
            ["file/a", "vanilla", "mods/global"],
            "{enabled:?}"
        );
        assert_eq!(lists.unwrap().enabled, ["file/a", "vanilla"]);
    }
    // The pack list alone cannot switch on a missing feature flag.
    let saved = level(&["vanilla", "redstone_experiments"], &[]);
    let (packs, _) = server.open(Some(&saved)).unwrap();
    assert!(!packs.enabled().any(|pack| pack.id.as_ref() == WIRES));
}

/// The initial lists choose a new world's packs. After that `level.dat` does.
#[test]
fn initial_packs_only_count_for_a_new_world() {
    let server = Server::new("initial");
    for name in ["a", "b", "c"] {
        server.pack(&format!("world/datapacks/{name}"), &[]);
    }
    let owned = |ids: &[&str]| -> Vec<String> { ids.iter().map(|id| (*id).to_owned()).collect() };
    let mut config = Config {
        initial_enabled_packs: owned(&["file/b", "vanilla", CARTS]),
        initial_disabled_packs: owned(&["file/a"]),
        ..server.config()
    };
    for _ in 0..2 {
        World::open(&config).unwrap().shutdown();
        let saved = LevelData::read(&config.world).unwrap().unwrap();
        let (packs, _) = server.open(Some(&saved)).unwrap();
        // Nobody named `c`, so it comes on as any new pack does.
        assert_eq!(ids(packs.enabled()), ["file/b", "vanilla", CARTS, "file/c"]);
        assert_eq!(ids(packs.available()), ["file/a"]);
        assert!(improved_carts(&saved));
        config.initial_enabled_packs = owned(&["vanilla", "file/a"]);
        config.initial_disabled_packs = owned(&["file/b", "file/c"]);
    }
}

#[test]
fn experimental_redstone_survives_a_restart() {
    if !alone() {
        return;
    }
    let server = Server::new("wire-world");
    let mut config = server.config();
    config.initial_enabled_packs = vec![VANILLA.into(), WIRES.into()];
    for _ in 0..2 {
        let world = World::open(&config).unwrap();
        assert!(world.has_feature(WIRES));
        world.shutdown();
        let level = LevelData::read(&config.world).unwrap().unwrap();
        assert_eq!(
            level.enabled_features().unwrap(),
            ["minecraft:vanilla", "minecraft:redstone_experiments"]
        );
        assert_eq!(level.data_packs().unwrap().0, [VANILLA, WIRES]);
        let mut selection = find(&server.folders(), saved(&level), Look::List).unwrap();
        assert_eq!(
            selection.disable(WIRES),
            Err(Refusal::Feature(WIRES.into()))
        );
        config.initial_enabled_packs = vec![VANILLA.into()];
    }
}

#[test]
fn trade_rebalance_survives_a_restart() {
    if !alone() {
        return;
    }
    let server = Server::new("rebalance");
    let mut stock = find(&server.folders(), Saved::default(), Look::List).unwrap();
    assert_eq!(
        stock.enable(TRADES, &Place::Last),
        Err(Refusal::NoFlags(
            TRADES.into(),
            "minecraft:trade_rebalance".into()
        ))
    );
    let mut config = server.config();
    config.initial_enabled_packs = vec![VANILLA.into(), TRADES.into(), CARTS.into()];
    for _ in 0..2 {
        let world = World::open(&config).unwrap();
        for profession in ["minecraft:armorer", "minecraft:librarian"] {
            for level in 0..5 {
                assert!(
                    glowberry_data::villagers::pool(profession, level)
                        .unwrap()
                        .changed(),
                    "{profession} {level}"
                );
            }
        }
        let books = glowberry_data::TagKey::lookup(
            "minecraft:enchantment",
            "minecraft:trades/swamp_common",
        )
        .unwrap();
        assert!(!books.ids().is_empty());
        for set in 0..3 {
            assert!(
                !glowberry_data::villagers::pool("minecraft:wandering_trader", set)
                    .unwrap()
                    .changed()
            );
        }
        world.shutdown();
        let level = LevelData::read(&config.world).unwrap().unwrap();
        assert_eq!(
            level.enabled_features().unwrap(),
            [
                "minecraft:vanilla",
                "minecraft:trade_rebalance",
                "minecraft:minecart_improvements"
            ]
        );
        let (enabled, disabled) = level.data_packs().unwrap();
        assert_eq!(enabled, [VANILLA, TRADES, CARTS]);
        assert_eq!(disabled, ["redstone_experiments"]);
        let mut selection = find(&server.folders(), saved(&level), Look::List).unwrap();
        assert_eq!(
            selection.disable(TRADES),
            Err(Refusal::Feature(TRADES.into()))
        );
        assert_eq!(
            selection.enable(TRADES, &Place::Last),
            Err(Refusal::AlreadyOn(TRADES.into()))
        );
        config.initial_enabled_packs = vec![VANILLA.into()];
    }
}

#[test]
fn trade_rebalance_chests_match_vanilla() {
    use crate::{
        game::tables::Stage,
        loot::{
            recording::{canonical, decode},
            seeded_roll,
        },
    };
    use glowberry_features::random::CarverRandom;
    use glowberry_protocol::packets::block::BlockPos;

    let Some(dir) = std::env::var_os("GLOWBERRY_REBALANCE_LOOT") else {
        return;
    };
    if !alone() {
        return;
    }
    let server = Server::new("rebalance-loot");
    let mut config = server.config();
    config.initial_enabled_packs = vec![VANILLA.into(), TRADES.into()];
    let world = World::open(&config).unwrap();
    let trace = fs::read_to_string(Path::new(&dir).join("rebalance.tsv")).unwrap();
    assert_eq!(trace.lines().count(), 5 * 64);
    for row in trace.lines() {
        let mut fields = row.split('\t');
        let id = fields.next().unwrap();
        let seed = fields.next().unwrap().parse().unwrap();
        let actual = seeded_roll(
            &world,
            id,
            0.,
            &mut CarverRandom::new(seed),
            Stage::beside(BlockPos::new(0, 0, 0)),
        )
        .unwrap();
        assert_eq!(
            actual.into_iter().map(canonical).collect::<Vec<_>>(),
            fields.map(decode).collect::<Vec<_>>(),
            "{id} seed {seed}"
        );
    }
    world.shutdown();
}

#[test]
fn explicitly_disabled_vanilla_survives_startup_and_save() {
    let server = Server::new("vanilla-disabled");
    let config = server.save_selection(&[], &["vanilla"]);
    let saved = config.world.join("level.dat");
    let before = fs::read(&saved).unwrap();
    server.pack("world/datapacks/fixture", &[]);
    let error = World::open(&config)
        .err()
        .expect("refuse the non-vanilla selection");
    assert!(
        error.contains("turns vanilla's own data pack off"),
        "{error}"
    );
    assert_eq!(fs::read(&saved).unwrap(), before);

    // Vanilla falls back when there are no packs selected. Keep the saved
    // disable in place, so a pack added next time won't change that choice.
    fs::rename(
        config.world.join("datapacks/fixture"),
        server.0.join("fixture"),
    )
    .unwrap();
    World::open(&config).unwrap().shutdown();
    let saved = LevelData::read(&config.world).unwrap().unwrap();
    assert_eq!(saved.data_packs(), Some((vec![], vec!["vanilla"])));
    World::open(&config).unwrap().shutdown();
}

#[test]
fn leading_missing_pack_is_pruned_when_vanilla_is_effectively_first() {
    let server = Server::new("leading-missing");
    let config = server.save_selection(&["file/missing", "vanilla", "file/fixture"], &[]);
    server.pack("world/datapacks/fixture", &[]);
    let world = World::open(&config).unwrap();
    assert_eq!(ids(world.packs().enabled()), ["vanilla", "file/fixture"]);
    world.shutdown();
    let saved = LevelData::read(&config.world).unwrap().unwrap();
    assert_eq!(saved.data_packs().unwrap().0, ["vanilla", "file/fixture"]);
    let world = World::open(&config).unwrap();
    assert_eq!(ids(world.packs().enabled()), ["vanilla", "file/fixture"]);
    world.shutdown();
}

#[test]
fn generation_tags_and_filters_refuse_an_existing_world() {
    let server = Server::new("protected-resources");
    let config = server.save_selection(&["vanilla", "file/fixture"], &[]);
    let saved = config.world.join("level.dat");
    let before = fs::read(&saved).unwrap();
    let root = "world/datapacks/fixture";
    for (tag, kind) in [
        (
            "worldgen/biome/has_structure/village_plains",
            "tags/worldgen/biome",
        ),
        ("block/features_cannot_replace", "tags/block"),
        ("block/oak_logs", "tags/block/logs"),
        ("fluid/water", "tags/fluid"),
        ("block/blocks_motion", "tags/block/blocks_fluid_flow"),
        (
            "block/blocks_motion_in_heightmap",
            "tags/block/blocks_motion_in_heightmap",
        ),
        (
            "block/blocks_motion_in_heightmap_no_leaves",
            "tags/block/blocks_motion_in_heightmap_no_leaves",
        ),
        ("block/replaceable", "tags/block/replaceable"),
        ("block/causes_suffocation", "tags/block/causes_suffocation"),
        ("block/campfires", "tags/block/campfires"),
    ] {
        let file = format!("data/minecraft/tags/{tag}.json");
        server.pack(root, &[(&file, r#"{"replace": true, "values": []}"#)]);
        let error = World::open(&config)
            .err()
            .expect("refuse the generation tag");
        assert!(error.contains(kind), "{error}");
        assert_eq!(fs::read(&saved).unwrap(), before);
        fs::remove_file(server.0.join(root).join(file)).unwrap();
    }
    let metadata = server.0.join(root).join("pack.mcmeta");
    for pattern in ["worldgen/.*", "tags/block/.*", "(?=worldgen/)worldgen/.*"] {
        fs::write(
            &metadata,
            meta(&format!(
                r#", "filter": {{"block": [{{"namespace": "minecraft", "path": "{pattern}"}}]}}"#
            )),
        )
        .unwrap();
        let error = World::open(&config)
            .err()
            .expect("refuse the generation filter");
        assert!(error.contains("1 filter"), "{error}");
        assert_eq!(fs::read(&saved).unwrap(), before);
    }
    // A bad entry invalidates the whole filter, including a worldgen pattern.
    fs::write(
        &metadata,
        meta(r#", "filter": {"block": [{"path": "worldgen/.*"}, {"namespace": "["}]}"#),
    )
    .unwrap();
    let world = World::open(&config).unwrap();
    assert_eq!(ids(world.packs().enabled()), ["vanilla", "file/fixture"]);
    world.shutdown();
}

#[test]
fn minecart_experiment_survives_pack_selection() {
    let server = Server::new("minecart-experiment");
    let mut saved = level(&["vanilla", "minecart_improvements"], &[]);
    assert!(!improved_carts(&saved));
    saved.data.insert(
        "enabled_features",
        vec![
            glowberry_nbt::Tag::string("minecraft:vanilla"),
            glowberry_nbt::Tag::string("minecraft:minecart_improvements"),
        ],
    );
    assert!(improved_carts(&saved));
    let (_, lists) = server.open(Some(&saved)).unwrap();
    let lists = lists.unwrap();
    assert_eq!(lists.enabled, ["vanilla", "minecart_improvements"]);
    assert!(
        !lists
            .disabled
            .iter()
            .any(|id| id == "minecart_improvements")
    );
}

#[test]
fn features_are_normalised_before_selection() {
    let server = Server::new("feature-flags");
    for (name, flag) in [
        ("vanilla-short", "vanilla"),
        ("vanilla-full", "minecraft:vanilla"),
        ("experiment", "trade_rebalance"),
        ("unknown", "example:no_such_flag"),
        ("invalid", "Vanilla"),
    ] {
        server.pack(
            &format!("world/datapacks/{name}"),
            &[(
                "pack.mcmeta",
                &meta(&format!(r#", "features": {{"enabled": ["{flag}"]}}"#)),
            )],
        );
    }
    let mut saved = level(&["vanilla"], &[]);
    saved.data.insert(
        "enabled_features",
        vec![glowberry_nbt::Tag::string("vanilla")],
    );
    let (packs, lists) = server.open(Some(&saved)).unwrap();
    assert_eq!(
        ids(packs.enabled()),
        ["vanilla", "file/vanilla-full", "file/vanilla-short"]
    );
    assert!(packs.available().next().is_none());
    let lists = lists.unwrap();
    assert_eq!(
        lists
            .disabled
            .iter()
            .filter(|id| id.starts_with("file/"))
            .collect::<Vec<_>>(),
        ["file/experiment"]
    );
    // Repairing rejected metadata makes the pack new on the next startup.
    fs::write(
        server.0.join("world/datapacks/unknown/pack.mcmeta"),
        meta(""),
    )
    .unwrap();
    saved.set_data_packs(&lists.enabled, &lists.disabled);
    let (packs, _) = server.open(Some(&saved)).unwrap();
    assert!(ids(packs.enabled()).contains(&"file/unknown"));
}

#[test]
fn local_pack_names_sort_by_utf16() {
    let server = Server::new("unicode-order");
    for name in ["\u{e000}", "😀"] {
        server.pack(&format!("world/datapacks/{name}"), &[]);
        server.pack(&format!("mods/{name}"), &[]);
    }
    let (packs, _) = server.open(None).unwrap();
    assert_eq!(
        ids(packs.enabled()),
        [
            "vanilla",
            "mods/\u{e000}",
            "mods/😀",
            "file/😀",
            "file/\u{e000}"
        ]
    );
    let saved = level(&["vanilla"], &["file/\u{e000}", "file/😀"]);
    let (packs, lists) = server.open(Some(&saved)).unwrap();
    assert_eq!(ids(packs.available()), ["file/😀", "file/\u{e000}"]);
    assert_eq!(lists.unwrap().disabled[..2], ["file/😀", "file/\u{e000}"]);
}

#[cfg(unix)]
#[test]
fn directory_discovery_rejects_linked_pack_roots() {
    use std::os::unix::fs::symlink;

    let server = Server::new("linked-paths");
    let shared = server.0.join("shared");
    fs::create_dir_all(shared.join("data")).unwrap();
    fs::write(shared.join("pack.mcmeta"), meta("")).unwrap();
    let root = server.0.join("world/datapacks");
    fs::create_dir(root.join("metadata")).unwrap();
    symlink(
        shared.join("pack.mcmeta"),
        root.join("metadata/pack.mcmeta"),
    )
    .unwrap();
    server.pack("world/datapacks/root", &[]);
    symlink(shared.join("data"), root.join("root/data")).unwrap();
    let (major, _) = DATA_PACK_VERSION;
    let overlay = meta(&format!(
        r#", "overlays": {{"entries": [
        {{"directory": "active", "min_format": {major}, "max_format": {major}}}
    ]}}"#
    ));
    server.pack("world/datapacks/overlay", &[("pack.mcmeta", &overlay)]);
    symlink(&shared, root.join("overlay/active")).unwrap();
    server.pack(
        "world/datapacks/overlay-data",
        &[("pack.mcmeta", &overlay), ("active/support.txt", "")],
    );
    symlink(shared.join("data"), root.join("overlay-data/active/data")).unwrap();
    server.pack("world/datapacks/plain", &[]);

    let (packs, lists) = server.open(None).unwrap();
    assert_eq!(ids(packs.enabled()), ["vanilla", "file/plain"]);
    assert_eq!(lists.unwrap().enabled, ["vanilla", "file/plain"]);
}

#[test]
fn zip_formats_survive_a_world_save_and_reopen() {
    let server = Server::new("zip-save");
    // Python's zipfile created all four. The ZIP64 entry fixture uses a
    // classic end record, and the descriptor fixture used an unseekable stream.
    let fixtures: [(&str, &[u8]); 4] = [
        ("comment.zip", include_bytes!("fixture-comment.zip")),
        ("descriptor.zip", include_bytes!("fixture-descriptor.zip")),
        (
            "zip64-directory.zip",
            include_bytes!("fixture-zip64-directory.zip"),
        ),
        ("zip64-entry.zip", include_bytes!("fixture-zip64-entry.zip")),
    ];
    let expected = [
        "vanilla",
        "file/zip64-entry.zip",
        "file/comment.zip",
        "file/descriptor.zip",
        "file/zip64-directory.zip",
    ];
    let config = server.save_selection(&expected, &[]);
    for (name, bytes) in fixtures {
        fs::write(config.world.join("datapacks").join(name), bytes).unwrap();
    }
    for _ in 0..2 {
        let world = World::open(&config).unwrap();
        assert_eq!(ids(world.packs().enabled()), expected);
        world.shutdown();
        let saved = LevelData::read(&config.world).unwrap().unwrap();
        assert_eq!(saved.data_packs().unwrap().0, expected);
    }
}

#[test]
fn an_unreadable_enabled_zip_is_never_pruned() {
    let server = Server::new("unreadable-zip");
    let config = server.save_selection(&["vanilla", "file/archive.zip"], &[]);
    let saved = config.world.join("level.dat");
    let before = fs::read(&saved).unwrap();
    fs::write(
        config.world.join("datapacks/archive.zip"),
        b"truncated archive",
    )
    .unwrap();
    let error = World::open(&config)
        .err()
        .expect("refuse an unreadable enabled pack");
    assert!(
        error.contains("file/archive.zip can't be inspected"),
        "{error}"
    );
    assert_eq!(fs::read(&saved).unwrap(), before);
}

#[test]
fn zips_overlays_and_broken_packs() {
    let server = Server::new("zip");
    let (major, _) = DATA_PACK_VERSION;
    let overlays = format!(
        r#", "overlays": {{"entries": [
            {{"directory": "now", "min_format": {major}, "max_format": {major}}},
            {{"directory": "later", "min_format": {next}, "max_format": {next}}}
        ]}}, "filter": {{"block": [{{"namespace": "minecraft", "path": "^recipe/.*"}}]}}"#,
        next = major + 1
    );
    zip::write_zip(
        &server.0.join("world/datapacks/zipped.zip"),
        &[
            ("pack.mcmeta", &meta(&overlays)),
            ("data/z/function/a.mcfunction", ""),
            ("data/z/function/", ""),
            ("now/data/z/function/a.mcfunction", ""),
            ("now/data/z/function/b.mcfunction", ""),
            ("later/data/z/worldgen/biome/x.json", "{}"),
            ("../escape/data/z/function/c.mcfunction", ""),
        ],
    );
    // A zip of a folder, the commonest mistake, has no pack.mcmeta at its root.
    zip::write_zip(
        &server.0.join("world/datapacks/nested.zip"),
        &[
            ("nested/pack.mcmeta", &meta("")),
            ("nested/data/n/function/a.mcfunction", ""),
        ],
    );
    server.pack("world/datapacks/wants-experiment", &[]);
    fs::write(
        server
            .0
            .join("world/datapacks/wants-experiment/pack.mcmeta"),
        meta(r#", "features": {"enabled": ["minecraft:trade_rebalance"]}"#),
    )
    .unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        server.0.join("world/datapacks/wants-experiment"),
        server.0.join("world/datapacks/link"),
    )
    .unwrap();

    let found = discover(&server.0.join("world/datapacks"), "file", true, &[]).unwrap();
    let names: Vec<_> = found.iter().map(|pack| pack.id.as_str()).collect();
    assert_eq!(names, ["file/wants-experiment", "file/zipped.zip"]);
    assert_eq!(found[1].meta.overlays, ["now"]);
    assert_eq!(found[1].meta.filters.len(), 1);

    // The overlay for this version adds `b` and replaces `a`; the one for the
    // next version, with its biome, doesn't apply.
    let report = Report::scan(&found[1], &mut report::ROOM.clone()).unwrap();
    assert!(report.functions.keys().eq(["z:a", "z:b"]));
    assert!(report.ignored.is_empty());
    assert_eq!(report.filters, 0, "a filter on recipes is applied");
    assert!(report.refused.is_empty());

    let (packs, lists) = server.open(None).unwrap();
    assert_eq!(ids(packs.enabled()), ["vanilla", "file/zipped.zip"]);
    // A pack that needs an experiment isn't offered, but level.dat lists it.
    assert_eq!(ids(packs.available()), [] as [&str; 0]);
    assert!(
        lists
            .unwrap()
            .disabled
            .iter()
            .any(|id| id == "file/wants-experiment")
    );
}

#[test]
fn crafting_and_workstation_recipes_follow_pack_and_overlay_order() {
    use glowberry_bake::Source;

    let server = Server::new("workstations");
    let path = "data/test/recipe/cut.json";
    let base = r#"{"type":"minecraft:stonecutting","ingredient":"stone","result":{"id":"gravel"}}"#;
    let upper = r#"{"type":"minecraft:stonecutting","ingredient":"stone","result":{"id":"sand"}}"#;
    let transformer = "data/minecraft/block_transformer/hoe.json";
    server.pack("mods/base", &[(path, base), (transformer, "[]")]);
    let (version, _) = DATA_PACK_VERSION;
    let overlays = format!(
        r#", "overlays": {{"entries":[{{"directory":"active","min_format":{version},"max_format":{version}}}]}}"#
    );
    zip::write_zip(
        &server.0.join("world/datapacks/more.zip"),
        &[
            ("pack.mcmeta", &meta(&overlays)),
            (path, base),
            ("active/data/test/recipe/cut.json", upper),
            (
                "data/test/recipe/upgrade.json",
                r#"{"type":"minecraft:smithing_transform","base":"stone","result":{"id":"sand"}}"#,
            ),
            (
                "data/test/recipe/trim.json",
                r#"{"type":"minecraft:smithing_trim","template":"paper","base":"iron_boots","addition":"diamond","pattern":"coast"}"#,
            ),
            (
                "data/test/recipe/dye.json",
                r##"{"type":"minecraft:crafting_dye","target":"paper","dye":"#minecraft:dyes","result":{"id":"paper"}}"##,
            ),
            (
                "data/test/recipe/rocket.json",
                r#"{"type":"minecraft:crafting_special_firework_rocket","shell":"book","fuel":"coal","star":"firework_star","result":{"id":"firework_rocket"}}"#,
            ),
            (
                "data/test/recipe/cook.json",
                r#"{"type":"minecraft:smelting"}"#,
            ),
        ],
    );
    let selected = |level| {
        open(&server.folders(), level, &Config::default())
            .unwrap()
            .loaded
    };
    let enabled = selected(None);
    let [base_layer, more] = &enabled.layers[..] else {
        panic!("one layer a pack")
    };
    assert_eq!(base_layer.files[path], base.as_bytes());
    assert_eq!(more.files[path], upper.as_bytes());
    assert_eq!(more.files.len(), 6);
    assert_eq!(enabled.below, 0);
    let transformers = enabled.registries.files.unwrap();
    assert_eq!(transformers.read(transformer).unwrap(), b"[]");
    let saved = level(&["vanilla"], &["file/more.zip"]);
    let disabled = selected(Some(&saved));
    assert_eq!(disabled.layers.len(), 1);
    assert_eq!(disabled.layers[0].pack, "mods/base");
}

#[test]
fn potions_match_vanilla_pack() {
    use crate::{block_entity::brewing::Progress, potion};
    use glowberry_data::{ItemId, StaticRegistry};
    use glowberry_protocol::item::ItemStack;

    if !alone() {
        return;
    }

    let server = Server::new("brewing");
    let recipe = |reagent| {
        serde_json::json!({
            "type": "minecraft:brewing",
            "reagent": {"item": reagent},
            "input": {"item": ["minecraft:potion", "minecraft:splash_potion"],
                      "potion_contents": {"potions": ["minecraft:water", "minecraft:awkward"]}},
            "output": {"id": "minecraft:potion", "components": {
                "minecraft:potion_contents": {"potion":"minecraft:mundane"},
                "minecraft:custom_name": "Fizz",
                "minecraft:potion_duration_scale": 0.5
            }}
        })
        .to_string()
    };
    server.pack(
        "mods/brewing",
        &[
            (
                "data/test/recipe/list.json",
                &recipe(serde_json::json!(["minecraft:stick", "minecraft:paper"])),
            ),
            (
                "data/test/recipe/tag.json",
                &recipe(serde_json::json!("#minecraft:planks")),
            ),
        ],
    );
    let loaded = open(&server.folders(), None, &Config::default())
        .unwrap()
        .loaded;
    let (tables, ()) =
        glowberry_data::reload::prepare(loaded.layers, loaded.below, || Ok(())).unwrap();
    tables.install();

    let id = |name| ItemId::from_name(name).unwrap();
    let potions = StaticRegistry::get("minecraft:potion").unwrap();
    let trace =
        std::env::var_os("GLOWBERRY_POTION_TRACE").map(|path| fs::read_to_string(path).unwrap());
    let mut expected = trace
        .as_deref()
        .unwrap_or("pack minecraft:paper Fizz 0.5\npack minecraft:oak_planks Fizz 0.5")
        .lines()
        .filter_map(|line| line.strip_prefix("pack "));
    for _ in 0..2 {
        let mut row = expected.next().unwrap().split_whitespace();
        let reagent = row.next().unwrap();
        let name = row.next().unwrap();
        let scale = row.next().unwrap().parse::<f32>().unwrap();
        let mut stand = Progress::default();
        let mut slots = [
            potion::water_bottle(),
            potion::bottle(
                id("splash_potion"),
                potions.id_of("minecraft:awkward").unwrap() as u16,
            ),
            ItemStack::EMPTY,
            ItemStack::new(id(reagent), 1, None),
            ItemStack::new(id("blaze_powder"), 1, None),
        ];
        for _ in 0..=400 {
            stand.tick(&mut slots);
        }
        for stack in &slots[..2] {
            assert_eq!(stack.item(), id("potion"));
            assert_eq!(potion::name(stack), Some("minecraft:mundane"));
            let saved = stack.to_nbt(|_| panic!()).unwrap();
            assert_eq!(
                saved
                    .compound("components")
                    .unwrap()
                    .str("minecraft:custom_name"),
                Some(name)
            );
            assert_eq!(potion::scale(stack), scale);
        }
    }
    assert!(expected.next().is_none());
}

#[test]
fn vanilla_transformers_follow_pack_order_and_filters() {
    let server = Server::new("stock-transformer");
    let path = "data/minecraft/block_transformer/hoe.json";
    server.pack("world/datapacks/tools", &[(path, "[]")]);
    let saved = level(&["file/tools", "vanilla"], &[]);
    let opened = open(&server.folders(), Some(&saved), &Config::default()).unwrap();
    assert!(opened.loaded.registries.files.is_none());
    let filter = meta(r#", "filter":{"block":[{"path":"^block_transformer/hoe\\.json$"}]}"#);
    server.pack("world/datapacks/hide", &[("pack.mcmeta", &filter)]);
    let opened = open(&server.folders(), Some(&saved), &Config::default()).unwrap();
    assert!(
        opened
            .loaded
            .registries
            .extend()
            .unwrap_err()
            .contains(path)
    );
}

#[test]
fn invalid_transformer_names_the_pack_and_field() {
    let server = Server::new("invalid-transformer");
    let path = "data/minecraft/block_transformer/axe.json";
    let mut actions: serde_json::Value =
        serde_json::from_str(include_str!("../../../../tools/farm-probe/axe.json")).unwrap();
    actions[0]["transform_type"] = "unknown".into();
    server.pack("mods/transforms", &[(path, &actions.to_string())]);
    let error = server.open(None).unwrap_err();
    for detail in ["mods/transforms", "axe.json", "transform_type", "unknown"] {
        assert!(error.contains(detail), "{error}");
    }
}

#[test]
fn lower_pack_cannot_override_a_stock_biome() {
    let server = Server::new("biome-order");
    server.pack(
        "world/datapacks/lower",
        &[("data/minecraft/worldgen/biome/plains.json", "{}")],
    );
    let saved = level(&["file/lower", "vanilla"], &[]);
    let opened = open(&server.folders(), Some(&saved), &Config::default()).unwrap();
    assert!(opened.loaded.registries.files.is_none());
}
