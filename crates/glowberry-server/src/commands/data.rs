//! Read-only inspection of entity and block entity NBT data.

use super::*;
use glowberry_anvil::PlayerData;
use glowberry_data::WORLD_VERSION;
use glowberry_nbt::{Compound, Tag};

pub(super) fn register(commands: &mut Dispatcher) {
    let literal = Builder::literal;
    let target = Builder::argument(
        "target",
        CommandArgument::Entity {
            single: true,
            players_only: false,
        },
    )
    .suggests(suggest_entities);
    commands.register(
        literal("data").requires(2).then(
            literal("get")
                .then(
                    literal("entity").then(
                        target.executes(entity).then(
                            Builder::argument("path", CommandArgument::NbtPath)
                                .executes(entity)
                                .then(
                                    Builder::argument("scale", CommandArgument::Double)
                                        .executes(entity),
                                ),
                        ),
                    ),
                )
                .then(
                    literal("block")
                        .then(Builder::argument("pos", CommandArgument::BlockPos).executes(block)),
                ),
        ),
    );
}

/// Encodes a player's live state into saved NBT on demand for `data get entity`.
fn player_snapshot(dimension: Dimension, player: &Player) -> Compound {
    let mut data = player
        .data
        .clone()
        .unwrap_or_else(|| PlayerData::new(player.uuid.as_u128(), WORLD_VERSION));
    let current = crate::player_data::Current {
        dimension,
        position: player.position,
        rotation: [player.yaw, player.pitch],
        game_mode: player.game_mode,
        previous_game_mode: player.previous_game_mode,
        flying: player.flying,
        vitals: &player.vitals,
        experience: player.experience,
        inventory: &player.inventory,
    };
    crate::player_data::store(&mut data, current, &player.name);
    data.data.insert("OnGround", player.on_ground);
    data.data.insert(
        "Motion",
        Tag::list(player.motion.velocity().map(Tag::Double)),
    );
    data.data.insert("Fire", player.projectile_fire);
    data.data.insert("XpSeed", player.enchantment_seed);
    data.data.insert("Air", player.air);
    if player.frozen_ticks > 0 {
        data.data
            .insert("TicksFrozen", i32::from(player.frozen_ticks));
    } else {
        data.data.remove("TicksFrozen");
    }
    player.effects.save(&mut data.data);
    player.sleep.save(&mut data);
    if let Some(item) = player.inventory.main_hand().to_nbt(|_| {}) {
        data.data.insert("SelectedItem", item);
    } else {
        data.data.remove("SelectedItem");
    }
    data.data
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

/// Formats `scale` to two decimal places with half-away-from-zero rounding to
/// match Java's `String.format(Locale.ROOT, "%.2f", scale)`.
fn format_scale(scale: f64) -> String {
    let rounded = (scale * 100.0).round() / 100.0;
    let rounded = if rounded == 0.0 { 0.0 } else { rounded };
    format!("{rounded:.2}")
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
            let Some((dimension, player)) = game.entity_sets().find_map(|(dim, players, _)| {
                players.iter().find(|p| p.conn == conn).map(|p| (dim, p))
            }) else {
                return Err(CommandError::new("argument.entity.notfound.entity"));
            };
            let name = display_name(game.world.board(), player);
            let data = player_snapshot(dimension, player);
            (name, data)
        }
        arguments::Target::Entity(dim, slot) => {
            let home = game.dimension();
            game.enter(dim);
            let result = game
                .entities
                .snapshot_single(slot)
                .and_then(|s| s.into_nbt().ok())
                .map(|data| {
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
        let text = snbt(&root)?;
        context.result.set(Some(1));
        source.reply(
            game,
            Text::translate("commands.data.entity.query", [name.into(), text.into()]),
        );
        return Ok(());
    };
    let matches = path.get(&root);
    let tag = match matches.as_slice() {
        [] => {
            return Err(CommandError::with_args(
                "arguments.nbtpath.nothing_found",
                [path.raw.to_string().into()],
                None,
            ));
        }
        [only] => *only,
        _ => return Err(CommandError::new("commands.data.get.multiple")),
    };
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
    let text = snbt(tag)?;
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
    let text = snbt(&Tag::compound(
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

// Leave room for modified UTF-8 expansion in a single chat component.
pub(super) fn snbt(value: &Tag) -> Result<String, CommandError> {
    fn append(out: &mut String, tag: &Tag, depth: usize) -> std::fmt::Result {
        use std::fmt::Write;
        if depth >= 64 || out.len() > 32000 {
            return Err(std::fmt::Error);
        }
        match tag {
            Tag::String(s) => out.push_str(&serde_json::to_string(s).unwrap()),
            Tag::Byte(n) => write!(out, "{n}b")?,
            Tag::Short(n) => write!(out, "{n}s")?,
            Tag::Int(n) => write!(out, "{n}")?,
            Tag::Long(n) => write!(out, "{n}L")?,
            Tag::Float(n) => write!(out, "{n}f")?,
            Tag::Double(n) => write!(out, "{n}d")?,
            Tag::List(list) => {
                out.push('[');
                for (i, item) in list.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    append(out, item, depth + 1)?;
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
                        out.push_str(&serde_json::to_string(key).unwrap());
                    }
                    out.push(':');
                    append(out, item, depth + 1)?;
                }
                out.push('}');
            }
            Tag::ByteArray(bytes) => array(out, 'B', bytes, "b")?,
            Tag::IntArray(ints) => array(out, 'I', ints, "")?,
            Tag::LongArray(longs) => array(out, 'L', longs, "L")?,
        }
        Ok(())
    }
    fn array(
        out: &mut String,
        kind: char,
        values: &[impl std::fmt::Display],
        suffix: &str,
    ) -> std::fmt::Result {
        use std::fmt::Write;
        write!(out, "[{kind};")?;
        for (i, n) in values.iter().enumerate() {
            if out.len() > 32000 {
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
    if append(&mut out, value, 0).is_err() || out.len() > 32000 {
        return Err(CommandError::new("parsing.nbt_too_complex"));
    }
    Ok(out)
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

    fn run_and_capture(game: &mut Game, cmd: &str) -> Option<(bool, i32)> {
        let parsed = game.commands.dispatcher.parse(cmd, 0, 4);
        match parsed.execute {
            Some(Execute::World(run) | Execute::Native(run)) if parsed.cursor == cmd.len() => {
                match run(game, Sender::Player(0), &parsed.context) {
                    Ok(()) => Some((true, parsed.context.result.get().unwrap_or(1))),
                    Err(err) => {
                        err.send(game, Sender::Player(0), cmd);
                        Some((false, 0))
                    }
                }
            }
            _ => {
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
    }

    /// `data get entity` works on both players and non-player entities for no
    /// path, a path, a scaled path, and error cases.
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
            None,
        );
        dispatch(
            &mut game,
            Sender::Player(0),
            "give @s diamond_sword 1",
            4,
            None,
        );
        drain_chat(&mut rx);

        for (cmd, expected_outcome, expected_key) in [
            (
                "data get entity @s OnGround",
                Some((true, 1)),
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
        drain_chat(&mut rx_a);

        let mut lines = trace.lines().peekable();
        while let Some(line) = lines.next() {
            if let Some(phase) = line.strip_prefix("phase\t") {
                match phase {
                    "player-empty" => {
                        for setup in [
                            r#"summon pig 1 140 2 {NoAI:1b,Tags:["probe_pig"],Health:7.5f}"#,
                            r#"summon pig 3 140 2 {NoAI:1b,Tags:["probe_pig2"],CustomName:'"Porky"'}"#,
                            r#"summon cow 2 140 2 {NoAI:1b,Tags:["probe_cow"],Age:-120}"#,
                            r#"summon item_frame 4 140 2 {Tags:["probe_frame"],Facing:1b}"#,
                        ] {
                            dispatch(&mut game, Sender::Player(0), setup, 4, None);
                        }
                        game.players[0].position = [0.5, 140.0, 2.5];
                        game.players[0].set_motion([0.0, -0.5, 0.25]);
                        game.players[0].on_ground = true;
                        let hand = 36 + game.players[0].inventory.selected();
                        game.players[0].inventory.set_slot(hand, ItemStack::EMPTY);
                        drain_chat(&mut rx_a);
                    }
                    "player-sword" => {
                        dispatch(
                            &mut game,
                            Sender::Player(0),
                            "give @s diamond_sword 1",
                            4,
                            None,
                        );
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
            while lines
                .peek()
                .is_some_and(|l| !l.starts_with("cmd\t") && !l.starts_with("phase\t"))
            {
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

            // Root compound filter (`{NoAI:1b}`) returns the number of keys in the
            // entity's compound, which varies slightly with optional vanilla fields.
            if cmd.ends_with("{NoAI:1b}") {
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

            if cmd.starts_with("time ") {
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
            } else if exp_key != "commands.data.entity.query" {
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
