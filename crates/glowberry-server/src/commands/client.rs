//! Commands that send a player to another server or change what they see.

mod dialog;

use super::*;
use glowberry_data::SyncedRegistry;
use glowberry_nbt::Tag;
use glowberry_protocol::{Clientbound, WriteExt, packets::common::Transfer};

const DIALOGS: &str = "minecraft:dialog";

pub(super) fn register(commands: &mut Dispatcher) {
    let lit = Builder::literal;
    let arg = Builder::argument;
    let players = || {
        arg(
            "targets",
            CommandArgument::Entity {
                single: false,
                players_only: true,
            },
        )
        .suggests(suggest_entities)
    };
    let effect = || {
        let mut id = arg("posteffect", CommandArgument::ResourceId);
        id.node.hints = Hints::PostEffects;
        id
    };
    commands.register(
        lit("posteffect")
            .requires(2)
            .then(
                lit("list").then(
                    arg(
                        "target",
                        CommandArgument::Entity {
                            single: true,
                            players_only: true,
                        },
                    )
                    .suggests(suggest_entities)
                    .executes(list_effects),
                ),
            )
            .then(lit("add").then(
                players().then(effect().executes(|g, s, c| change_effects(g, s, c, Change::Add))),
            ))
            .then(
                lit("remove")
                    .then(players().then(
                        effect().executes(|g, s, c| change_effects(g, s, c, Change::Remove)),
                    )),
            )
            .then(
                lit("clear")
                    .then(players().executes(|g, s, c| change_effects(g, s, c, Change::Clear))),
            ),
    );
    let port = CommandArgument::Integer {
        min: Some(1),
        max: Some(65535),
    };
    commands.register(
        lit("transfer").requires(3).then(
            arg("hostname", CommandArgument::QuotedString)
                .executes(transfer)
                .then(
                    arg("port", port)
                        .executes(transfer)
                        .then(players().executes(transfer)),
                ),
        ),
    );
    commands.register(
        lit("dialog")
            .requires(2)
            .then(
                lit("show").then(
                    players().then(
                        arg("dialog", CommandArgument::Dialog)
                            .suggests(suggest_dialogs)
                            .executes(show_dialog),
                    ),
                ),
            )
            .then(lit("clear").then(players().executes(clear_dialog))),
    );
}

fn suggest_dialogs(_: &Game, _: usize, prefix: &str) -> Vec<Suggestion> {
    let dialogs = SyncedRegistry::get(DIALOGS).expect("vanilla registry");
    functions::complete(dialogs.entries.iter().copied(), prefix)
}

pub(super) fn parse_dialog<'a>(reader: &mut Cursor<'a>) -> Result<Argument<'a>, CommandError> {
    if reader.peek() == Some('{') {
        let fields = snbt::parse_compound(reader)?;
        return dialog::inline(&fields)
            .map(Argument::InlineDialog)
            .map_err(|reason| {
                CommandError::with_args(
                    "argument.resource_or_id.failed_to_parse",
                    [reason.into()],
                    Some(reader.pos),
                )
            });
    }
    let raw = arguments::read_id(reader)?;
    if raw.is_empty() {
        return Err(reader.error("snbt.parser.expected_unquoted_string"));
    }
    let id = arguments::normalise_id(raw);
    let index = SyncedRegistry::get(DIALOGS).and_then(|dialogs| dialogs.id_of(&id));
    match index {
        Some(index) => Ok(Argument::Int(index as i32)),
        None => Err(CommandError::with_args(
            "argument.resource_or_id.no_such_element",
            [id.into_owned().into(), DIALOGS.into()],
            Some(reader.pos),
        )),
    }
}

/// Sends one packet to the targets and says who got it: the name of the only
/// one, or how many there were.
fn send(
    game: &Game,
    source: Sender,
    ctx: &Context<'_>,
    packet: &impl Clientbound,
) -> Result<(TranslationArg, i32), CommandError> {
    let targets = match ctx.get("targets") {
        Some(Argument::Entity(selector, _)) => selector.select_players(game, source),
        _ => vec![game.players[source.player()?].conn],
    };
    let body = encode(packet);
    let mut last = None;
    for player in game.all_players().filter(|p| targets.contains(&p.conn)) {
        player.send_bytes(body.clone());
        last = Some(player);
    }
    let last = last.ok_or_else(|| CommandError::new("argument.entity.notfound.player"))?;
    Ok(match targets.len() {
        1 => (display_name(game.world.board(), last).into(), 1),
        count => ((count as i32).into(), count as i32),
    })
}

