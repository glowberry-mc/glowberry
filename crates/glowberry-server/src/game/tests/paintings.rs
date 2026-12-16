use super::*;
use crate::{
    block::{DirectionExt, relative},
    entity::{painting, saved::StoredEntity},
    inventory::HOTBAR,
};
use glowberry_data::{ItemId, block as blocks};
use glowberry_protocol::{Reader, packets::block::BlockHit};
use storage::bytes;

const WALL: BlockPos = BlockPos::new(8, 80, 8);

fn fixture() -> (TestWorld, Game, OutboundReceiver) {
    let (dir, mut game, packets) = joined_game();
    entity_chunks::tests::load(&mut game, ChunkPos::of_block(WALL));
    game.players[0].position = [8.5, 80., 5.5];
    game.players[0].awaiting_teleport = None;
    game.set_game_mode(0, GameMode::Survival);
    (dir, game, packets)
}

fn equip(game: &mut Game, item: &str) {
    game.players[0].inventory.set_slot(
        HOTBAR.start,
        ItemStack::new(ItemId::from_name(item).unwrap(), 2, None),
    );
}

#[test]
fn paintings_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_PAINTING_TRACE") else {
        return;
    };
    let (_dir, mut game, _packets) = fixture();
    let trace = std::fs::read_to_string(path).unwrap();
    let mut lines = trace.lines();
    for line in lines.by_ref().take(120) {
        let fields: Vec<_> = line.split_whitespace().collect();
        let face = match fields[0] {
            "up" => Direction::Up,
            "down" => Direction::Down,
            "north" => Direction::North,
            "south" => Direction::South,
            "west" => Direction::West,
            "east" => Direction::East,
            _ => panic!("{line}"),
        };
        let size: i32 = fields[1].parse().unwrap();
        let [dx, _, dz] = if face.is_horizontal() {
            face.counter_clockwise().step()
        } else {
            [1, 0, 0]
        };
        for x in -1..=2 {
            for y in -1..=2 {
                let pos = BlockPos::new(8 + x * dx, 80 + y, 8 + x * dz);
                let span = (-(size - 1) / 2)..=size / 2;
                game.world.set_block(
                    pos,
                    if span.contains(&x) && span.contains(&y) {
                        blocks::STONE
                    } else {
                        blocks::AIR
                    },
                );
                if face.is_horizontal() {
                    game.world.set_block(
                        relative(pos, face),
                        if size == 5 && x == 1 && y == 1 {
                            blocks::STONE
                        } else {
                            blocks::AIR
                        },
                    );
                }
            }
        }
        equip(&mut game, painting::NAME);
        let id = game.next_entity_id;
        let seed = fields.get(4).unwrap_or(&"0").parse().unwrap();
        game.place_painting(0, WALL, face, Hand::Main, || seed);
        assert_eq!(
            game.players[0].inventory.main_hand().count().to_string(),
            fields[3],
            "{line}"
        );
        if fields.len() == 4 {
            assert!(game.entities.is_empty());
            continue;
        }
        let slot = game.entities.by_id(id).unwrap();
        let mut p = game.entities.painting(slot).clone();
        assert_eq!(
            painting::variants().entries[usize::from(p.variant.id)],
            fields[6],
            "{line}"
        );
        let nbt = glowberry_nbt::read_disk_compound_slice(
            &mut &bytes(fields[5])[..],
            glowberry_nbt::Limits::unlimited(),
        )
        .unwrap();
        let stored = StoredEntity::read_counting(
            nbt.clone(),
            game.world.mob_registry(),
            &mut Default::default(),
        )
        .unwrap();
        assert!(matches!(stored, StoredEntity::Painting(_)));
        assert_eq!(stored.into_nbt().unwrap(), nbt);
        p.id = 1;
        let packets = super::super::paintings::pairing(&p);
        let mut spawn = Reader::new(&packets[0]);
        spawn.varint().unwrap();
        assert_eq!(spawn.varint().unwrap(), 1);
        assert_eq!(spawn.uuid().unwrap().as_u128(), p.uuid);
        assert_eq!(spawn.bytes(spawn.remaining()).unwrap(), bytes(fields[7]));
        if fields[8] == "-" {
            assert_eq!(packets.len(), 1);
        } else {
            let mut data = Reader::new(&packets[1]);
            data.varint().unwrap();
            assert_eq!(data.bytes(data.remaining()).unwrap(), bytes(fields[8]));
        }
        game.place_painting(0, WALL, face, Hand::Main, || seed);
        assert_eq!(
            game.players[0].inventory.main_hand().count().to_string(),
            fields[9]
        );
        game.world.set_block(WALL, blocks::AIR);
        for _ in 0..fields[10].parse::<usize>().unwrap() {
            assert!(!game.entities.removed(slot));
            game.tick_entities();
        }
        assert!(game.entities.removed(slot));
        game.entities.sweep();
        assert_eq!(game.entities.len(), 1);
        let drop = game.entities.item(game.entities.at(0));
        assert_eq!(drop.stack.item().name(), fields[11]);
        assert_eq!(
            drop.pos,
            std::array::from_fn(|i| fields[i + 12].parse::<f64>().unwrap())
        );
        game.entities.remove_where(|_, _| true);
    }
    for line in lines.by_ref().take(6) {
        let fields: Vec<_> = line.split_whitespace().collect();
        assert_eq!(fields[0], "fixed");
        let fixed = BlockPos::new(8, 85, 8);
        for x in -2..=1 {
            for y in -1..=2 {
                let solid = fields[2] == "4" || (x == 0 && y == 0);
                game.world.set_block(
                    BlockPos::new(8 + x, 85 + y, 8),
                    if solid { blocks::STONE } else { blocks::AIR },
                );
            }
        }
        let stack = ItemStack::from_nbt(
            &glowberry_nbt::Compound::new()
                .with("id", painting::NAME)
                .with(
                    "components",
                    glowberry_nbt::Compound::new().with(
                        "minecraft:painting/variant",
                        format!("minecraft:{}", fields[1]),
                    ),
                ),
        )
        .unwrap();
        game.players[0].inventory.set_slot(HOTBAR.start, stack);
        game.place_wall_entity(0, fixed, Direction::North, Hand::Main);
        assert_eq!(
            game.players[0].inventory.main_hand().count().to_string(),
            fields[3],
            "{line}"
        );
        if fields.len() == 4 {
            assert!(game.entities.is_empty());
            continue;
        }
        let p = game.entities.painting(game.entities.at(0));
        assert_eq!(
            painting::variants().entries[usize::from(p.variant.id)],
            fields[4]
        );
        game.world.set_block(fixed, blocks::AIR);
        for _ in 0..101 {
            game.tick_entities();
        }
        game.entities.sweep();
        let mut wire = Vec::new();
        game.entities
            .item(game.entities.at(0))
            .stack
            .encode_optional(&mut wire, glowberry_protocol::item::StackCodec::Trusted);
        assert_eq!(wire, bytes(fields[5]), "{line}");
        game.entities.remove_where(|_, _| true);
    }

    commands::console(&mut game, "fill 5 77 5 11 83 11 air");
    game.world
        .set_block(relative(WALL, Direction::Down), blocks::STONE);
    game.players[0].chunks.sent.insert(ChunkPos::of_block(WALL));
    let click = |game: &mut Game| {
        game.use_item_on(
            0,
            UseItemOn {
                hand: Hand::Main,
                sequence: 1,
                hit: BlockHit {
                    pos: WALL,
                    face: Direction::North,
                    cursor: [0.5, 0.5, 0.0],
                    inside: false,
                    world_border: false,
                },
            },
        );
        game.players[0].inventory.main_hand().count()
    };
    for line in lines.by_ref().take(56) {
        let fields: Vec<_> = line.split_whitespace().collect();
        assert_eq!(fields[0], "use");
        commands::console(&mut game, &format!("setblock 8 80 8 {}", fields[2]));
        game.set_sneaking(0, fields[3].parse().unwrap());
        equip(&mut game, fields[1]);
        assert_eq!(click(&mut game).to_string(), fields[4], "{line}");
        if game.players[0].open_container.is_some() {
            game.close_open_container(0, false);
        }
        if let Some(ticks) = fields.get(5) {
            let slot = game.entities.at(0);
            if fields[2] == "minecraft:stone" {
                game.world.set_block(WALL, blocks::AIR);
            }
            let mut elapsed = 0;
            while elapsed < 110 && !game.entities.removed(slot) {
                game.tick_entities();
                elapsed += 1;
            }
            assert_eq!(elapsed.to_string(), *ticks, "{line}");
            game.entities.remove_where(|_, _| true);
        } else {
            assert!(game.entities.is_empty(), "{line}");
        }
        commands::console(&mut game, "setblock 8 80 8 air");
    }
    game.set_sneaking(0, false);
    game.world.set_block(WALL, blocks::STONE);
    let inline = glowberry_nbt::Compound::new()
        .with("asset_id", "minecraft:earth")
        .with("width", 2)
        .with("height", 2)
        .with("title", "Earth");
    let stack = ItemStack::from_nbt(
        &glowberry_nbt::Compound::new()
            .with("id", painting::NAME)
            .with(
                "components",
                glowberry_nbt::Compound::new().with("minecraft:painting/variant", inline),
            ),
    )
    .unwrap();
    game.players[0].inventory.set_slot(HOTBAR.start, stack);
    assert_eq!(
        format!("inline {}", click(&mut game)),
        lines.next().unwrap()
    );
    assert!(game.entities.is_empty());
    equip(&mut game, "minecraft:item_frame");
    assert_eq!(click(&mut game), 1);
    game.players[0].inventory.set_slot(
        HOTBAR.start,
        ItemStack::new(ItemId::from_name(painting::NAME).unwrap(), 1, None),
    );
    let next = game.rng.clone().next_u64();
    let left = click(&mut game);
    assert_eq!(
        format!("overlap {left} {}", game.rng.next_u64() == next),
        lines.next().unwrap()
    );
    assert_eq!(game.entities.len(), 1);
    game.entities.remove_where(|_, _| true);

    let east = BlockPos::new(11, 90, 8);
    let west = BlockPos::new(5, 90, 8);
    equip(&mut game, painting::NAME);
    for support in [east, west] {
        game.world.set_block(support, blocks::STONE);
        game.place_wall_entity(0, support, Direction::North, Hand::Main);
    }
    for support in [west, east] {
        game.world.set_block(support, blocks::AIR);
    }
    let mut drops = Vec::new();
    for tick in 1..=110 {
        let first = game.entities.len();
        game.tick_entities();
        for i in first..game.entities.len() {
            let drop = game.entities.item(game.entities.at(i));
            drops.push(format!("drop {tick} {}", drop.pos[0]));
        }
        if drops.len() == 2 {
            break;
        }
    }
    assert_eq!(drops.len(), 2);
    assert_eq!(drops, lines.collect::<Vec<_>>());
}

#[test]
fn late_spectator_sees_but_cannot_break_a_painting() {
    let (_dir, mut game, _packets) = fixture();
    game.world.set_block(WALL, blocks::STONE);
    equip(&mut game, painting::NAME);
    let id = game.next_entity_id;
    game.place_wall_entity(0, WALL, Direction::North, Hand::Main);
    equip(&mut game, "minecraft:item_frame");
    game.place_wall_entity(0, WALL, Direction::North, Hand::Main);
    assert_eq!(game.entities.len(), 1);
    let _viewer = join_reader(&mut game, 2, "bob");
    game.players[1].position = game.players[0].position;
    game.players[1].awaiting_teleport = None;
    game.set_game_mode(1, GameMode::Spectator);
    game.players[1].chunks.sent.insert(ChunkPos::of_block(WALL));
    game.sync_entities();
    assert!(game.players[1].tracking.contains(&id));
    game.attack(1, id);
    game.sweep_entities();
    assert!(game.entities.by_id(id).is_some());
    game.set_game_mode(1, GameMode::Creative);
    game.attack(1, id);
    game.sweep_entities();
    assert!(game.entities.is_empty());
}
