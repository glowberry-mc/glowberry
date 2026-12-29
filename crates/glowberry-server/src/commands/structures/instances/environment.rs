//! Validate the entire selection before a test can place blocks or run a hook.
use super::*;
use crate::world::{
    TestSettings,
    timelines::{Flag, Timeline},
};
use glowberry_anvil::{Difficulty, RuleDef, RuleValue, gamerules::find_rule};
use serde_json::Value;

pub(super) enum Change {
    Timelines(std::sync::Arc<[Timeline]>),
    Clock(u32, i64),
    Difficulty(Difficulty),
    Rule(&'static RuleDef, RuleValue),
    Weather {
        rain: bool,
        thunder: bool,
    },
    Function {
        setup: Option<String>,
        teardown: Option<String>,
    },
}

const MAX_DEPTH: usize = 16;
const MAX_CHANGES: usize = 256;
const INVALID: &str = "Invalid game test environment.";

pub(super) fn parse(test: TestInfo) -> Result<Vec<Change>, CommandError> {
    let mut changes = Vec::new();
    if !test.settings.is_empty() {
        let settings =
            serde_json::from_str(test.settings).map_err(|_| CommandError::new(INVALID))?;
        let mut remaining = 256 << 10;
        collect(&settings, &mut changes, 0, &mut remaining).map_err(|reason| {
            CommandError::with_args("%s %s", [test.environment.into(), reason.into()], None)
        })?;
    }
    Ok(changes)
}

fn collect(
    settings: &Value,
    changes: &mut Vec<Change>,
    depth: usize,
    remaining: &mut usize,
) -> Result<(), &'static str> {
    if depth > MAX_DEPTH {
        return Err("Game test environment is nested too deeply.");
    }
    let name = |key: &str| settings[key].as_str().ok_or(INVALID);
    let kind = name("type")?;
    match kind.strip_prefix("minecraft:").unwrap_or(kind) {
        "all_of" => {
            for child in settings["definitions"].as_array().ok_or(INVALID)? {
                collect(child, changes, depth + 1, remaining)?;
            }
        }
        "clock_time" => {
            let clock =
                glowberry_data::world_clock_id(&normalise_id(name("clock")?)).ok_or(INVALID)?;
            let time = settings["time"]
                .as_i64()
                .filter(|&n| n >= 0)
                .ok_or(INVALID)?;
            changes.push(Change::Clock(clock, time));
        }
        "difficulty" => changes.push(Change::Difficulty(
            Difficulty::parse(name("difficulty")?).ok_or(INVALID)?,
        )),
        "game_rules" => {
            for (key, value) in settings["rules"].as_object().ok_or(INVALID)? {
                let rule = find_rule(key).ok_or(INVALID)?;
                let value = rule.parse(&value.to_string()).ok_or(INVALID)?;
                changes.push(Change::Rule(rule, value));
            }
        }
        "weather" => {
            let weather = name("weather")?;
            if !matches!(weather, "clear" | "rain" | "thunder") {
                return Err(INVALID);
            }
            changes.push(Change::Weather {
                rain: weather != "clear",
                thunder: weather == "thunder",
            });
        }
        "function" => {
            let hook = |key: &str| {
                settings
                    .get(key)
                    .map(|_| {
                        let id = name(key)?;
                        if id.starts_with('#') {
                            return Err(INVALID);
                        }
                        Ok(normalise_id(id).into_owned())
                    })
                    .transpose()
            };
            changes.push(Change::Function {
                setup: hook("setup")?,
                teardown: hook("teardown")?,
            });
        }
        "timeline_attributes" => {
            let ids = settings["timelines"].as_array().ok_or(INVALID)?;
            if ids.len() > MAX_CHANGES {
                return Err(INVALID);
            }
            let mut tracks = Vec::new();
            for id in ids {
                let name = normalise_id(id.as_str().ok_or(INVALID)?);
                match &*name {
                    "minecraft:day" => tracks.push(Timeline::Day),
                    "minecraft:early_game" => tracks.push(Timeline::EarlyGame),
                    "minecraft:moon" | "minecraft:villager_schedule" => (),
                    _ => {
                        let json = glowberry_data::test_timeline(&name).ok_or(INVALID)?;
                        *remaining = remaining
                            .checked_sub(json.len())
                            .ok_or("Test timelines are too large.")?;
                        custom(json, &mut tracks).ok_or("Unsupported test timeline track.")?;
                    }
                }
                if tracks.len() > MAX_CHANGES {
                    return Err(INVALID);
                }
            }
            // One list composes its tracks. Another definition replaces the list.
            changes.push(Change::Timelines(tracks.into()));
        }
        _ => return Err(INVALID),
    }
    if changes.len() > MAX_CHANGES {
        return Err("Too many game test environment changes.");
    }
    Ok(())
}

