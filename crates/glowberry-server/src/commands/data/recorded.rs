//! Plays back what `tools/datapack-probe/data_commands.py` recorded on
//! vanilla. `GLOWBERRY_DATA_TRACE` names the folder with a recording of each
//! mode, and `GLOWBERRY_DATA_REPORT` a folder for every difference found.

use std::path::PathBuf;

use glowberry_data::packets::play::clientbound as id;
use glowberry_nbt::Tag;
use glowberry_protocol::{
    Reader,
    item::HashedStack,
    packets::inventory::{ContainerClick, ContainerInput},
};

use super::super::{
    replay::{Replay, changed_alike, hex, plain, shown},
    snbt, *,
};

/// Fields of an entity that aren't modelled as vanilla does. Some of them
/// only differ because nothing ticks in the recording.
const UNKEPT: [&str; 17] = [
    "Bred",
    "BatFlags",
    "ChestedHorse",
    "DrownedConversionTime",
    "EatingHaystack",
    "FreezingTime",
    "FrostbiteConversionTime",
    "HasTicked",
    "InWaterTime",
    "LastOutput",
    "Nonsense",
    "OnGround",
    "anger_end_time",
    "attributes",
    "home_pos",
    "item_based_steering",
    "a",
];

/// What the same goes for in a block. Keys nothing reads stay in ours, and
/// the blocks that are only stored don't fill in what is missing.
const UNKEPT_IN_BLOCKS: [&str; 38] = [
    "Age",
    "CustomName",
    "Levels",
    "Lock",
    "Nonsense",
    "Page",
    "TransferCooldown",
    "a",
    "author",
    "config",
    "cursors",
    "final_state",
    "ignoreEntities",
    "integrity",
    "joint",
    "listener",
    "metadata",
    "mirror",
    "mode",
    "name",
    "placement_priority",
    "pool",
    "posX",
    "posY",
    "posZ",
    "powered",
    "rotation",
    "seed",
    "selection_priority",
    "server_data",
    "shared_data",
    "showair",
    "showboundingbox",
    "sizeX",
    "sizeY",
    "sizeZ",
    "strict",
    "target",
];

/// The same for one kind of entity or block.
fn unkept_by(kind: &str) -> &'static [&'static str] {
    match kind {
        // Shown as they are saved, without what a spawner fills in.
        "spawner_minecart" => &[
            "Delay",
            "MaxNearbyEntities",
            "MaxSpawnDelay",
            "MinSpawnDelay",
            "RequiredPlayerRange",
            "SpawnCount",
            "SpawnData",
            "SpawnPotentials",
            "SpawnRange",
        ],
        "spawner" => &["SpawnPotentials"],
        "comparator" => &["components"],
        // Their first tick sets these in vanilla.
        "villager" => &["CanPickUpLoot", "VillagerDataFinalized"],
        "vex" => &["NoGravity", "equipment"],
        "piglin" => &["equipment"],
        // One nobody described gets its job at random, and a cure its effect.
        "zombie_villager" => &["VillagerData", "VillagerDataFinalized", "active_effects"],
        // These never move by themselves.
        "evoker_fangs" | "ominous_item_spawner" | "painting" | "item_frame" | "glow_item_frame" => {
            &["Motion", "Rotation"]
        }
        // Vanilla has forgotten the first of these and we keep both.
        "area_effect_cloud" => &["Motion", "Particle", "Rotation", "custom_particle"],
        // Whole numbers of another width.
        "firework_rocket" => &["FireworksItem"],
        "donkey" | "llama" => &["Items", "ChestedHorse"],
        "pig" => &["Team"],
        "enderman" => &["carriedBlockState"],
        "lectern" => &["Book"],
        _ => &[],
    }
}