fn transfer(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<i32, CommandError> {
    let host = ctx.word("hostname");
    let port = match ctx.get("port") {
        Some(&Argument::Int(port)) => port as u16,
        _ => 25565,
    };
    let packet = Transfer {
        host,
        port,
        properties: &[],
    };
    let (who, count) = send(game, source, ctx, &packet)?;
    let key = if count == 1 {
        "commands.transfer.success.single"
    } else {
        "commands.transfer.success.multiple"
    };
    let args = [who, host.to_owned().into(), i32::from(port).into()];
    feedback(game, source, Text::translate(key, args));
    Ok(count)
}

fn show_dialog(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<i32, CommandError> {
    let (who, count) = match ctx.get("dialog") {
        Some(&Argument::Int(dialog)) => send(game, source, ctx, &play::ShowDialog(dialog as u32))?,
        Some(Argument::InlineDialog(tag)) => send(game, source, ctx, &dialog::Inline(tag))?,
        _ => unreachable!("the parser requires a dialog"),
    };
    let key = if count == 1 {
        "commands.dialog.show.single"
    } else {
        "commands.dialog.show.multiple"
    };
    feedback(game, source, Text::translate(key, [who]));
    Ok(count)
}

fn clear_dialog(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<i32, CommandError> {
    let (who, count) = send(game, source, ctx, &play::ClearDialog)?;
    let key = if count == 1 {
        "commands.dialog.clear.single"
    } else {
        "commands.dialog.clear.multiple"
    };
    feedback(game, source, Text::translate(key, [who]));
    Ok(count)
}

struct PostEffects<'a>(&'a [&'a str]);

impl Clientbound for PostEffects<'_> {
    const ID: i32 = glowberry_data::packets::play::clientbound::POST_EFFECTS;

    fn write(&self, out: &mut bytes::BytesMut) {
        out.put_varint(self.0.len() as i32);
        for id in self.0 {
            out.put_string(id);
        }
    }
}

impl Player {
    pub(in crate::game) fn restore_post_effects(&mut self) {
        let Some(Tag::List(ids)) = self
            .data
            .as_mut()
            .and_then(|file| file.data.get_mut("post_effects"))
        else {
            return;
        };
        for value in ids {
            if let Some(id) = value.as_str()
                && id.len() <= 32767
                && let Cow::Owned(full) = normalise_id(id)
                && full.len() <= 32767
            {
                *value = Tag::string(full);
            }
        }
    }

    // Keep the ordered list in the player file, including across dimension changes.
    fn post_effects(&self) -> Vec<&str> {
        let Some(ids) = self
            .data
            .as_ref()
            .and_then(|file| file.data.get("post_effects"))
            .or(self.session_effects.as_deref())
            .and_then(Tag::as_list)
        else {
            return Vec::new();
        };
        let mut effects = Vec::new();
        let mut room = u16::MAX as usize;
        for id in ids.iter().filter_map(Tag::as_str) {
            let mut reader = Cursor::new(id, 0);
            if !id.contains(':')
                || id.starts_with(':')
                || id.len() > 32767
                || arguments::parse_resource_location(&mut reader).is_err()
                || !reader.rest().is_empty()
            {
                continue;
            }
            let Some(left) = room.checked_sub(id.len() + 2) else {
                break;
            };
            room = left;
            effects.push(id);
        }
        effects
    }

    pub(in crate::game) fn send_post_effects(&self) {
        self.send(&PostEffects(&self.post_effects()));
    }
}

fn list_effects(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<i32, CommandError> {
    let Some(Argument::Entity(selector, _)) = ctx.get("target") else {
        unreachable!()
    };
    let targets = selector.select_players(game, source);
    let player = game
        .all_players()
        .find(|p| targets.contains(&p.conn))
        .ok_or_else(|| CommandError::new("argument.entity.notfound.player"))?;
    let effects = player.post_effects();
    let count = effects.len() as i32;
    let name = display_name(game.world.board(), player);
    source.reply(
        game,
        if effects.is_empty() {
            Text::translate("commands.posteffect.list.empty", [name.into()])
        } else {
            Text::translate(
                "commands.posteffect.list.success",
                [name.into(), count.into(), effects.join(", ").into()],
            )
        },
    );
    Ok(count)
}

#[derive(Clone, Copy)]
enum Change {
    Add,
    Remove,
    Clear,
}

fn change_effects(
    game: &mut Game,
    source: Sender,
    ctx: &Context<'_>,
    change: Change,
) -> Result<i32, CommandError> {
    let Some(Argument::Entity(selector, _)) = ctx.get("targets") else {
        unreachable!()
    };
    let targets = selector.select_players(game, source);
    if targets.is_empty() {
        return Err(CommandError::new("argument.entity.notfound.player"));
    }
    let id = match change {
        Change::Clear => Cow::Borrowed(""),
        _ => normalise_id(ctx.word("posteffect")),
    };
    let mut count = 0;
    let mut last = None;
    for player in game.all_players_mut().filter(|p| targets.contains(&p.conn)) {
        let mut effects = player.post_effects();
        match change {
            Change::Add if !effects.contains(&id.as_ref()) => {
                // The list reply must still fit in a single NBT string.
                if id.len() > 32767
                    || effects.iter().map(|s| s.len() + 2).sum::<usize>() + id.len() + 2
                        > u16::MAX as usize
                {
                    continue;
                }
                effects.push(&id);
            }
            Change::Remove if effects.contains(&id.as_ref()) => effects.retain(|s| *s != id),
            Change::Clear if !effects.is_empty() => effects.clear(),
            _ => continue,
        }
        let list: Vec<_> = effects.iter().copied().map(Tag::string).collect();
        if let Some(file) = player.data.as_mut() {
            if list.is_empty() {
                file.data.remove("post_effects");
            } else {
                file.data.insert("post_effects", Tag::list(list));
            }
        } else {
            player.session_effects = (!list.is_empty()).then(|| Box::new(Tag::list(list)));
        }
        player.send_post_effects();
        count += 1;
        last = Some(player.conn);
    }
    let (failed, single, multiple) = match change {
        Change::Add => (
            "commands.posteffect.add.failed",
            "commands.posteffect.add.success.single",
            "commands.posteffect.add.success.multiple",
        ),
        Change::Remove => (
            "commands.posteffect.remove.failed",
            "commands.posteffect.remove.success.single",
            "commands.posteffect.remove.success.multiple",
        ),
        Change::Clear => (
            "commands.posteffect.clear.failed",
            "commands.posteffect.clear.success.single",
            "commands.posteffect.clear.success.multiple",
        ),
    };
    let Some(last) = last else {
        return Err(CommandError::new(failed));
    };
    let (key, who): (_, TranslationArg) = if count == 1 {
        let player = game.all_players().find(|p| p.conn == last).unwrap();
        (single, display_name(game.world.board(), player).into())
    } else {
        (multiple, count.into())
    };
    let text = match change {
        Change::Clear => Text::translate(key, [who]),
        _ => Text::translate(key, [id.into_owned().into(), who]),
    };
    feedback(game, source, text);
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn post_effects_are_ordered_unique_and_saved_on_the_player() {
        let (_dir, mut game, _reader) = crate::game::tests::joined_game();
        let uuid = game.players[0].uuid;
        game.shared.admin.write().unwrap().op(uuid, "alice".into());
        for id in ["z", "custom:a", "minecraft:z"] {
            execute(&mut game, 0, &format!("posteffect add @s {id}"));
        }
        assert_eq!(game.players[0].post_effects(), ["minecraft:z", "custom:a"]);
        execute(&mut game, 0, "posteffect remove @s z");
        assert_eq!(game.players[0].post_effects(), ["custom:a"]);
        execute(&mut game, 0, "posteffect clear @s");
        assert!(game.players[0].post_effects().is_empty());
    }

    #[test]
    fn saved_effects_use_full_ids_and_an_unreadable_file_stays_untouched() {
        let (_dir, mut game, mut reader) = crate::game::tests::joined_game();
        let player = &mut game.players[0];
        player
            .data
            .as_mut()
            .unwrap()
            .data
            .insert("post_effects", Tag::list([Tag::string("keep")]));
        player.restore_post_effects();
        assert_eq!(player.post_effects(), ["minecraft:keep"]);
        player.data = None;
        game.shared
            .admin
            .write()
            .unwrap()
            .op(player.uuid, "alice".into());
        execute(&mut game, 0, "posteffect add @s keep");
        assert!(game.players[0].data.is_none());
        assert_eq!(game.players[0].post_effects(), ["minecraft:keep"]);
        while reader.try_recv().is_ok() {}
        game.send_level_info(&game.players[0]);
        assert_eq!(
            reader.try_recv().unwrap(),
            encode(&PostEffects(&["minecraft:keep"]))
        );
    }

    #[test]
    fn dialog_items_validate_nested_components_and_text() {
        for patch in [
            r#"container:[{slot:0,item:{id:"stone",components:{"bogus:bad":1}}}]"#,
            r#"bundle_contents:[{id:"stone",components:{custom_name:{score:1}}}]"#,
            r#"use_remainder:{id:"stone",components:{lore:[{score:1}]}}"#,
            r#"pot_decorations:{back:{id:"brick",components:{item_name:{score:1}}}}"#,
            r#"written_book_content:{title:"Test",author:"Bob",pages:[{raw:"OK",filtered:{score:1}}]}"#,
            r#"sign_text_front:{messages:["a","b","c",{score:1}]}"#,
            r#"can_break:{components:{"minecraft:custom_name":{score:1}}}"#,
            r#"attribute_modifiers:[{type:"attack_damage",id:"demo:a",amount:1,operation:"add_value",display:{type:"override",value:{score:1}}}]"#,
        ] {
            let input = format!(
                r#"{{type:"notice",title:"Hi",body:{{type:"item",item:{{id:"shulker_box",components:{{{patch}}}}}}}}}"#
            );
            assert!(
                parse_dialog(&mut Cursor::new(&input, 0)).is_err(),
                "{patch}"
            );
        }
    }

    #[test]
    fn inline_dialogs_validate_buttons_and_use_the_direct_holder() {
        let parse = |input| parse_dialog(&mut Cursor::new(input, 0));
        let Ok(Argument::InlineDialog(tag)) = parse(r#"{type:"notice",title:{text:"Hi"}}"#) else {
            panic!("missing dialog");
        };
        let mut body = bytes::BytesMut::new();
        dialog::Inline(&tag).write(&mut body);
        assert_eq!(
            body.as_ref(),
            b"\0\x0a\x08\0\x05title\0\x02Hi\x08\0\x04type\0\x10minecraft:notice\0"
        );
        for component in [
            r#"{text:"x",hover_event:{action:"show_text",value:1}}"#,
            r#"{text:"x",extra:[]}"#,
            r#"{text:"x",extra:1}"#,
            r#"{score:1}"#,
            r#"{text:"x",extra:[{text:"link",click_event:{action:"show_dialog",dialog:{type:"notice",title:{score:1}}}}]}"#,
        ] {
            let input = format!(r#"{{type:"notice",title:{component}}}"#);
            assert!(
                parse_dialog(&mut Cursor::new(&input, 0)).is_err(),
                "{input}"
            );
        }
        let long = format!(r#"{{type:"notice",title:"{}"}}"#, "界".repeat(22000));
        assert!(parse_dialog(&mut Cursor::new(&long, 0)).is_err());
        for malformed in [
            r#"{type:"notice",title:"A",inputs:[{type:"text",label:"X",key:"x",multiline:{height:513}}]}"#,
            r#"{type:"notice",title:"A",inputs:[{type:"text",label:"X",key:"x",multiline:{max_lines:0}}]}"#,
            r#"{type:"notice",title:"A",action:{label:"Go",action:{type:"dynamic/custom",id:"x",additions:1}}}"#,
            r#"{type:"notice",title:"A",body:{type:"item",item:{id:"stone",components:{custom_name:{score:1}}}}}"#,
            r#"{type:"dialog_list",title:"A",dialogs:[{type:"notice"}]}"#,
            r#"{type:"notice",title:"Hi",action:{label:"Go",action:{type:"dynamic/run_command",template:"$(bad name)"}}}"#,
            r#"{type:"notice",title:"Hi",action:{label:"Go",action:{type:"dynamic/run_command",template:"$(x"}}}"#,
            r#"{type:"notice",title:"Hi",action:{label:"Go",action:{type:"dynamic/run_command",template:"hello"}}}"#,
            r#"{type:"notice",title:"Hi",inputs:[{type:"text",label:"X",key:"x",initial:"123456789012345678901234567890123"}]}"#,
            r#"{type:"notice",title:"Hi",inputs:[{type:"text",label:"X",key:"x",initial:"🍎",max_length:1}]}"#,
            r#"{type:"notice",title:"Hi",action:{label:"Go",action:{type:"open_url",url:"https://example.org:65536"}}}"#,
            r#"{type:"notice",title:"Hi",action:{label:"Go",action:{type:"open_url",url:"https://example.org:bad"}}}"#,
            r#"{type:"notice",title:"Hi",action:{label:"Go",action:{type:"open_url",url:"https://example.org/<bad>"}}}"#,
            r#"{type:"notice"}"#,
            r#"{type:"confirmation",title:"Hi"}"#,
            r#"{type:"multi_action",title:"Hi",actions:[]}"#,
            r#"{type:"notice",title:"Hi",action:{label:"Go",action:{type:"open_url",url:"file:///example"}}}"#,
        ] {
            assert!(parse(malformed).is_err());
        }
    }
}
