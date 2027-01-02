//! Command registration, parsing and completion. The dispatcher stores one
//! graph for the server. Only the visible nodes are sent to each client.

mod admin;
mod advancement;
mod arguments;
mod attribute;
mod biomes;
mod border;
mod chain;
mod client;
mod compute;
mod damage;
pub(super) mod data;
pub(super) mod datapacks;
mod definitions;
pub(super) mod diagnostics;
mod edit;
mod effects;
mod enchant;
#[cfg(test)]
mod entity_replay;
#[cfg(test)]
mod entity_tests;
mod experience;
mod feedback;
mod filters;
mod forceload;
pub(super) mod functions;
mod item_test;
mod items;
pub(super) mod later;
mod locate;
mod loot;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod management;
mod names;
pub(super) mod path;
pub(super) mod place;
pub(super) mod profiles;
mod random;
mod recipe;
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(super) mod remote;
#[cfg(test)]
mod replay;
mod ride;
mod rotate;
mod run;
pub(super) mod scoreboard;
pub(super) mod slots;
pub(super) mod snbt;
mod spread;
mod stopwatch;
pub(super) mod structures;
mod summon;
pub(super) mod swing;
mod tags;
mod teleport;
pub(super) mod tick;
mod vanilla;
mod version;
pub(super) mod voice;
mod world;
mod writing;
pub(super) use arguments::Origin;
pub(crate) use arguments::{json_to_nbt, normalise_id};
pub(super) use place::draw;
pub(super) use vanilla::change_game_mode;
pub(crate) use writing::tidy_text;
pub(super) use writing::{decorate, hash_order, nbt_words, resolve_book, resolve_words};

use std::{borrow::Cow, rc::Rc, sync::Arc};

#[cfg(test)]
use glowberry_data::BlockState;
use glowberry_data::definitions::Kind;
use glowberry_protocol::{
    Text, encode,
    item::ItemStack,
    packets::commands::{
        CommandArgument, CommandNode, CommandSuggestions, DeclareCommands, NodeKind, Suggestion,
        SuggestionProvider,
    },
    text::TranslationArg,
};
use uuid::Uuid;

use super::{ConnId, Game, Player, play, tables};
use crate::{Shared, world::Dimension};

#[cfg(feature = "plugins")]
pub(super) use teleport::teleport_location_response;
pub(super) use teleport::valid_teleport_position;

use arguments::{BlockPredicate, Coordinates, Cursor, SELECTORS, Selector};
pub(super) use names::{entity_display_name, item_display_name};

pub(super) fn saved_compound(snbt: &str) -> Option<glowberry_nbt::Compound> {
    let mut reader = Cursor::new(snbt, 0);
    let value = snbt::parse_compound(&mut reader).ok()?;
    reader.rest().trim().is_empty().then_some(value)
}

/// An NBT path with nothing after it.
pub(super) fn whole_path(text: &str) -> Option<std::rc::Rc<path::Path>> {
    let mut reader = Cursor::new(text, 0);
    let path = path::Path::parse(&mut reader).ok()?;
    reader.rest().is_empty().then_some(path)
}

#[cfg(test)]
pub(super) fn probe_item(input: &str) -> glowberry_protocol::item::ItemStack {
    arguments::parse_item_stack(&mut Cursor::new(input, 0))
        .unwrap_or_else(|e| panic!("{} in {input}", e.key))
}

#[cfg(test)]
pub(super) fn probe_tag(snbt: &str) -> glowberry_nbt::Compound {
    snbt::parse_compound(&mut Cursor::new(snbt, 0))
        .unwrap_or_else(|e| panic!("{} in {snbt}", e.key))
}

#[cfg(test)]
pub(super) fn probe_block(text: &str) -> BlockState {
    arguments::parse_block_state(&mut Cursor::new(text, 0))
        .unwrap_or_else(|e| panic!("{} in {text}", e.key))
        .state
}

#[cfg(test)]
pub(super) fn probe_stack(text: &str) -> glowberry_protocol::item::ItemStack {
    // The count is an argument of its own.
    let (item, count) = text
        .rsplit_once(' ')
        .and_then(|(item, count)| Some((item, count.parse().ok()?)))
        .unwrap_or((text, 1));
    arguments::parse_item_stack(&mut Cursor::new(item, 0))
        .unwrap_or_else(|e| panic!("{} in {text}", e.key))
        .with_count(count)
}

/// Runs a line as the console and gives what each branch of it came to.
#[cfg(test)]
pub(super) fn probe_run(game: &mut Game, line: &str) -> Vec<Option<i32>> {
    let parsed = game.commands.dispatcher.parse(line, 0, 4);
    let Some(execute) = parsed.execute.filter(|_| parsed.cursor == line.len()) else {
        return Vec::new();
    };
    let mut results = Vec::new();
    run::line(
        game,
        Sender::Console,
        line,
        &parsed.context,
        execute,
        |result| results.push(result),
    );
    results
}

/// Who a selector finds from `pos` as `actor`, by name or entity id, or the key
/// and arguments of what is wrong with it.
#[cfg(test)]
pub(super) fn probe_select(
    game: &Game,
    actor: Option<i32>,
    pos: [f64; 3],
    selector: &str,
) -> Result<Vec<Result<String, i32>>, String> {
    let mut reader = arguments::Cursor::new(selector, 0);
    let found = arguments::Selector::parse(&mut reader, true, false, false)
        .map_err(|error| {
            let args = error.args.iter().map(|arg| match arg {
                TranslationArg::String(text) => text.to_string(),
                other => format!("{other:?}"),
            });
            format!("{} [{}]", error.key, args.collect::<Vec<_>>().join(", "))
        })?
        .select_entities(game, Origin::Branch(pos, actor));
    assert_eq!(reader.rest(), "", "{selector}");
    let named = found.into_iter().map(|target| match target {
        arguments::Target::Player(conn) => {
            let player = game.all_players().find(|player| player.conn == conn);
            Ok(player.unwrap().name.clone())
        }
        arguments::Target::Entity(_, slot) => Err(game.entities.identity(slot).0),
    });
    Ok(named.collect())
}

/// The console has no player identity. Command blocks and carts are branches.
#[derive(Clone, Copy)]
pub(super) enum Sender {
    Player(usize),
    Branch(chain::Source),
    Console,
}

impl From<usize> for Sender {
    fn from(index: usize) -> Self {
        Self::Player(index)
    }
}

impl Sender {
    fn player(self) -> Result<usize, CommandError> {
        match self {
            Self::Player(i) => Ok(i),
            Self::Branch(branch) if let Some(i) = branch.player => Ok(i),
            _ => Err(CommandError::new("permissions.requires.player")),
        }
    }

    fn origin(self, game: &Game) -> Origin<'_> {
        match self {
            Self::Branch(branch) => Origin::Branch(branch.pos, branch.actor),
            Self::Player(i) => Origin::Player(&game.players[i]),
            Self::Console => Origin::Position(game.world.spawn().pos.map(f64::from)),
        }
    }

    /// The same sender by its ids. A command that moves or removes players
    /// renumbers their slots.
    fn pinned(self, game: &Game) -> Self {
        Self::Branch(chain::Source::new(game, self))
    }

    fn conn(self, game: &Game) -> Option<ConnId> {
        if let Self::Branch(branch) = self {
            return branch.reply;
        }
        self.player().ok().map(|i| game.players[i].conn)
    }

    fn name(self, game: &Game) -> Text {
        if let Self::Branch(branch) = self
            && let Some(actor) = branch.actor
        {
            for (_, players, pool) in game.entity_sets() {
                if let Some(player) = players.iter().find(|p| p.entity_id == actor) {
                    return display_name(game.world.board(), player);
                }
                if let Some(slot) = pool.by_id(actor) {
                    return entity_display_name(game.world.board(), pool, slot);
                }
            }
        }
        if let Self::Branch(chain::Source { post: true, .. }) = self
            && let Some(voice) = &game.voice
        {
            return voice.name().clone();
        }
        self.player().map_or_else(
            |_| Text::plain(remote::console_name(game)),
            |i| display_name(game.world.board(), &game.players[i]),
        )
    }

    fn reply(self, game: &Game, text: Text) {
        match self {
            Self::Branch(branch) => branch.reply(game, text),
            Self::Player(i) => system(&game.players[i], text),
            Self::Console => remote::console_reply(game, &text),
        }
    }

    /// Whether anybody is told what a command did.
    fn is_heard(self) -> bool {
        !matches!(self, Self::Branch(branch) if branch.silent)
    }

    /// Says why a command failed.
    fn complain(self, game: &Game, text: Text) {
        match self {
            Self::Branch(branch) => branch.complain(game, text),
            _ => self.reply(game, text),
        }
    }

    fn location(self, game: &Game) -> ([f64; 3], f32, f32) {
        match self {
            Self::Branch(branch) => (branch.pos, branch.rot[0], branch.rot[1]),
            Self::Player(i) => {
                let player = &game.players[i];
                (player.position, player.yaw, player.pitch)
            }
            Self::Console => (self.origin(game).position(), 0., 0.),
        }
    }
}

