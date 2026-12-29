//! Plays back what `tools/datapack-probe/reload.py` recorded on vanilla.
//! `GLOWBERRY_RELOAD_TRACE` names the folder with a recording of each mode.

use crate::world::wait::Wait;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::super::super::{
    functions::tests::copy,
    replay::{hex, json},
};
use super::*;

/// Mistakes vanilla lets a pack make in what Glowberry refuses to load at
/// all, and those that fail a reload there in what Glowberry doesn't read.
const JUDGED_OTHERWISE: [&str; 5] = ["biome", "enchantment", "damage_type", "loot", "predicate"];

/// Steps that differ for a reason, besides the packs.
fn known(command: &str) -> bool {
    [
        // Tags in a predicate aren't suggested here yet.
        "complete \"clear ",
        "complete \"execute if ",
        // Progress in an advancement that goes comes back with it. Vanilla
        // forgets it.
        "advancement revoke @s only t:",
    ]
    .iter()
    .any(|start| command.starts_with(start))
        || BEHIND.contains(&command)
}

/// Several commands at once. Vanilla stops its tick for each reload, so what
/// follows one waits for it, and the recording can stop before the last.
const BEHIND: [&str; 4] = [
    "reload then function t:text then reload",
    "reload then execute in the_nether run tp Alice 0 100 0",
    "datapack disable \"file/b\" then reload",
    "function t:reloads",
];

/// Registry to tag to members, in the order the packet lists the members.
type Tags = BTreeMap<String, BTreeMap<String, Vec<i32>>>;

fn read_tags(body: &[u8]) -> Tags {
    let mut r = Reader::new(body);
    let mut registries = Tags::new();
    for _ in 0..r.varint().unwrap() {
        let registry = r.string(32767).unwrap().to_owned();
        let tags = registries.entry(registry).or_default();
        for _ in 0..r.varint().unwrap() {
            let name = r.string(32767).unwrap().to_owned();
            let members = 0..r.varint().unwrap();
            tags.insert(name, members.map(|_| r.varint().unwrap()).collect());
        }
    }
    assert_eq!(r.remaining(), 0);
    registries
}

/// Something Alice was sent while a step ran.
#[derive(Clone, Debug, PartialEq)]
enum Sent {
    Line(String),
    Packet(&'static str),
    Tags(Tags),
}

impl std::fmt::Display for Sent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Line(line) => write!(f, "<{line}>"),
            Self::Packet(name) => f.write_str(name),
            Self::Tags(_) => f.write_str("tags"),
        }
    }
}

fn sent(name: &str, body: &[u8]) -> Option<Sent> {
    Some(match name {
        "update_tags" => Sent::Tags(read_tags(body)),
        "update_recipes" => Sent::Packet("recipes"),
        "recipe_book_settings" => Sent::Packet("settings"),
        "recipe_book_add" => Sent::Packet("book"),
        "update_advancements" => Sent::Packet("advancements"),
        "system_chat" => {
            let line = plain(&super::super::super::replay::component(body)?);
            // How fast a sprint went is up to the machine.
            Sent::Line(match line.starts_with("[Server: Sprint completed") {
                true => "sprinted".into(),
                false => line,
            })
        }
        _ => return None,
    })
}

const NAMES: [(i32, &str); 6] = [
    (id::UPDATE_TAGS, "update_tags"),
    (id::UPDATE_RECIPES, "update_recipes"),
    (id::RECIPE_BOOK_SETTINGS, "recipe_book_settings"),
    (id::RECIPE_BOOK_ADD, "recipe_book_add"),
    (id::UPDATE_ADVANCEMENTS, "update_advancements"),
    (id::SYSTEM_CHAT, "system_chat"),
];

