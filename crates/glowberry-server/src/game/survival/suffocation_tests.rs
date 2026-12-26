use std::fmt::Write;

use glowberry_data::{
    SyncedRegistry, block,
    packets::play::clientbound,
    property::{SLAB_TYPE, SlabLayer},
};
use glowberry_nbt::Compound;
use glowberry_protocol::codec::Reader;
use uuid::Uuid;

use super::*;
use crate::game::entity_chunks::tests::{TestWorld, join_probe, load, open_game};

#[test]
fn suffocation_matches_vanilla_trace() {
    let Some(path) = std::env::var_os("GLOWBERRY_SUFFOCATION_TRACE") else {
        return;
    };
    let expected = std::fs::read_to_string(path).unwrap();
    assert!(!expected.is_empty(), "empty vanilla suffocation trace");
    let types = SyncedRegistry::get("minecraft:damage_type").unwrap();
    let dir =
        TestWorld(std::env::temp_dir().join(format!("glowberry-suffocation-{}", Uuid::new_v4())));
    let mut game = open_game(&dir.0);
    // The probe ticks just the subjects. Dry farmland turning to dirt
    // changes whether a player above its top face suffocates.
    game.world.set_game_rule(
        glowberry_anvil::gamerules::find_rule("random_tick_speed").unwrap(),
        glowberry_anvil::RuleValue::Int(0),
    );
    game.world.set_game_rule(
        glowberry_anvil::gamerules::find_rule("spawn_mobs").unwrap(),
        glowberry_anvil::RuleValue::Bool(false),
    );
    load(&mut game, ChunkPos { x: 0, z: 0 });
    join_probe(&mut game, [8.5, -60.0, 8.5]);
    let (send, mut received) = crate::net::play_channel();
    game.players[0].out = send;

    let head = BlockPos::new(8, -59, 8);
    let foot = BlockPos::new(8, -60, 8);
    let mut actual = String::new();
    for line in expected.lines() {
        let case = line.split_whitespace().next().unwrap();
        let state = match case {
            "glass" => block::GLASS,
            "farmland" | "above_farmland" => block::FARMLAND,
            "leaves" => block::OAK_LEAVES,
            "slab_bottom" => block::STONE_SLAB,
            "slab_top" => block::STONE_SLAB.with(SLAB_TYPE, SlabLayer::Top).unwrap(),
            "slab_double" => block::STONE_SLAB
                .with(SLAB_TYPE, SlabLayer::Double)
                .unwrap(),
            "falling_sand" | "falling_gravel" => block::AIR,
            "stone" | "head_only" | "edge" | "sliver" | "touch" | "outside" | "corner"
            | "eye_below" | "eye_on_face" | "eye_above" | "creative" | "spectator" | "pig" => {
                block::STONE
            }
            _ => panic!("unknown suffocation case {case}"),
        };
        game.world.set_block(head, state);
        game.world.set_block(
            foot,
            match case {
                "head_only" => block::AIR,
                "pig" => state,
                _ => block::GLASS,
            },
        );
        let half = f64::from(0.6_f32 * 0.8) / 2.0;
        let x = match case {
            "edge" | "corner" => 8.0 - half + 0.001,
            "sliver" => 8.0 - half + 0.00000005,
            "touch" => 8.0 - half,
            "outside" => 8.0 - half - 0.001,
            _ => 8.5,
        };
        let z = if case == "corner" { x } else { 8.5 };
        let eye_on_face = f64::from(head.y) - f64::from(Stance::Standing.eye_height());
        let y = match case {
            "eye_below" => eye_on_face - 0.000001,
            "eye_on_face" => eye_on_face,
            "eye_above" => eye_on_face + 0.000001,
            "farmland" => eye_on_face + 0.9,
            "above_farmland" => eye_on_face + 0.97,
            _ => f64::from(foot.y),
        };
        let player = &mut game.players[0];
        player.position = [x, y, z];
        player.vitals = Vitals::default();
        player.vitals.food = 17;
        player.spawn_protection = 0;
        player.stance = Stance::Standing;
        player.game_mode = match case {
            "creative" | "pig" => GameMode::Creative,
            "spectator" => GameMode::Spectator,
            _ => GameMode::Survival,
        };
        let mob = (case == "pig").then(|| {
            let id = game.next_entity_id;
            game.summon(
                "minecraft:pig",
                [x, y, z],
                Compound::new().with("NoAI", true).with("NoGravity", true),
            )
            .unwrap();
            game.entities.by_id(id).unwrap()
        });
        let falling = match case {
            "falling_sand" => Some(block::SAND),
            "falling_gravel" => Some(block::GRAVEL),
            _ => None,
        };
        if let Some(state) = falling {
            game.spawn_falling_block(BlockPos::new(head.x, head.y + 4, head.z), state, 0.0, None);
        }
        let subject = mob.map_or(game.players[0].entity_id, |slot| game.entities.mob(slot).id);
        let mut landed = false;
        actual.push_str(case);
        for tick in 1..=25 {
            let health = mob.map_or(game.players[0].vitals.health, |slot| {
                game.entities.mob(slot).health
            });
            if mob.is_some() {
                game.players[0].tracking.insert(subject);
            }
            game.tick_dimension();
            if !landed && falling.is_some_and(|state| game.world.block(head) == state) {
                landed = true;
                write!(actual, " {tick}:landed").unwrap();
            }
            let now = mob.map_or(game.players[0].vitals.health, |slot| {
                game.entities.mob(slot).health
            });
            let mut source = None;
            while let Ok(body) = received.try_recv() {
                let mut packet = Reader::new(&body);
                if packet.varint().unwrap() == clientbound::DAMAGE_EVENT
                    && packet.varint().unwrap() == subject
                {
                    let id = packet.varint().unwrap() as usize;
                    assert!(source.replace(types.entries[id]).is_none());
                    assert_eq!(packet.varint().unwrap(), 0);
                    assert_eq!(packet.varint().unwrap(), 0);
                    assert!(!packet.bool().unwrap());
                }
            }
            assert_eq!(source.is_some(), now < health, "{case}, tick {tick}");
            if let Some(source) = source {
                write!(actual, " {tick}:{source}:{}", health - now).unwrap();
            }
        }
        actual.push('\n');
        if let Some(slot) = mob {
            game.entities.remove_where(|_, current| slot == current);
        }
    }
    assert_eq!(actual, expected);
    game.world.shutdown();
}