type NativeExecute = fn(&mut Game, Sender, &Context<'_>) -> Result<i32, CommandError>;

#[derive(Clone, Copy)]
enum Execute {
    Native(NativeExecute),
    Condition,
    /// `/function`
    Function,
    /// `/return` with a value or `fail`
    Return,
    #[cfg(feature = "plugins")]
    Plugin {
        slot: usize,
        handler: i32,
    },
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    Guest,
}
type Suggest = fn(&Game, usize, &str) -> Vec<Suggestion>;
type NodeId = usize;
/// The node every command hangs off, for a redirect that starts over.
const ROOT: NodeId = 0;

#[derive(Clone)]
struct CommandError {
    exception: Option<&'static str>,
    key: &'static str,
    args: Vec<TranslationArg>,
    cursor: Option<usize>,
}

impl CommandError {
    fn exception(message: &'static str) -> Self {
        Self {
            exception: Some(message),
            ..Self::new("command.failed")
        }
    }

    fn new(key: &'static str) -> Self {
        Self::with_args(key, [], None)
    }

    fn at(key: &'static str, cursor: usize) -> Self {
        Self::with_args(key, [], Some(cursor))
    }

    fn with_args(
        key: &'static str,
        args: impl Into<Vec<TranslationArg>>,
        cursor: Option<usize>,
    ) -> Self {
        Self {
            exception: None,
            key,
            args: args.into(),
            cursor,
        }
    }

    /// The message on one line of English, as in a log.
    fn explain(self, input: &str) -> String {
        let message = names::plain(&Text::translate(self.key, self.args));
        let Some(cursor) = self.cursor else {
            return message;
        };
        let before = &input[..cursor];
        let start = tail(before);
        let dots = if start > 0 { "..." } else { "" };
        format!(
            "{message} at position {}: {dots}{}<--[HERE]",
            before.encode_utf16().count(),
            &before[start..]
        )
    }

    fn send(self, game: &Game, source: Sender, input: &str) {
        let mut message = Text::translate(self.key, self.args);
        if let Some(detail) = self.exception {
            message = message.hover_text(Text::plain(detail));
        }
        source.complain(game, Text::default().color("red").append(message));
        if let Some(cursor) = self.cursor {
            let before = &input[..cursor];
            let start = tail(before);
            let mut context = Text::default()
                .color("gray")
                .suggest_command(format!("/{input}"));
            if start > 0 {
                context = context.append(Text::plain("..."));
            }
            if start < cursor {
                context = context.append(Text::plain(before[start..].to_owned()));
            }
            if cursor < input.len() {
                context = context.append(
                    Text::plain(input[cursor..].to_owned())
                        .color("red")
                        .underlined(),
                );
            }
            context = context.append(
                Text::translate("command.context.here", [])
                    .color("red")
                    .italic(),
            );
            source.complain(game, Text::default().color("red").append(context));
        }
    }
}

/// Where the last ten characters start. Java counts UTF-16 units. Keep code
/// points intact at the boundary.
fn tail(text: &str) -> usize {
    let mut units = 0;
    text.char_indices()
        .rev()
        .find_map(|(index, ch)| {
            units += ch.len_utf16();
            (units > 10).then_some(index + ch.len_utf8())
        })
        .unwrap_or(0)
}

pub(super) struct Commands {
    /// Shared with the thread that checks a reload's functions.
    dispatcher: Arc<Dispatcher>,
    #[cfg(feature = "plugins")]
    native_nodes: usize,
    guest_roots: Vec<NodeId>,
}

impl Commands {
    pub(super) fn load(has_feature: impl Fn(&str) -> bool) -> Self {
        let mut dispatcher = Dispatcher::new();
        vanilla::register(&mut dispatcher, &has_feature);
        loot::register(&mut dispatcher);
        items::register(&mut dispatcher);
        attribute::register(&mut dispatcher);
        damage::register(&mut dispatcher);
        ride::register(&mut dispatcher);
        rotate::register(&mut dispatcher);
        enchant::register(&mut dispatcher);
        swing::register(&mut dispatcher);
        compute::register(&mut dispatcher);
        // The vanilla dispatcher offers its root words even to players who
        // cannot enter those branches. Extensions keep their own permissions.
        for i in 0..dispatcher.nodes[ROOT].children.len() {
            let root = dispatcher.nodes[ROOT].children[i];
            dispatcher.nodes[root].hints = Hints::PublicRoot;
        }
        #[cfg(feature = "plugins")]
        if !crate::host::embedded() {
            dispatcher.register(Builder::literal("glowberry").requires(4).then(
                Builder::literal("reload").then(
                    Builder::argument("plugin", CommandArgument::Word).executes(reload_plugin),
                ),
            ));
        }
        Self::from_dispatcher(dispatcher)
    }

    fn from_dispatcher(dispatcher: Dispatcher) -> Self {
        Self {
            #[cfg(feature = "plugins")]
            native_nodes: dispatcher.nodes.len(),
            dispatcher: Arc::new(dispatcher),
            guest_roots: Vec::new(),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn register_guest_tree(&mut self, tree_json: &str) -> Result<(), String> {
        #[derive(serde::Deserialize)]
        struct GuestTree {
            nodes: Vec<GuestNode>,
        }
        #[derive(serde::Deserialize)]
        struct GuestNode {
            kind: String,
            name: String,
            #[serde(default)]
            arg_type: String,
            #[serde(default)]
            min: Option<i32>,
            #[serde(default)]
            max: Option<i32>,
            #[serde(default)]
            executable: bool,
            #[serde(default)]
            perm_level: u8,
            #[serde(default)]
            ask_server: bool,
            #[serde(default)]
            children: Vec<usize>,
        }

        // The wire format here is a tree, with one parent per node. Taking each
        // node once also rejects cycles and repeated edges before expanding them.
        fn build_subtree(
            nodes: &mut [Option<GuestNode>],
            idx: usize,
            depth: u8,
        ) -> Result<Builder, String> {
            if depth > 16 {
                return Err("guest command exceeds 16 levels".into());
            }
            let node = nodes
                .get_mut(idx)
                .and_then(Option::take)
                .ok_or_else(|| format!("missing or repeated command node {idx}"))?;
            if node.name.is_empty() || node.perm_level > 4 {
                return Err(format!("invalid command node {idx}"));
            }
            let kind = match node.kind.as_str() {
                "literal" => NodeKind::Literal(Cow::Owned(node.name)),
                "argument" if depth > 0 => {
                    let arg = match node.arg_type.as_str() {
                        "player" => CommandArgument::Entity {
                            single: true,
                            players_only: true,
                        },
                        "integer" => CommandArgument::Integer {
                            min: node.min,
                            max: node.max,
                        },
                        "greedy_string" => CommandArgument::GreedyString,
                        "quotable_string" => CommandArgument::QuotedString,
                        "word" => CommandArgument::Word,
                        other => return Err(format!("unsupported command argument {other}")),
                    };
                    NodeKind::Argument(Cow::Owned(node.name), arg)
                }
                _ => return Err(format!("invalid kind at command node {idx}")),
            };
            let mut builder = Builder::new(kind).requires(node.perm_level);
            if node.executable {
                builder.node.execute = Some(Execute::Guest);
            }
            builder.node.guest_suggest = node.ask_server;
            for child in node.children {
                builder = builder.then(build_subtree(nodes, child, depth + 1)?);
            }
            Ok(builder)
        }

        let tree: GuestTree = serde_json::from_str(tree_json).map_err(|e| e.to_string())?;
        let mut nodes: Vec<_> = tree.nodes.into_iter().map(Some).collect();
        let root = nodes
            .first_mut()
            .and_then(Option::take)
            .filter(|node| node.kind == "root")
            .ok_or("missing command root")?;
        for index in root.children {
            let builder = build_subtree(&mut nodes, index, 0)?;
            let NodeKind::Literal(name) = &builder.node.kind else {
                return Err("expected a command literal".into());
            };
            if self.dispatcher.nodes[0].children.iter().any(|&id| {
                matches!(&self.dispatcher.nodes[id].kind, NodeKind::Literal(existing) if existing == name)
            }) {
                return Err(format!("command /{name} is already registered"));
            }
            let dispatcher = Arc::make_mut(&mut self.dispatcher);
            self.guest_roots.push(dispatcher.register(builder));
        }
        // Reloading a plugin replaces just the commands registered after these.
        #[cfg(feature = "plugins")]
        {
            self.native_nodes = self.dispatcher.nodes.len();
        }
        Ok(())
    }

    fn is_guest_command(&self, input: &str, level: u8) -> bool {
        let trimmed = input.strip_prefix('/').unwrap_or(input);
        let root = trimmed.split_whitespace().next().unwrap_or_default();
        self.guest_roots.iter().any(|&id| {
            self.dispatcher.allowed(id, level)
                && matches!(&self.dispatcher.nodes[id].kind, NodeKind::Literal(name) if name == root)
        })
    }

    #[cfg(feature = "plugins")]
    pub(super) fn register_plugins(
        &mut self,
        commands: impl Iterator<Item = (usize, String, u8, i32)>,
    ) {
        let dispatcher = Arc::make_mut(&mut self.dispatcher);
        dispatcher.nodes.truncate(self.native_nodes);
        dispatcher.nodes[0]
            .children
            .retain(|&node| node < self.native_nodes);
        for (slot, name, level, handler) in commands {
            if dispatcher.nodes[0].children.iter().any(|&node| {
                matches!(&dispatcher.nodes[node].kind, NodeKind::Literal(existing) if *existing == name)
            }) {
                continue;
            }
            let mut builder = Builder::new(NodeKind::Literal(name.into())).requires(level);
            builder.node.execute = Some(Execute::Plugin { slot, handler });
            dispatcher.register(builder);
        }
    }

    pub(super) fn permission(&self, shared: &Shared, uuid: Uuid) -> u8 {
        shared
            .admin
            .read()
            .expect("admin lock poisoned")
            .permission(uuid)
    }

    pub(super) fn send_tree(&self, shared: &Shared, player: &Player) {
        let level = self.permission(shared, player.uuid);
        player.send(&play::EntityEvent {
            entity_id: player.entity_id,
            event: 24 + level,
        });
        let nodes = self.dispatcher.visible_nodes(level);
        player.send(&DeclareCommands {
            nodes: &nodes,
            root: 0,
        });
    }
}

pub(super) fn signable<'a>(
    game: &Game,
    source: usize,
    input: &'a str,
) -> Option<(&'static str, &'a str)> {
    let level = game
        .commands
        .permission(&game.shared, game.players[source].uuid);
    game.commands
        .dispatcher
        .parse(input, 0, level)
        .context
        .args
        .into_iter()
        .find_map(|(name, arg)| match arg {
            Argument::Message(m) => Some((name, m.raw)),
            _ => None,
        })
}

pub(super) fn execute(game: &mut Game, source: usize, input: &str) {
    let level = game
        .commands
        .permission(&game.shared, game.players[source].uuid);
    if game.guest.is_some() && game.commands.is_guest_command(input, level) {
        game.guest_execute_command(source, level, input);
        return;
    }
    dispatch(game, source.into(), input, level);
}

/// Saved text as a player reads it.
#[cfg(test)]
pub(super) fn plain(tag: &glowberry_nbt::Tag) -> String {
    names::plain(&Text::from_nbt(tag.clone()))
}

/// The permission belongs to the trusted sign, even for an operator clicking
/// it. Nothing is said about how the command went.
pub(super) fn sign_command(
    game: &mut Game,
    source: usize,
    pos: glowberry_protocol::packets::block::BlockPos,
    input: &str,
) {
    let pos = [pos.x, pos.y, pos.z].map(|n| f64::from(n) + 0.5);
    let sign = chain::Source::at_sign(game, source, pos);
    let input = input.strip_prefix('/').unwrap_or(input);
    dispatch(game, Sender::Branch(sign), input, 2);
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn console(game: &mut Game, line: &str) {
    let input = line.trim();
    if input.is_empty() {
        return;
    }
    game.note_command();
    game.enter(game.world.spawn_dimension());
    dispatch(
        game,
        Sender::Console,
        input.strip_prefix('/').unwrap_or(input),
        4,
    );
    game.enter(Dimension::Overworld);
}

fn dispatch(game: &mut Game, source: Sender, input: &str, level: u8) {
    let parsed = game.commands.dispatcher.parse(input, 0, level);
    #[cfg(not(target_arch = "wasm32"))]
    if !matches!(source, Sender::Branch(_))
        && parsed.cursor == input.len()
        && matches!(parsed.execute, Some(Execute::Native(_)))
        && profiles::defer(game, source, input, &parsed.context)
    {
        return;
    }
    if parsed.cursor == input.len()
        && let Some(execute) = parsed.execute
        && (parsed.context.next.is_some()
            || matches!(
                execute,
                Execute::Condition | Execute::Function | Execute::Return
            ))
    {
        run::line(game, source, input, &parsed.context, execute, |_| {});
        return;
    }
    let result = match parsed.execute {
        Some(Execute::Native(run)) if parsed.cursor == input.len() => {
            // Taken now, since the command can renumber players.
            let sender = chain::Source::new(game, source);
            let result = run(game, source, &parsed.context);
            later::queue(game, sender, &parsed.context, input);
            result.map(|_| ())
        }
        #[cfg(feature = "plugins")]
        Some(Execute::Plugin { slot, handler }) if parsed.cursor == input.len() => source
            .player()
            .map(|i| game.plugin_command(i, slot, handler)),
        // Direct guest commands have already gone to the guest dispatcher.
        Some(Execute::Guest) => Err(CommandError::new(
            "Fabric commands cannot run through execute",
        )),
        _ => Err(parsed.error(input)),
    };
    if let Err(error) = result {
        error.send(game, source, input);
    }
    functions::run_rewards(game);
}

#[cfg(feature = "plugins")]
fn reload_plugin(
    game: &mut Game,
    source: Sender,
    context: &Context<'_>,
) -> Result<i32, CommandError> {
    let Some(Argument::String(name)) = context.get("plugin") else {
        unreachable!("the parser requires a plugin name");
    };
    game.reload_plugin(source.player()?, name);
    Ok(1)
}

pub(super) fn complete(game: &mut Game, source: usize, id: i32, input: &str) {
    let level = game
        .commands
        .permission(&game.shared, game.players[source].uuid);
    if game.guest.is_some() && game.commands.is_guest_command(input, level) {
        game.guest_complete_command(source, level, id, input);
        return;
    }
    let start = usize::from(input.starts_with('/'));
    let dispatcher = &game.commands.dispatcher;
    let parsed = dispatcher.parse(input, start, level);
    let (node, mut start) = parsed.completion;
    let prefix = &input[start..];
    let lowercase = prefix.to_ascii_lowercase();
    let mut suggestions = Vec::new();
    let mut templates = false;
    for &child in &dispatcher.nodes[node].children {
        if !dispatcher.allowed(child, level)
            && !(node == ROOT && matches!(dispatcher.nodes[child].hints, Hints::PublicRoot))
        {
            continue;
        }
        let child = &dispatcher.nodes[child];
        if let Hints::Context(suggest) = child.hints {
            suggest(&parsed.context, &lowercase, &mut suggestions);
            continue;
        }
        if let Hints::Fixed(words) = child.hints {
            let words = words.iter().filter(|word| word.starts_with(&lowercase));
            suggestions.extend(words.map(|word| suggestion(word)));
            continue;
        }
        templates |= matches!(child.hints, Hints::Templates);
        match &child.kind {
            NodeKind::Literal(name) if name.starts_with(&lowercase) => {
                suggestions.push(suggestion(name));
            }
            NodeKind::Argument(
                _,
                kind @ (CommandArgument::ItemSlot | CommandArgument::SlotSource),
            ) => {
                slots::suggest(
                    &lowercase,
                    matches!(kind, CommandArgument::SlotSource),
                    &mut suggestions,
                );
            }
            NodeKind::Argument(_, CommandArgument::HexColor) => {
                let typed = prefix.to_ascii_uppercase();
                suggestions.extend(
                    ["F00", "FF0000"]
                        .into_iter()
                        .filter(|name| name.starts_with(&typed))
                        .map(suggestion),
                );
            }
            NodeKind::Argument(
                _,
                CommandArgument::NbtTag | CommandArgument::Component | CommandArgument::Style,
            ) if prefix.starts_with(|ch: char| ch.is_ascii_alphabetic())
                && arguments::Cursor::new(prefix, 0).word() == prefix =>
            {
                start = input.len();
                suggestions.push(suggestion("("));
            }
            NodeKind::Argument(
                _,
                CommandArgument::Entity { .. } | CommandArgument::ScoreHolder { .. },
            ) if level >= 2 && prefix.starts_with('@') && prefix.contains('[') => {
                start =
                    parsed.completion.1 + arguments::suggest_selector(&lowercase, &mut suggestions);
            }
            NodeKind::Argument(
                _,
                CommandArgument::Entity { .. } | CommandArgument::GameProfile,
            ) if child.suggest.is_none() => {
                suggestions.extend(suggest_entities(game, source, prefix));
            }
            NodeKind::Argument(_, CommandArgument::GameMode) => {
                suggestions.extend(
                    play::GameMode::ALL
                        .into_iter()
                        .map(play::GameMode::name)
                        .filter(|name| name.starts_with(&lowercase))
                        .map(suggestion),
                );
            }
            NodeKind::Argument(
                _,
                kind @ (CommandArgument::ItemStack | CommandArgument::ItemPredicate),
            ) => {
                start = parsed.completion.1
                    + arguments::suggest_item(
                        &lowercase,
                        matches!(kind, CommandArgument::ItemPredicate),
                        &mut suggestions,
                    );
            }
            NodeKind::Argument(_, CommandArgument::ResourceId)
                if matches!(child.hints, Hints::Sounds) =>
            {
                arguments::suggest_registry("minecraft:sound_event", &lowercase, &mut suggestions);
            }
            NodeKind::Argument(_, CommandArgument::Bool) => {
                suggestions.extend(
                    ["true", "false"]
                        .into_iter()
                        .filter(|name| name.starts_with(&lowercase))
                        .map(suggestion),
                );
            }
            NodeKind::Argument(_, CommandArgument::Heightmap) => {
                suggestions.extend(
                    crate::world::chunk::HEIGHTMAPS
                        .iter()
                        .map(|(key, _)| key.to_ascii_lowercase())
                        .filter(|key| key.starts_with(&lowercase))
                        .map(|key| suggestion(&key)),
                );
            }
            NodeKind::Argument(_, CommandArgument::Time { .. })
                if prefix.parse().is_ok_and(f32::is_finite) =>
            {
                start = input.len();
                suggestions.extend(["d", "s", "t"].map(suggestion));
            }
            NodeKind::Argument(_, CommandArgument::Dimension) => {
                suggestions.extend(
                    Dimension::registered()
                        .iter()
                        .map(|d| d.id())
                        .filter(|key| {
                            key.starts_with(&lowercase)
                                || key
                                    .strip_prefix("minecraft:")
                                    .is_some_and(|p| p.starts_with(&lowercase))
                        })
                        .map(suggestion),
                );
            }
            NodeKind::Argument(_, CommandArgument::ResourceOrTag(registry)) => {
                locate::suggest(registry, &lowercase, &mut suggestions);
            }
            NodeKind::Argument(
                _,
                CommandArgument::Resource(
                    registry @ (biomes::REGISTRY | place::POOLS | locate::STRUCTURES),
                ),
            ) => locate::suggest_ids(registry, &lowercase, &mut suggestions),
            NodeKind::Argument(_, CommandArgument::Feature) => {
                locate::suggest_ids(place::FEATURES, &lowercase, &mut suggestions);
            }
            NodeKind::Argument(_, CommandArgument::TemplateRotation) => {
                let names = place::ROTATIONS.iter().map(|&(name, _)| name);
                suggestions.extend(names.filter(|n| n.starts_with(&lowercase)).map(suggestion));
            }
            NodeKind::Argument(_, CommandArgument::TemplateMirror) => {
                let names = place::MIRRORS.iter().map(|&(name, _)| name);
                suggestions.extend(names.filter(|n| n.starts_with(&lowercase)).map(suggestion));
            }
            // The words still to come, after those already there.
            NodeKind::Argument(_, CommandArgument::BlockPos)
                if prefix.is_empty() || prefix.ends_with(' ') =>
            {
                let typed = prefix.split_whitespace().count();
                let left = (1..=3 - typed.min(3)).map(|n| vec!["~"; n].join(" "));
                suggestions.extend(left.map(|rest| suggestion(&format!("{prefix}{rest}"))));
            }
            NodeKind::Argument(
                _,
                kind @ (CommandArgument::BlockState | CommandArgument::BlockPredicate),
            ) => {
                let tags = matches!(kind, CommandArgument::BlockPredicate);
                start = parsed.completion.1
                    + arguments::suggest_block(&lowercase, tags, &mut suggestions);
            }
            NodeKind::Argument(_, CommandArgument::ColumnPos | CommandArgument::Vec2)
                if prefix.is_empty() =>
            {
                suggestions.extend(["~", "~ ~"].map(suggestion));
            }
            NodeKind::Argument(_, CommandArgument::Vec3 { .. }) if prefix.is_empty() => {
                suggestions.extend(["~", "~ ~", "~ ~ ~"].map(suggestion));
            }
            NodeKind::Argument(_, CommandArgument::SwingAnimation) => {
                suggestions.extend(
                    swing::ANIMATIONS
                        .into_iter()
                        .filter(|name| name.starts_with(&lowercase))
                        .map(suggestion),
                );
            }
            NodeKind::Argument(_, CommandArgument::EntityAnchor) => {
                suggestions.extend(
                    ["eyes", "feet"]
                        .into_iter()
                        .filter(|name| name.starts_with(&lowercase))
                        .map(suggestion),
                );
            }
            NodeKind::Argument(_, CommandArgument::Resource("minecraft:world_clock")) => {
                suggestions.extend(
                    glowberry_data::world_clocks()
                        .iter()
                        .copied()
                        .filter(|key| {
                            key.starts_with(&lowercase)
                                || key
                                    .strip_prefix("minecraft:")
                                    .is_some_and(|p| p.starts_with(&lowercase))
                        })
                        .map(suggestion),
                );
            }
            NodeKind::Argument(_, CommandArgument::LootTable(_)) => {
                suggestions.extend(definitions::suggest(Kind::LootTable, prefix));
            }
            NodeKind::Argument(_, CommandArgument::LootModifier) => {
                suggestions.extend(definitions::suggest(Kind::ItemModifier, prefix));
            }
            NodeKind::Argument(_, CommandArgument::LootPredicate) => {
                suggestions.extend(definitions::suggest(Kind::Predicate, prefix));
            }
            NodeKind::Argument(_, CommandArgument::Provider { float, .. }) => {
                let kind = if *float {
                    Kind::FloatProvider
                } else {
                    Kind::IntProvider
                };
                suggestions.extend(definitions::suggest(kind, prefix));
            }
            NodeKind::Argument(name, CommandArgument::ResourceId)
                if name == "id" && parsed.context.get("attribute").is_some() =>
            {
                if !parsed.context.has_literal("add") {
                    let context = &parsed.context;
                    suggestions.extend(attribute::suggest_modifiers(game, source, context, prefix));
                }
            }
            NodeKind::Argument(name, CommandArgument::ResourceId) if name == "timemarker" => {
                let clock_id = match parsed.context.get("clock") {
                    Some(Argument::String(id)) => glowberry_data::world_clock_id(id),
                    _ => game.dimension().default_clock_id(),
                };
                if let Some(clock_id) = clock_id {
                    suggestions.extend(
                        glowberry_data::command_time_markers(clock_id)
                            .filter(|key| {
                                key.starts_with(&lowercase)
                                    || key
                                        .strip_prefix("minecraft:")
                                        .is_some_and(|p| p.starts_with(&lowercase))
                            })
                            .map(suggestion),
                    );
                }
            }
            NodeKind::Argument(name, CommandArgument::Resource("minecraft:timeline"))
                if name == "timeline" =>
            {
                let clock_id = match parsed.context.get("clock") {
                    Some(Argument::String(id)) => glowberry_data::world_clock_id(id),
                    _ => game.dimension().default_clock_id(),
                };
                if let Some(clock_id) = clock_id {
                    suggestions.extend(
                        glowberry_data::clock_timelines(clock_id)
                            .filter(|key| {
                                key.starts_with(&lowercase)
                                    || key
                                        .strip_prefix("minecraft:")
                                        .is_some_and(|p| p.starts_with(&lowercase))
                            })
                            .map(suggestion),
                    );
                }
            }
            NodeKind::Argument(_, kind) => {
                if child.suggest.is_none() {
                    scoreboard::tree::suggest(game, *kind, &lowercase, &mut suggestions);
                }
                if let Some(suggest) = child.suggest {
                    suggestions.extend(suggest(game, source, prefix));
                }
            }
            _ => {}
        }
    }
    let completion = Completion {
        to: game.players[source].conn,
        id,
        start: input[..start].encode_utf16().count() as i32,
        length: input[start..].encode_utf16().count() as i32,
        prefix: input[start..].to_owned(),
        suggestions,
    };
    if templates {
        structures::complete(game, source, completion);
    } else {
        completion.send(game);
    }
}

/// Entries one answer holds at most.
const SUGGESTIONS: usize = 1000;

/// Registry order can differ from display order. Keep only the first names
/// alphabetically, plus one in case the exact input is removed on send.
fn first_ids<'a>(names: impl Iterator<Item = &'a str>) -> impl Iterator<Item = &'a str> {
    let mut first = std::collections::BinaryHeap::new();
    for name in names {
        if first.len() <= SUGGESTIONS {
            first.push(name);
        } else if name < *first.peek().unwrap() {
            *first.peek_mut().unwrap() = name;
        }
    }
    first.into_iter()
}

/// What a player who is typing a command will be offered.
struct Completion {
    to: ConnId,
    id: i32,
    /// What an answer replaces, in UTF-16 code units.
    start: i32,
    length: i32,
    /// The word being typed.
    prefix: String,
    suggestions: Vec<Suggestion>,
}

// Keep large, unsorted name lists bounded while gathering them. The final
// merge also removes any match identical to the input.
fn push_name(out: &mut Vec<Suggestion>, name: &str) {
    out.push(suggestion(name));
    if out.len() >= 2 * SUGGESTIONS {
        trim_suggestions(out, SUGGESTIONS + 1);
    }
}

fn trim_suggestions(out: &mut Vec<Suggestion>, limit: usize) {
    out.sort_by_cached_key(|entry| entry.text.to_ascii_lowercase());
    out.dedup_by(|a, b| a.text == b.text);
    out.truncate(limit);
}

impl Completion {
    fn send(mut self, game: &Game) {
        let suggestions = &mut self.suggestions;
        suggestions.retain(|entry| entry.text != self.prefix);
        trim_suggestions(suggestions, SUGGESTIONS);
        // Leave room in a frame for lengths, flags and selector tooltips.
        let mut remaining = 1024 * 1024;
        suggestions.truncate(
            suggestions
                .iter()
                .take_while(|entry| {
                    let len = entry.text.len();
                    if len > remaining || entry.text.encode_utf16().count() > 32767 {
                        return false;
                    }
                    remaining -= len;
                    true
                })
                .count(),
        );
        let (start, length) = if suggestions.is_empty() {
            (0, 0)
        } else {
            (self.start, self.length)
        };
        if let Some(player) = game.all_players().find(|player| player.conn == self.to) {
            player.send(&CommandSuggestions {
                id: self.id,
                start,
                length,
                suggestions,
            });
        }
    }
}

/// Ids that match what has been typed, with or without their namespace.
fn suggest_ids<'a>(ids: impl IntoIterator<Item = &'a str>, prefix: &str) -> Vec<Suggestion> {
    // A word further on will do, as in `out` for `dry_out`.
    let starts = |text: &str| {
        text.starts_with(prefix)
            || text
                .match_indices(['_', '/', '.'])
                .any(|(at, _)| text[at + 1..].starts_with(prefix))
    };
    first_ids(ids.into_iter().filter(|id| match id.split_once(':') {
        _ if prefix.contains(':') => id.starts_with(prefix),
        Some((namespace, path)) => starts(namespace) || namespace == "minecraft" && starts(path),
        None => starts(id),
    }))
    .map(suggestion)
    .collect()
}

