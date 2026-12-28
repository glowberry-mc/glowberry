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

const MAX_DEPTH: usize = 16;
const MAX_CHANGES: usize = 256;
const INVALID: &str = "Invalid game test environment.";

pub(super) fn parse(test: TestInfo) -> Result<Vec<Change>, CommandError> {
    let mut changes = Vec::new();
    if !test.settings.is_empty() {
        let settings =
            serde_json::from_str(test.settings).map_err(|_| CommandError::new(INVALID))?;
        collect(&settings, &mut changes, 0).map_err(|reason| {
            CommandError::with_args("%s %s", [test.environment.into(), reason.into()], None)
        })?;
    }
    Ok(changes)
}

fn collect(settings: &Value, changes: &mut Vec<Change>, depth: usize) -> Result<(), &'static str> {
    if depth > MAX_DEPTH {
        return Err("Game test environment is nested too deeply.");
    }
    let name = |key: &str| settings[key].as_str().ok_or(INVALID);
    let kind = name("type")?;
    match kind.strip_prefix("minecraft:").unwrap_or(kind) {
        "all_of" => {
            for child in settings["definitions"].as_array().ok_or(INVALID)? {
                collect(child, changes, depth + 1)?;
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
            return Err("Unsupported game test environment: timeline_attributes");
        }
        _ => return Err(INVALID),
    }
    if changes.len() > MAX_CHANGES {
        return Err("Too many game test environment changes.");
    }
    Ok(())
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
        assert!(collect(&invalid, &mut Vec::new(), 0).is_err());
    }
}
