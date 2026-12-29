//! Chat, title, sound and particle commands: `tellraw`, `title`, `playsound`,
//! `stopsound` and `particle`.

use glowberry_protocol::packets::play::{
    ClearTitles, CustomParticles, LevelParticles, SetActionBarText, SetSubtitleText, SetTitleText,
    SetTitlesAnimation, Sound, SoundSource, StopSound,
};

use super::*;

const PLAYERS: CommandArgument = CommandArgument::Entity {
    single: false,
    players_only: true,
};

pub(super) fn register(commands: &mut Dispatcher) {
    let literal = Builder::literal;
    let argument = Builder::argument;
    let players = |name| argument(name, PLAYERS);
    let sound = || {
        let mut node = argument("sound", CommandArgument::ResourceId);
        node.node.hints = Hints::Sounds;
        node
    };

    commands.register(literal("tellraw").requires(2).then(
        players("targets").then(argument("message", CommandArgument::Component).executes(tellraw)),
    ));

    commands.register(
        literal("title").requires(2).then(
            players("targets")
                .then(literal("clear").executes(title_clear))
                .then(literal("reset").executes(title_reset))
                .then(
                    literal("title")
                        .then(argument("title", CommandArgument::Component).executes(title_show)),
                )
                .then(
                    literal("subtitle")
                        .then(argument("title", CommandArgument::Component).executes(title_show)),
                )
                .then(
                    literal("actionbar")
                        .then(argument("title", CommandArgument::Component).executes(title_show)),
                )
                .then(
                    literal("times").then(
                        argument("fadeIn", CommandArgument::Time { min: 0 }).then(
                            argument("stay", CommandArgument::Time { min: 0 }).then(
                                argument("fadeOut", CommandArgument::Time { min: 0 })
                                    .executes(title_times),
                            ),
                        ),
                    ),
                ),
        ),
    );

    let mut playsound_sound = sound().executes(playsound);
    for &(source_name, _) in &SoundSource::COMMAND_NAMES {
        playsound_sound = playsound_sound.then(
            literal(source_name).executes(playsound).then(
                players("targets").executes(playsound).then(
                    argument("pos", CommandArgument::Vec3 { auto_center: true })
                        .executes(playsound)
                        .then(
                            argument(
                                "volume",
                                CommandArgument::Float {
                                    min: Some(0.0),
                                    max: None,
                                },
                            )
                            .executes(playsound)
                            .then(
                                argument(
                                    "pitch",
                                    CommandArgument::Float {
                                        min: Some(0.0),
                                        max: Some(2.0),
                                    },
                                )
                                .executes(playsound)
                                .then(
                                    argument(
                                        "minVolume",
                                        CommandArgument::Float {
                                            min: Some(0.0),
                                            max: Some(1.0),
                                        },
                                    )
                                    .executes(playsound),
                                ),
                            ),
                        ),
                ),
            ),
        );
    }
    commands.register(literal("playsound").requires(2).then(playsound_sound));

    let mut stopsound_targets = players("targets")
        .executes(stopsound)
        .then(literal("*").then(sound().executes(stopsound)));
    for &(source_name, _) in &SoundSource::COMMAND_NAMES {
        stopsound_targets = stopsound_targets.then(
            literal(source_name)
                .executes(stopsound)
                .then(sound().executes(stopsound)),
        );
    }
    commands.register(literal("stopsound").requires(2).then(stopsound_targets));

    commands.register(
        literal("particle").requires(2).then(
            argument("name", CommandArgument::Particle)
                .lists_registry(|_, _, prefix| {
                    let kinds =
                        glowberry_data::StaticRegistry::get("minecraft:particle_type").unwrap();
                    suggest_ids(kinds.entries.iter().copied(), &prefix.to_ascii_lowercase())
                })
                .executes(particle)
                .then(
                    argument("pos", CommandArgument::Vec3 { auto_center: true })
                        .executes(particle)
                        .then(
                            argument("delta", CommandArgument::Vec3 { auto_center: false }).then(
                                argument(
                                    "speed",
                                    CommandArgument::Float {
                                        min: Some(0.0),
                                        max: None,
                                    },
                                )
                                .then(
                                    argument(
                                        "count",
                                        CommandArgument::Integer {
                                            min: Some(0),
                                            max: None,
                                        },
                                    )
                                    .executes(particle)
                                    .then(
                                        literal("force")
                                            .executes(particle)
                                            .then(players("viewers").executes(particle)),
                                    )
                                    .then(
                                        literal("normal")
                                            .executes(particle)
                                            .then(players("viewers").executes(particle)),
                                    ),
                                ),
                            ),
                        ),
                ),
        ),
    );
}