fn suggestion(text: &str) -> Suggestion {
    Suggestion {
        text: text.to_owned(),
        tooltip: None,
    }
}

fn suggest_entities(game: &Game, source: usize, prefix: &str) -> Vec<Suggestion> {
    let prefix = prefix.to_ascii_lowercase();
    let mut suggestions = Vec::new();
    for player in game.all_players() {
        if player.name.to_ascii_lowercase().starts_with(&prefix) {
            push_name(&mut suggestions, &player.name);
        }
    }
    if game
        .commands
        .permission(&game.shared, game.players[source].uuid)
        >= 2
    {
        suggestions.extend(
            SELECTORS
                .into_iter()
                .filter(|(name, _)| name.starts_with(&prefix))
                .map(|(name, key)| Suggestion {
                    text: name.to_owned(),
                    tooltip: Some(Text::translate(key, [])),
                }),
        );
        if SELECTORS.iter().any(|(name, _)| *name == prefix) {
            suggestions.push(suggestion(&format!("{prefix}[")));
        }
    }
    suggestions
}

/// Where a client gets an argument's completions.
#[derive(Clone, Copy)]
enum Hints {
    PublicRoot,
    Context(fn(&Context<'_>, &str, &mut Vec<Suggestion>)),
    /// From the server, if the node has any.
    Ask,
    Summonable,
    PostEffects,
    Sounds,
    /// From the registry, which it has. The server still answers others.
    Registry,
    /// Templates, some of which the server may have to look for on disk.
    Templates,
    /// These, which it is sent with the command tree. The reference to a
    /// reference keeps a node small.
    Fixed(&'static &'static [&'static str]),
}

#[derive(Clone)]
struct Node {
    kind: NodeKind<Cow<'static, str>>,
    execute: Option<Execute>,
    level: u8,
    suggest: Option<Suggest>,
    guest_suggest: bool,
    hints: Hints,
    redirect: Option<NodeId>,
    children: Vec<NodeId>,
}

impl Node {
    fn new(kind: NodeKind<Cow<'static, str>>) -> Self {
        Self {
            kind,
            execute: None,
            level: 0,
            suggest: None,
            guest_suggest: false,
            hints: Hints::Ask,
            redirect: None,
            children: Vec::new(),
        }
    }
}

/// A registration uses the same builder for vanilla commands and extensions.
struct Builder {
    node: Node,
    children: Vec<Builder>,
}

impl Builder {
    fn literal(name: &'static str) -> Self {
        Self::new(NodeKind::Literal(name.into()))
    }

    fn argument(name: &'static str, kind: CommandArgument) -> Self {
        Self::new(NodeKind::Argument(name.into(), kind))
    }

    fn new(kind: NodeKind<Cow<'static, str>>) -> Self {
        Self {
            node: Node::new(kind),
            children: Vec::new(),
        }
    }

    fn then(mut self, child: Builder) -> Self {
        assert!(
            self.node.redirect.is_none(),
            "a redirect cannot have children"
        );
        self.children.push(child);
        self
    }

    fn executes(mut self, execute: NativeExecute) -> Self {
        self.node.execute = Some(Execute::Native(execute));
        self
    }

    fn requires(mut self, level: u8) -> Self {
        self.node.level = level;
        self
    }

    fn suggests(mut self, suggest: Suggest) -> Self {
        self.node.suggest = Some(suggest);
        self
    }

    /// Completes the jar's templates from `suggest` and adds the world's own.
    fn lists_templates(mut self, suggest: Suggest) -> Self {
        self.node.hints = Hints::Templates;
        self.suggests(suggest)
    }

    /// Completes the entries of a registry that clients know.
    fn lists_registry(mut self, suggest: Suggest) -> Self {
        self.node.hints = Hints::Registry;
        self.suggests(suggest)
    }

    fn hints(mut self, words: &'static &'static [&'static str]) -> Self {
        self.node.hints = Hints::Fixed(words);
        self
    }

    fn redirect(mut self, target: NodeId) -> Self {
        assert!(self.children.is_empty(), "a redirect cannot have children");
        self.node.redirect = Some(target);
        self
    }
}

#[derive(Clone)]
struct Dispatcher {
    nodes: Vec<Node>,
}

impl Dispatcher {
    fn new() -> Self {
        Self {
            nodes: vec![Node::new(NodeKind::Root)],
        }
    }

    fn register(&mut self, builder: Builder) -> NodeId {
        assert!(matches!(builder.node.kind, NodeKind::Literal(_)));
        let id = self.insert(builder);
        self.nodes[0].children.push(id);
        id
    }

    fn insert(&mut self, mut builder: Builder) -> NodeId {
        let id = self.nodes.len();
        assert!(builder.node.redirect.is_none_or(|target| target < id));
        self.nodes.push(builder.node);
        for child in builder.children.drain(..) {
            let child = self.insert(child);
            self.nodes[id].children.push(child);
        }
        id
    }

    fn allowed(&self, id: NodeId, level: u8) -> bool {
        let node = &self.nodes[id];
        level >= node.level
            && node
                .redirect
                .is_none_or(|target| self.allowed(target, level))
    }

    fn visible_nodes(&self, level: u8) -> Vec<CommandNode<'_>> {
        // Assign wire indices in breadth-first order like the vanilla codec.
        let mut ids = vec![None; self.nodes.len()];
        let mut queue = vec![0];
        ids[0] = Some(0);
        let mut output = Vec::new();
        while let Some(&id) = queue.get(output.len()) {
            let node = &self.nodes[id];
            let mut wire_id = |id: NodeId| {
                *ids[id].get_or_insert_with(|| {
                    let index = queue.len();
                    queue.push(id);
                    index
                })
            };
            let children = node
                .children
                .iter()
                .copied()
                .filter(|&id| self.allowed(id, level))
                .map(&mut wire_id)
                .collect();
            let redirect = node.redirect.map(wire_id);
            output.push(CommandNode {
                kind: match &node.kind {
                    NodeKind::Root => NodeKind::Root,
                    NodeKind::Literal(name) => NodeKind::Literal(name),
                    NodeKind::Argument(name, argument) => NodeKind::Argument(name, *argument),
                },
                children,
                redirect,
                executable: node.execute.is_some(),
                restricted: node.level > 0,
                suggestions: match node.hints {
                    Hints::Sounds => Some(SuggestionProvider::AvailableSounds),
                    Hints::PostEffects => Some(SuggestionProvider::PostEffects),
                    Hints::Summonable => Some(SuggestionProvider::SummonableEntities),
                    Hints::Fixed(words) => Some(SuggestionProvider::Literal(words)),
                    Hints::Templates | Hints::Context(_) => Some(SuggestionProvider::AskServer),
                    Hints::Ask if node.suggest.is_some() || node.guest_suggest => {
                        Some(SuggestionProvider::AskServer)
                    }
                    Hints::Ask | Hints::Registry | Hints::PublicRoot => None,
                },
            });
        }
        output
    }

    fn parse<'a>(&self, input: &'a str, start: usize, level: u8) -> Parsed<'a> {
        let mut parsed = self.parse_children(input, start, level, 0, 128);
        let mut ctx = &mut parsed.context;
        loop {
            ctx.permission = level;
            let Some(inner) = ctx.next.as_deref_mut() else {
                break;
            };
            ctx = inner;
        }
        parsed
    }

    /// Why a line of a function can't run at `level`, in English.
    fn check(&self, input: &str, level: u8) -> Result<(), String> {
        let parsed = self.parse(input, 0, level);
        if parsed.cursor == input.len() && parsed.execute.is_some() {
            return Ok(());
        }
        Err(parsed.error(input).explain(input))
    }

    fn parse_children<'a>(
        &self,
        input: &'a str,
        start: usize,
        level: u8,
        parent: NodeId,
        depth_left: u8,
    ) -> Parsed<'a> {
        let word = input[start..].split(' ').next().unwrap_or_default();
        let children = &self.nodes[parent].children;
        let literal = children
            .iter()
            .copied()
            .find(|&id| matches!(&self.nodes[id].kind, NodeKind::Literal(name) if name == word));
        let mut best: Option<Parsed<'a>> = None;
        let mut errors = 0;
        let mut error = None;
        for &id in children {
            let node = &self.nodes[id];
            let relevant = match literal {
                Some(literal) => id == literal,
                None => matches!(node.kind, NodeKind::Argument(..)),
            };
            if !relevant || !self.allowed(id, level) {
                continue;
            }
            let mut cursor = Cursor::new(input, start);
            let arg = match &node.kind {
                NodeKind::Literal(_) => {
                    cursor.pos += word.len();
                    Ok((Some(word), None))
                }
                NodeKind::Argument(name, kind) => {
                    parse_arg(*kind, &mut cursor, level).map(|value| {
                        let arg = match name {
                            Cow::Borrowed(static_name) => Some((*static_name, value)),
                            Cow::Owned(_) => None,
                        };
                        (None, arg)
                    })
                }
                NodeKind::Root => unreachable!(),
            };
            let (matched_literal, arg) = match arg {
                Ok(pair) if cursor.peek().is_none_or(|ch| ch == ' ') => pair,
                invalid => {
                    errors += 1;
                    error = Some(
                        invalid
                            .err()
                            .unwrap_or_else(|| cursor.error("command.expected.separator")),
                    );
                    continue;
                }
            };
            let end = cursor.pos;
            let next = node.redirect.unwrap_or(id);
            let remaining = input.len() - end;
            // `execute ... run` can redirect to the root indefinitely.
            let mut candidate =
                if depth_left > 0 && remaining > usize::from(node.redirect.is_none()) {
                    self.parse_children(input, end + 1, level, next, depth_left - 1)
                } else {
                    Parsed {
                        cursor: end,
                        help_node: id,
                        execute: node.execute,
                        context: Context::default(),
                        completion: if remaining == 0 {
                            (parent, start)
                        } else {
                            (next, end + 1)
                        },
                        error: None,
                        had_errors: false,
                    }
                };
            if node.redirect.is_some() {
                candidate.help_node = id;
                // Keep arguments on their own side of each execute redirect.
                // Aliases such as tp still share the destination context.
                if remaining > 0
                    && (next == ROOT
                        || matches!(&self.nodes[next].kind, NodeKind::Literal(name) if name == "execute"))
                {
                    let inner = std::mem::take(&mut candidate.context);
                    candidate.context.next = Some(Box::new(inner));
                }
            }
            if let Some(lit) = matched_literal {
                candidate.context.literals.push(lit);
            }
            if let Some(arg) = arg {
                candidate.context.args.push(arg);
            }
            // Fully consumed branches win. With unread input, prefer a branch
            // without parse exceptions, then retain registration order.
            let rank = |parsed: &Parsed<'_>| (parsed.cursor == input.len(), !parsed.had_errors);
            if best
                .as_ref()
                .is_none_or(|current| rank(&candidate) > rank(current))
            {
                best = Some(candidate);
            }
        }
        best.unwrap_or(Parsed {
            cursor: start,
            help_node: parent,
            execute: None,
            context: Context::default(),
            completion: (parent, start),
            error: if errors == 1 { error } else { None },
            had_errors: errors > 0,
        })
    }

