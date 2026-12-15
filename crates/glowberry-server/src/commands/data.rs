//! Read-only inspection of a player's selected item and block entity data.

use super::*;
use glowberry_nbt::Tag;

pub(super) fn register(commands: &mut Dispatcher) {
    let literal = Builder::literal;
    let target = Builder::argument(
        "target",
        CommandArgument::Entity {
            single: true,
            players_only: true,
        },
    )
    .suggests(suggest_entities);
    commands.register(
        literal("data").requires(2).then(
            literal("get")
                .then(
                    literal("entity").then(target.then(literal("SelectedItem").executes(selected))),
                )
                .then(
                    literal("block")
                        .then(Builder::argument("pos", CommandArgument::BlockPos).executes(block)),
                ),
        ),
    );
}

fn selected(game: &mut Game, source: usize, context: &Context<'_>) -> Result<(), CommandError> {
    let Some(Argument::Entity(selector, _)) = context.get("target") else {
        unreachable!()
    };
    let index = selector
        .select(game, source)
        .into_iter()
        .next()
        .ok_or_else(|| CommandError::new("argument.entity.notfound.player"))?;
    let player = &game.players[index];
    let item = player.inventory.main_hand().to_nbt(|_| {}).ok_or_else(|| {
        CommandError::with_args(
            "arguments.nbtpath.nothing_found",
            ["SelectedItem".to_owned().into()],
            None,
        )
    })?;
    let text = snbt(&Tag::compound(item))?;
    system(
        &game.players[source],
        Text::translate(
            "commands.data.entity.query",
            [display_name(game.world.board(), player).into(), text.into()],
        ),
    );
    Ok(())
}

fn block(game: &mut Game, source: usize, context: &Context<'_>) -> Result<(), CommandError> {
    let pos = world::resolve_block_pos(game, source, context, "pos").unwrap();
    let be = game
        .world
        .block_entity(pos)
        .ok_or_else(|| CommandError::new("commands.data.block.invalid"))?;
    let text = snbt(&Tag::compound(
        be.data.save_nbt(pos, game.world.game_time()),
    ))?;
    system(
        &game.players[source],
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
