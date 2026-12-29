use super::*;
use crate::game::commands::{console, probe_tag};
use glowberry_protocol::{WriteExt, item::ComponentType};

fn bytes(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

#[test]
fn item_edges_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_ITEM_EDGES") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game, [mut client, _other]) = arena();
    for p in &mut game.players {
        p.game_mode = GameMode::Spectator;
    }
    console(&mut game, "time set midnight");
    console(&mut game, "fill 4 79 4 14 79 14 stone");
    let mut packets = Vec::new();
    let mut counts = [0; 4];
    for line in trace.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields[..] {
            ["fox", range, distance, damage] => {
                counts[0] += 1;
                game.entities.remove_where(|_, _| true);
                let at = [8. + distance.parse::<f64>().unwrap(), 80., 8.];
                let prey = game
                    .summon(
                        "minecraft:chicken",
                        [8., 80., 8.],
                        probe_tag("{NoAI:1b,attributes:[{id:max_health,base:40}],Health:40f}"),
                    )
                    .unwrap();
                let patch = if range == "{}" {
                    String::new()
                } else {
                    format!(",components:{{attack_range:{range}}}")
                };
                let gear = format!("equipment:{{mainhand:{{id:iron_sword{patch}}}}}");
                let speed = "attributes:[{id:movement_speed,base:0}]";
                console(
                    &mut game,
                    &format!("summon fox {} 80 8 {{{speed},{gear}}}", at[0]),
                );
                let hunter = game.entities.at(1);
                for _ in 0..200 {
                    let fox = game.entities.mob_mut(hunter);
                    fox.pos = at;
                    fox.vel = [0.; 3];
                    game.tick_entities();
                    if game.entities.mob(prey).health != 40. {
                        break;
                    }
                }
                assert_eq!(
                    40. - game.entities.mob(prey).health,
                    damage.parse::<f32>().unwrap(),
                    "{line}"
                );
            }
            ["saved", spec, expected] => {
                counts[1] += 1;
                let data = probe_tag(&format!("{{{spec}}}"));
                let (name, tag) = data.iter().next().unwrap();
                let name = format!("minecraft:{name}");
                let ty = ComponentType::from_name(&name).unwrap();
                let result = ty.canonical_nbt(tag);
                if expected == "rejected" {
                    assert_eq!(result, None, "{line}");
                    if tag.as_compound().is_some() {
                        let saved = Compound::new()
                            .with("id", "minecraft:stick")
                            .with("components", Compound::new().with(name, tag.clone()));
                        assert!(ItemStack::from_nbt(&saved).is_err(), "{line}");
                    }
                } else {
                    let want = probe_tag(expected);
                    assert_eq!(
                        result.as_ref(),
                        want.compound("components").unwrap().get(&name),
                        "{line}"
                    );
                    if name == "minecraft:tool" {
                        let saved = Compound::new()
                            .with("id", "minecraft:stick")
                            .with("components", Compound::new().with(name, tag.clone()));
                        let stack = ItemStack::from_nbt(&saved).unwrap();
                        assert_eq!(stack.to_nbt(|_| panic!()), Some(want), "{line}");
                    }
                }
            }
            ["slot", input, expected] => {
                counts[2] += 1;
                let mut body = Vec::new();
                body.put_varint(glowberry_data::packets::play::serverbound::SET_CREATIVE_MODE_SLOT);
                body.extend(bytes(input));
                let result = play::Serverbound::decode(&body);
                if expected == "rejected" {
                    assert!(result.is_err(), "{line}");
                } else {
                    let play::Serverbound::SetCreativeModeSlot(packet) = result.unwrap() else {
                        panic!("{line}");
                    };
                    let mut out = packet.slot.to_be_bytes().to_vec();
                    let item = packet.item;
                    item.encode_optional(&mut out, StackCodec::Untrusted);
                    assert_eq!(out, bytes(expected), "{line}");
                    game.players[0].inventory.set_slot(36, item);
                    game.dig_progress(0, glowberry_data::block::STONE);
                }
            }
            ["join" | "respawn"] => {
                while client.try_recv().is_ok() {}
                if line == "join" {
                    game.players[0].game_mode = GameMode::Creative;
                    game.players[0].send_effects_on_join();
                } else {
                    game.players[0].send_respawn_attributes();
                }
                packets = std::iter::from_fn(|| client.try_recv().ok()).collect();
            }
            ["mode", "CREATIVE"] => (),
            ["reach", name, base, id, amount] => {
                counts[3] += 1;
                let key = glowberry_data::StaticRegistry::get("minecraft:attribute")
                    .unwrap()
                    .id_of(name)
                    .unwrap();
                let modifier = play::AttributeModifier {
                    id,
                    amount: amount.parse().unwrap(),
                    operation: 0,
                };
                let packet = encode(&play::UpdateAttributes {
                    entity_id: game.players[0].entity_id,
                    attributes: &[(key as i32, base.parse().unwrap(), &[modifier])],
                });
                assert!(packets.contains(&packet), "{line}");
            }
            _ => panic!("{line}"),
        }
    }
    assert_eq!(counts, [6, 7, 10, 4]);
    game.world.shutdown();
}
