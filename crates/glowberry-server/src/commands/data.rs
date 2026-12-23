//! `/data`: reads entities and block entities, merges into the latter and
//! edits displays, interactions and markers.

use super::*;
use crate::entity::Slot;
use glowberry_nbt::{Compound, Tag};

const UNEDITABLE: &str = "Only displays, interactions and markers can be edited so far";

pub(super) fn register(commands: &mut Dispatcher) {
    let literal = Builder::literal;
    let target = || {
        Builder::argument(
            "target",
            CommandArgument::Entity {
                single: true,
                players_only: false,
            },
        )
        .suggests(suggest_entities)
    };
    let get = literal("get")
        .then(
            literal("entity").then(
                target().executes(entity).then(
                    Builder::argument("path", CommandArgument::NbtPath)
                        .executes(entity)
                        .then(Builder::argument("scale", CommandArgument::Double).executes(entity)),
                ),
            ),
        )
        .then(
            literal("block")
                .then(Builder::argument("pos", CommandArgument::BlockPos).executes(block)),
        );
    let nbt = || Builder::argument("nbt", CommandArgument::NbtCompound);
    let merge = literal("merge")
        .then(literal("entity").then(target().then(nbt().executes(edit))))
        .then(literal("block").then(
            Builder::argument("pos", CommandArgument::BlockPos).then(nbt().executes(merge_block)),
        ));
    let remove =
        literal("remove").then(literal("entity").then(
            target().then(Builder::argument("path", CommandArgument::NbtPath).executes(edit)),
        ));
    commands.register(
        literal("data")
            .requires(2)
            .then(get)
            .then(merge)
            .then(remove),
    );
}

/// `data merge entity` and `data remove entity`.
fn edit(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let (dim, slot) = match context.selection("target", game, source).as_slice() {
        [] => return Err(CommandError::new("argument.entity.notfound.entity")),
        [arguments::Target::Entity(dim, slot)] => (*dim, *slot),
        [_] => return Err(CommandError::new("commands.data.entity.invalid")),
        _ => return Err(CommandError::new("argument.entity.toomany")),
    };
    if slot.pool() != crate::entity::PROPS {
        return Err(CommandError::new(UNEDITABLE));
    }
    let home = game.dimension();
    game.enter(dim);
    let result = edit_entity(game, slot, context);
    let name = entity_display_name(game.world.board(), &game.entities, slot);
    game.enter(home);
    context.result.set(Some(result?));
    feedback(
        game,
        source,
        Text::translate("commands.data.entity.modified", [name.into()]),
    );
    Ok(())
}

fn edit_entity(game: &mut Game, slot: Slot, context: &Context<'_>) -> Result<i32, CommandError> {
    let before = game
        .entities
        .snapshot_data(slot)
        .ok_or_else(|| CommandError::new("argument.entity.notfound.entity"))?;
    let mut after = before.clone();
    let result = match (context.get("nbt"), context.get("path")) {
        (Some(Argument::NbtCompound(changes)), _) => {
            merge_into(&mut after, changes);
            i32::from(after != before)
        }
        (_, Some(Argument::NbtPath(path))) => path.remove(&mut after),
        _ => unreachable!("one of them is required"),
    };
    if result == 0 {
        return Err(CommandError::new("commands.data.merge.failed"));
    }
    if !game.edit_prop(slot, after) {
        return Err(CommandError::new("command.failed"));
    }
    Ok(result)
}

fn merge_into(data: &mut Compound, changes: &Compound) {
    for (key, change) in changes.iter() {
        match (data.get_mut(key), change) {
            (Some(Tag::Compound(inner)), Tag::Compound(change)) => merge_into(inner, change),
            _ => {
                data.insert(key, change.clone());
            }
        }
    }
}

/// Vanilla's integer command return value for an unscaled `data get` tag.
fn tag_result(tag: &Tag) -> i32 {
    match tag {
        Tag::Byte(n) => i32::from(*n),
        Tag::Short(n) => i32::from(*n),
        Tag::Int(n) => *n,
        Tag::Long(n) => (*n as f64).floor() as i32,
        Tag::Float(n) => f64::from(*n).floor() as i32,
        Tag::Double(n) => n.floor() as i32,
        Tag::String(s) => s.encode_utf16().count() as i32,
        Tag::List(list) => list.len() as i32,
        Tag::Compound(fields) => fields.len() as i32,
        Tag::ByteArray(a) => a.len() as i32,
        Tag::IntArray(a) => a.len() as i32,
        Tag::LongArray(a) => a.len() as i32,
    }
}