    fn smart_usage(&self, parent: NodeId, level: u8) -> Vec<String> {
        let optional = self.nodes[parent].execute.is_some();
        self.nodes[parent]
            .children
            .iter()
            .copied()
            .filter(|&id| self.allowed(id, level))
            .map(|id| self.usage(id, level, optional, false))
            .collect()
    }

    fn usage(&self, id: NodeId, level: u8, optional: bool, deep: bool) -> String {
        let node = &self.nodes[id];
        let name = usage_name(&node.kind);
        let own = if optional { format!("[{name}]") } else { name };
        if deep {
            return own;
        }
        if let Some(target) = node.redirect {
            return format!("{own} -> {}", usage_name(&self.nodes[target].kind));
        }
        let children: Vec<_> = node
            .children
            .iter()
            .copied()
            .filter(|&id| self.allowed(id, level))
            .collect();
        let child_optional = node.execute.is_some();
        match children.as_slice() {
            [] => own,
            [child] => format!(
                "{own} {}",
                self.usage(*child, level, child_optional, child_optional)
            ),
            _ => {
                let mut usages = children
                    .iter()
                    .map(|&id| self.usage(id, level, child_optional, true));
                let first = usages.next().unwrap();
                if usages.all(|usage| usage == first) {
                    format!("{own} {first}")
                } else {
                    let names = children
                        .iter()
                        .map(|&id| usage_name(&self.nodes[id].kind))
                        .collect::<Vec<_>>()
                        .join("|");
                    if child_optional {
                        format!("{own} [{names}]")
                    } else {
                        format!("{own} ({names})")
                    }
                }
            }
        }
    }
}