/// What a step sent, without what the steps before it had yet to send.
fn told(all: Vec<Sent>) -> Vec<Sent> {
    const FAILED: &str = "Reload failed; keeping old data";
    // A tick function can speak while the previous reload is still sending
    // its advancements. Only the command's own reply starts this step.
    let said = |sent: &Sent| matches!(sent, Sent::Line(line) if line != "tick" && !line.starts_with("load "));
    let mut told: Vec<Sent> = all.into_iter().skip_while(|sent| !said(sent)).collect();
    // Glowberry gives the reason too.
    if let Some(at) = told
        .iter()
        .position(|sent| *sent == Sent::Line(FAILED.into()))
    {
        told.truncate(at + 1);
    }
    // A recipe unlocked by something else can turn up at any time.
    let mut last = None;
    told.retain(|sent| {
        let after = last.replace(sent.clone());
        *sent != Sent::Packet("book") || after == Some(Sent::Packet("settings"))
    });
    // One tick can send several lines, and the recording's ticks are longer.
    told.retain(|sent| *sent != Sent::Line("tick".into()));
    told
}

fn show(all: &[Sent]) -> String {
    let all: Vec<_> = all.iter().map(ToString::to_string).collect();
    all.join(" ")
}

struct Player {
    dir: PathBuf,
    open: Option<Replay>,
    failures: Vec<String>,
}

impl Player {
    fn check(&mut self, what: &str, ours: &str, theirs: &str) {
        if ours != theirs && !known(what) {
            self.failures
                .push(format!("{what}\n   ours: {ours}\n theirs: {theirs}"));
        }
    }

    /// Puts a set of packs in the world's folder in place of what is there.
    fn files(&self, stage: &str, world: &Path) {
        let folder = world.join("datapacks");
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        copy(&self.dir.join("packs").join(stage), &folder);
        // Glowberry only takes a filter it can tell leaves generation alone.
        let filtered = folder.join("b_high/pack.mcmeta");
        if let Ok(meta) = std::fs::read_to_string(&filtered) {
            let mut meta: serde_json::Value = serde_json::from_str(&meta).unwrap();
            meta["filter"] = serde_json::json!({"block": [
                {"namespace": "t", "path": "^tags/item/filtered"},
                {"namespace": "minecraft", "path": "^tags/item/hoglin_food"},
                {"namespace": "minecraft", "path": "^tags/item/sheep_food"},
                {"path": "^recipe/filtered"},
            ]});
            std::fs::write(&filtered, meta.to_string()).unwrap();
        }
    }

    fn finish(&mut self) {
        let replay = self.open.as_mut().unwrap();
        let wait = Wait::new("a reload");
        while replay.game.reloads.is_some() || !replay.game.later.is_empty() {
            wait.on_thread();
            replay.tick();
        }
    }
}

/// The lists `level.dat` was left with, without the packs vanilla ships.
fn lists(shown: serde_json::Value) -> String {
    let own = |list: &serde_json::Value| -> Vec<String> {
        let ids = list.as_array().into_iter().flatten();
        let ids = ids.map(|id| id.as_str().unwrap().to_owned());
        ids.filter(|id| id.contains('/') || id == "vanilla")
            .collect()
    };
    format!("{:?} {:?}", own(&shown[0]), own(&shown[1]))
}

fn saved_lists(world: &Path) -> String {
    let level = glowberry_anvil::LevelData::read(world).unwrap().unwrap();
    let (on, off) = level.data_packs().unwrap_or_default();
    lists(serde_json::json!([on, off]))
}

