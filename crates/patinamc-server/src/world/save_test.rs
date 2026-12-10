//! A save can't undo a later write of the level's files.

use std::{fs, path::Path, time::Duration};

use patinamc_anvil::{GameRules, RuleValue, WeatherData, WorldClocks, gamerules::find_rule};

use super::{World, tests::temp_world};
use crate::config::{Config, LevelType};

fn flat(dir: &Path) -> Config {
    Config {
        world: dir.to_owned(),
        level_type: LevelType::Flat,
        ..Config::default()
    }
}

#[test]
fn a_queued_save_cannot_undo_a_later_command() {
    let dir = temp_world("save-then-command");
    let mut world = World::open(&flat(&dir)).unwrap();
    let rule = find_rule("random_tick_speed").unwrap();

    let resume = world.io.pause();
    world.save_all();
    assert!(world.set_game_rule(rule, RuleValue::Int(17)));
    world.set_weather(0, 6000, true, false);
    drop(resume);
    // Held up again once it has written everything queued above.
    drop(world.io.pause());

    let rules = GameRules::read(&dir).unwrap().unwrap();
    assert_eq!(rules.get(rule), RuleValue::Int(17));
    assert!(WeatherData::read(&dir).unwrap().unwrap().raining);
    world.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_queued_save_cannot_undo_the_shutdown_save() {
    let dir = temp_world("save-then-shutdown");
    let mut world = World::open(&flat(&dir)).unwrap();

    let resume = world.io.pause();
    world.set_day_time(1234);
    world.save_all();
    world.set_day_time(5678);
    let stopping = std::thread::spawn(move || world.shutdown());
    // Long enough for a shutdown that wrote the files itself to have done so.
    std::thread::sleep(Duration::from_millis(200));
    drop(resume);
    stopping.join().unwrap();

    let clocks = WorldClocks::read(&dir).unwrap().unwrap();
    assert_eq!(clocks.overworld_ticks(), 5678);
    let _ = fs::remove_dir_all(&dir);
}