/// Says a component the same way whoever wrote it. Data in one is read back,
/// so the order of its fields doesn't matter.
fn say(tag: &Tag, kind: &str) -> String {
    let value = |tag: &Tag| {
        let shown = plain(tag);
        match snbt::parse(&mut Cursor::new(&shown, 0)) {
            Ok(mut tag) if shown.starts_with(['{', '[']) => {
                if let Tag::Compound(fields) = &mut tag {
                    let unkept: &[&str] = match (fields.contains("UUID"), fields.contains("x")) {
                        (true, _) => &UNKEPT,
                        (_, true) => &UNKEPT_IN_BLOCKS,
                        _ => &[],
                    };
                    for key in unkept.iter().chain(unkept_by(kind)) {
                        fields.remove(key);
                    }
                }
                snbt::write(&tag, usize::MAX).unwrap()
            }
            _ => shown,
        }
    };
    let Some(fields) = tag.as_compound() else {
        return value(tag);
    };
    if let Some(inner) = fields.get("").filter(|_| fields.len() == 1) {
        return say(inner, kind);
    }
    if let Some(key) = fields.str("translate") {
        let args: Vec<_> = fields
            .list("with")
            .unwrap_or_default()
            .iter()
            .map(|tag| say(tag, kind))
            .collect();
        return format!("{key}({})", args.join(", "));
    }
    match fields.list("extra") {
        Some([only]) if fields.str("text") == Some("") => say(only, kind),
        _ => value(tag),
    }
}

/// What a packet tells the client about an entity or a block that was edited.
/// Small steps are left out, as vanilla sends some that go nowhere.
fn show_sent(name: &str, body: &[u8]) -> Option<String> {
    match name {
        "set_entity_data" | "set_entity_motion" | "rotate_head" => {
            let hex: String = body.iter().map(|byte| format!("{byte:02x}")).collect();
            // The end of the list is no part of what it says.
            let hex = match name {
                "set_entity_data" => hex.strip_suffix("ff").unwrap().to_owned(),
                _ => hex,
            };
            Some(format!("{name}:{hex}"))
        }
        "block_entity_data" => {
            let mut r = Reader::new(body);
            r.bytes(8).unwrap();
            let kind = r.varint().unwrap();
            let mut data = r.bytes(r.remaining()).unwrap();
            let limits = glowberry_protocol::nbt::Limits::network();
            let data = glowberry_protocol::nbt::read_network_slice(&mut data, limits).unwrap();
            let data = snbt::write(&data, usize::MAX).unwrap();
            Some(format!("{name}:{kind} {data}"))
        }
        _ => None,
    }
}

fn sent(packets: &[(String, bytes::Bytes)]) -> Vec<String> {
    let mut shown = Vec::new();
    for (_, packet) in packets.iter().filter(|(name, _)| name == "Alice") {
        let mut r = Reader::new(packet);
        let name = match r.varint().unwrap() {
            id::SET_ENTITY_DATA => "set_entity_data",
            id::SET_ENTITY_MOTION => "set_entity_motion",
            id::ROTATE_HEAD => "rotate_head",
            id::BLOCK_ENTITY_DATA => "block_entity_data",
            _ => continue,
        };
        if name != "block_entity_data" {
            r.varint().unwrap();
        }
        shown.extend(show_sent(name, r.bytes(r.remaining()).unwrap()));
    }
    shown.dedup();
    shown
}

struct Trace {
    replay: Replay,
    mode: &'static str,
    /// What was last summoned or placed.
    kind: String,
    failures: Vec<String>,
    checked: usize,
}

impl Trace {
    fn check(&mut self, what: &str, ours: String, theirs: String) {
        self.checked += 1;
        if ours != theirs {
            self.failures
                .push(format!("{what}\n   ours: {ours}\n theirs: {theirs}"));
        }
    }
}

const ABSENT: [&str; 7] = [
    "minecraft:dragon_fireball",
    "minecraft:ender_dragon",
    "minecraft:fox",
    "minecraft:leash_knot",
    "minecraft:mannequin",
    "minecraft:shulker",
    "minecraft:shulker_bullet",
];

/// Some mobs still come with what a natural one has when they are summoned
/// with data of their own. Nothing here is about that.
fn plainly(line: &str) -> std::borrow::Cow<'_, str> {
    let given = [
        ("minecraft:piglin", "equipment:{}"),
        ("minecraft:vex", "equipment:{}"),
        ("minecraft:axolotl", "Variant:0"),
    ];
    let own = given.iter().find(|(kind, _)| {
        line.strip_prefix("summon ")
            .is_some_and(|rest| rest.starts_with(&format!("{kind} ")))
    });
    match own {
        Some((_, data)) if !line.contains(data.split(':').next().unwrap()) => {
            line.replacen('{', &format!("{{{data},"), 1).into()
        }
        _ => line.into(),
    }
}

