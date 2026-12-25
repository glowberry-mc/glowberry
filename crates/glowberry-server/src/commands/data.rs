//! `/data`: reads and edits what blocks, entities and storages save. Built
//! to the datapack probe's `/data` recordings.

use super::*;
use chain::nbt::Address;
use glowberry_nbt::{Compound, Tag};
use path::{Draft, Path};

/// Puts what comes after `name` behind each kind of thing that holds NBT.
fn holders(node: Builder, name: &'static str, then: impl Fn(Builder) -> Builder) -> Builder {
    let literal = Builder::literal;
    let entity = CommandArgument::Entity {
        single: true,
        players_only: false,
    };
    node.then(literal("entity").then(then(Builder::argument(name, entity))))
        .then(literal("block").then(then(Builder::argument(name, CommandArgument::BlockPos))))
        .then(literal("storage").then(then(chain::storage(name))))
}

pub(super) fn register(commands: &mut Dispatcher) {
    let literal = Builder::literal;
    let path = |name| Builder::argument(name, CommandArgument::NbtPath);
    let index = |name| {
        Builder::argument(
            name,
            CommandArgument::Integer {
                min: None,
                max: None,
            },
        )
    };
    let sources = |node: Builder| {
        let from = holders(literal("from"), "source", |source| {
            source
                .executes(modify)
                .then(path("sourcePath").executes(modify))
        });
        let string = holders(literal("string"), "source", |source| {
            source.executes(modify).then(
                path("sourcePath").executes(modify).then(
                    index("start")
                        .executes(modify)
                        .then(index("end").executes(modify)),
                ),
            )
        });
        let value = Builder::argument("value", CommandArgument::NbtTag).executes(modify);
        node.then(from)
            .then(string)
            .then(compute::sources(modify, false))
            .then(literal("value").then(value))
    };
    let get = holders(literal("get"), "target", |target| {
        target.executes(get).then(
            path("path")
                .executes(get)
                .then(Builder::argument("scale", CommandArgument::Double).executes(get)),
        )
    });
    let merge = holders(literal("merge"), "target", |target| {
        target.then(Builder::argument("nbt", CommandArgument::NbtCompound).executes(merge))
    });
    let modify = holders(literal("modify"), "target", |target| {
        let mut to = path("targetPath").then(literal("insert").then(sources(index("index"))));
        for name in ["prepend", "append", "set", "merge"] {
            to = to.then(sources(literal(name)));
        }
        target.then(to)
    });
    let remove = holders(literal("remove"), "target", |target| {
        target.then(path("path").executes(remove))
    });
    commands.register(
        literal("data")
            .requires(2)
            .then(merge)
            .then(get)
            .then(remove)
            .then(modify),
    );
}