fn usage_name(kind: &NodeKind<Cow<'static, str>>) -> String {
    match kind {
        NodeKind::Root => "...".to_owned(),
        NodeKind::Literal(name) => name.to_string(),
        NodeKind::Argument(name, _) => format!("<{name}>"),
    }
}

struct Parsed<'a> {
    cursor: usize,
    help_node: NodeId,
    execute: Option<Execute>,
    context: Context<'a>,
    completion: (NodeId, usize),
    error: Option<CommandError>,
    had_errors: bool,
}

impl Parsed<'_> {
    /// Why `input` can't run.
    fn error(self, input: &str) -> CommandError {
        self.error.unwrap_or_else(|| {
            // A redirect to the root still consumed the outer command.
            let key = if self.cursor != input.len() && self.help_node != ROOT {
                "command.unknown.argument"
            } else {
                "command.unknown.command"
            };
            CommandError::at(key, self.cursor)
        })
    }
}

#[derive(Default)]
struct Context<'a> {
    next: Option<Box<Context<'a>>>,
    /// What a command that returned early still has to do.
    later: std::cell::Cell<Option<later::Job>>,
    permission: u8,
    args: Vec<(&'static str, Argument<'a>)>,
    /// Matched literal node names, innermost first.
    literals: Vec<&'a str>,
}

