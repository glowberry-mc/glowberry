use super::*;
use crate::{
    entity::{
        mob::{navigation::Step, test_type},
        physics::tests::Grid,
    },
    game::entity_chunks::tests::{join_probe, open_game},
    inventory::HOTBAR,
    rng::Rng,
};
use glowberry_data::{ItemId, block};

#[test]
fn mob_tuning_matches_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_MOB_TUNING") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    let _client = join_probe(&mut game, [0.5, 100., 0.5]);
    game.players[0].inventory.set_slot(
        HOTBAR.start,
        ItemStack::new(ItemId::from_name("minecraft:carrot").unwrap(), 1, None),
    );

    let mut edge = Grid::floor(block::STONE, 99);
    edge.0.insert((1, 100, 0), block::STONE);
    let water = Grid::floor(block::WATER, 100);
    let mut rng = Rng::seeded(42);
    let ty = test_type("pig");
    let number = |s: &str| s.parse::<f64>().unwrap();
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let row: Vec<_> = line.split_whitespace().collect();
        let mut pig = Mob::new(ty, 1, [0.5, 100., 0.5]);
        pig.on_ground = true;
        match row.as_slice() {
            ["follow", range, distance, selected] => {
                pig.set_attribute("minecraft:follow_range", number(range));
                assert_eq!(
                    number(distance) <= pig.follow_range(),
                    *selected == "true",
                    "{line}"
                );
            }
            ["tempt", range, distance, attracted] => {
                pig.set_attribute("minecraft:tempt_range", number(range));
                game.players[0].position[0] = pig.pos[0] + number(distance);
                let pursuit = find_target(&pig, &game.players).and_then(|t| t.pursuit);
                assert_eq!(
                    matches!(pursuit, Some(Pursuit::Tempt)),
                    *attracted == "true",
                    "{line}"
                );
            }
            ["scale", size, width, height, eyes] => {
                pig.set_attribute("minecraft:scale", number(size));
                assert_eq!(
                    pig.dimensions().map(|v| v as f32),
                    [width, height, eyes].map(|v| v.parse::<f32>().unwrap()),
                    "{line}"
                );
            }
            ["gravity", rate, velocity] => {
                pig.set_attribute("minecraft:gravity", number(rate));
                pig.on_ground = false;
                pig.tick(&Grid::default(), None, None, &mut rng);
                assert_eq!(pig.vel[1], number(velocity), "{line}");
            }
            ["jump", strength, rise] => {
                pig.set_attribute("minecraft:jump_strength", number(strength));
                pig.vel[0] = 0.4;
                let step = Step {
                    point: [1.25, 101., 0.5],
                    speed: 0.,
                };
                pig.tick(&edge, None, Some(step), &mut rng);
                assert_eq!(pig.pos[1], 100. + number(rise), "{line}");
            }
            ["step", height, x, y] => {
                pig.set_attribute("minecraft:step_height", number(height));
                pig.vel[0] = 0.4;
                pig.tick(&edge, None, None, &mut rng);
                assert_eq!(
                    [pig.pos[0] + 8., pig.pos[1]],
                    [number(x), number(y)],
                    "{line}"
                );
            }
            ["water", efficiency, grounded, drag, acceleration] => {
                pig.set_attribute("minecraft:water_movement_efficiency", number(efficiency));
                pig.on_ground = *grounded == "true";
                pig.vel[0] = 0.25;
                let step = Step {
                    point: [0.5, 100., 3.5],
                    speed: 0.25,
                };
                pig.tick(&water, None, Some(step), &mut rng);
                assert_eq!(pig.vel[0], number(drag), "{line}");
                assert_eq!(pig.pos[2], 0.5 + number(acceleration), "{line}");
            }
            _ => panic!("{line}"),
        }
    }
}