/// Where the two are known to differ.
fn known(mode: &str, kind: &str, line: &str) -> bool {
    match mode {
        _ if mode.starts_with("entities") => {
            let path = line.rsplit(' ').next().unwrap();
            let first = path
                .trim_start_matches('{')
                .split([':', '.', '['])
                .next()
                .unwrap();
            UNKEPT.contains(&first)
                || unkept_by(kind).contains(&first)
                || line.contains("DisplayState")
        }
        "blocks" => {
            let path = line.rsplit(' ').next().unwrap();
            let first = path.trim_start_matches('{').split([':', '.', '[']).next();
            first.is_some_and(|key| {
                UNKEPT_IN_BLOCKS.contains(&key) || unkept_by(kind).contains(&key)
            })
        }
        _ if mode.starts_with("comparators") => {
            let refuses = ["furnace", "brewing_stand", "crafter", "jukebox"];
            // Ours don't read a shelf's slots or a frame's turn.
            (matches!(kind, "oak_shelf" | "item_frame") && line.contains("OutputSignal"))
                // Loot goes in slots that would turn it away, and not in a pot.
                || refuses.contains(&kind) && line.starts_with("loot ")
                || kind == "decorated_pot" && line.starts_with("loot insert ")
                // Emptying an empty slot counts as touching it.
                || kind == "chiseled_bookshelf" && line.contains(" with air")
                // A lectern that only says it has a book reads as if it had one.
                || kind == "lectern" && line.contains(" Book")
        }
        // Characters by their Unicode names.
        "literals" => line.contains("\\N{Snowman}") || line.ends_with("p:v/104 v"),
        // Vanilla lets a merge nest deeper than its own files can hold.
        "deep_joins" => line.contains(" merge from "),
        // Fields of a player that aren't kept.
        "sources" => line.contains("entity Alice") || line.ends_with("p:s/1585 new"),
        // The tests inside a predicate aren't checked until it is used.
        // Rolled, or read from what isn't modelled here.
        "compute" => line.contains("environment_attribute"),
        "compute_edges" => {
            line.contains("min:4,max:5")
                || ["weather_check", "entity_properties", "location_check"]
                    .iter()
                    .any(|test| line.contains(test))
        }
        // Nothing reads the ones that packs and the jar give a name.
        "compute_command" => {
            // Nor can these conditions be read, here or in `/execute`.
            let conditions = [
                "damage_source_properties",
                "entity_properties",
                "entity_scores",
                "killed_by_player",
                "location_check",
                "survives_explosion",
                "weather_check",
            ];
            line.contains("environment_attribute")
                || conditions.iter().any(|condition| line.contains(condition))
                || line.split(' ').any(|word| {
                    let named = ["p:", "minecraft:brewing/", "minecraft:c"];
                    named.iter().any(|start| word.starts_with(start)) || word.contains("[\"p:")
                })
        }
        // What gear and effects do for an attribute is worked out when it is
        // read, so a command can't take it away. Players heal and get hurt as
        // time passes for them.
        "attributes" => {
            let worked_out = ["armor.chestplate", "effect.speed", "base_attack_damage"];
            worked_out.iter().any(|id| line.contains(id))
                || line.ends_with("Alice armor get")
                || line.ends_with("Alice attack_damage get")
                || line == "data get entity Alice attributes"
                || line == "data get entity Alice Health"
        }
        // Slimes come in any size. The lists of the others differ over a base
        // that `/attribute` gives alike.
        _ if mode.starts_with("attribute_bases") => {
            ["magma_cube", "slime"].contains(&kind)
                || ["rabbit", "wither_skeleton"].contains(&kind) && line.starts_with("data get ")
        }
        "air" => line.contains("minecraft:nope"),
        // An item that is emptied goes at once and not on its next tick.
        "slots0" => kind == "item",
        "dressed" => {
            kind == "item" || line.starts_with("data get entity") && line.split(' ').count() == 4
        }
        "carried" => line.starts_with("summon minecraft:item "),
        // The saved list has no gaps.
        "slots1" => kind == "piglin" && line.contains("nventory"),
        // Nothing keeps these for a player.
        "saddled" => line.contains("Alice"),
        "clients" => {
            kind == "command_block_minecart"
                || [
                    "DisplayState",
                    "block_state",
                    "LifeTime",
                    "VillagerData",
                    "Radius",
                ]
                .iter()
                .any(|key| line.contains(key))
        }
        // Vanilla only seats a rider on its first tick, and these get none.
        "targets" => line.contains("Pos") && ["rider", "top"].iter().any(|who| line.contains(who)),
        _ => false,
    }
}