fn path<'a>(context: &'a Context<'_>, name: &str) -> Option<&'a Path> {
    match context.get(name) {
        Some(Argument::NbtPath(path)) => Some(path),
        _ => None,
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

fn get(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let address = Address::bind(game, source, context, "target")?;
    let heard = source.is_heard();
    let path = path(context, "path");
    let scale = match context.get("scale") {
        Some(&Argument::Double(scale)) => Some(scale),
        _ => None,
    };
    let (result, text) = address.view(game, |data| {
        let Some(path) = path else {
            return Ok((1, heard.then(|| snbt::pretty(data))));
        };
        let tag = path.only(data)?;
        let Some(scale) = scale else {
            return Ok((tag_result(&tag), heard.then(|| snbt::pretty(&tag))));
        };
        let Some(number) = tag.as_double() else {
            return Err(CommandError::with_args(
                "commands.data.get.invalid",
                [path.raw.to_string().into()],
                None,
            ));
        };
        Ok(((number * scale).floor() as i32, None))
    })??;
    context.result.set(Some(result));
    if !heard {
        return Ok(());
    }
    let (kind, mut args) = address.describe(game);
    if let (Some(path), Some(scale)) = (path, scale) {
        args.insert(0, path.raw.to_string().into());
        args.push(format_scale(scale).into());
        args.push(result.into());
    }
    let form = if let Some(text) = text {
        args.push(text.into());
        "query"
    } else {
        "get"
    };
    source.reply(
        game,
        Text::translate(format!("commands.data.{kind}.{form}"), args),
    );
    Ok(())
}

/// Edits the target, then says what became of it.
fn edit(
    game: &mut Game,
    source: Sender,
    context: &Context<'_>,
    change: impl FnOnce(&mut Draft<'_>) -> Result<usize, CommandError>,
) -> Result<(), CommandError> {
    let address = Address::bind(game, source, context, "target")?;
    let changed = address.edit(game, change)?;
    if changed == 0 {
        return Err(CommandError::new("commands.data.merge.failed"));
    }
    context.result.set(Some(changed as i32));
    if source.is_heard() {
        let (kind, args) = address.describe(game);
        feedback(
            game,
            source,
            Text::translate(format!("commands.data.{kind}.modified"), args),
        );
    }
    Ok(())
}

fn merge(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let Some(Argument::NbtCompound(changes)) = context.get("nbt") else {
        unreachable!()
    };
    edit(game, source, context, |draft| {
        let data = draft.tag.as_compound_mut();
        let data = data.expect("the whole is an object");
        *draft.changed = merge_into(data, changes);
        Ok((*draft.changed).into())
    })
}

fn remove(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let path = path(context, "path").expect("required");
    edit(game, source, context, |draft| Ok(path.remove(draft)))
}

/// How something found goes where it is wanted.
#[derive(Clone, Copy)]
pub(in crate::game) enum Copying {
    Replace,
    Append,
    Merge,
}

/// Copies what `from` finds in `source` to `to`, and says whether that
/// changed anything. What doesn't fit there is left out.
pub(in crate::game) fn copy(
    from: &Path,
    source: &Tag,
    to: &Path,
    data: &mut Tag,
    how: Copying,
) -> bool {
    let Ok(values) = from.find(source) else {
        return false;
    };
    let values: Vec<_> = values.into_iter().map(Cow::into_owned).collect();
    let Some(last) = values.last().filter(|_| to.check_depth(&values).is_ok()) else {
        return false;
    };
    let mut changed = false;
    let draft = &mut Draft {
        tag: data,
        changed: &mut changed,
    };
    let edited = match how {
        Copying::Replace => to.set(draft, last),
        Copying::Append => to.edit(draft, &Tag::list(Vec::<Tag>::new()), &values, |tag| {
            let len = path::items(tag);
            Ok(len.is_some_and(|len| path::splice(tag, len..len, &values) > 0))
        }),
        Copying::Merge => to.edit(draft, &Tag::compound(Compound::new()), &values, |tag| {
            let Tag::Compound(old) = tag else {
                return Ok(false);
            };
            let mut changed = false;
            for change in values.iter().filter_map(Tag::as_compound) {
                changed |= merge_into(old, change);
            }
            Ok(changed)
        }),
    };
    edited.is_ok_and(|count| count > 0) || changed
}

/// Lays `changes` over `data`, going into the objects both have, and says
/// whether that changed anything.
pub(in crate::game) fn merge_into(data: &mut Compound, changes: &Compound) -> bool {
    let mut changed = false;
    for (key, change) in changes {
        match (data.get_mut(key), change) {
            (Some(Tag::Compound(old)), Tag::Compound(change)) => changed |= merge_into(old, change),
            (Some(old), _) if old == change => {}
            _ => {
                data.insert(key, change.clone());
                changed = true;
            }
        }
    }
    changed
}

fn modify(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let path = path(context, "targetPath").expect("required");
    // The target comes first when neither is there.
    Address::bind(game, source, context, "target")?;
    let values = values(game, source, context)?;
    edit(game, source, context, |draft| {
        if context.has_literal("merge") {
            return combine(path, draft, &values);
        }
        path.check_depth(&values)?;
        if context.has_literal("set") {
            return path.set(draft, values.last().expect("a source finds something"));
        }
        let index = match context.get("index") {
            Some(&Argument::Int(index)) => index,
            _ if context.has_literal("prepend") => 0,
            _ => -1,
        };
        path.edit(draft, &Tag::list(Vec::<Tag>::new()), &values, |tag| {
            let Some(len) = path::items(tag) else {
                return Err(unexpected("commands.data.modify.expected_list", tag));
            };
            if !values.iter().any(|value| path::holds(tag, value)) {
                return Ok(false);
            }
            // From the end, minus one is after the last.
            let at = if index < 0 {
                len as i64 + i64::from(index) + 1
            } else {
                index.into()
            };
            let Some(at) = usize::try_from(at).ok().filter(|&at| at <= len) else {
                return Err(CommandError::with_args(
                    "commands.data.modify.invalid_index",
                    [(at as i32).into()],
                    None,
                ));
            };
            path::splice(tag, at..at, &values);
            Ok(true)
        })
    })
}

/// `data modify ... merge`, where every source has to be an object.
fn combine(path: &Path, draft: &mut Draft<'_>, values: &[Tag]) -> Result<usize, CommandError> {
    let object = |tag: &Tag| unexpected("commands.data.modify.expected_object", tag);
    let mut changes = Compound::new();
    for value in values {
        merge_into(
            &mut changes,
            value.as_compound().ok_or_else(|| object(value))?,
        );
    }
    let changes = [Tag::compound(changes)];
    path.check_depth(&changes)?;
    path.edit(draft, &Tag::compound(Compound::new()), &changes, |tag| {
        if let (Tag::Compound(old), [Tag::Compound(changes)]) = (&mut *tag, &changes) {
            Ok(merge_into(old, changes))
        } else {
            Err(object(tag))
        }
    })
}

fn unexpected(key: &'static str, tag: &Tag) -> CommandError {
    let text = snbt::write(tag, 32_000).unwrap_or_else(|| "<...>".to_owned());
    CommandError::with_args(key, [text.into()], None)
}

/// What `data modify` puts in place, at least one.
fn values(
    game: &mut Game,
    sender: Sender,
    context: &Context<'_>,
) -> Result<Vec<Tag>, CommandError> {
    if let Some(Argument::NbtTag(value)) = context.get("value") {
        return Ok(vec![value.clone()]);
    }
    if let Some(number) = compute::value(game, sender, context)? {
        return Ok(vec![number]);
    }
    let bound = |name| match context.get(name) {
        Some(&Argument::Int(n)) => Some(n),
        _ => None,
    };
    let path = path(context, "sourcePath");
    let string = context.has_literal("string");
    Address::bind(game, sender, context, "source")?.view(game, |data| {
        let found = match path {
            Some(path) => path.find(data)?,
            None => vec![Cow::Borrowed(data)],
        };
        found
            .into_iter()
            .map(|tag| {
                if string {
                    cut(&tag, bound("start"), bound("end")).map(Tag::string)
                } else {
                    Ok(tag.into_owned())
                }
            })
            .collect()
    })?
}

/// Part of some text, or of how a number is written, counted in UTF-16.
fn cut(tag: &Tag, start: Option<i32>, end: Option<i32>) -> Result<String, CommandError> {
    let text = match tag {
        Tag::String(text) => Cow::Borrowed(text.as_ref()),
        _ => snbt::number(tag)
            .map(Cow::Owned)
            .ok_or_else(|| unexpected("commands.data.modify.expected_value", tag))?,
    };
    let units: Vec<u16> = text.encode_utf16().collect();
    let len = units.len() as i32;
    let from_end = |n: i32| if n < 0 { len.saturating_add(n) } else { n };
    let (start, end) = (from_end(start.unwrap_or(0)), from_end(end.unwrap_or(len)));
    if start < 0 || start > end || end > len {
        return Err(CommandError::with_args(
            "commands.data.modify.invalid_substring",
            [start.into(), end.into()],
            None,
        ));
    }
    Ok(String::from_utf16_lossy(
        &units[start as usize..end as usize],
    ))
}

#[cfg(test)]
mod live;
#[cfg(test)]
mod recorded;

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
            // The held item leaves an empty compound, as in vanilla.
            (
                "data get entity @s equipment",
                Some((true, 0)),
                "commands.data.entity.query",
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
