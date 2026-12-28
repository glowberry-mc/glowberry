//! Validate the entire selection before a test can place blocks or run a hook.
use super::*;
use crate::world::TestSettings;
use glowberry_anvil::{Difficulty, RuleDef, RuleValue, gamerules::find_rule};
use serde_json::Value;

pub(super) enum Change {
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

const INVALID: &str = "Invalid game test environment.";

pub(super) fn parse(test: TestInfo) -> Result<Vec<Change>, CommandError> {
    let mut changes = Vec::new();
    if !test.settings.is_empty() {
        let settings =
            serde_json::from_str(test.settings).map_err(|_| CommandError::new(INVALID))?;
        collect(&settings, &mut changes).map_err(CommandError::new)?;
    }
    Ok(changes)
}

fn collect(settings: &Value, changes: &mut Vec<Change>) -> Result<(), &'static str> {
    let name = |key: &str| settings[key].as_str().ok_or(INVALID);
    let kind = name("type")?;
    match kind.strip_prefix("minecraft:").unwrap_or(kind) {
        "all_of" => {
            for child in settings["definitions"].as_array().ok_or(INVALID)? {
                collect(child, changes)?;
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
                    .map(|_| name(key).map(|id| normalise_id(id).into_owned()))
                    .transpose()
            };
            changes.push(Change::Function {
                setup: hook("setup")?,
                teardown: hook("teardown")?,
            });
        }
        "timeline_attributes" => {
            return Err("Unsupported game test environment: timeline_attributes");
        }
        _ => return Err(INVALID),
    }
    Ok(())
}

fn call(game: &mut Game, name: &str) {
    let here = game.dimension();
    functions::call(game, name, None);
    game.enter(here);
}

pub(super) fn start(game: &mut Game, changes: &[Change]) {
    if changes.is_empty() {
        return;
    }
    let mut original = TestSettings::default();
    let mut weather = false;
    for change in changes {
        match *change {
            Change::Clock(id, _) => original.clocks.push((id, game.world.clock(id))),
            Change::Difficulty(_) => original.difficulty = Some(game.world.difficulty()),
            Change::Rule(rule, _) => original
                .rules
                .push((rule, game.world.game_rules().get(rule))),
            Change::Weather { .. } => weather = true,
            Change::Function { .. } => {}
        }
    }
    game.world.begin_test(original, weather);
    for change in changes {
        match *change {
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
                if let Some(name) = setup {
                    call(game, name);
                }
            }
        }
    }
}

pub(super) fn finish(game: &mut Game, changes: &[Change]) {
    if changes.is_empty() {
        return;
    }
    for change in changes {
        if let Change::Function {
            teardown: Some(name),
            ..
        } = change
        {
            call(game, name);
        }
    }
    let weather = (game.world.rain_level(), game.world.thunder_level());
    if let Some(settings) = game.world.end_test() {
        if weather != (game.world.rain_level(), game.world.thunder_level()) {
            game.apply_time_weather(crate::world::TimeWeatherStep {
                raining_changed: Some(game.world.is_raining()),
                ..Default::default()
            });
        }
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
}