/// Compares what `data get ... attributes` answered: the list, or that there
/// is none.
fn lists_alike(ours: &str, theirs: &str) -> bool {
    let [ours, theirs] = [ours, theirs].map(|said| {
        let list = &said[said.find('[')?..said.rfind(']')? + 1];
        shown(list)
    });
    changed_alike(ours.as_ref(), theirs.as_ref())
}

fn replay(mode: &'static str) {
    let Some(dir) = std::env::var_os("GLOWBERRY_DATA_TRACE").map(PathBuf::from) else {
        return;
    };
    let trace = std::fs::read_to_string(dir.join(format!("{mode}/{mode}.tsv"))).unwrap();
    let mut rows = trace
        .lines()
        .map(|row| row.split('\t').collect::<Vec<_>>())
        .peekable();
    // One with packs says where it kept them first.
    let start = rows.find(|row| row[0] == "start").unwrap();
    let mut trace = Trace {
        replay: Replay::open(tempfile::tempdir().unwrap(), start[1]),
        mode,
        kind: String::new(),
        failures: Vec::new(),
        checked: 0,
    };
    // Far enough to follow what a command moves.
    trace.replay.view = 8;
    let (mut follow, mut again) = (false, false);
    let mut written = (String::new(), String::new());
    while let Some(row) = rows.next() {
        let mut heard = Vec::new();
        while let Some(row) = rows.next_if(|row| row[0] == "reply") {
            let mut body = &hex(row[1])[..];
            let limits = glowberry_protocol::nbt::Limits::network();
            heard.push(glowberry_protocol::nbt::read_network_slice(&mut body, limits).unwrap());
        }
        if row[0] == "do"
            && let Some((_, rest)) = row[1].split_once("minecraft:")
        {
            let end = rest.find(|c: char| c != '_' && !c.is_ascii_lowercase());
            trace.kind = rest[..end.unwrap_or(rest.len())].to_owned();
        }
        // What comparators read comes down to the last write to the block.
        let reading = mode.starts_with("comparators");
        if reading && matches!(row[0], "do" | "value") {
            let block = row[1].strip_prefix("setblock 4 -60 4 minecraft:");
            let frame = row[1].strip_prefix("summon minecraft:");
            if let Some(what) = block.or(frame) {
                let end = what.find(|c: char| c != '_' && !c.is_ascii_lowercase());
                written = (what[..end.unwrap_or(what.len())].to_owned(), String::new());
            } else if row[0] == "value" && !row[1].starts_with("execute ") {
                written.1 = row[1].to_owned();
            }
        }
        if reading {
            trace.kind.clone_from(&written.0);
        }
        let about = if reading && row.len() > 1 {
            &format!("{} then {}", written.1, row[1])
        } else {
            row.get(1).copied().unwrap_or_default()
        };
        let kind = &trace.kind.clone();
        // Advancements wait for the tick in ours.
        let theirs = heard
            .iter()
            .filter(|tag| {
                let key = tag.as_compound().and_then(|text| text.str("translate"));
                key.is_none_or(|key| !key.starts_with("chat.type.advancement"))
            })
            .map(|tag| say(tag, kind))
            .collect::<Vec<_>>()
            .join(" | ");
        let ours = |lines: Vec<Tag>| {
            lines
                .iter()
                .map(|tag| say(tag, kind))
                .collect::<Vec<_>>()
                .join(" | ")
        };
        let replay = &mut trace.replay;
        match row[0] {
            "join" => {
                replay.tick();
                if again {
                    replay.rejoin(row[1]);
                } else {
                    replay.join(row[1]);
                }
                replay.arrive();
                // Whatever the last visit left forced.
                replay.wait(0.);
                replay.chat();
            }
            "leave" => replay.leave(row[1]),
            "start" => {
                trace.replay = trace.replay.reopen(row[1]);
                again = true;
            }
            "frozen" => {
                replay.frozen = true;
                replay.run("tick freeze");
            }
            "step" => {
                let ticks: usize = row[1].parse().unwrap();
                replay.run(&format!("tick step {ticks}"));
                (0..ticks).for_each(|_| replay.tick());
            }
            "name" => {}
            "storage" => {
                let data = probe_tag(row[2]);
                replay.game.world.store_command_data(row[1], data);
            }
            // Kinds that aren't simulated can't be summoned.
            "do" if (row[1].strip_prefix("summon ")).is_some_and(|rest| {
                let kind = rest.split(' ').next().unwrap();
                (mode.starts_with("attribute_bases") || ABSENT.contains(&kind))
                    && replay.game.summonable_name(kind).is_none()
            }) =>
            {
                while rows
                    .next_if(|row| !(row[0] == "do" && row[1].starts_with("summon ")))
                    .is_some()
                {}
            }
            "do" => {
                let line = row[1].strip_suffix(" strict").unwrap_or(row[1]);
                let line = plainly(line);
                let said = ours(replay.run(&line));
                if row[1].starts_with("summon ")
                    && !said.starts_with("commands.summon.success")
                    && !known(mode, kind, row[1])
                {
                    trace
                        .failures
                        .push(format!("{}\n   ours: {said}\n theirs: ", row[1]));
                }
                let replay = &mut trace.replay;
                if row[1].starts_with("tp ") {
                    replay.arrive();
                }
                if row[1].starts_with("forceload add ") {
                    replay.wait(0.);
                }
            }
            // Carries on from the number vanilla came to.
            "command" if std::mem::take(&mut follow) => {
                let shown = theirs.trim_end_matches(')').rsplit(", ").next().unwrap();
                let holder = row[1].trim_start_matches("data get ");
                replay.run(&format!("data modify {holder} set value {shown}"));
            }
            "command" => {
                let said = ours(replay.run(row[1]));
                // Whether bare hands and heads are saved at all varies.
                let bare = |said: &str| said.contains("(equipment)") || said.ends_with(", {})");
                // A stack that was summoned without a count keeps none.
                let theirs = match mode {
                    "enchant" => theirs.replace("{offhand:{count:1,", "{offhand:{"),
                    _ => theirs,
                };
                if row[1].ends_with(" equipment") && bare(&said) && bare(&theirs) {
                    continue;
                }
                let listed = row[1].ends_with(" attributes") && lists_alike(&said, &theirs);
                if !listed && !known(mode, kind, about) {
                    trace.check(row[1], said, theirs);
                }
            }
            // Item modifiers are still to come. This is what these leave.
            "value" if row[1].contains("type:\"minecraft:set_count") => {
                replay.run("item replace entity Alice hotbar.0 with dirt 3");
                rows.next_if(|row| row[0] == "outcome");
            }
            "value" => {
                if mode == "attributes" {
                    // Players have their turns in a frozen world too.
                    replay.tick();
                }
                replay.seen = Some(Vec::new());
                let (said, outcome) = replay.value(row[1]);
                let sent = sent(&replay.seen.take().unwrap());
                let expected = rows.next_if(|row| row[0] == "outcome").unwrap();
                if known(mode, kind, about) {
                    follow = mode.starts_with("compute");
                    continue;
                }
                if row[1].starts_with("data get ") && row[1].ends_with(" attributes") {
                    let said = ours(said);
                    if !lists_alike(&said, &theirs) {
                        trace.check(row[1], said, theirs);
                    }
                    trace.checked += 1;
                    continue;
                }
                let refused = expected[1] == "-1";
                trace.check(
                    &format!("outcome of {}", row[1]),
                    outcome.join(","),
                    expected[1..].join(","),
                );
                // A line that doesn't parse is refused in other words.
                if !refused {
                    trace.check(row[1], ours(said), theirs);
                }
                let mut seen = Vec::new();
                while let Some(row) = rows.next_if(|row| row[0] == "saw") {
                    seen.extend(show_sent(row[1], &hex(row.last().unwrap())));
                }
                seen.dedup();
                // Ours repeats what didn't change beside what did.
                let lost = seen.iter().filter(|theirs| {
                    let (name, body) = theirs.split_once(':').unwrap();
                    !sent
                        .iter()
                        .any(|ours| ours.starts_with(name) && ours.contains(body))
                });
                let lost: Vec<_> = lost.cloned().collect();
                if mode == "clients" {
                    trace.checked += 1;
                    if !lost.is_empty() {
                        let (sent, lost) = (sent.join(" "), lost.join(" "));
                        trace.check(&format!("sent for {}", row[1]), sent, lost);
                    }
                }
            }
            "saw" => {}
            "click" => {
                let [slot, button] = [2, 3].map(|i| row[i].parse::<i8>().unwrap());
                let click = ContainerClick {
                    container_id: 0,
                    state_id: 0,
                    slot: slot.into(),
                    button,
                    input: ContainerInput::Pickup,
                    changed_slots: Default::default(),
                    carried_item: HashedStack::from_stack(&ItemStack::EMPTY).unwrap(),
                };
                replay.game.players[0].inventory.click(&click, &mut |_| {});
            }
            other => panic!("{other}"),
        }
    }
    trace.finish();
}