impl<'a> Context<'a> {
    fn get(&self, name: &str) -> Option<&Argument<'a>> {
        self.args
            .iter()
            .find_map(|(key, value)| (*key == name).then_some(value))
    }

    fn dimension(&self, name: &str) -> Result<Option<Dimension>, CommandError> {
        match self.get(name) {
            Some(Argument::Dimension(Ok(dimension))) => Ok(Some(*dimension)),
            Some(Argument::Dimension(Err(unknown))) => Err(CommandError::with_args(
                "argument.dimension.invalid",
                [unknown.clone().into()],
                None,
            )),
            _ => Ok(None),
        }
    }

    fn has_literal(&self, name: &str) -> bool {
        self.literals.contains(&name)
    }
}

enum Argument<'a> {
    Bool(bool),
    Heightmap(usize),
    ItemSlot(usize),
    Int(i32),
    Range(std::ops::RangeInclusive<i32>),
    DoubleRange(Option<f64>, Option<f64>),
    Float(f32),
    Double(f64),
    String(Cow<'a, str>),
    Component(Text),
    Message(Message<'a>),
    Entity(Selector, bool),
    GameProfile(GameProfileTarget),
    Uuid(Uuid),
    Position(Coordinates<3>),
    Rotation(Coordinates<2>),
    Horizontal(Coordinates<2>),
    /// A block column. The height is always relative.
    Column(Coordinates<3>),
    BlockState(arguments::BlockInput),
    BlockPredicate(BlockPredicate),
    Particle(Box<arguments::Particle>),
    Eyes(bool),
    GameMode(play::GameMode),
    ItemStack(ItemStack),
    ItemPredicate(item_test::ItemTest),
    /// The name of some slots, and their numbers.
    Slots(&'a str, Vec<usize>),
    Table(definitions::Given<tables::Table>),
    Predicate(Rc<tables::Test>),
    Modifier(Rc<tables::Changes>),
    /// Numbers to work out.
    IntProvider(definitions::Given<tables::Number<i32>>),
    FloatProvider(definitions::Given<tables::Number<f32>>),
    NbtPath(std::rc::Rc<path::Path>),
    NbtCompound(glowberry_nbt::Compound),
    NbtTag(glowberry_nbt::Tag),
    InlineDialog(Box<[u8]>),
    /// One the server doesn't have is only refused once the command runs.
    Dimension(Result<Dimension, String>),
    Turn(glowberry_structures::transform::Rotation),
    Flip(glowberry_structures::transform::Mirror),
}

enum GameProfileTarget {
    Selector(Selector),
    Name(String),
}

struct Message<'a> {
    raw: &'a str,
    selectors: Vec<(std::ops::Range<usize>, Selector)>,
}

impl<'a> Message<'a> {
    fn parse(reader: &mut Cursor<'a>, allow_selectors: bool) -> Result<Self, CommandError> {
        let raw = reader.rest();
        let length = raw.encode_utf16().count();
        if length > 256 {
            return Err(CommandError::with_args(
                "argument.message.too_long",
                [(length as i32).into(), 256.into()],
                None,
            ));
        }
        let offset = reader.pos;
        let mut selectors = Vec::new();
        if allow_selectors {
            while let Some(index) = reader.rest().find('@') {
                reader.pos += index;
                let start = reader.pos;
                if !reader
                    .rest()
                    .get(..2)
                    .is_some_and(|name| SELECTORS.iter().any(|(selector, _)| *selector == name))
                {
                    reader.pos += 1;
                    continue;
                }
                let selector = Selector::parse(reader, true, false, false)?;
                selectors.push((start - offset..reader.pos - offset, selector));
            }
        }
        reader.pos = reader.input.len();
        Ok(Self { raw, selectors })
    }

    fn decorated(&self, game: &Game, source: Sender) -> Option<Text> {
        let mut parts = self.selectors.iter();
        let (first, selector) = parts.next()?;
        let names = |selector: &Selector| {
            list_text(
                selector
                    .select_entities(game, source.origin(game))
                    .into_iter()
                    .filter_map(|target| target_name(game, target)),
            )
        };
        let mut text = Text::plain(self.raw[..first.start].to_owned()).append(names(selector));
        let mut end = first.end;
        for (range, selector) in parts {
            if end < range.start {
                text = text.append(Text::plain(self.raw[end..range.start].to_owned()));
            }
            text = text.append(names(selector));
            end = range.end;
        }
        if end < self.raw.len() {
            text = text.append(Text::plain(self.raw[end..].to_owned()));
        }
        Some(text)
    }
}

fn parse_arg<'a>(
    kind: CommandArgument,
    reader: &mut Cursor<'a>,
    level: u8,
) -> Result<Argument<'a>, CommandError> {
    Ok(match kind {
        CommandArgument::ResourceSelector(_) => {
            let start = reader.pos;
            while reader.peek().is_some_and(|ch| {
                ch.is_ascii_lowercase() || ch.is_ascii_digit() || "-_.:/*?".contains(ch)
            }) {
                reader.read();
            }
            Argument::String(reader.input[start..reader.pos].into())
        }
        CommandArgument::Bool => Argument::Bool(arguments::parse_bool(reader)?),
        CommandArgument::Float { min, max } => {
            Argument::Float(arguments::parse_float(reader, min, max)?)
        }
        CommandArgument::Integer { min, max } => {
            Argument::Int(arguments::parse_int(reader, min, max)?)
        }
        CommandArgument::ScoreHolder { multiple } if reader.peek() == Some('@') => {
            Argument::Entity(
                Selector::parse(reader, level >= 2, !multiple, false)?,
                false,
            )
        }
        CommandArgument::IntRange => Argument::Range(arguments::int_range(reader.word(), reader)?),
        CommandArgument::FloatRange => {
            let (min, max) = arguments::double_range(reader)?;
            Argument::DoubleRange(min, max)
        }
        CommandArgument::Swizzle => {
            let start = reader.pos;
            let axes = reader.rest().split(' ').next().unwrap_or_default();
            reader.pos += axes.len();
            for (i, axis) in axes.char_indices() {
                if !"xyz".contains(axis) || axes[..i].contains(axis) {
                    return Err(CommandError::at(
                        "arguments.swizzle.invalid",
                        start + i + axis.len_utf8(),
                    ));
                }
            }
            Argument::String(Cow::Borrowed(axes))
        }
        CommandArgument::Double => {
            let start = reader.pos;
            let n = reader.number()?;
            if n.is_infinite() {
                let low = n < 0.;
                let key = ["argument.double.big", "argument.double.low"][usize::from(low)];
                let limit = if low { f64::MIN } else { f64::MAX };
                return Err(CommandError::with_args(
                    key,
                    [limit.into(), n.into()],
                    Some(start),
                ));
            }
            Argument::Double(n)
        }
        CommandArgument::ColumnPos => Argument::Column(Coordinates::parse_column(reader)?),
        CommandArgument::Vec2 => Argument::Horizontal(Coordinates::parse(reader, true)?),
        CommandArgument::BoundedDouble { min, max } => {
            let start = reader.pos;
            let n = reader.number()?;
            if !(min..=max).contains(&n) {
                let (key, limit) = if n < min {
                    ("argument.double.low", min)
                } else {
                    ("argument.double.big", max)
                };
                return Err(CommandError::with_args(
                    key,
                    [format!("{limit:E}").into(), format!("{n:E}").into()],
                    Some(start),
                ));
            }
            Argument::Double(n)
        }
        CommandArgument::NbtPath => Argument::NbtPath(path::Path::parse(reader)?),
        CommandArgument::LootTable(context) => {
            Argument::Table(definitions::Given::parse(reader, context)?)
        }
        CommandArgument::LootModifier => {
            let given = definitions::Given::parse(reader, "minecraft:command_modifier")?;
            Argument::Modifier(given.whole())
        }
        CommandArgument::LootPredicate => {
            let given = definitions::Given::parse(reader, "minecraft:command_predicate")?;
            Argument::Predicate(given.whole())
        }
        CommandArgument::Function => Argument::String(arguments::parse_function(reader)?.into()),
        CommandArgument::Heightmap => {
            let text = reader.word();
            let Some(index) = crate::world::chunk::HEIGHTMAPS
                .iter()
                .position(|(name, _)| name.to_ascii_lowercase() == text)
            else {
                return Err(CommandError::with_args(
                    "argument.enum.invalid",
                    [text.to_owned().into()],
                    Some(reader.pos),
                ));
            };
            Argument::Heightmap(index)
        }
        CommandArgument::ItemPredicate => {
            Argument::ItemPredicate(item_test::ItemTest::parse(reader)?)
        }
        CommandArgument::Provider { float, context } => match float {
            true => Argument::FloatProvider(definitions::Given::parse(reader, context)?),
            false => Argument::IntProvider(definitions::Given::parse(reader, context)?),
        },
        CommandArgument::ItemSlot => {
            let name = reader.rest().split(' ').next().unwrap_or_default();
            reader.pos += name.len();
            Argument::ItemSlot(slots::number(name).ok_or_else(|| {
                CommandError::with_args("slot.unknown", [name.to_owned().into()], Some(reader.pos))
            })?)
        }
        CommandArgument::SlotSource => slots::parse(reader)?,
        CommandArgument::Style => {
            let start = reader.pos;
            let value = snbt::parse(reader)?;
            Argument::NbtCompound(writing::command_style(value).map_err(|why| {
                CommandError::with_args("argument.style.invalid", [why.into()], Some(start))
            })?)
        }
        CommandArgument::HexColor => Argument::Int(scoreboard::parse_hex(reader)?),
        CommandArgument::ScoreHolder { .. }
        | CommandArgument::Criteria
        | CommandArgument::Operation => {
            let text = reader.rest().split(' ').next().unwrap_or_default();
            if text.is_empty() {
                return Err(CommandError::at("parsing.string.expected", reader.pos));
            }
            let start = reader.pos;
            reader.pos += text.len();
            scoreboard::validate(kind, text, start, reader.pos)?;
            Argument::String(Cow::Borrowed(text))
        }
        CommandArgument::Uuid => {
            let start = reader.pos;
            Argument::Uuid(
                Uuid::parse_str(reader.word())
                    .map_err(|_| CommandError::at("argument.uuid.invalid", start))?,
            )
        }
        CommandArgument::Word | CommandArgument::Objective | CommandArgument::Team => {
            Argument::String(Cow::Borrowed(reader.word()))
        }
        CommandArgument::TeamColor | CommandArgument::ScoreboardSlot => {
            let start = reader.pos;
            let text = reader.word();
            scoreboard::validate(kind, text, start, reader.pos)?;
            Argument::String(Cow::Borrowed(text))
        }
        CommandArgument::QuotedString => Argument::String(reader.string()?.into()),
        CommandArgument::GreedyString => {
            let text = reader.rest();
            reader.pos = reader.input.len();
            Argument::String(Cow::Borrowed(text))
        }
        CommandArgument::Entity {
            single,
            players_only,
        } => Argument::Entity(
            Selector::parse(reader, level >= 2, single, players_only)?,
            players_only,
        ),
        CommandArgument::GameProfile => {
            if reader.peek() == Some('@') {
                Argument::GameProfile(GameProfileTarget::Selector(Selector::parse(
                    reader,
                    level >= 2,
                    false,
                    true,
                )?))
            } else {
                let start = reader.pos;
                let name = reader.string()?;
                if name.is_empty() || name.encode_utf16().count() > 16 {
                    return Err(CommandError::at("argument.player.unknown", start));
                }
                Argument::GameProfile(GameProfileTarget::Name(name))
            }
        }
        CommandArgument::Component => Argument::Component(arguments::parse_component(reader)?),
        CommandArgument::Message => Argument::Message(Message::parse(reader, level >= 2)?),
        CommandArgument::Particle => {
            Argument::Particle(Box::new(arguments::parse_particle(reader)?))
        }
        CommandArgument::BlockPos => Argument::Position(Coordinates::parse_block_pos(reader)?),
        CommandArgument::Vec3 { auto_center } => {
            Argument::Position(Coordinates::parse(reader, auto_center)?)
        }
        CommandArgument::Rotation => Argument::Rotation(Coordinates::parse(reader, false)?),
        CommandArgument::BlockState => Argument::BlockState(arguments::parse_block_state(reader)?),
        CommandArgument::BlockPredicate => Argument::BlockPredicate(BlockPredicate::parse(reader)?),
        CommandArgument::ResourceOrTag(registry) => {
            let tag = reader.eat('#');
            let id = arguments::normalise_id(arguments::read_id(reader)?);
            let key = if tag {
                Cow::Owned(format!("#{id}"))
            } else {
                id.clone()
            };
            if !locate::known(registry, &key) {
                return Err(CommandError::with_args(
                    if tag {
                        "argument.resource_tag.not_found"
                    } else {
                        "argument.resource.not_found"
                    },
                    [id.into_owned().into(), registry.into()],
                    Some(reader.pos),
                ));
            }
            Argument::String(key)
        }
        CommandArgument::Resource(
            registry @ ("minecraft:entity_type"
            | "minecraft:world_clock"
            | "minecraft:timeline"
            | "minecraft:attribute"
            | "minecraft:damage_type"
            | "minecraft:enchantment"),
        ) => {
            let raw = arguments::read_id(reader)?;
            let full = arguments::normalise_id(raw);
            let known = match glowberry_data::SyncedRegistry::get(registry) {
                Some(registry) => registry.id_of(&full).is_some(),
                None => glowberry_data::StaticRegistry::get(registry)
                    .is_some_and(|r| r.id_of(&full).is_some()),
            };
            if !known {
                return Err(CommandError::with_args(
                    "argument.resource.not_found",
                    [full.into_owned().into(), registry.into()],
                    Some(reader.pos),
                ));
            }
            Argument::String(full)
        }
        CommandArgument::Resource(registry @ ("minecraft:recipe" | "minecraft:advancement")) => {
            let id = arguments::normalise_id(arguments::read_id(reader)?);
            let known = match registry {
                "minecraft:recipe" => glowberry_data::recipe_book::recipe_exists(&id),
                _ => glowberry_data::advancements::find(&id).is_some(),
            };
            if !known {
                return Err(CommandError::with_args(
                    "argument.resource.not_found",
                    [id.into_owned().into(), registry.into()],
                    Some(reader.pos),
                ));
            }
            Argument::String(id)
        }
        CommandArgument::Resource(
            registry @ (biomes::REGISTRY | place::POOLS | locate::STRUCTURES),
        ) => {
            let id = arguments::normalise_id(arguments::read_id(reader)?);
            if !locate::known(registry, &id) {
                return Err(CommandError::with_args(
                    "argument.resource.not_found",
                    [id.into_owned().into(), registry.into()],
                    Some(reader.pos),
                ));
            }
            Argument::String(id)
        }
        CommandArgument::Feature => place::parse_feature(reader)?,
        CommandArgument::TemplateRotation => {
            Argument::Turn(place::parse_named(reader, &place::ROTATIONS)?)
        }
        CommandArgument::TemplateMirror => {
            Argument::Flip(place::parse_named(reader, &place::MIRRORS)?)
        }
        // Vanilla reads an empty id and then trips over what follows it.
        CommandArgument::ResourceId if reader.peek().is_some_and(|ch| !ch.is_ascii_lowercase()) => {
            let start = reader.pos;
            Argument::String(
                arguments::parse_resource_location(reader)
                    .map_err(|mut error| {
                        if reader.pos == start {
                            error.key = "command.expected.separator";
                        }
                        error
                    })?
                    .into(),
            )
        }
        CommandArgument::ResourceId | CommandArgument::Resource(_) => {
            Argument::String(arguments::parse_resource_location(reader)?.into())
        }
        CommandArgument::NbtTag => Argument::NbtTag(snbt::parse(reader)?),
        CommandArgument::NbtCompound => Argument::NbtCompound(snbt::parse_compound(reader)?),
        CommandArgument::Time { min } => Argument::Int(arguments::parse_time(reader, min)?),
        CommandArgument::GameMode => {
            let start = reader.pos;
            let name = reader.word();
            match play::GameMode::from_name(name) {
                Some(mode) => Argument::GameMode(mode),
                None => {
                    return Err(CommandError::with_args(
                        "argument.gamemode.invalid",
                        [name.to_owned().into()],
                        Some(start),
                    ));
                }
            }
        }
        CommandArgument::Dialog => client::parse_dialog(reader)?,
        CommandArgument::SwingAnimation => {
            let start = reader.pos;
            let name = reader.word();
            match swing::ANIMATIONS.iter().position(|known| *known == name) {
                Some(animation) => Argument::Int(animation as i32),
                None => {
                    return Err(CommandError::with_args(
                        "argument.swing_animation.invalid",
                        [name.to_owned().into()],
                        Some(start),
                    ));
                }
            }
        }
        CommandArgument::ItemStack => Argument::ItemStack(arguments::parse_item_stack(reader)?),
        CommandArgument::Dimension => {
            let id = arguments::normalise_id(arguments::read_id(reader)?);
            Argument::Dimension(Dimension::from_id(&id).ok_or_else(|| id.into_owned()))
        }
        CommandArgument::EntityAnchor => {
            let start = reader.pos;
            match reader.word() {
                "eyes" => Argument::Eyes(true),
                "feet" => Argument::Eyes(false),
                other => {
                    return Err(CommandError::with_args(
                        "argument.anchor.invalid",
                        [other.to_owned().into()],
                        Some(start),
                    ));
                }
            }
        }
    })
}

