use super::*;
use wire::{BossChange, BossEvent};
fn bar_title(key: &str, data: &Compound) -> Text {
    title(data)
        .color(data.str("Color").unwrap_or("white").to_owned())
        .hover_text(Text::plain(key.to_owned()))
        .insertion(key.to_owned())
}

pub(super) fn bossbar(game: &mut Game, i: Sender, ctx: &Context<'_>) -> ResultOf<i32> {
    let mut r = args(ctx);
    let action = r.token();
    let bars = &game.world.board().bars;
    if action == "list" {
        r.end()?;
        if bars.is_empty() {
            reply(game, i, "commands.bossbar.list.bars.none", [])
        } else {
            reply(
                game,
                i,
                "commands.bossbar.list.bars.some",
                [
                    (bars.len() as i32).into(),
                    list_text(bars.iter().map(|(id, bar)| bar_title(id, &bar.data))).into(),
                ],
            )
        }
        return Ok(bars.len() as i32);
    }
    let key = arguments::normalise_id(arguments::parse_resource_location(&mut r)?);
    r.skip_whitespace();
    let key = key.as_ref();
    if action == "add" {
        if bars.contains_key(key) {
            return Err(error("commands.bossbar.create.failed", key));
        }
        let data = Compound::new()
            .with("Name", r.component()?)
            .with("Visible", true);
        reply(
            game,
            i,
            "commands.bossbar.create.success",
            [bar_title(key, &data).into()],
        );
        let b = game.world.board_mut();
        b.bars_changed = true;
        b.bars.insert(
            key.into(),
            Bar {
                id: crate::host::uuid(),
                data,
            },
        );
        return Ok(b.bars.len() as i32);
    }
    let bar = bars
        .get(key)
        .ok_or_else(|| error("commands.bossbar.unknown", key))?;
    let before: Vec<_> = game
        .all_players()
        .filter(|p| bar.shown(p.uuid))
        .map(|p| p.uuid)
        .collect();
    let remove = encode(&BossEvent(bar.id, BossChange::Remove));
    if action == "remove" {
        r.end()?;
        for p in game.all_players().filter(|p| before.contains(&p.uuid)) {
            p.send_bytes(remove.clone())
        }
        reply(
            game,
            i,
            "commands.bossbar.remove.success",
            [bar_title(key, &bar.data).into()],
        );
        let b = game.world.board_mut();
        b.bars_changed = true;
        b.bars.remove(key);
        return Ok(b.bars.len() as i32);
    }
    let option = r.token();
    if action == "set" {
        let (field, value, unchanged) = match option {
            "value" => (
                "Value",
                Tag::from(r.integer(Some(0))?),
                "commands.bossbar.set.value.unchanged",
            ),
            "max" => (
                "Max",
                Tag::from(r.integer(Some(1))?),
                "commands.bossbar.set.max.unchanged",
            ),
            "visible" => {
                let on = r.boolean()?;
                (
                    "Visible",
                    Tag::from(on),
                    if on {
                        "commands.bossbar.set.visibility.unchanged.visible"
                    } else {
                        "commands.bossbar.set.visibility.unchanged.hidden"
                    },
                )
            }
            "name" => (
                "Name",
                r.component()?,
                "commands.bossbar.set.name.unchanged",
            ),
            "color" => {
                let v = r.token();
                if !BAR_COLOURS.contains(&v) {
                    return Err(syntax());
                }
                (
                    "Color",
                    Tag::string(v),
                    "commands.bossbar.set.color.unchanged",
                )
            }
            "style" => {
                let v = r.token();
                if !OVERLAYS.contains(&v) {
                    return Err(syntax());
                }
                (
                    "Overlay",
                    Tag::string(v),
                    "commands.bossbar.set.style.unchanged",
                )
            }
            "players" => {
                let mut players = vec![];
                if !r.rest().is_empty() {
                    let selector = Selector::parse(&mut r, true, false, true)?;
                    let targets = selector.select_players(game, i);
                    if targets.is_empty() {
                        return Err(CommandError::new("argument.entity.notfound.player"));
                    }
                    for p in game.all_players().filter(|p| targets.contains(&p.conn)) {
                        players.push(Tag::int_array(uuid_words(p.uuid).to_vec()))
                    }
                }
                (
                    "Players",
                    Tag::list(players),
                    "commands.bossbar.set.players.unchanged",
                )
            }
            _ => return Err(syntax()),
        };
        r.end()?;
        let same = bar.data.get(field).map_or_else(
            || match field {
                "Max" => value.as_int() == Some(100),
                "Value" => value.as_int() == Some(0),
                "Color" => value.as_str() == Some("white"),
                "Overlay" => value.as_str() == Some("progress"),
                "Players" => value.as_list() == Some(&[]),
                _ => false,
            },
            |old| *old == value,
        );
        if same {
            return Err(CommandError::new(unchanged));
        }
        let b = game.world.board_mut();
        b.bars_changed = true;
        b.bars.get_mut(key).unwrap().data.insert(field, value);
        let bar = &game.world.board().bars[key];
        let change = match option {
            "name" => Some(BossChange::Title(bar.data.get("Name").unwrap())),
            "value" | "max" => Some(BossChange::Progress(bar.progress())),
            "style" | "color" => {
                let (c, o) = bar.style();
                Some(BossChange::Style(c, o))
            }
            _ => None,
        }
        .map(|change| encode(&BossEvent(bar.id, change)));
        let mut add = None;
        for p in game.all_players() {
            match (before.contains(&p.uuid), bar.shown(p.uuid)) {
                (true, false) => p.send_bytes(remove.clone()),
                (false, true) => p.send_bytes(add.get_or_insert_with(|| bar.add()).clone()),
                (true, true) => {
                    if let Some(body) = &change {
                        p.send_bytes(body.clone())
                    }
                }
                _ => (),
            }
        }
    } else if action != "get" {
        return Err(syntax());
    }
    r.end()?;
    let bar = &game.world.board().bars[key];
    let mut values = vec![bar_title(key, &bar.data).into()];
    let mut key = format!("commands.bossbar.{action}.{option}");
    if action == "set" {
        key.push_str(".success")
    }
    let result = match option {
        "players" => {
            let players = game
                .all_players()
                .filter(|p| bar.member(p.uuid))
                .map(|p| Text::from_nbt(automatic_name(display_name(game.world.board(), p))))
                .collect::<Vec<_>>();
            let count = players.len() as i32;
            if players.is_empty() {
                key.push_str(".none")
            } else {
                key.push_str(".some");
                values.push((players.len() as i32).into());
                values.push(list_text(players.into_iter()).into())
            }
            count
        }
        "visible" => {
            let visible = bar.data.bool("Visible").unwrap_or(false);
            key.push_str(if visible { ".visible" } else { ".hidden" });
            i32::from(action == "get" && visible)
        }
        "value" | "max" => {
            let value = if option == "value" {
                bar.data.int("Value").unwrap_or(0)
            } else {
                bar.data.int("Max").unwrap_or(100)
            };
            values.push(value.into());
            value
        }
        "name" | "style" | "color" if action == "set" => 0,
        _ => return Err(syntax()),
    };
    reply(game, i, key, values);
    Ok(result)
}
pub(super) fn waypoint(game: &mut Game, i: Sender, ctx: &Context<'_>) -> ResultOf<i32> {
    let mut r = args(ctx);
    match r.token() {
        "list" => {
            r.end()?;
            let dim = game.dimension().id().to_owned();
            let names = game
                .players
                .iter()
                .filter(|p| p.waypoint_range(true) > 0.)
                .map(|p| Text::from_nbt(automatic_name(display_name(game.world.board(), p))))
                .chain(
                    game.entities
                        .waypoints
                        .iter()
                        .filter_map(|(id, _, _)| game.entities.by_id(*id))
                        .map(|slot| entity_display_name(game.world.board(), &game.entities, slot)),
                )
                .collect::<Vec<_>>();
            let count = names.len() as i32;
            if names.is_empty() {
                reply(game, i, "commands.waypoint.list.empty", [dim.into()])
            } else {
                reply(
                    game,
                    i,
                    "commands.waypoint.list.success",
                    [
                        (names.len() as i32).into(),
                        dim.into(),
                        list_text(names.into_iter()).into(),
                    ],
                )
            }
            return Ok(count);
        }
        "modify" => {
            let selector = Selector::parse(&mut r, true, true, false)?;
            let target = selector
                .select_living(game, i)
                .into_iter()
                .next()
                .ok_or_else(|| CommandError::new("argument.entity.notfound.entity"))?;
            let option = r.token();
            let value = r.token();
            let (field, tag, key, values) = match (option, value) {
                ("color", "reset") => (
                    "color",
                    None,
                    "commands.waypoint.modify.color.reset",
                    vec![],
                ),
                ("color", name) => {
                    let (rgb, label) = if name == "hex" {
                        r.token();
                        let Some(&Argument::Int(rgb)) = ctx.get("color") else {
                            unreachable!()
                        };
                        (
                            rgb,
                            Text::plain(format!("{rgb:06X}")).color(format!("#{rgb:06X}")),
                        )
                    } else {
                        (
                            colour(name).ok_or_else(syntax)?,
                            Text::plain(name.to_owned()).color(name.to_owned()),
                        )
                    };
                    (
                        "color",
                        Some(Tag::from(rgb)),
                        "commands.waypoint.modify.color",
                        vec![label.into()],
                    )
                }
                ("style", "reset" | "set") => {
                    let style = if value == "reset" {
                        "minecraft:default".to_owned()
                    } else {
                        arguments::normalise_id(arguments::parse_resource_location(&mut r)?)
                            .into_owned()
                    };
                    (
                        "style",
                        Some(Tag::string(style)),
                        "commands.waypoint.modify.style",
                        vec![],
                    )
                }
                _ => return Err(syntax()),
            };
            r.end()?;
            let data = match target {
                crate::game::effects::Living::Player(index) => {
                    &mut game.players[index].data.as_mut().ok_or_else(syntax)?.data
                }
                crate::game::effects::Living::Mob(slot) => std::sync::Arc::make_mut(
                    game.entities.mob_mut(slot).extra.get_or_insert_default(),
                ),
                crate::game::effects::Living::Stand(slot) => std::sync::Arc::make_mut(
                    game.entities.stand_mut(slot).extra.get_or_insert_default(),
                ),
            };
            let mut icon = data
                .remove("locator_bar_icon")
                .and_then(Tag::into_compound)
                .unwrap_or_else(|| Compound::new().with("style", "minecraft:default"));
            if let Some(tag) = tag {
                icon.insert(field, tag);
            } else {
                icon.remove(field);
            }
            data.insert("locator_bar_icon", icon);
            reply(game, i, key, values)
        }
        _ => return Err(syntax()),
    }
    Ok(1)
}