impl Trace {
    fn finish(self) {
        let count = self.failures.len();
        if let Some(dir) = std::env::var_os("GLOWBERRY_DATA_REPORT") {
            let path = PathBuf::from(dir).join(format!("{}.txt", self.mode));
            std::fs::write(path, self.failures.join("\n\n")).unwrap();
        }
        let shown = self.failures.iter().take(20).cloned().collect::<Vec<_>>();
        assert!(
            count == 0,
            "{}: {count} of {} differ\n\n{}",
            self.mode,
            self.checked,
            shown.join("\n\n")
        );
        println!("{}: {} compared", self.mode, self.checked);
    }
}

macro_rules! modes {
    ($($test:ident: $mode:literal,)*) => {
        $(#[test]
        fn $test() {
            replay($mode);
        })*
    };
}

modes! {
    paths_match_vanilla: "paths",
    edits_match_vanilla: "edits",
    sources_match_vanilla: "sources",
    literals_match_vanilla: "literals",
    computed_match_vanilla: "compute",
    computed_edges_match_vanilla: "compute_edges",
    deep_values_match_vanilla: "deep_values",
    deep_joins_match_vanilla: "deep_joins",
    deep_paths_match_vanilla: "deep_paths",
    blocks_match_vanilla: "blocks",
    items_match_vanilla: "entities0",
    projectiles_match_vanilla: "entities1",
    vehicles_match_vanilla: "entities2",
    mobs_match_vanilla: "entities3",
    targets_match_vanilla: "targets",
    clients_match_vanilla: "clients",
    clearing_matches_vanilla: "clear",
    first_slots_match_vanilla: "slots0",
    second_slots_match_vanilla: "slots1",
    third_slots_match_vanilla: "slots2",
    block_slots_match_vanilla: "block_slots",
    moved_items_match_vanilla: "items",
    gear_matches_vanilla: "dressed",
    saddles_match_vanilla: "saddled",
    single_stacks_match_vanilla: "carried",
    air_matches_vanilla: "air",
    first_comparators_match_vanilla: "comparators0",
    second_comparators_match_vanilla: "comparators1",
    third_comparators_match_vanilla: "comparators2",
    fourth_comparators_match_vanilla: "comparators3",
    attributes_match_vanilla: "attributes",
    attribute_ranges_match_vanilla: "attribute_ranges",
    first_attribute_bases_match_vanilla: "attribute_bases0",
    second_attribute_bases_match_vanilla: "attribute_bases1",
    third_attribute_bases_match_vanilla: "attribute_bases2",
    enchanting_matches_vanilla: "enchant",
    computing_matches_vanilla: "compute_command",
    invalid_numbers_match_vanilla: "compute_invalid",
    stacks_match_vanilla: "stacks0",
}