/// Formats `scale` to two decimal places by rounding the shortest decimal
/// representation half up and keeping the sign of zero, matching Java's
/// `String.format(Locale.ROOT, "%.2f", scale)`.
fn format_scale(scale: f64) -> String {
    if !scale.is_finite() {
        return if scale.is_nan() {
            "NaN".into()
        } else if scale.is_sign_negative() {
            "-Infinity".into()
        } else {
            "Infinity".into()
        };
    }
    let negative = scale.is_sign_negative();
    let raw = format!("{}", scale.abs());
    let (int_part, frac_part) = raw.split_once('.').unwrap_or((&raw, ""));
    let mut digits = Vec::with_capacity(int_part.len() + 3);
    digits.extend_from_slice(int_part.as_bytes());
    let frac = frac_part.as_bytes();
    for i in 0..2 {
        digits.push(frac.get(i).copied().unwrap_or(b'0'));
    }
    if frac.get(2).is_some_and(|&d| d >= b'5') {
        let mut carry = true;
        for d in digits.iter_mut().rev() {
            if *d == b'9' {
                *d = b'0';
            } else {
                *d += 1;
                carry = false;
                break;
            }
        }
        if carry {
            digits.insert(0, b'1');
        }
    }
    let split = digits.len() - 2;
    let mut out = String::with_capacity(digits.len() + 2);
    if negative {
        out.push('-');
    }
    out.push_str(std::str::from_utf8(&digits[..split]).unwrap());
    out.push('.');
    out.push_str(std::str::from_utf8(&digits[split..]).unwrap());
    out
}

fn entity(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let targets = context.selection("target", game, source);
    let target = match targets.as_slice() {
        [] => return Err(CommandError::new("argument.entity.notfound.entity")),
        [only] => *only,
        _ => return Err(CommandError::new("argument.entity.toomany")),
    };
    let (name, compound) = match target {
        arguments::Target::Player(conn) => {
            let Some(name) = game
                .all_players()
                .find_map(|p| (p.conn == conn).then(|| display_name(game.world.board(), p)))
            else {
                return Err(CommandError::new("argument.entity.notfound.entity"));
            };
            let Some(data) = game.snapshot_player(conn) else {
                return Err(CommandError::new("argument.entity.notfound.entity"));
            };
            (name, data)
        }
        arguments::Target::Entity(dim, slot) => {
            let home = game.dimension();
            game.enter(dim);
            let result = game.entities.snapshot_data(slot).map(|data| {
                (
                    entity_display_name(game.world.board(), &game.entities, slot),
                    data,
                )
            });
            game.enter(home);
            let Some((name, data)) = result else {
                return Err(CommandError::new("argument.entity.notfound.entity"));
            };
            (name, data)
        }
    };
    let root = Tag::compound(compound);
    let Some(Argument::NbtPath(path)) = context.get("path") else {
        let text = pretty_nbt(&root)?;
        context.result.set(Some(1));
        source.reply(
            game,
            Text::translate("commands.data.entity.query", [name.into(), text.into()]),
        );
        return Ok(());
    };
    let tag = path.only(&root)?;
    let tag = tag.as_ref();
    if let Some(&Argument::Double(scale)) = context.get("scale") {
        let Some(number) = tag.as_double() else {
            return Err(CommandError::with_args(
                "commands.data.get.invalid",
                [path.raw.to_string().into()],
                None,
            ));
        };
        let result = (number * scale).floor() as i32;
        context.result.set(Some(result));
        source.reply(
            game,
            Text::translate(
                "commands.data.entity.get",
                [
                    path.raw.to_string().into(),
                    name.into(),
                    format_scale(scale).into(),
                    result.into(),
                ],
            ),
        );
        return Ok(());
    }
    let result = tag_result(tag);
    let text = pretty_nbt(tag)?;
    context.result.set(Some(result));
    source.reply(
        game,
        Text::translate("commands.data.entity.query", [name.into(), text.into()]),
    );
    Ok(())
}

fn block(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let pos = world::resolve_block_pos(game, source, context, "pos").unwrap();
    let be = game
        .world
        .block_entity(pos)
        .ok_or_else(|| CommandError::new("commands.data.block.invalid"))?;
    let text = pretty_nbt(&Tag::compound(
        be.data.save_nbt(pos, game.world.game_time()),
    ))?;
    source.reply(
        game,
        Text::translate(
            "commands.data.block.query",
            [pos.x.into(), pos.y.into(), pos.z.into(), text.into()],
        ),
    );
    Ok(())
}

fn merge_block(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let Some(Argument::NbtCompound(changes)) = context.get("nbt") else {
        unreachable!()
    };
    let address = chain::nbt::Address::bind(game, source, context, "pos")?;
    let pos = world::resolve_block_pos(game, source, context, "pos").unwrap();
    let old = address
        .load(game)
        .ok_or_else(|| CommandError::new("commands.data.block.invalid"))?;
    let mut new = old.clone();
    merge(&mut new, changes);
    if new == old {
        return Err(CommandError::new("commands.data.merge.failed"));
    }
    world::store_data(game, pos, Box::new(new));
    game.send_block_entity(pos);
    feedback(
        game,
        source,
        Text::translate(
            "commands.data.block.modified",
            [pos.x.into(), pos.y.into(), pos.z.into()],
        ),
    );
    Ok(())
}