pub(super) fn select_players(
    game: &Game,
    source: Sender,
    context: &Context<'_>,
    name: &str,
) -> Result<Vec<ConnId>, CommandError> {
    let Some(Argument::Entity(selector, _)) = context.get(name) else {
        unreachable!()
    };
    let mut targets = selector.select_players(game, source);
    if targets.is_empty() {
        return Err(CommandError::new("argument.entity.notfound.player"));
    }
    targets.sort_unstable();
    Ok(targets)
}

fn readers<'a>(game: &'a Game, targets: &'a [ConnId]) -> impl Iterator<Item = &'a Player> {
    game.all_players()
        .filter(|p| targets.binary_search(&p.conn).is_ok())
}

fn tellraw(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<i32, CommandError> {
    let targets = select_players(game, source, context, "targets")?;
    let Some(Argument::Component(text)) = context.get("message") else {
        unreachable!()
    };
    writing::tell(game, source, readers(game, &targets), text, |text| {
        encode(&play::SystemChat {
            text,
            overlay: false,
        })
    })?;
    Ok(targets.len() as i32)
}

fn title_feedback(
    game: &Game,
    source: Sender,
    targets: &[ConnId],
    single: &'static str,
    multiple: &'static str,
) {
    let response = if targets.len() == 1 {
        let player = readers(game, targets).next().unwrap();
        Text::translate(single, [display_name(game.world.board(), player).into()])
    } else {
        Text::translate(multiple, [(targets.len() as i32).into()])
    };
    feedback(game, source, response);
}

fn title_clear(
    game: &mut Game,
    source: Sender,
    context: &Context<'_>,
) -> Result<i32, CommandError> {
    let targets = select_players(game, source, context, "targets")?;
    let packet = encode(&ClearTitles { reset: false });
    for player in readers(game, &targets) {
        player.send_bytes(packet.clone());
    }
    title_feedback(
        game,
        source,
        &targets,
        "commands.title.cleared.single",
        "commands.title.cleared.multiple",
    );
    Ok(targets.len() as i32)
}

fn title_reset(
    game: &mut Game,
    source: Sender,
    context: &Context<'_>,
) -> Result<i32, CommandError> {
    let targets = select_players(game, source, context, "targets")?;
    let packet = encode(&ClearTitles { reset: true });
    for player in readers(game, &targets) {
        player.send_bytes(packet.clone());
    }
    title_feedback(
        game,
        source,
        &targets,
        "commands.title.reset.single",
        "commands.title.reset.multiple",
    );
    Ok(targets.len() as i32)
}

fn title_show(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<i32, CommandError> {
    let targets = select_players(game, source, context, "targets")?;
    let Some(Argument::Component(text)) = context.get("title") else {
        unreachable!()
    };
    type Show = fn(&Text) -> bytes::Bytes;
    let (show, single, multiple): (Show, _, _) = if context.has_literal("subtitle") {
        (
            |text| encode(&SetSubtitleText(text)),
            "commands.title.show.subtitle.single",
            "commands.title.show.subtitle.multiple",
        )
    } else if context.has_literal("actionbar") {
        (
            |text| encode(&SetActionBarText(text)),
            "commands.title.show.actionbar.single",
            "commands.title.show.actionbar.multiple",
        )
    } else {
        (
            |text| encode(&SetTitleText(text)),
            "commands.title.show.title.single",
            "commands.title.show.title.multiple",
        )
    };
    writing::tell(game, source, readers(game, &targets), text, show)?;
    title_feedback(game, source, &targets, single, multiple);
    Ok(targets.len() as i32)
}

fn title_times(
    game: &mut Game,
    source: Sender,
    context: &Context<'_>,
) -> Result<i32, CommandError> {
    let targets = select_players(game, source, context, "targets")?;
    let Some(&Argument::Int(fade_in)) = context.get("fadeIn") else {
        unreachable!()
    };
    let Some(&Argument::Int(stay)) = context.get("stay") else {
        unreachable!()
    };
    let Some(&Argument::Int(fade_out)) = context.get("fadeOut") else {
        unreachable!()
    };
    let packet = encode(&SetTitlesAnimation {
        fade_in,
        stay,
        fade_out,
    });
    for player in readers(game, &targets) {
        player.send_bytes(packet.clone());
    }
    title_feedback(
        game,
        source,
        &targets,
        "commands.title.times.single",
        "commands.title.times.multiple",
    );
    Ok(targets.len() as i32)
}

fn playsound(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<i32, CommandError> {
    let Some(Argument::String(raw_sound)) = context.get("sound") else {
        unreachable!()
    };
    let sound_id = if raw_sound.contains(':') {
        raw_sound.to_string()
    } else {
        format!("minecraft:{raw_sound}")
    };
    let sound_source = context
        .literals
        .iter()
        .find_map(|name| SoundSource::parse(name))
        .unwrap_or(SoundSource::Master);
    let targets = if context.get("targets").is_some() {
        select_players(game, source, context, "targets")?
    } else {
        let actor = source.origin(game).actor();
        let player = game
            .all_players()
            .find(|p| Some(p.entity_id) == actor)
            .ok_or_else(|| CommandError::new("permissions.requires.player"))?;
        vec![player.conn]
    };
    let (origin, yaw, pitch) = source.location(game);
    let pos = match context.get("pos") {
        Some(Argument::Position(coords)) => coords.position(origin, yaw, pitch),
        _ => origin,
    };
    let volume = match context.get("volume") {
        Some(&Argument::Float(v)) => v,
        _ => 1.0,
    };
    let pitch = match context.get("pitch") {
        Some(&Argument::Float(v)) => v,
        _ => 1.0,
    };
    let min_volume = match context.get("minVolume") {
        Some(&Argument::Float(v)) => v,
        _ => 0.0,
    };
    let max_dist = f64::from(if volume > 1.0 { volume * 16.0 } else { 16.0 });
    let seed = crate::host::entropy().unwrap_or(0) as i64;

    let mut heard = 0usize;
    let mut single_target = None;
    // The selector can find players anywhere, but sound only travels in this dimension.
    for player in game
        .players
        .iter()
        .filter(|p| targets.binary_search(&p.conn).is_ok())
    {
        let dx = pos[0] - player.position[0];
        let dy = pos[1] - player.position[1];
        let dz = pos[2] - player.position[2];
        let dist_sq = dx * dx + dy * dy + dz * dz;
        let (play_pos, play_volume) = if dist_sq > max_dist * max_dist {
            if min_volume <= 0.0 {
                continue;
            }
            let dist = dist_sq.sqrt();
            let shifted = [
                player.position[0] + dx / dist * 2.0,
                player.position[1] + dy / dist * 2.0,
                player.position[2] + dz / dist * 2.0,
            ];
            (shifted, min_volume)
        } else {
            (pos, volume)
        };
        player.send(&Sound {
            id: &sound_id,
            fixed_range: None,
            source: sound_source as i32,
            position: play_pos,
            volume: play_volume,
            pitch,
            seed,
        });
        heard += 1;
        single_target = Some(player);
    }
    if heard == 0 {
        return Err(CommandError::new("commands.playsound.failed"));
    }
    let response = if heard == 1 {
        Text::translate(
            "commands.playsound.success.single",
            [
                sound_id.into(),
                display_name(game.world.board(), single_target.unwrap()).into(),
            ],
        )
    } else {
        Text::translate(
            "commands.playsound.success.multiple",
            [sound_id.into(), (heard as i32).into()],
        )
    };
    feedback(game, source, response);
    Ok(heard as i32)
}

fn stopsound(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<i32, CommandError> {
    let targets = select_players(game, source, context, "targets")?;
    let sound_source = context
        .literals
        .iter()
        .find_map(|name| SoundSource::parse(name));
    let sound_id = match context.get("sound") {
        Some(Argument::String(raw)) => Some(if raw.contains(':') {
            raw.to_string()
        } else {
            format!("minecraft:{raw}")
        }),
        _ => None,
    };
    let packet = encode(&StopSound {
        source: sound_source,
        sound: sound_id.as_deref(),
    });
    for player in readers(game, &targets) {
        player.send_bytes(packet.clone());
    }
    let response = match (sound_source, sound_id) {
        (Some(src), Some(sound)) => Text::translate(
            "commands.stopsound.success.source.sound",
            [sound.into(), src.command_name().to_owned().into()],
        ),
        (Some(src), None) => Text::translate(
            "commands.stopsound.success.source.any",
            [src.command_name().to_owned().into()],
        ),
        (None, Some(sound)) => Text::translate(
            "commands.stopsound.success.sourceless.sound",
            [sound.into()],
        ),
        (None, None) => Text::translate("commands.stopsound.success.sourceless.any", []),
    };
    feedback(game, source, response);
    Ok(targets.len() as i32)
}

fn particle(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<i32, CommandError> {
    let Some(Argument::Particle(kind)) = context.get("name") else {
        unreachable!()
    };
    let (origin, yaw, pitch) = source.location(game);
    let pos = match context.get("pos") {
        Some(Argument::Position(coords)) => coords.position(origin, yaw, pitch),
        _ => origin,
    };
    let delta = match context.get("delta") {
        Some(Argument::Position(coords)) => {
            let [dx, dy, dz] = coords.position([0.0; 3], 0.0, 0.0);
            [dx as f32, dy as f32, dz as f32]
        }
        _ => [0.0; 3],
    };
    let speed = match context.get("speed") {
        Some(&Argument::Float(v)) => v,
        _ => 0.0,
    };
    let count = match context.get("count") {
        Some(&Argument::Int(v)) => v,
        _ => 0,
    };
    let force = context.has_literal("force");
    let viewers = context
        .get("viewers")
        .map(|_| select_players(game, source, context, "viewers"))
        .transpose()?;
    let max_dist = if force { 512.0 } else { 32.0 };
    let packet = encode(&CustomParticles {
        effect: &kind.effect,
        particles: LevelParticles {
            particle_id: kind.id,
            override_limiter: force,
            always_show: false,
            uniform: false,
            position: pos,
            delta,
            speed,
            count,
        },
    });

    let mut sent = 0usize;
    for player in &game.players {
        if viewers
            .as_ref()
            .is_some_and(|ids| ids.binary_search(&player.conn).is_err())
        {
            continue;
        }
        // Vanilla measures from the centre of the viewer's block.
        let dist_sq: f64 = (0..3)
            .map(|i| (pos[i] - (player.position[i].floor() + 0.5)).powi(2))
            .sum();
        if dist_sq < max_dist * max_dist {
            player.send_bytes(packet.clone());
            sent += 1;
        }
    }
    if sent == 0 {
        return Err(CommandError::new("commands.particle.failed"));
    }
    feedback(
        game,
        source,
        Text::translate("commands.particle.success", [kind.name.clone().into()]),
    );
    Ok(sent as i32)
}

#[cfg(test)]
mod tests;