fn custom(json: &str, tracks: &mut Vec<Timeline>) -> Option<()> {
    let doc: Value = serde_json::from_str(json).ok()?;
    let clock = glowberry_data::world_clock_id(&normalise_id(doc["clock"].as_str()?))?;
    let period = match doc.get("period_ticks") {
        Some(n) => Some(
            n.as_i64()
                .filter(|n| (1..=i64::from(i32::MAX)).contains(n))?,
        ),
        None => None,
    };
    for (name, track) in doc["tracks"].as_object()? {
        let name = name.strip_prefix("minecraft:").unwrap_or(name);
        let frames = track["keyframes"].as_array()?;
        if frames.is_empty() || frames.len() > 1024 || tracks.len() >= MAX_CHANGES {
            return None;
        }
        let mut last = -1;
        for frame in frames {
            let tick = frame["ticks"].as_i64()?;
            if tick <= last || tick >= period.unwrap_or(i64::MAX) {
                return None;
            }
            last = tick;
        }
        let modifier = track
            .get("modifier")
            .map_or(Some("override"), Value::as_str)?;
        if name == "gameplay/sky_light_level" {
            let multiply = match modifier {
                "override" => false,
                "multiply" => true,
                _ => return None,
            };
            let constant = match track.get("ease").map_or(Some("linear"), Value::as_str)? {
                "linear" => false,
                "constant" => true,
                _ => return None,
            };
            let frames = frames
                .iter()
                .map(|f| {
                    let value = f["value"].as_f64()? as f32;
                    value.is_finite().then_some((f["ticks"].as_i64()?, value))
                })
                .collect::<Option<_>>()?;
            tracks.push(Timeline::Light {
                clock,
                period,
                frames,
                multiply,
                constant,
            });
        } else {
            if modifier != "override" {
                return None;
            }
            let key = match name {
                "gameplay/monsters_burn" => Flag::MonstersBurn,
                "gameplay/bees_stay_in_hive" => Flag::BeesStayInHive,
                "gameplay/creaking_active" => Flag::CreakingActive,
                "gameplay/eyeblossom_open" => Flag::EyeblossomOpen,
                "gameplay/can_pillager_patrol_spawn" => Flag::Patrol,
                _ => return None,
            };
            let frames = frames
                .iter()
                .map(|f| Some((f["ticks"].as_i64()?, f["value"].as_bool()?)))
                .collect::<Option<_>>()?;
            tracks.push(Timeline::Flag {
                key,
                clock,
                period,
                frames,
            });
        }
    }
    Some(())
}

fn call(game: &mut Game, name: &str) -> bool {
    let generation = game.test_generation;
    let here = game.dimension();
    functions::call(game, name, None);
    game.enter(here);
    generation == game.test_generation
}