/// Lays `changes` over `data`, going into the compounds both have.
fn merge(data: &mut Compound, changes: &Compound) {
    for (key, change) in changes {
        match (data.get_mut(key), change.as_compound()) {
            (Some(Tag::Compound(old)), Some(change)) => merge(old, change),
            (Some(old), _) => *old = change.clone(),
            (None, _) => {
                data.insert(key, change.clone());
            }
        }
    }
}

fn format_float(n: f32) -> String {
    let mut s = n.to_string();
    if n.is_finite() && !s.contains(['.', 'e', 'E']) {
        s.push_str(".0");
    }
    s
}

fn format_double(n: f64) -> String {
    let mut s = n.to_string();
    if n.is_finite() && !s.contains(['.', 'e', 'E']) {
        s.push_str(".0");
    }
    s
}

/// Formats an NBT tag as vanilla's coloured text component (e.g. `140.0d` with
/// gold digits and red type suffixes).
fn pretty_nbt(value: &Tag) -> Result<Text, CommandError> {
    struct Pretty {
        parts: Vec<Text>,
        bytes: usize,
    }
    impl Pretty {
        fn push(&mut self, text: Text) -> Result<(), ()> {
            self.bytes += text.text.len();
            if self.bytes > 32_000 {
                return Err(());
            }
            self.parts.push(text);
            Ok(())
        }
        fn push_plain(&mut self, s: impl Into<std::borrow::Cow<'static, str>>) -> Result<(), ()> {
            self.push(Text::plain(s))
        }
        fn push_colored(
            &mut self,
            s: impl Into<std::borrow::Cow<'static, str>>,
            color: &'static str,
        ) -> Result<(), ()> {
            self.push(Text::plain(s).color(color))
        }
        fn push_quoted(&mut self, s: &str, color: &'static str) -> Result<(), ()> {
            let (quote, quote_str) = if s.contains('"') && !s.contains('\'') {
                ('\'', "'")
            } else {
                ('"', "\"")
            };
            let mut escaped = String::with_capacity(s.len());
            for ch in s.chars() {
                if ch == '\\' || ch == quote {
                    escaped.push('\\');
                }
                escaped.push(ch);
            }
            self.push_plain(quote_str)?;
            self.push_colored(escaped, color)?;
            self.push_plain(quote_str)
        }
        fn visit(&mut self, tag: &Tag, depth: usize) -> Result<(), ()> {
            if depth >= 64 {
                return Err(());
            }
            match tag {
                Tag::String(s) => self.push_quoted(s, "green"),
                Tag::Byte(n) => {
                    self.push_colored(n.to_string(), "gold")?;
                    self.push_colored("b", "red")
                }
                Tag::Short(n) => {
                    self.push_colored(n.to_string(), "gold")?;
                    self.push_colored("s", "red")
                }
                Tag::Int(n) => self.push_colored(n.to_string(), "gold"),
                Tag::Long(n) => {
                    self.push_colored(n.to_string(), "gold")?;
                    self.push_colored("L", "red")
                }
                Tag::Float(n) => {
                    self.push_colored(format_float(*n), "gold")?;
                    self.push_colored("f", "red")
                }
                Tag::Double(n) => {
                    self.push_colored(format_double(*n), "gold")?;
                    self.push_colored("d", "red")
                }
                Tag::List(list) => {
                    self.push_plain("[")?;
                    for (i, item) in list.iter().enumerate() {
                        if i > 0 {
                            self.push_plain(",")?;
                            self.push_plain(" ")?;
                        }
                        self.visit(item, depth + 1)?;
                    }
                    self.push_plain("]")
                }
                Tag::Compound(fields) => {
                    self.push_plain("{")?;
                    for (i, (key, item)) in fields.iter().enumerate() {
                        if i > 0 {
                            self.push_plain(",")?;
                            self.push_plain(" ")?;
                        }
                        if !key.is_empty()
                            && key.bytes().all(|b| {
                                b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'+')
                            })
                        {
                            self.push_colored(key.to_owned(), "aqua")?;
                        } else {
                            self.push_quoted(key, "aqua")?;
                        }
                        self.push_plain(":")?;
                        self.push_plain(" ")?;
                        self.visit(item, depth + 1)?;
                    }
                    self.push_plain("}")
                }
                Tag::ByteArray(bytes) => {
                    self.push_plain("[")?;
                    self.push_colored("B", "red")?;
                    self.push_plain(";")?;
                    if !bytes.is_empty() {
                        self.push_plain(" ")?;
                    }
                    for (i, n) in bytes.iter().enumerate() {
                        if i > 0 {
                            self.push_plain(",")?;
                            self.push_plain(" ")?;
                        }
                        self.push_colored(n.to_string(), "gold")?;
                        self.push_colored("b", "red")?;
                    }
                    self.push_plain("]")
                }
                Tag::IntArray(ints) => {
                    self.push_plain("[")?;
                    self.push_colored("I", "red")?;
                    self.push_plain(";")?;
                    if !ints.is_empty() {
                        self.push_plain(" ")?;
                    }
                    for (i, n) in ints.iter().enumerate() {
                        if i > 0 {
                            self.push_plain(",")?;
                            self.push_plain(" ")?;
                        }
                        self.push_colored(n.to_string(), "gold")?;
                    }
                    self.push_plain("]")
                }
                Tag::LongArray(longs) => {
                    self.push_plain("[")?;
                    self.push_colored("L", "red")?;
                    self.push_plain(";")?;
                    if !longs.is_empty() {
                        self.push_plain(" ")?;
                    }
                    for (i, n) in longs.iter().enumerate() {
                        if i > 0 {
                            self.push_plain(",")?;
                            self.push_plain(" ")?;
                        }
                        self.push_colored(n.to_string(), "gold")?;
                        self.push_colored("L", "red")?;
                    }
                    self.push_plain("]")
                }
            }
        }
    }
    let mut out = Pretty {
        parts: Vec::new(),
        bytes: 0,
    };
    if out.visit(value, 0).is_err() {
        return Err(CommandError::new("parsing.nbt_too_complex"));
    }
    let mut text = Text::plain("");
    text.extra = out.parts;
    Ok(text)
}