/// The trees sent at each permission level.
#[test]
fn trees_match_vanilla() {
    let Some(dir) = std::env::var_os("GLOWBERRY_DATA_TRACE").map(PathBuf::from) else {
        return;
    };
    let trace = std::fs::read_to_string(dir.join("trees/vanilla.tsv")).unwrap();
    let mut compared = 0;
    for row in trace.lines().filter_map(|row| row.strip_prefix("tree\t")) {
        let [level, name, expected] = row.split('\t').collect::<Vec<_>>()[..] else {
            panic!("{row}");
        };
        let mut commands = Dispatcher::new();
        match name {
            "clear" => items::register(&mut commands),
            "data" => super::register(&mut commands),
            // Item modifiers are still to come.
            _ => continue,
        }
        commands.nodes[ROOT].children.truncate(1);
        let nodes = commands.visible_nodes(level.parse().unwrap());
        let tree = glowberry_protocol::packets::encode(&DeclareCommands {
            nodes: &nodes,
            root: 0,
        });
        assert_eq!(tree[1..], hex(expected), "{name} at {level}");
        compared += 1;
    }
    assert_eq!(compared, 10);
}

/// Data as the probe's script reads it out of a file.
fn json(tag: &Tag) -> serde_json::Value {
    match tag {
        Tag::Compound(data) => data
            .iter()
            .map(|(key, tag)| (key.to_owned(), json(tag)))
            .collect(),
        Tag::List(list) => list.iter().map(json).collect(),
        Tag::ByteArray(list) => list.to_vec().into(),
        Tag::IntArray(list) => list.to_vec().into(),
        Tag::LongArray(list) => list.to_vec().into(),
        Tag::String(text) => text.as_ref().into(),
        Tag::Float(_) | Tag::Double(_) => tag.as_double().into(),
        _ => tag.as_long().into(),
    }
}