fn replay(mode: &str) {
    let Some(dir) = std::env::var_os("GLOWBERRY_RELOAD_TRACE").map(PathBuf::from) else {
        return;
    };
    if !alone() {
        return;
    }
    let dir = dir.join(mode);
    let trace = std::fs::read_to_string(dir.join(format!("{mode}.tsv"))).unwrap();
    let mut rows = trace.lines().map(|row| row.split('\t').collect::<Vec<_>>());
    let mut rows = rows.by_ref().peekable();
    let mut player = Player {
        dir,
        open: None,
        failures: Vec::new(),
    };
    let new = tempfile::tempdir().unwrap();
    let mut world = Some(new);
    let (mut compared, mut scheduled, mut saved) = (0, false, false);
    let (mut skipping, mut from_console) = (false, false);
    let mut dimension_warning = None;
    let mut joining: Option<Tags> = None;
    let mut menu = Menu::default();
    while let Some(row) = rows.next() {
        if row[0] == "case" {
            skipping = JUDGED_OTHERWISE.contains(&row[1]);
            if matches!(row[1], "dimension" | "dimension_type") {
                dimension_warning = Some(format!("data/t/{}/x.json", row[1]));
            }
        }
        if skipping && row[0] != "files" {
            continue;
        }
        // Vanilla can go on without its own data, and turn on a pack whose
        // files have gone. Glowberry can't.
        if row == ["watch", "datapack disable vanilla"]
            || (mode == "scan" && row == ["files", "none"])
        {
            break;
        }
        let watched = rows.peek().is_some_and(|row| row[0] == "watch");
        let mut spoken = |kind: &str| {
            let mut lines = Vec::new();
            while let Some(row) = rows.next_if(|row| row[0] == kind) {
                let line = super::super::super::replay::component(&hex(row[1]));
                lines.extend(line.as_ref().map(plain));
            }
            timeless(&lines.join(" | "))
        };
        let ours = |tags: Vec<Tag>| timeless(&lines(&tags).join(" | "));
        match row[0] {
            "files" => {
                let at = match (&world, &player.open) {
                    (Some(world), _) => world.path().to_owned(),
                    (None, Some(replay)) => super::world(replay),
                    (None, None) => unreachable!(),
                };
                player.files(row[1], &at);
                // The recorder had the console reload while nobody was on.
                if let Some(replay) = &mut player.open
                    && replay.players.is_empty()
                {
                    console(&mut replay.game, "reload");
                    player.finish();
                }
                continue;
            }
            "start" => {
                let mut replay = Replay::open(world.take().unwrap(), row[1]);
                replay.seen = Some(Vec::new());
                replay.chat_seen = true;
                player.open = Some(replay);
                continue;
            }
            // Those outside a step came with a login.
            "packet" => {
                if row[2] == "update_tags" {
                    joining = Some(read_tags(&player.blob(row[3])));
                }
                continue;
            }
            "joining" | "case" | "log" | "watched" => continue,
            _ => {}
        }
        compared += 1;
        let replay = player.open.as_mut().unwrap();
        match row[0] {
            "join" => {
                replay.tick();
                replay.join(row[1]);
                replay.arrive();
                replay.chat();
                let mut body = bytes::BytesMut::new();
                let packet = &glowberry_protocol::packets::config::UpdateTags;
                glowberry_protocol::packets::Clientbound::write(packet, &mut body);
                let theirs = joining.take().unwrap();
                player.same_tags("joining", &read_tags(&body), &theirs);
            }
            "mine" => {
                use glowberry_protocol::packets::block::{
                    BlockPos, PlayerAction, PlayerActionKind,
                };
                replay.act(play::Serverbound::PlayerAction(PlayerAction {
                    action: PlayerActionKind::StartDestroyBlock,
                    pos: BlockPos::new(4, -60, 0),
                    direction: glowberry_data::property::Direction::Up,
                    sequence: 1,
                }));
                replay.wait(1.6);
            }
            "leave" => replay.leave(row[1]),
            "do" => {
                replay.run(row[1]);
                player.finish();
                let replay = player.open.as_mut().unwrap();
                if let Some(count) = row[1].strip_prefix("tick step ") {
                    for _ in 0..count.parse::<usize>().unwrap() {
                        replay.tick();
                    }
                }
                // Part of the way through an item. Vanilla stood still for the
                // reload that comes next, and Glowberry goes on.
                if row[1].contains("furnace{") {
                    replay.wait(0.5);
                }
                if row[1].starts_with("tp ") {
                    replay.arrive();
                }
            }
            // The next row is the same command, or says what it did.
            "console" if watched => from_console = true,
            "console" => {
                console(&mut replay.game, row[1]);
                player.finish();
                player.open.as_mut().unwrap().wait(1.);
            }
            "command" => {
                scheduled |= row[1].starts_with("schedule function");
                let mut said = ours(replay.run(row[1]));
                // Time for the furnace to finish what it can.
                if row[1].ends_with("cooking_total_time") {
                    replay.wait(10.);
                }
                let mut theirs = spoken("reply");
                if row[1].starts_with("data get block ") {
                    (said, theirs) = (block_data(&said), block_data(&theirs));
                }
                player.check(row[1], &said, &theirs);
            }
            "value" => {
                let (said, outcome) = replay.value(row[1]);
                let theirs = spoken("reply");
                let outcome = outcome.join(",");
                player.check(row[1], &ours(said), &theirs);
                let expected = rows.next().unwrap();
                assert_eq!(expected[0], "outcome");
                player.check(row[1], &outcome, &expected[1..].join(","));
            }
            "complete" => {
                let number = hex(&row[2][..2])[0];
                replay.receive();
                complete(&mut replay.game, 0, number.into(), &format!("/{}", row[1]));
                let what = format!("complete {:?}", row[1]);
                let found = replay.suggestions();
                player.check(&what, &found, row[2]);
            }
            "lists" => {
                if row[1] == "saved" {
                    replay.run("save-all flush");
                    saved = true;
                } else if !saved {
                    // Vanilla also writes the file as it makes a world.
                    continue;
                }
                let found = saved_lists(replay.dir.path());
                let theirs = lists(serde_json::from_str(row[2]).unwrap());
                player.check(&format!("{} lists", row[1]), &found, &theirs);
            }
            "made" => {
                let path = replay.dir.path().join("datapacks").join(row[1]);
                let found = match path.is_dir() {
                    true => "/".to_owned(),
                    false => std::fs::read_to_string(&path).unwrap_or_default(),
                };
                let theirs: String = serde_json::from_str(row[2]).unwrap();
                player.check(row[1], &found, &theirs);
            }
            "act" => {
                replay.receive();
                replay.seen.as_mut().unwrap().clear();
                menu.act(replay, &row[1..]);
                let mut theirs = Vec::new();
                while let Some(row) = rows.next_if(|row| row[0] == "packet") {
                    theirs.push((row[2].to_owned(), player.blob(row[3])));
                }
                // What closing one leaves is in the inventory's own packets, and
                // one recording stopped before the slots of its first take.
                if row[1] == "close" || row[1..] == ["take", "two"] {
                    continue;
                }
                let packets = std::mem::take(player.open.as_mut().unwrap().seen.as_mut().unwrap());
                for (_, packet) in &packets {
                    let mut r = Reader::new(packet);
                    let id = r.varint().unwrap();
                    let body = r.bytes(r.remaining()).unwrap();
                    if let Some((_, name)) = Shown::PACKETS.iter().find(|(known, _)| *known == id) {
                        menu.ours.take(name, body);
                    }
                }
                for (name, body) in &theirs {
                    menu.theirs.take(name, body);
                }
                let (ours, theirs) = (menu.ours.show(), menu.theirs.show());
                player.check(&row[1..].join(" "), &ours, &theirs);
            }
            "watch" => {
                replay.receive();
                replay.seen.as_mut().unwrap().clear();
                for command in &row[1..] {
                    match from_console {
                        true => console(&mut replay.game, command),
                        false => replay.say(0, command, 4),
                    }
                }
                from_console = false;
                player.finish();
                let replay = player.open.as_mut().unwrap();
                replay.wait(if std::mem::take(&mut scheduled) {
                    5.5
                } else {
                    0.5
                });
                while replay.game.pace.sprinting() {
                    replay.tick();
                }
                replay.receive();
                let packets = std::mem::take(replay.seen.as_mut().unwrap());
                let packets = packets.iter().filter(|(name, _)| name == "Alice");
                let found = packets.filter_map(|(_, packet)| {
                    let mut r = Reader::new(packet);
                    let id = r.varint().unwrap();
                    let (_, name) = NAMES.iter().find(|(known, _)| *known == id)?;
                    sent(name, r.bytes(r.remaining()).unwrap())
                });
                let mut found = told(found.collect());
                // Check Glowberry's extra diagnostic, then compare every vanilla packet.
                if let Some(path) = dimension_warning.take() {
                    let at = found
                        .iter()
                        .position(|s| {
                            matches!(s, Sent::Line(line)
                        if line.starts_with("Fix before restarting:") && line.contains(&path))
                        })
                        .expect("warning about the broken dimension file");
                    found.remove(at);
                }
                let mut theirs = Vec::new();
                while let Some(row) = rows.next_if(|row| row[0] == "packet") {
                    theirs.extend(sent(row[2], &player.blob(row[3])));
                }
                let theirs = told(theirs);
                let what = row[1..].join(" then ");
                player.check(&what, &show(&found), &show(&theirs));
                for (found, theirs) in found.iter().zip(&theirs) {
                    if let (Sent::Tags(found), Sent::Tags(theirs)) = (found, theirs) {
                        player.same_tags(&what, found, theirs);
                    }
                }
            }
            _ => panic!("{row:?}"),
        }
    }
    player.open.unwrap().game.shutdown();
    let failures = player.failures;
    assert!(
        failures.is_empty(),
        "{} of {compared} differ:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

impl Player {
    fn blob(&self, digest: &str) -> Vec<u8> {
        std::fs::read(self.dir.join("blobs").join(digest)).unwrap()
    }

    fn same_tags(&mut self, what: &str, ours: &Tags, theirs: &Tags) {
        let names = |tags: &Tags| {
            let tags = tags.iter().flat_map(|(registry, tags)| {
                tags.keys().map(move |tag| format!("{registry} #{tag}"))
            });
            tags.collect::<std::collections::BTreeSet<_>>()
        };
        for name in names(ours).symmetric_difference(&names(theirs)) {
            self.failures.push(format!("{what}: only one has {name}"));
        }
        for (registry, tags) in theirs {
            for (tag, members) in tags {
                let found = ours.get(registry).and_then(|tags| tags.get(tag));
                if found.is_some_and(|found| found != members) {
                    let what = format!("{what}: {registry} #{tag}");
                    self.check(&what, &format!("{found:?}"), &format!("{members:?}"));
                }
            }
        }
    }
}

/// What `/data get block` found, with the keys in order and no time of day.
fn block_data(reply: &str) -> String {
    let Some((_, found)) = reply.split_once("block data: ") else {
        return reply.to_owned();
    };
    let found = super::super::super::probe_tag(&format!("{{v: {found}}}"));
    let mut found = json(found.get("v").unwrap());
    if let Some(serde_json::Value::String(time)) = found.get_mut("text") {
        *time = time.replace(|c: char| c.is_ascii_digit(), "0");
    }
    found.to_string()
}

/// A menu as a client sees it: an item and count per slot.
#[derive(Default)]
struct Shown {
    window: i32,
    slots: BTreeMap<i32, String>,
    carried: String,
}

impl Shown {
    const PACKETS: [(i32, &str); 3] = [
        (id::CONTAINER_SET_CONTENT, "container_set_content"),
        (id::CONTAINER_SET_SLOT, "container_set_slot"),
        (id::SET_CURSOR_ITEM, "set_cursor_item"),
    ];

    fn stack(r: &mut Reader<'_>) -> String {
        let count = r.varint().unwrap();
        if count == 0 {
            return String::new();
        }
        let item = ItemId(r.varint().unwrap() as u16);
        let components = (r.varint().unwrap(), r.varint().unwrap());
        assert_eq!(components, (0, 0), "{} has components", item.name());
        format!("{count} {}", item.name())
    }

    fn take(&mut self, name: &str, body: &[u8]) {
        let mut r = Reader::new(body);
        match name {
            "container_set_content" => {
                self.window = r.varint().unwrap();
                r.varint().unwrap();
                let slots = 0..r.varint().unwrap();
                self.slots = slots.map(|slot| (slot, Self::stack(&mut r))).collect();
                self.carried = Self::stack(&mut r);
            }
            "container_set_slot" => {
                if r.varint().unwrap() == self.window {
                    r.varint().unwrap();
                    let slot = i32::from(r.u16().unwrap());
                    self.slots.insert(slot, Self::stack(&mut r));
                }
            }
            "set_cursor_item" => self.carried = Self::stack(&mut r),
            _ => {}
        }
    }

    fn show(&self) -> String {
        let slots = self.slots.iter().filter(|(_, stack)| !stack.is_empty());
        let slots: Vec<_> = slots
            .map(|(slot, stack)| format!("{slot}: {stack}"))
            .collect();
        format!("{} carrying {:?}", slots.join(", "), self.carried)
    }
}

/// The clicks the recorder made.
#[derive(Default)]
struct Menu {
    ours: Shown,
    theirs: Shown,
}

impl Menu {
    fn act(&mut self, replay: &mut Replay, label: &[&str]) {
        use glowberry_protocol::{
            item::HashedStack,
            packets::inventory::{ContainerClick, ContainerInput},
        };
        replay.settle();
        let menu = |replay: &mut Replay| {
            let index = replay.game.locate(1).unwrap();
            let player = &replay.game.players[index];
            player.open_container.as_ref().map_or(0, |menu| menu.id())
        };
        let click = |replay: &mut Replay, slot: i16, button: i8, input: ContainerInput| {
            let click = ContainerClick {
                container_id: menu(replay),
                state_id: -1,
                slot,
                button,
                input,
                changed_slots: Default::default(),
                carried_item: HashedStack::from_stack(&ItemStack::EMPTY).unwrap(),
            };
            replay.act(play::Serverbound::ContainerClick(click));
        };
        // Where it is, the slots it is filled in, its result and the hotbar.
        let (x, slots, result, hotbar): (i32, &[i16], i16, i16) = match label {
            [_, "crafting", ..] => (-2, &[1], 0, 37),
            [_, "cutter", ..] => (-1, &[0], 1, 29),
            [_, "smithing", ..] => (0, &[1, 0, 2], 3, 31),
            _ => (0, &[1], 0, 36),
        };
        let pickup = ContainerInput::Pickup;
        match label[0] {
            "place" | "touch" => {
                click(replay, hotbar, 0, pickup);
                click(replay, 1, 1, pickup);
            }
            "wait" => {}
            "open" => {
                let pos = glowberry_protocol::packets::block::BlockPos::new(x, -60, 2);
                let index = replay.game.locate(1).unwrap();
                replay.game.open_menu(index, pos);
                replay.wait(0.5);
                for (from, &slot) in (hotbar..).zip(slots) {
                    click(replay, from, 0, pickup);
                    click(replay, slot, 1, pickup);
                    click(replay, from, 0, pickup);
                }
                if label[1] == "cutter" {
                    let container_id = menu(replay);
                    replay.act(play::Serverbound::ContainerButtonClick {
                        container_id,
                        button: 0,
                    });
                }
            }
            "take" => click(replay, result, 0, ContainerInput::QuickMove),
            "again" => {
                click(replay, hotbar, 0, pickup);
                click(replay, slots[0], 0, pickup);
                click(replay, hotbar, 0, pickup);
            }
            "close" => {
                let id = menu(replay);
                replay.act(play::Serverbound::ContainerClose(id));
            }
            other => panic!("{other}"),
        }
        replay.wait(0.5);
        replay.receive();
    }
}

/// A reply without the time it names.
fn timeless(line: &str) -> String {
    line.split(" at gametime ").next().unwrap().to_owned()
}

macro_rules! modes {
    ($($test:ident: $mode:literal,)*) => {$(
        #[test]
        fn $test() {
            replay($mode);
        }
    )*};
}

modes! {
    support_updates_match_vanilla: "support",
    block_and_fluid_tags_match_vanilla: "blocks",
    pack_tags_match_vanilla: "tags",
    reloads_match_vanilla: "reload",
    broken_packs_match_vanilla: "broken",
    datapack_commands_match_vanilla: "packs",
    new_packs_are_found_as_vanilla_finds_them: "found",
    logins_across_a_reload_match_vanilla: "joins",
    menus_open_over_a_reload_match_vanilla: "menus",
    only_a_listing_or_a_reload_sees_new_packs: "scan",
}

/// Each restart gets a fresh process, including the data image. The save
/// fixture checks what survives while the pack is absent.
#[test]
fn registry_restarts() {
    use glowberry_data::{DamageKind, SyncedRegistry};
    const STAGE: &str = "GLOWBERRY_REGISTRY_STAGE";
    let Some(dir) = std::env::var_os("GLOWBERRY_REGISTRY_TRACE") else {
        return;
    };
    let folder = PathBuf::from(dir).join("restarts");
    let trace = std::fs::read_to_string(folder.join("restarts.tsv")).unwrap();
    let Ok(start) = std::env::var(STAGE) else {
        for name in [
            "stock",
            "restart with it",
            "restart without it",
            "restart with it back",
        ] {
            crate::packs::tests::child(STAGE, name);
        }
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let packs = dir.path().join("datapacks");
    let install = || copy(&folder.join("packs/full"), &packs);
    let change = || {
        let path = "p/data/t/damage_type/zap.json";
        copy(&folder.join("packs/late").join(path), &packs.join(path));
    };
    let enabled = start.starts_with("restart with ");
    if enabled {
        install();
    }
    if start.ends_with("back") {
        change();
    }
    let mut replay = Replay::open(dir, CONFIG);
    replay.join("Alice");
    replay.arrive();
    replay.tick();
    replay.chat();
    if start == "restart without it" {
        install();
        change();
        run(&mut replay, "datapack list available");
    }
    let mut active = false;
    let mut checked = 0;
    for line in trace.lines() {
        let fields: Vec<_> = line.split('\t').collect();
        match fields[..] {
            ["stage", name] if name == start => active = true,
            _ if !active => continue,
            ["stage", "reload with a new pack"] => install(),
            ["stage", "reload with a changed file"] => change(),
            ["stage", name] if name.starts_with("restart") => break,
            ["opened", "True"] => checked += 1,
            ["asked", cmd, reply]
                if cmd == "reload"
                    || cmd.starts_with("datapack enable")
                    || cmd.starts_with("datapack disable") =>
            {
                let said = run(&mut replay, cmd).join(" ");
                assert!(said.contains("Restart the server"), "{start} {cmd}: {said}");
                let list = run(&mut replay, "datapack list enabled").join(" ");
                assert_eq!(
                    list.contains("file/p"),
                    enabled && !cmd.starts_with("datapack disable"),
                    "{cmd}: {reply} {list}"
                );
                checked += 1;
            }
            ["asked", cmd, reply] => {
                let (registry, id) = if cmd.starts_with("damage Alice ") {
                    ("damage_type", cmd.split_whitespace().last().unwrap())
                } else if let Some(id) = cmd.strip_prefix("enchant Alice ") {
                    ("enchantment", id)
                } else if cmd.contains("instrument=\"t:kazoo\"") {
                    ("instrument", "t:kazoo")
                } else {
                    continue;
                };
                let reg = SyncedRegistry::get(&format!("minecraft:{registry}")).unwrap();
                let missing = reply.contains("argument.resource.not_found")
                    || reply.contains("arguments.item.component.malformed");
                assert_eq!(reg.id_of(id).is_none(), missing, "{start} {cmd}");
                checked += 1;
            }
            _ => {}
        }
    }
    assert!(active && checked > 0);
    assert_eq!(
        DamageKind::named("t:zap").map(|d| d.exhaustion()),
        enabled.then_some(if start.ends_with("back") { 9. } else { 0.5 })
    );
}