// Leave room for modified UTF-8 expansion in a single chat component.
pub(super) fn snbt(value: &Tag) -> Result<String, CommandError> {
    snbt_within(value, 32_000).ok_or_else(|| CommandError::new("parsing.nbt_too_complex"))
}

/// A tag's SNBT, unless it takes more than about `limit` bytes.
pub(super) fn snbt_within(value: &Tag, limit: usize) -> Option<String> {
    fn quoted(s: &str) -> String {
        let json = serde_json::to_string(s).unwrap();
        if s.contains('"') && !s.contains('\'') {
            format!("'{}'", json[1..json.len() - 1].replace("\\\"", "\""))
        } else {
            json
        }
    }
    fn append(out: &mut String, tag: &Tag, depth: usize, limit: usize) -> std::fmt::Result {
        use std::fmt::Write;
        if depth >= 64 || out.len() > limit {
            return Err(std::fmt::Error);
        }
        match tag {
            Tag::String(s) => out.push_str(&quoted(s)),
            Tag::Byte(n) => write!(out, "{n}b")?,
            Tag::Short(n) => write!(out, "{n}s")?,
            Tag::Int(n) => write!(out, "{n}")?,
            Tag::Long(n) => write!(out, "{n}L")?,
            Tag::Float(n) => write!(out, "{}f", format_float(*n))?,
            Tag::Double(n) => write!(out, "{}d", format_double(*n))?,
            Tag::List(list) => {
                out.push('[');
                for (i, item) in list.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    append(out, item, depth + 1, limit)?;
                }
                out.push(']');
            }
            Tag::Compound(fields) => {
                out.push('{');
                for (i, (key, item)) in fields.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    if !key.is_empty()
                        && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                    {
                        out.push_str(key);
                    } else {
                        out.push_str(&quoted(key));
                    }
                    out.push(':');
                    append(out, item, depth + 1, limit)?;
                }
                out.push('}');
            }
            Tag::ByteArray(bytes) => array(out, 'B', bytes, "B", limit)?,
            Tag::IntArray(ints) => array(out, 'I', ints, "", limit)?,
            Tag::LongArray(longs) => array(out, 'L', longs, "L", limit)?,
        }
        Ok(())
    }
    fn array(
        out: &mut String,
        kind: char,
        values: &[impl std::fmt::Display],
        suffix: &str,
        limit: usize,
    ) -> std::fmt::Result {
        use std::fmt::Write;
        write!(out, "[{kind};")?;
        for (i, n) in values.iter().enumerate() {
            if out.len() > limit {
                return Err(std::fmt::Error);
            }
            if i > 0 {
                out.push(',');
            }
            write!(out, "{n}{suffix}")?;
        }
        out.push(']');
        Ok(())
    }
    let mut out = String::new();
    let written = append(&mut out, value, 0, limit).is_ok();
    (written && out.len() <= limit).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use glowberry_data::packets::play::clientbound;
    use glowberry_nbt::Tag;
    use glowberry_protocol::{
        Reader,
        item::ItemStack,
        nbt::{Limits, read_network_slice},
    };
    use uuid::Uuid;

    use crate::{
        game::{
            Joining,
            entity_chunks::tests::{TestWorld, load, open_game},
        },
        net::play_channel,
        world::chunk::ChunkPos,
    };

    fn decode_hex_chat(hex: &str) -> Tag {
        let bytes: Vec<u8> = hex
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect();
        let mut slice = bytes.as_slice();
        read_network_slice(&mut slice, Limits::network()).unwrap()
    }

    fn drain_chat(rx: &mut crate::net::OutboundReceiver) -> Vec<Tag> {
        let mut out = Vec::new();
        while let Ok(packet) = rx.try_recv() {
            let mut reader = Reader::new(&packet);
            if reader.varint().unwrap() == clientbound::SYSTEM_CHAT {
                let mut payload = reader.bytes(reader.remaining()).unwrap();
                out.push(read_network_slice(&mut payload, Limits::network()).unwrap());
            }
        }
        out
    }

    /// Unwrap heterogeneous NBT list element `{ "": v }` into `v`.
    fn unwrap_arg(tag: &Tag) -> &Tag {
        if let Some(c) = tag.as_compound()
            && c.len() == 1
            && let Some(v) = c.get("")
        {
            return v;
        }
        tag
    }

    fn translation_key(tag: &Tag) -> Option<(&str, &[Tag])> {
        let c = tag.as_compound()?;
        if let Some(key) = c.str("translate") {
            return Some((key, c.list("with").unwrap_or(&[])));
        }
        if let Some(extra) = c.list("extra")
            && let Some(first) = extra.first()
        {
            return translation_key(first);
        }
        None
    }

    fn flatten_text(tag: &Tag) -> String {
        fn walk(tag: &Tag, out: &mut String) {
            match unwrap_arg(tag) {
                Tag::String(s) => out.push_str(s),
                Tag::Compound(c) => {
                    if let Some(s) = c.str("text") {
                        out.push_str(s);
                    }
                    if let Some(extra) = c.list("extra") {
                        for item in extra {
                            walk(item, out);
                        }
                    }
                }
                _ => {}
            }
        }
        let mut out = String::new();
        walk(tag, &mut out);
        out
    }

    fn parse_snbt_value(text: &str) -> Tag {
        probe_tag(&format!("{{v:{text}}}"))
            .remove("v")
            .unwrap_or_else(|| panic!("missing parsed SNBT value for `{text}`"))
    }

    fn tags_equal(a: &Tag, b: &Tag) -> bool {
        match (a, b) {
            (Tag::Compound(ac), Tag::Compound(bc)) => {
                ac.len() == bc.len()
                    && ac
                        .iter()
                        .all(|(k, av)| bc.get(k).is_some_and(|bv| tags_equal(av, bv)))
            }
            (Tag::List(al), Tag::List(bl)) => {
                al.len() == bl.len() && al.iter().zip(bl).all(|(av, bv)| tags_equal(av, bv))
            }
            _ => a == b,
        }
    }

    fn run_and_capture(game: &mut Game, cmd: &str) -> Option<(bool, i32)> {
        let parsed = game.commands.dispatcher.parse(cmd, 0, 4);
        if let Some(run_cmd) = parsed.execute.filter(|_| parsed.cursor == cmd.len()) {
            let mut outcome = None;
            run::line(
                game,
                Sender::Player(0),
                cmd,
                &parsed.context,
                run_cmd,
                |n| {
                    outcome = Some(match n {
                        Some(v) => (true, v),
                        None => (false, 0),
                    });
                },
            );
            outcome
        } else {
            let err = parsed.error.unwrap_or_else(|| {
                let key = if parsed.cursor != cmd.len() && parsed.node != 0 {
                    "command.unknown.argument"
                } else {
                    "command.unknown.command"
                };
                CommandError::at(key, parsed.cursor)
            });
            err.send(game, Sender::Player(0), cmd);
            None
        }
    }

    #[test]
    fn format_scale_matches_java() {
        for (input, expected) in [
            (1.005, "1.01"),
            (0.285, "0.29"),
            (-0.001, "-0.00"),
            (-0.0, "-0.00"),
            (0.0, "0.00"),
            (2.675, "2.68"),
            (0.005, "0.01"),
            (9.995, "10.00"),
            (1e12, "1000000000000.00"),
        ] {
            assert_eq!(format_scale(input), expected, "{input}");
        }
    }

    /// `data get entity` works on both players and non-player entities for no
    /// path, a path, a scaled path, passengers, arrays, dying mobs and errors.
    #[test]
    fn data_get_entity_works_for_players_and_mobs() {
        let dir =
            TestWorld(std::env::temp_dir().join(format!("glowberry-data-get-{}", Uuid::new_v4())));
        let mut game = open_game(&dir.0);
        let uuid = Uuid::from_u128(1);
        game.shared.admin.write().unwrap().op(uuid, "alice".into());
        let (out, mut rx) = play_channel();
        game.join(
            Joining {
                conn: 1,
                ip: std::net::Ipv4Addr::LOCALHOST.into(),
                uuid,
                name: "alice".into(),
                properties: Vec::new(),
                client: Default::default(),
                out,
            },
            Ok(None),
        );
        load(&mut game, ChunkPos { x: 0, z: 0 });
        game.players[0].position = [0.5, 140.0, 2.5];
        game.players[0].set_motion([0.0, -0.5, 0.25]);
        game.players[0].on_ground = true;
        dispatch(
            &mut game,
            Sender::Player(0),
            r#"summon pig 1 140 2 {NoAI:1b,Tags:["p1"],Health:7.5f}"#,
            4,
        );
        dispatch(
            &mut game,
            Sender::Player(0),
            r#"summon pig 3 140 2 {NoAI:1b,Tags:["rider"],Passengers:[{id:"minecraft:chicken",NoAI:1b,Tags:["seat"]}]}"#,
            4,
        );
        dispatch(&mut game, Sender::Player(0), "give @s diamond_sword 1", 4);
        drain_chat(&mut rx);

        for (cmd, expected_outcome, expected_key) in [
            (
                "data get entity @s OnGround",
                Some((true, 1)),
                "commands.data.entity.query",
            ),
            (
                "execute if data entity @s {OnGround:1b}",
                Some((true, 1)),
                "commands.execute.conditional.pass_count",
            ),
            (
                "data get entity @s UUID[3]",
                Some((true, 1)),
                "commands.data.entity.query",
            ),
            (
                "execute if data entity @s UUID[3]",
                Some((true, 1)),
                "commands.execute.conditional.pass_count",
            ),
            (
                "execute if data entity @s UUID[5]",
                Some((false, 0)),
                "commands.execute.conditional.fail",
            ),
            (
                "data get entity @s EnderItems",
                Some((true, 0)),
                "commands.data.entity.query",
            ),
            (
                "data get entity @s SleepTimer",
                Some((true, 0)),
                "commands.data.entity.query",
            ),
            (
                "data get entity @s seenCredits",
                Some((true, 0)),
                "commands.data.entity.query",
            ),
            (
                "data get entity @s HurtTime",
                Some((true, 0)),
                "commands.data.entity.query",
            ),
            (
                "data get entity @s equipment",
                Some((false, 0)),
                "arguments.nbtpath.nothing_found",
            ),
            (
                "data get entity @s Pos[1] 2",
                Some((true, 280)),
                "commands.data.entity.get",
            ),
            (
                "data get entity @s Motion[1] 3",
                Some((true, -2)),
                "commands.data.entity.get",
            ),
            (
                "data get entity @s SelectedItem.count",
                Some((true, 1)),
                "commands.data.entity.query",
            ),
            (
                "data get entity @e[tag=p1,limit=1]",
                Some((true, 1)),
                "commands.data.entity.query",
            ),
            (
                "data get entity @e[tag=p1,limit=1] id",
                Some((false, 0)),
                "arguments.nbtpath.nothing_found",
            ),
            (
                "data get entity @e[tag=rider,limit=1] Passengers",
                Some((true, 1)),
                "commands.data.entity.query",
            ),
            (
                "data get entity @e[tag=rider,limit=1] Passengers[0].id",
                Some((true, 17)),
                "commands.data.entity.query",
            ),
            (
                "data get entity @e[tag=p1,limit=1] Health 2",
                Some((true, 15)),
                "commands.data.entity.get",
            ),
            (
                "data get entity @e[tag=p1,limit=1] Missing",
                Some((false, 0)),
                "arguments.nbtpath.nothing_found",
            ),
            (
                "data get entity @e[tag=p1,limit=1] Pos[]",
                Some((false, 0)),
                "commands.data.get.multiple",
            ),
            (
                "data get entity @e[tag=p1,limit=1] Tags[0] 2",
                Some((false, 0)),
                "commands.data.get.invalid",
            ),
            (
                "data get entity @e[tag=none,limit=1]",
                Some((false, 0)),
                "argument.entity.notfound.entity",
            ),
            (
                "data get entity @e[tag=p1]",
                None,
                "argument.entity.toomany",
            ),
        ] {
            drain_chat(&mut rx);
            assert_eq!(run_and_capture(&mut game, cmd), expected_outcome, "{cmd}");
            let chat = drain_chat(&mut rx);
            let (key, _) = translation_key(&chat[0]).unwrap();
            assert_eq!(key, expected_key, "{cmd}");
        }

        // A dying mob (0 health, still in death animation) still answers `data get entity` by UUID.
        let pig_slot = game
            .entities
            .mob_slots()
            .find(|&s| {
                game.entities
                    .mob(s)
                    .extra
                    .as_ref()
                    .and_then(|e| e.list("Tags"))
                    .is_some_and(|t| t.iter().any(|v| v.as_str() == Some("p1")))
            })
            .unwrap();
        let pig_uuid = Uuid::from_u128(game.entities.identity(pig_slot).1);
        game.entities.mob_mut(pig_slot).health = 0.0;
        drain_chat(&mut rx);
        let dying_cmd = format!("data get entity {pig_uuid} Health");
        assert_eq!(run_and_capture(&mut game, &dying_cmd), Some((true, 0)));
        let chat = drain_chat(&mut rx);
        let (key, args) = translation_key(&chat[0]).unwrap();
        assert_eq!(key, "commands.data.entity.query");
        assert_eq!(flatten_text(&args[1]), "0.0f");
        assert_eq!(parse_snbt_value(&flatten_text(&args[1])), Tag::Float(0.0));

        // Doubles format with `.0d` in coloured NBT components (`140.0d`).
        drain_chat(&mut rx);
        assert_eq!(
            run_and_capture(&mut game, "data get entity @s Pos[1]"),
            Some((true, 140))
        );
        let chat = drain_chat(&mut rx);
        let (key, args) = translation_key(&chat[0]).unwrap();
        assert_eq!(key, "commands.data.entity.query");
        assert_eq!(flatten_text(&args[1]), "140.0d");
        let extra = args[1].as_compound().unwrap().list("extra").unwrap();
        assert_eq!(extra[0].as_compound().unwrap().str("color"), Some("gold"));
        assert_eq!(extra[0].as_compound().unwrap().str("text"), Some("140.0"));
        assert_eq!(extra[1].as_compound().unwrap().str("color"), Some("red"));
        assert_eq!(extra[1].as_compound().unwrap().str("text"), Some("d"));

        // `/time add` and `/time set <marker>` past 2^31 ticks reduce modulo i32::MAX.
        assert_eq!(
            run_and_capture(&mut game, "time set 2147483647"),
            Some((true, 2_147_483_647)),
        );
        assert_eq!(
            run_and_capture(&mut game, "time add 2147483647"),
            Some((true, 0)),
        );
        assert_eq!(
            run_and_capture(&mut game, "time set day"),
            Some((true, 1706)),
        );
        assert_eq!(
            run_and_capture(&mut game, "time add -2147483648"),
            Some((true, 1705)),
        );
        game.world.shutdown();
    }

    /// Replay the `time-data` fixture from `tools/scoreboard-probe` against Glowberry.
    #[test]
    fn time_and_data_get_match_vanilla() {
        let Some(path) = std::env::var_os("GLOWBERRY_TIME_DATA_TRACE") else {
            return;
        };
        let trace = std::fs::read_to_string(path).unwrap();
        let dir =
            TestWorld(std::env::temp_dir().join(format!("glowberry-time-data-{}", Uuid::new_v4())));
        let mut game = open_game(&dir.0);
        let alice_uuid = Uuid::from_u128(1);
        let bob_uuid = Uuid::from_u128(2);
        game.shared
            .admin
            .write()
            .unwrap()
            .op(alice_uuid, "alice".into());
        let (out_a, mut rx_a) = play_channel();
        game.join(
            Joining {
                conn: 1,
                ip: std::net::Ipv4Addr::LOCALHOST.into(),
                uuid: alice_uuid,
                name: "alice".into(),
                properties: Vec::new(),
                client: Default::default(),
                out: out_a,
            },
            Ok(None),
        );
        let (out_b, _rx_b) = play_channel();
        game.join(
            Joining {
                conn: 2,
                ip: std::net::Ipv4Addr::LOCALHOST.into(),
                uuid: bob_uuid,
                name: "witness".into(),
                properties: Vec::new(),
                client: Default::default(),
                out: out_b,
            },
            Ok(None),
        );
        game.world.set_day_time(0);
        load(&mut game, ChunkPos { x: 0, z: 0 });
        game.players[0].position = [0.5, 140.0, 2.5];
        game.players[1].position = [0.5, 140.0, 2.5];
        drain_chat(&mut rx_a);

        let mut lines = trace.lines().peekable();
        while let Some(line) = lines.next() {
            if let Some(setup) = line.strip_prefix("setup\t") {
                dispatch(&mut game, Sender::Player(0), setup, 4);
                drain_chat(&mut rx_a);
                continue;
            }
            if let Some(phase) = line.strip_prefix("phase\t") {
                match phase {
                    "player-empty" => {
                        game.players[0].position = [0.5, 140.0, 2.5];
                        game.players[0].set_motion([0.0, -0.5, 0.25]);
                        game.players[0].on_ground = true;
                        let hand = 36 + game.players[0].inventory.selected();
                        game.players[0].inventory.set_slot(hand, ItemStack::EMPTY);
                        drain_chat(&mut rx_a);
                    }
                    "player-sword" => {
                        dispatch(&mut game, Sender::Player(0), "give @s diamond_sword 1", 4);
                        drain_chat(&mut rx_a);
                    }
                    _ => {}
                }
                continue;
            }
            let Some(cmd) = line.strip_prefix("cmd\t") else {
                continue;
            };
            let mut expected_packets = Vec::new();
            let mut expected_outcome = None;
            while lines.peek().is_some_and(|l| {
                !l.starts_with("cmd\t") && !l.starts_with("phase\t") && !l.starts_with("setup\t")
            }) {
                let row = lines.next().unwrap();
                if let Some(hex) = row.strip_prefix("packet\t") {
                    expected_packets.push(decode_hex_chat(hex));
                } else if let Some(rest) = row.strip_prefix("outcome\t") {
                    let (ok, val) = rest.split_once('\t').unwrap();
                    expected_outcome = Some((ok == "true", val.parse::<i32>().unwrap()));
                }
            }

            drain_chat(&mut rx_a);
            let actual_outcome = run_and_capture(&mut game, cmd);
            let actual_packets = drain_chat(&mut rx_a);

            if cmd == "time query gametime" {
                let expected_gt = (game.world.game_time() % i64::from(i32::MAX)) as i32;
                assert_eq!(actual_outcome, Some((true, expected_gt)), "{cmd}");
                let (key, args) = translation_key(&actual_packets[0]).unwrap();
                assert_eq!(key, "commands.time.query.gametime", "{cmd}");
                assert_eq!(
                    unwrap_arg(&args[0]),
                    &Tag::Long(game.world.game_time()),
                    "{cmd}"
                );
                continue;
            }

            // Root compound filters (`{NoAI:1b}`, `{OnGround:1b}`) return the
            // total key count of the entity's compound, which varies slightly
            // with optional vanilla fields.
            let is_root_filter = cmd.ends_with(" {NoAI:1b}") || cmd.ends_with(" {OnGround:1b}");
            if is_root_filter {
                let Some((true, n)) = actual_outcome else {
                    panic!("{cmd}: expected success, got {actual_outcome:?}");
                };
                assert!(n > 0, "{cmd}: expected non-empty compound");
            } else {
                assert_eq!(
                    actual_outcome, expected_outcome,
                    "outcome mismatch for `{cmd}`"
                );
            }

            assert!(
                !actual_packets.is_empty(),
                "expected feedback packet for `{cmd}`"
            );
            let (exp_key, exp_args) =
                translation_key(&expected_packets[0]).expect("vanilla translation key");
            let (act_key, act_args) =
                translation_key(&actual_packets[0]).expect("glowberry translation key");
            assert_eq!(act_key, exp_key, "translation key mismatch for `{cmd}`");
            assert_eq!(
                act_args.len(),
                exp_args.len(),
                "arg count mismatch for `{cmd}`"
            );

            if cmd.starts_with("time ") || cmd.contains(" run time ") {
                for (i, (a, e)) in act_args.iter().zip(exp_args).enumerate() {
                    assert_eq!(
                        unwrap_arg(a),
                        unwrap_arg(e),
                        "time arg {i} mismatch for `{cmd}`"
                    );
                }
            } else if exp_key == "commands.data.entity.get" {
                // [path, entity_name, scale_str, result_int]
                assert_eq!(unwrap_arg(&act_args[0]), unwrap_arg(&exp_args[0]), "{cmd}");
                assert_eq!(unwrap_arg(&act_args[2]), unwrap_arg(&exp_args[2]), "{cmd}");
                assert_eq!(unwrap_arg(&act_args[3]), unwrap_arg(&exp_args[3]), "{cmd}");
            } else if exp_key == "commands.data.entity.query" {
                let exp_tag = parse_snbt_value(&flatten_text(&exp_args[1]));
                let act_tag = parse_snbt_value(&flatten_text(&act_args[1]));
                let is_whole_entity = cmd
                    .rsplit_once("data get entity ")
                    .is_some_and(|(_, rest)| !rest.contains(' '))
                    || is_root_filter;
                if is_whole_entity {
                    let act_c = act_tag.as_compound().expect("entity compound");
                    assert!(
                        !act_c.contains("id"),
                        "root `id` must be absent for `{cmd}`"
                    );
                } else if cmd.ends_with(" Passengers") {
                    let exp_list = exp_tag.as_list().expect("vanilla Passengers list");
                    let act_list = act_tag.as_list().expect("glowberry Passengers list");
                    assert_eq!(act_list.len(), exp_list.len(), "{cmd}");
                    for (a, e) in act_list.iter().zip(exp_list) {
                        let ac = a.as_compound().expect("passenger compound");
                        let ec = e.as_compound().expect("vanilla passenger compound");
                        assert_eq!(ac.str("id"), ec.str("id"), "{cmd}");
                        assert_eq!(ac.get("Tags"), ec.get("Tags"), "{cmd}");
                    }
                } else if cmd.ends_with(" UUID") && !cmd.contains("@s") {
                    assert_eq!(act_tag.as_int_array().map(<[i32]>::len), Some(4), "{cmd}");
                } else {
                    fn has_compound(tag: &Tag) -> bool {
                        match tag {
                            Tag::Compound(_) => true,
                            Tag::List(list) => list.iter().any(has_compound),
                            _ => false,
                        }
                    }
                    assert!(
                        tags_equal(&act_tag, &exp_tag),
                        "query value mismatch for `{cmd}`:\n  actual:   {act_tag:?}\n  expected: {exp_tag:?}"
                    );
                    if !has_compound(&exp_tag) {
                        assert_eq!(
                            flatten_text(&act_args[1]),
                            flatten_text(&exp_args[1]),
                            "formatted query text mismatch for `{cmd}`"
                        );
                    }
                }
            } else if exp_key == "commands.scoreboard.players.get.success" {
                assert_eq!(
                    flatten_text(&act_args[0]),
                    flatten_text(&exp_args[0]),
                    "{cmd}"
                );
                assert_eq!(unwrap_arg(&act_args[1]), unwrap_arg(&exp_args[1]), "{cmd}");
            } else {
                for (i, (a, e)) in act_args.iter().zip(exp_args).enumerate() {
                    assert_eq!(
                        unwrap_arg(a),
                        unwrap_arg(e),
                        "error arg {i} mismatch for `{cmd}`"
                    );
                }
            }
        }
        game.world.shutdown();
    }
}