pub(super) fn start(game: &mut Game, changes: &[Change]) -> bool {
    if changes.is_empty() {
        return true;
    }
    let mut original = TestSettings::default();
    let mut weather = false;
    for change in changes {
        match *change {
            Change::Clock(id, _) => {
                if !original.clocks.iter().any(|&(key, _)| key == id) {
                    original.clocks.push((id, game.world.clock(id)));
                }
            }
            Change::Difficulty(_) => original.difficulty = Some(game.world.difficulty()),
            Change::Rule(rule, _) => {
                if !original.rules.iter().any(|(key, _)| key.id == rule.id) {
                    original
                        .rules
                        .push((rule, game.world.game_rules().get(rule)));
                }
            }
            Change::Weather { .. } => weather = true,
            Change::Function { .. } | Change::Timelines(_) => {}
        }
    }
    game.world.begin_test(original, weather);
    for change in changes {
        match *change {
            Change::Timelines(ref tracks) => game.world.set_test_timelines(tracks.clone()),
            Change::Clock(id, ticks) => {
                game.world.set_clock_ticks(id, ticks);
                game.broadcast_time();
            }
            Change::Difficulty(level) => game.change_difficulty(level),
            Change::Rule(rule, value) => game.apply_game_rule(rule, value),
            Change::Weather { rain, thunder } => {
                if rain {
                    game.world.set_weather(0, 100_000, true, thunder);
                } else {
                    game.world.set_weather(100_000, 0, false, false);
                }
            }
            Change::Function { ref setup, .. } => {
                if let Some(name) = setup
                    && !call(game, name)
                {
                    return false;
                }
            }
        }
    }
    true
}

pub(super) fn finish(game: &mut Game, changes: &[Change]) -> bool {
    if changes.is_empty() {
        return true;
    }
    for change in changes {
        if let Change::Function {
            teardown: Some(name),
            ..
        } = change
            && !call(game, name)
        {
            return false;
        }
    }
    restore(game);
    true
}

pub(super) fn restore(game: &mut Game) {
    let here = game.dimension();
    game.enter(Dimension::Overworld);
    if let Some((settings, step)) = game.world.end_test() {
        game.apply_time_weather(step);
        for (rule, value) in settings.rules {
            game.apply_game_rule(rule, value);
        }
        if let Some(level) = settings.difficulty {
            game.change_difficulty(level);
        }
        if !settings.clocks.is_empty() {
            game.broadcast_time();
        }
    }
    game.enter(here);
}

#[test]
fn game_test_environment_limits_apply_to_the_whole_tree() {
    use serde_json::json;
    let mut setting = json!({"type":"function","setup":"p:up"});
    for _ in 0..=MAX_DEPTH {
        setting = json!({"type":"all_of","definitions":[setting]});
    }
    for invalid in [
        setting,
        json!({"type":"all_of","definitions":vec![json!({"type":"difficulty","difficulty":"easy"});MAX_CHANGES+1]}),
        json!({"type":"function","teardown":"#p:tag"}),
    ] {
        assert!(collect(&invalid, &mut Vec::new(), 0, &mut 0).is_err());
    }
}

#[test]
fn test_timelines_follow_the_clock_and_replace_the_previous_list() {
    let (_dir, mut game, _rx) = crate::game::tests::joined_game();
    let mut tracks = Vec::new();
    custom(r#"{"clock":"overworld","period_ticks":24000,"tracks":{
        "gameplay/monsters_burn":{"keyframes":[{"ticks":0,"value":true},{"ticks":6000,"value":false}]},
        "gameplay/sky_light_level":{"keyframes":[{"ticks":0,"value":3}]}
    }}"#, &mut tracks).unwrap();
    game.world.set_day_time(18000);
    let changes = [
        Change::Timelines([Timeline::Day, Timeline::Day].into()),
        Change::Timelines(tracks.into()),
    ];
    assert!(start(&mut game, &changes));
    assert_eq!(game.world.extra_days(), 0);
    assert_eq!(game.world.sky_level(), 3.);
    game.world.set_day_time(24000);
    assert!(game.world.monsters_burn());
    game.world.set_day_time(30000);
    assert!(!game.world.monsters_burn());
    assert!(finish(&mut game, &changes));
    assert!(game.world.monsters_burn());
    assert_eq!(game.world.sky_level(), 15.);
}
