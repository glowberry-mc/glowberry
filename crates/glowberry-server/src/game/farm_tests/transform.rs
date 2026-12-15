use super::*;
use glowberry_data::{SoundEventId, transform};
use glowberry_protocol::{
    Clientbound, Reader,
    packets::block::{LevelEvent, Sound, UseItemOn},
};

fn heard(packets: &mut crate::net::OutboundReceiver) -> String {
    let mut events = String::from("-");
    while let Ok(body) = packets.try_recv() {
        let mut reader = Reader::new(&body);
        match reader.varint().unwrap() {
            Sound::ID => {
                let sound = SoundEventId((reader.varint().unwrap() - 1) as u16);
                events.push(',');
                events.push_str(sound.name().trim_start_matches("minecraft:"));
            }
            LevelEvent::ID => {
                let id = i32::from_be_bytes(reader.bytes(4).unwrap().try_into().unwrap());
                events.push(',');
                events.push_str(&id.to_string());
            }
            _ => {}
        }
    }
    events
}

fn stack(name: &str, patch: &str, count: i32, damage: i32) -> ItemStack {
    let item = ItemStack::new(ItemId::from_name(name).unwrap(), count, None);
    if patch == "-" && damage == 0 {
        return item;
    }
    let components = if patch == "-" {
        Compound::new().with("minecraft:damage", damage)
    } else if patch == "removed" {
        Compound::new().with(format!("!{}", transform::KEY), Compound::new())
    } else {
        let name = patch.strip_prefix("iron_").unwrap_or(patch);
        Compound::new().with(transform::KEY, format!("minecraft:{name}"))
    };
    ItemStack::from_nbt(
        &Compound::new()
            .with("id", item.item().name())
            .with("count", count)
            .with("components", components),
    )
    .unwrap()
}

#[test]
fn matches_vanilla_transform_trace() {
    let Some(path) = std::env::var_os("GLOWBERRY_TRANSFORM_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game) = farm();
    let mut actor = join_probe(&mut game, [6.5, 80., 8.5]);
    let mut observer = join_probe(&mut game, [6.5, 80., 8.5]);
    game.players[0].awaiting_teleport = None;
    game.world.set_block(BlockPos::new(8, 79, 8), block::STONE);
    for line in trace.lines() {
        if line == "end" {
            return;
        }
        let fields: Vec<_> = line.split_whitespace().collect();
        let initial = state(fields[2]);
        let mode = fields[3].trim_end_matches('+');
        let creative = mode == "creative";
        let player = &mut game.players[0];
        player.sneaking = fields[3].ends_with('+');
        player.game_mode = if creative {
            GameMode::Creative
        } else {
            GameMode::Survival
        };
        player.inventory.set_creative_mode(creative);
        let off = mode == "off";
        let slot = if off { crate::inventory::OFF_HAND } else { 36 };
        player.inventory.set_slot(36, ItemStack::EMPTY);
        player
            .inventory
            .set_slot(crate::inventory::OFF_HAND, ItemStack::EMPTY);
        let held = stack(
            fields[0],
            fields[1],
            fields[10].parse().unwrap(),
            fields[11].parse().unwrap(),
        );
        let used_item = held.item().0;
        let used = glowberry_data::stat_type::USED;
        let before = player.statistics.get(used, used_item);
        player.inventory.set_slot(slot, held);
        let partner = BlockPos::new(P.x + 1, P.y, P.z);
        game.world.set_block(partner, state(fields[12]));
        let above =
            initial
                .with(DOUBLE_BLOCK_HALF, TallHalf::Upper)
                .unwrap_or(if mode == "blocked" {
                    block::STONE
                } else {
                    block::AIR
                });
        game.world.set_block(TOP, above);
        game.world.set_block(P, initial);
        heard(&mut actor);
        heard(&mut observer);
        game.use_item_on(
            0,
            UseItemOn {
                hand: if off { Hand::Off } else { Hand::Main },
                hit: BlockHit {
                    pos: P,
                    face: if mode == "down" {
                        Direction::Down
                    } else {
                        Direction::East
                    },
                    cursor: [0.5; 3],
                    inside: false,
                    world_border: false,
                },
                sequence: 1,
            },
        );
        let held = game.players[0].inventory.slot(slot);
        let damage = held
            .integer_component("minecraft:damage", Some(0))
            .unwrap_or_default();
        let result = game.world.block(P);
        assert_eq!(
            result,
            state(fields[4]),
            "{line}: {initial} became {result}"
        );
        assert_eq!(held.count().to_string(), fields[5], "{line}");
        assert_eq!(damage.to_string(), fields[6], "{line}");
        assert_eq!(heard(&mut actor), fields[7], "{line}");
        assert_eq!(heard(&mut observer), fields[8], "{line}");
        assert_eq!(
            game.players[0].statistics.get(used, used_item) - before,
            fields[9].parse::<i32>().unwrap(),
            "{line}"
        );
        assert_eq!(game.world.block(partner), state(fields[13]), "{line}");
        let mut drops = Vec::new();
        game.entities.remove_where(|entities, slot| {
            if slot.pool() != crate::entity::ITEMS {
                return false;
            }
            let stack = &entities.item(slot).stack;
            drops.push(format!(
                "{}:{}",
                stack.item().name().trim_start_matches("minecraft:"),
                stack.count()
            ));
            true
        });
        assert_eq!(drops, &fields[14..], "{line}");
    }
    panic!("incomplete transformer recording");
}