pub(super) fn display_name(board: &crate::world::scoreboard::Board, player: &Player) -> Text {
    let name = Text::plain(player.name.clone());
    team_name(board, &player.name, name.clone())
        .suggest_command(format!("/tell {} ", player.name))
        .hover_entity("minecraft:player", player.uuid, name)
        .insertion(player.name.clone())
}

fn team_name(board: &crate::world::scoreboard::Board, holder: &str, name: Text) -> Text {
    let Some(team) = board.team(holder) else {
        return name;
    };
    let part = |key| {
        team.data
            .get(key)
            .cloned()
            .map(Text::from_nbt)
            .unwrap_or_default()
    };
    let mut text = Text::default()
        .append(part("MemberNamePrefix"))
        .append(name)
        .append(part("MemberNameSuffix"));
    if let Some(colour) = team.data.str("TeamColor") {
        text = text.color(colour.to_owned());
    }
    text
}

fn target_name(game: &Game, target: arguments::Target) -> Option<Text> {
    use arguments::Target;
    match target {
        Target::Player(conn) => game
            .all_players()
            .find(|p| p.conn == conn)
            .map(|p| display_name(game.world.board(), p)),
        Target::Entity(dim, slot) => game
            .entity_sets()
            .find(|(id, _, _)| *id == dim)
            .map(|(_, _, entities)| entity_display_name(game.world.board(), entities, slot)),
    }
}