/// The script leaves a mixed list's items in the objects a file wraps them in.
fn unwrapped(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(mut fields) if fields.len() == 1 && fields.contains_key("") => {
            fields.remove("").unwrap()
        }
        serde_json::Value::Object(fields) => fields
            .into_iter()
            .map(|(key, value)| (key, unwrapped(value)))
            .collect(),
        serde_json::Value::Array(list) => list.into_iter().map(unwrapped).collect(),
        other => other,
    }
}

#[test]
fn completions_match_vanilla() {
    offers("completions");
}

#[test]
fn storage_files_match_vanilla() {
    offers("restart");
}

/// Plays back what completions offered, and what storages were saved as.
fn offers(mode: &str) {
    let Some(dir) = std::env::var_os("GLOWBERRY_DATA_TRACE").map(PathBuf::from) else {
        return;
    };
    let trace = std::fs::read_to_string(dir.join(format!("{mode}/{mode}.tsv"))).unwrap();
    let mut replay = Replay::open(tempfile::tempdir().unwrap(), "minecraft:flat");
    replay.join("Alice");
    let uuid = replay.game.players[0].uuid;
    let admin = &replay.game.shared.admin;
    admin.write().unwrap().op(uuid, "Alice".into());
    let mut failures = Vec::new();
    for row in trace.lines() {
        match row.split('\t').collect::<Vec<_>>()[..] {
            ["storage", id, doc] => {
                replay.run(&format!("data merge storage {id} {doc}"));
            }
            ["do", line] => {
                replay.run(line);
            }
            ["file", file, data] => {
                let saved =
                    glowberry_anvil::world_state::read_saved_data(&replay.dir.path().join(file));
                let ours = json(&Tag::compound(saved.unwrap().unwrap().0));
                let theirs = unwrapped(serde_json::from_str(data).unwrap());
                if ours != theirs {
                    failures.push(format!("{file}\n   ours: {ours}\n theirs: {theirs}"));
                }
            }
            ["complete", input, start, list] => {
                while replay.players[0].1.try_recv().is_ok() {}
                complete(&mut replay.game, 0, 1, &format!("/{input}"));
                let ours = replay.players[0].1.try_recv().map_or_else(
                    |_| "nothing".to_owned(),
                    |packet| {
                        let mut r = Reader::new(&packet);
                        let [_, _, start, _, count] = [(); 5].map(|()| r.varint().unwrap());
                        let texts: Vec<_> = (0..count)
                            .map(|_| {
                                let text = r.string(32767).unwrap();
                                if r.bool().unwrap() {
                                    let mut rest = r.bytes(r.remaining()).unwrap();
                                    let limits = glowberry_protocol::nbt::Limits::network();
                                    glowberry_protocol::nbt::read_network_slice(&mut rest, limits)
                                        .unwrap();
                                    r = Reader::new(rest);
                                }
                                format!("\"{text}\"")
                            })
                            .collect();
                        format!("{} [{}]", start - 1, texts.join(", "))
                    },
                );
                let theirs = format!("{start} {list}");
                // Clients complete items, slots and numbers themselves.
                if ours != theirs && !ours.ends_with("[]") && input != "item " {
                    failures.push(format!("{input}\n   ours: {ours}\n theirs: {theirs}"));
                }
            }
            _ => {}
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