fn list_text(mut names: impl Iterator<Item = Text>) -> Text {
    let Some(first) = names.next() else {
        return Text::default();
    };
    let Some(second) = names.next() else {
        return first;
    };
    names.fold(
        Text::default()
            .append(first)
            .append(Text::plain(", ").color("gray"))
            .append(second),
        |list, name| list.append(Text::plain(", ").color("gray")).append(name),
    )
}

pub(super) fn system(player: &Player, text: Text) {
    player.send(&play::SystemChat {
        text: &text,
        overlay: false,
    });
}

#[derive(Clone, Copy)]
enum FeedbackSource {
    Console,
    Player(ConnId),
    CommandBlock,
}

impl From<Option<ConnId>> for FeedbackSource {
    fn from(conn: Option<ConnId>) -> Self {
        conn.map_or(Self::Console, Self::Player)
    }
}

// Check before constructing expensive success messages. Console replies and
// command block output can still be needed when player feedback is off.
fn needs_feedback(game: &Game, source: Sender) -> bool {
    match source {
        Sender::Branch(branch) if branch.silent => return false,
        Sender::Branch(branch) if branch.post || branch.reply.is_none() => return true,
        Sender::Console => return true,
        _ => {}
    }
    let rules = game.world.game_rules();
    rules.send_command_feedback() || rules.get_bool("minecraft:log_admin_commands", true)
}

pub(super) fn feedback(game: &Game, source: impl Into<Sender>, text: Text) {
    let source = source.into();
    if matches!(source, Sender::Branch(branch) if branch.silent) {
        return;
    }
    feedback_from(game, source, &source.name(game), text);
}

/// [`feedback`] for a command that waited, whose sender may have gone.
fn feedback_from(game: &Game, source: Sender, name: &Text, text: Text) {
    let kind = match source {
        Sender::Branch(branch) if branch.silent => return,
        Sender::Branch(branch) if branch.post => {
            if !game.voice.as_ref().is_some_and(|voice| voice.is_tracked()) {
                return;
            }
            branch.reply(game, text.clone());
            FeedbackSource::CommandBlock
        }
        Sender::Branch(branch) => branch.reply.into(),
        Sender::Player(i) => FeedbackSource::Player(game.players[i].conn),
        Sender::Console => FeedbackSource::Console,
    };
    if matches!(kind, FeedbackSource::CommandBlock)
        && !game
            .world
            .game_rules()
            .get_bool("minecraft:command_block_output", true)
    {
        return;
    }
    send_feedback(game, kind, name, text);
}

pub(super) fn log_message(text: &Text) {
    log_chat("System chat:", text);
}

fn log_chat(prefix: &str, text: &Text) {
    tracing::info!("{prefix} {}", names::plain(text));
}

fn send_feedback(game: &Game, source: FeedbackSource, sender: &Text, text: Text) {
    let rules = game.world.game_rules();
    let console = matches!(source, FeedbackSource::Console);
    let rcon = console && game.capture.borrow().is_some();
    if console {
        remote::console_reply(game, &text);
        let config = &game.shared.config;
        if !(if rcon {
            config.broadcast_rcon_to_ops
        } else {
            config.broadcast_console_to_ops
        }) {
            return;
        }
    }
    let admin = Text::translate(
        "chat.type.admin",
        [sender.clone().into(), text.clone().into()],
    )
    .color("gray")
    .italic();
    if (!console || rcon) && rules.get_bool("minecraft:log_admin_commands", true) {
        log_message(&admin);
    }
    if !rules.send_command_feedback() {
        return;
    }
    let direct = match source {
        FeedbackSource::Player(conn) => Some(conn),
        FeedbackSource::Console | FeedbackSource::CommandBlock => None,
    };
    let packet = encode(&play::SystemChat {
        text: &admin,
        overlay: false,
    });
    for player in game.all_players() {
        if Some(player.conn) == direct {
            system(player, text.clone());
        } else if game
            .shared
            .admin
            .read()
            .expect("admin lock poisoned")
            .is_operator(player.uuid)
        {
            player.send_bytes(packet.clone());
        }
    }
}
pub(super) fn wrap_degrees(angle: f32) -> f32 {
    let angle = angle % 360.0;
    if angle >= 180.0 {
        angle - 360.0
    } else if angle < -180.0 {
        angle + 360.0
    } else {
        angle
    }
}

#[cfg(test)]
mod tests {
    use bytes::BytesMut;
    use glowberry_protocol::WriteExt;

    use super::*;

    #[test]
    fn level_two_command_tree_matches_vanilla_vec3_payloads() {
        let commands = Commands::load(|_| false);
        let nodes = commands.dispatcher.visible_nodes(2);
        let packet = encode(&DeclareCommands {
            nodes: &nodes,
            root: 0,
        });

        let delta = nodes
            .iter()
            .position(|node| matches!(node.kind, NodeKind::Argument("delta", _)))
            .unwrap();
        // Vanilla 26.4 sends the executable position node with its child index,
        // then the argument name, vec3 parser ID and auto-centre flag.
        let mut pos = BytesMut::from(&b"\x06\x01"[..]);
        pos.put_varint(delta as i32);
        pos.extend_from_slice(b"\x03pos\x3d\x01");
        assert!(packet.windows(pos.len()).any(|bytes| bytes == pos));

        let delta = b"\x05delta\x3d\x00";
        assert!(packet.windows(delta.len()).any(|bytes| bytes == delta));
    }

    #[test]
    fn guest_commands_obey_permissions_and_reject_cycles() {
        let mut commands = Commands::load(|_| false);
        commands
            .register_guest_tree(
                r#"{"nodes":[
            {"kind":"root","name":"","children":[1]},
            {"kind":"literal","name":"private","perm_level":2,"executable":true}
        ]}"#,
            )
            .unwrap();
        assert!(!commands.is_guest_command("/private argument", 0));
        assert!(commands.is_guest_command("private argument", 2));
        assert!(!commands.is_guest_command("/private2", 2));
        let cyclic = r#"{"nodes":[
            {"kind":"root","name":"","children":[1]},
            {"kind":"literal","name":"loop","children":[1]}
        ]}"#;
        assert!(commands.register_guest_tree(cyclic).is_err());
    }

    #[test]
    fn guest_command_tree_exports_literals_arguments_and_ask_server_suggestions() {
        let mut commands = Commands::load(|_| false);
        let tree_json = r#"{
            "nodes": [
                {
                    "kind": "root",
                    "name": "",
                    "executable": false,
                    "perm_level": 0,
                    "children": [1]
                },
                {
                    "kind": "literal",
                    "name": "home",
                    "executable": true,
                    "perm_level": 0,
                    "children": [2]
                },
                {
                    "kind": "argument",
                    "name": "name",
                    "arg_type": "word",
                    "executable": true,
                    "perm_level": 0,
                    "ask_server": true,
                    "children": []
                }
            ]
        }"#;
        commands.register_guest_tree(tree_json).unwrap();

        let nodes = commands.dispatcher.visible_nodes(0);
        let home = nodes
            .iter()
            .find(|n| matches!(n.kind, NodeKind::Literal("home")))
            .expect("guest literal /home must be visible to players");
        assert!(home.executable);
        assert_eq!(home.children.len(), 1);

        let arg = &nodes[home.children[0]];
        assert!(matches!(
            arg.kind,
            NodeKind::Argument("name", CommandArgument::Word)
        ));
        assert!(arg.executable);
        assert!(matches!(
            arg.suggestions,
            Some(SuggestionProvider::AskServer)
        ));
    }
}
