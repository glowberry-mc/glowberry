use super::*;
use crate::world::wait::Wait;
use glowberry_data::block;
use glowberry_protocol::packets::block::{
    BlockHit, JigsawGenerate, SetJigsawBlock, SetStructureBlock, StructureAction, StructureMode,
};

const POS: BlockPos = BlockPos::new(2, -60, 2);

fn board(game: &mut Game, command: &str) {
    commands::console(game, command);
}

fn near(game: &mut Game) {
    for z in -1..=1 {
        for x in -1..=1 {
            entity_chunks::tests::load(game, ChunkPos { x, z });
        }
    }
}

/// Runs until nothing waits for the disk or a chunk.
fn settle(game: &mut Game) {
    let mut wait = Wait::new("the structure");
    game.tick();
    while !game.later.is_empty() {
        wait.on_world(&game.world);
        game.tick();
    }
}

fn edit(action: StructureAction, mode: StructureMode, name: &str) -> SetStructureBlock {
    SetStructureBlock {
        pos: POS,
        action,
        mode,
        name: name.into(),
        offset: [2, 0, 2],
        size: [2, 1, 2],
        mirror: 0,
        rotation: 0,
        metadata: String::new(),
        integrity: 1.0,
        seed: 0,
        ignore_entities: true,
        show_air: false,
        show_bounds: false,
        strict: false,
    }
}

/// The keys of what a player was told.
fn told(packets: &mut OutboundReceiver, key: &str) -> bool {
    std::iter::from_fn(|| packets.try_recv().ok())
        .filter(|body| body.windows(key.len()).any(|part| part == key.as_bytes()))
        .count()
        > 0
}

fn stand(game: &mut Game, level: u8, mode: GameMode) {
    let mut admin = game.shared.admin.write().unwrap();
    let uuid = game.players[0].uuid;
    admin.deop(uuid);
    admin.grant(uuid, "alice".into(), level);
    drop(admin);
    game.players[0].awaiting_teleport = None;
    game.players[0].game_mode = mode;
}

#[test]
fn a_saved_structure_loads_turned_after_a_restart() {
    let (dir, mut game, mut packets) = joined_game();
    near(&mut game);
    stand(&mut game, 2, GameMode::Creative);
    for command in [
        "setblock 4 -60 4 gold_block",
        "setblock 5 -60 4 oak_log[axis=x]",
        "setblock 4 -60 5 chest[facing=north]{Items:[{Slot:0b,id:diamond,count:3}]}",
        "setblock 2 -60 2 structure_block",
    ] {
        board(&mut game, command);
    }
    let save = edit(StructureAction::Save, StructureMode::Save, "shed");
    game.edit_structure_block(0, &save);
    settle(&mut game);
    assert!(told(&mut packets, "structure_block.save_success"));
    assert!(
        dir.0
            .join("generated/minecraft/structure/shed.nbt")
            .is_file()
    );
    game.shutdown();

    let mut game = open_game(&dir.0);
    near(&mut game);
    board(&mut game, "place template shed 10 -60 10 clockwise_90");
    settle(&mut game);
    let at = |x, z| BlockPos::new(x, -60, z);
    assert_eq!(game.world.block(at(10, 10)), block::GOLD_BLOCK);
    let log = block::OAK_LOG.with_str("axis", "z").unwrap();
    assert_eq!(game.world.block(at(10, 11)), log);
    let chest = block::CHEST.with_str("facing", "east").unwrap();
    assert_eq!(game.world.block(at(9, 10)), chest);
    board(
        &mut game,
        "execute unless items block 9 -60 10 container.0 diamond[count=3] run setblock 9 -60 10 air",
    );
    assert_eq!(game.world.block(at(9, 10)), chest);
    game.shutdown();
}

#[test]
fn only_operators_in_creative_edit_a_structure_block() {
    let (dir, mut game, mut packets) = joined_game();
    near(&mut game);
    board(&mut game, "setblock 2 -60 2 structure_block");
    let save = edit(StructureAction::Save, StructureMode::Save, "shed");
    for (level, mode) in [
        (1, GameMode::Creative),
        (4, GameMode::Survival),
        (4, GameMode::Adventure),
        (4, GameMode::Spectator),
    ] {
        stand(&mut game, level, mode);
        game.edit_structure_block(0, &save);
        settle(&mut game);
        let block = game.world.structure_block(POS).unwrap();
        assert!(block.name.is_empty(), "level {level} in {mode:?}");
        assert!(!told(&mut packets, "structure_block."));
    }
    stand(&mut game, 2, GameMode::Creative);
    let escape = edit(StructureAction::Save, StructureMode::Save, "../../escape");
    game.edit_structure_block(0, &escape);
    settle(&mut game);
    assert!(told(&mut packets, "structure_block.save_failure"));
    assert!(!dir.0.join("generated").exists());
    game.shutdown();
}

/// What redstone saves never reaches the disk, and a corner forgets it.
#[test]
fn redstone_saves_only_to_memory() {
    let (dir, mut game, _packets) = joined_game();
    near(&mut game);
    let power = |game: &mut Game, mode: &str| {
        for command in [
            "setblock 1 -60 2 air",
            "setblock 2 -60 2 air",
            &format!(
                "setblock 2 -60 2 structure_block{{mode:\"{mode}\",name:\"pulse\",posX:2,posZ:2,sizeX:1,sizeY:1,sizeZ:1}}"
            ),
            "setblock 1 -60 2 redstone_block",
        ] {
            board(game, command);
        }
        settle(game);
    };
    let load = |game: &mut Game| {
        board(game, "setblock 8 -60 8 air");
        board(game, "place template pulse 8 -60 8");
        settle(game);
        game.world.block(BlockPos::new(8, -60, 8))
    };
    board(&mut game, "setblock 4 -60 4 gold_block");
    board(&mut game, "setblock 4 -59 4 gold_block");
    power(&mut game, "SAVE");
    assert!(!dir.0.join("generated").exists());
    let saved = load(&mut game);
    power(&mut game, "CORNER");
    let forgotten = load(&mut game);
    assert_eq!([saved, forgotten], [block::GOLD_BLOCK, block::AIR]);
    game.shutdown();
}

/// Has the player use what they hold on the top of a block.
fn put_on(game: &mut Game, pos: BlockPos) {
    game.use_item_on(
        0,
        UseItemOn {
            hand: Hand::Main,
            sequence: 1,
            hit: BlockHit {
                pos,
                face: Direction::Up,
                cursor: [0.5, 1., 0.5],
                inside: false,
                world_border: false,
            },
        },
    );
}

fn data(game: &Game, pos: BlockPos) -> glowberry_nbt::Compound {
    let holder = game.world.block_entity(pos).expect("a block with data");
    let mut nbt = holder.data.view_nbt(pos, 0);
    for key in ["x", "y", "z"] {
        nbt.remove(key);
    }
    nbt
}

#[test]
fn a_copied_block_keeps_its_own_data() {
    let (_dir, mut game, _packets) = joined_game();
    near(&mut game);
    stand(&mut game, 2, GameMode::Creative);
    let player = &mut game.players[0];
    player.position = [2.5, -60.0, 0.5];
    player.inventory.set_creative_mode(true);
    player.chunks.sent.insert(ChunkPos { x: 0, z: 0 });
    let placed = BlockPos::new(3, -60, 3);
    // A chest's items are in a component of their own.
    let items = "container=[{slot:4,item:{id:diamond,count:3}}],";
    for (block, data_of, own, more) in [
        ("command_block", "command_block", "Command:\"say hi\"", ""),
        (
            "chest",
            "chest",
            "Items:[{Slot:4b,id:diamond,count:3}]",
            items,
        ),
        ("oak_sign", "sign", "is_waxed:0b", ""),
        (
            "structure_block",
            "structure_block",
            "name:\"shed\",mode:\"SAVE\",posX:3",
            "",
        ),
        (
            "test_instance_block",
            "test_instance_block",
            r#"data:{test:"probe:example",size:[I;2,3,4],rotation:"clockwise_90",ignore_entities:1b,status:"cleared"}"#,
            "",
        ),
        (
            "jigsaw",
            "jigsaw",
            "name:\"a:b\",pool:\"a:c\",joint:\"aligned\"",
            "",
        ),
    ] {
        board(&mut game, "setblock 3 -60 3 air");
        board(&mut game, &format!("setblock 2 -60 2 {block}{{{own}}}"));
        let item = format!("{block}[{more}block_entity_data={{id:{data_of},{own}}}]");
        board(
            &mut game,
            &format!("item replace entity @a weapon.mainhand with {item}"),
        );
        put_on(&mut game, BlockPos::new(3, -61, 3));
        let [mut held, mut set] = [placed, POS].map(|pos| data(&game, pos));
        if block == "structure_block" {
            assert_eq!(held.str("author"), Some("alice"));
            held.remove("author");
            set.remove("author");
        }
        assert_eq!(held, set, "{item}");
    }
    // Without any, a jigsaw block is as it always starts out.
    for command in [
        "setblock 3 -60 3 air",
        "setblock 2 -60 2 air",
        "setblock 2 -60 2 jigsaw",
        "item replace entity @a weapon.mainhand with jigsaw",
    ] {
        board(&mut game, command);
    }
    put_on(&mut game, BlockPos::new(3, -61, 3));
    assert_eq!(data(&game, placed), data(&game, POS));
    game.shutdown();
}

#[test]
fn a_block_of_another_size_only_takes_the_size() {
    let (_dir, mut game, mut packets) = joined_game();
    near(&mut game);
    stand(&mut game, 2, GameMode::Creative);
    board(&mut game, "setblock 4 -60 4 gold_block");
    board(&mut game, "setblock 2 -60 2 structure_block");
    game.edit_structure_block(0, &edit(StructureAction::Save, StructureMode::Save, "shed"));
    settle(&mut game);
    // From the disk, then from memory.
    for forget in [true, false] {
        if forget {
            game.world.structures().reload();
        }
        board(&mut game, "setblock 4 -60 4 air");
        let mut load = edit(StructureAction::Load, StructureMode::Load, "shed");
        load.size = [0; 3];
        game.edit_structure_block(0, &load);
        settle(&mut game);
        assert!(told(&mut packets, "structure_block.load_prepare"));
        assert_eq!(game.world.structure_block(POS).unwrap().size, [2, 1, 2]);
        let at = BlockPos::new(4, -60, 4);
        assert_eq!(game.world.block(at), block::AIR);
        load.size = [2, 1, 2];
        game.edit_structure_block(0, &load);
        settle(&mut game);
        assert!(told(&mut packets, "structure_block.load_success"));
        assert_eq!(game.world.block(at), block::GOLD_BLOCK);
    }
    game.shutdown();
}

#[test]
fn a_block_edited_while_its_file_is_read_loads_nothing() {
    let (_dir, mut game, mut packets) = joined_game();
    near(&mut game);
    stand(&mut game, 2, GameMode::Creative);
    board(&mut game, "setblock 4 -60 4 gold_block");
    board(&mut game, "setblock 2 -60 2 structure_block");
    game.edit_structure_block(0, &edit(StructureAction::Save, StructureMode::Save, "shed"));
    settle(&mut game);
    board(&mut game, "setblock 4 -60 4 air");
    let load = edit(StructureAction::Load, StructureMode::Load, "shed");
    for (mode, name) in [
        (StructureMode::Load, "barn"),
        (StructureMode::Save, "shed"),
        (StructureMode::Load, "shed"),
    ] {
        game.world.structures().reload();
        game.edit_structure_block(0, &load);
        assert!(!game.later.is_empty(), "it has to be read first");
        game.edit_structure_block(0, &edit(StructureAction::Update, mode, name));
        settle(&mut game);
        let loads = (mode, name) == (StructureMode::Load, "shed");
        assert_eq!(told(&mut packets, "structure_block.load"), loads);
        let expected = if loads { block::GOLD_BLOCK } else { block::AIR };
        assert_eq!(game.world.block(BlockPos::new(4, -60, 4)), expected);
    }
    game.shutdown();
}

#[test]
fn a_save_that_has_no_room_to_wait_writes_nothing() {
    let (dir, mut game, mut packets) = joined_game();
    near(&mut game);
    stand(&mut game, 2, GameMode::Creative);
    board(&mut game, "setblock 2 -60 2 structure_block");
    for n in 0..16 {
        board(&mut game, &format!("place template missing_{n} 8 -60 8"));
    }
    let save = edit(StructureAction::Save, StructureMode::Save, "shed");
    game.edit_structure_block(0, &save);
    assert!(told(&mut packets, "Too many commands are waiting"));
    settle(&mut game);
    assert!(!told(&mut packets, "structure_block.save"));
    assert!(!dir.0.join("generated").exists());
    game.edit_structure_block(0, &save);
    settle(&mut game);
    assert!(told(&mut packets, "structure_block.save_success"));
    game.shutdown();
}

/// The chunk one lands in is loaded for it, whichever chunk the rest is in.
#[test]
fn a_structure_of_nothing_but_entities_places_them() {
    let (_dir, mut game, mut packets) = joined_game();
    near(&mut game);
    stand(&mut game, 2, GameMode::Creative);
    // A slime would count as one of the structure's.
    board(&mut game, "gamerule spawn_mobs false");
    board(&mut game, "fill 4 -60 4 5 -60 5 structure_void");
    board(&mut game, "summon marker 5.5 -59.5 4.5");
    board(&mut game, "setblock 2 -60 2 structure_block");
    let mut save = edit(StructureAction::Save, StructureMode::Save, "ghost");
    save.ignore_entities = false;
    game.edit_structure_block(0, &save);
    settle(&mut game);
    assert!(told(&mut packets, "structure_block.save_success"));
    board(&mut game, "kill @e[type=marker]");
    game.tick();

    let beyond = ChunkPos { x: 2, z: 0 };
    assert!(game.world.loaded(beyond).is_none());
    board(&mut game, "place template ghost 31 -60 4");
    settle(&mut game);
    entity_chunks::tests::load(&mut game, beyond);
    let slots = game.entities.all_slots();
    let ghosts: Vec<_> = slots.map(|slot| game.entities.identity(slot).2).collect();
    assert_eq!(ghosts, [[32.5, -59.5, 4.5]]);
    game.shutdown();
}

#[test]
fn a_structure_with_too_many_entities_says_so() {
    let (dir, mut game, mut packets) = joined_game();
    near(&mut game);
    stand(&mut game, 2, GameMode::Creative);
    let ints = |n: [i32; 3]| glowberry_nbt::Tag::list(n.map(glowberry_nbt::Tag::Int).to_vec());
    let entity = glowberry_nbt::Compound::new();
    let entities = vec![glowberry_nbt::Tag::compound(entity); 4097];
    let root = glowberry_nbt::Compound::new()
        .with("size", ints([2, 1, 2]))
        .with("entities", glowberry_nbt::Tag::list(entities));
    let bytes = glowberry_nbt::to_disk_bytes("", &glowberry_nbt::Tag::compound(root)).unwrap();
    let mut zip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    std::io::Write::write_all(&mut zip, &bytes).unwrap();
    let folder = dir.0.join("generated/minecraft/structure");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("herd.nbt"), zip.finish().unwrap()).unwrap();
    board(&mut game, "setblock 2 -60 2 structure_block");
    game.edit_structure_block(0, &edit(StructureAction::Load, StructureMode::Load, "herd"));
    settle(&mut game);
    assert!(told(&mut packets, "it has more than 4096 entities"));

    // Nor is one saved that couldn't be loaded again.
    for _ in 0..4097 {
        game.summon(
            "minecraft:marker",
            [4.5, -59.5, 4.5],
            glowberry_nbt::Compound::new(),
        )
        .unwrap();
    }
    let mut save = edit(StructureAction::Save, StructureMode::Save, "flock");
    save.ignore_entities = false;
    game.edit_structure_block(0, &save);
    settle(&mut game);
    assert!(told(&mut packets, "it has more than 4096 entities"));
    assert!(!folder.join("flock.nbt").exists());
    game.shutdown();
}

#[test]
fn corners_give_a_save_block_its_size() {
    let (_dir, mut game, mut packets) = joined_game();
    near(&mut game);
    stand(&mut game, 2, GameMode::Creative);
    let corner = |game: &mut Game, x: i32, y: i32, z: i32, name: &str| {
        let data = format!("{{mode:\"CORNER\",name:\"{name}\"}}");
        board(game, &format!("setblock {x} {y} {z} structure_block{data}"));
    };
    let mut detect = |game: &mut Game| {
        game.edit_structure_block(
            0,
            &edit(StructureAction::Detect, StructureMode::Save, "shed"),
        );
        let [found, failed] = {
            let bodies: Vec<_> = std::iter::from_fn(|| packets.try_recv().ok()).collect();
            [
                "structure_block.size_success",
                "structure_block.size_failure",
            ]
            .map(|key| {
                let mut bodies = bodies.iter();
                bodies.any(|body| body.windows(key.len()).any(|part| part == key.as_bytes()))
            })
        };
        assert_ne!(found, failed);
        let block = game.world.structure_block(POS).unwrap();
        found.then_some((block.offset, block.size))
    };
    board(&mut game, "setblock 2 -60 2 structure_block");
    assert_eq!(detect(&mut game), None);
    corner(&mut game, 9, -60, 9, "barn");
    assert_eq!(detect(&mut game), None);
    // One lies opposite the block itself.
    corner(&mut game, 7, -55, -4, "shed");
    assert_eq!(detect(&mut game), Some(([1, 1, -5], [4, 4, 5])));
    corner(&mut game, 5, -57, 8, "shed");
    assert_eq!(detect(&mut game), Some(([4, 4, -5], [1, 1, 11])));
    // Nothing fits between two in one plane.
    corner(&mut game, 7, -55, -4, "barn");
    corner(&mut game, 9, -57, 12, "shed");
    assert_eq!(detect(&mut game), None);
    game.shutdown();
}

#[test]
fn an_edited_jigsaw_block_grows_a_street() {
    let (_dir, mut game, _packets) = joined_game();
    for z in -5..=5 {
        for x in -5..=5 {
            entity_chunks::tests::load(&mut game, ChunkPos { x, z });
        }
    }
    board(&mut game, "setblock 2 -60 2 jigsaw[orientation=north_up]");
    let mut fill = SetJigsawBlock {
        pos: POS,
        name: "minecraft:street".into(),
        target: "minecraft:street".into(),
        pool: "minecraft:village/plains/streets".into(),
        final_state: "minecraft:dirt_path".into(),
        joint: "aligned".into(),
        selection_priority: 1,
        placement_priority: 2,
    };
    let ask = JigsawGenerate {
        pos: POS,
        levels: 1,
        keep_jigsaws: false,
    };
    let paths = |game: &Game| {
        let cells = (-40..=40).flat_map(|x| (-60..=2).map(move |z| (x, z)));
        let cells = cells.flat_map(|(x, z)| (-62..=-59).map(move |y| BlockPos::new(x, y, z)));
        let path = |at: &BlockPos| game.world.block(*at).block() == block::DIRT_PATH.block();
        cells.filter(path).count()
    };
    stand(&mut game, 1, GameMode::Creative);
    game.edit_jigsaw_block(0, fill.clone());
    game.generate_jigsaw(0, ask);
    settle(&mut game);
    assert_eq!(
        game.world.jigsaw(POS).unwrap().pool.as_ref(),
        "minecraft:empty"
    );
    assert_eq!(paths(&game), 0);

    stand(&mut game, 2, GameMode::Creative);
    game.edit_jigsaw_block(0, fill.clone());
    let kept = data(&game, POS);
    assert_eq!(kept.str("pool"), Some("minecraft:village/plains/streets"));
    assert_eq!(kept.str("final_state"), Some("minecraft:dirt_path"));
    assert_eq!(kept.int("placement_priority"), Some(2));
    game.generate_jigsaw(0, ask);
    settle(&mut game);
    assert!(paths(&game) > 8, "{} blocks of path", paths(&game));

    // Nothing in the pool has a connector of this name.
    board(&mut game, "fill -40 -62 -60 40 -62 2 stone");
    let before = paths(&game);
    fill.target = "minecraft:nothing".into();
    game.edit_jigsaw_block(0, fill);
    game.generate_jigsaw(0, ask);
    settle(&mut game);
    assert_eq!(paths(&game), before);
    game.shutdown();
}

#[test]
fn test_block_edits_require_a_builder_and_keep_the_input_latch() {
    use glowberry_data::property::{TEST_BLOCK_MODE, TestBlockAction};
    let (_dir, mut game, _packets) = joined_game();
    entity_chunks::tests::load(&mut game, ChunkPos::of_block(POS));
    board(&mut game, "setblock 2 -60 2 test_block[mode=accept]");
    board(&mut game, "setblock 2 -60 3 redstone_block");
    let edit = |game: &mut Game| {
        game.handle_packet(
            0,
            play::Serverbound::SetTestBlock {
                pos: POS,
                mode: TestBlockAction::Fail,
                message: "missed".into(),
            },
        );
    };
    for (level, mode) in [(1, GameMode::Creative), (2, GameMode::Survival)] {
        stand(&mut game, level, mode);
        edit(&mut game);
        assert_eq!(data(&game, POS).str("message"), Some(""));
    }
    stand(&mut game, 2, GameMode::Creative);
    edit(&mut game);
    assert_eq!(
        game.world.block(POS).get(TEST_BLOCK_MODE),
        Some(TestBlockAction::Fail)
    );
    assert_eq!(data(&game, POS).str("message"), Some("missed"));
    assert_eq!(data(&game, POS).bool("powered"), Some(true));
    board(&mut game, "setblock 2 -60 3 air");
    assert_eq!(data(&game, POS).bool("powered"), Some(false));
}

#[test]
fn a_start_test_block_gives_power_and_ignores_it() {
    use glowberry_data::property::LIT;
    let (_dir, mut game, _packets) = joined_game();
    entity_chunks::tests::load(&mut game, ChunkPos::of_block(POS));
    let lamp = BlockPos::new(3, -60, 2);
    for powered in [false, true] {
        // A lamp only looks for power when a neighbour changes, so it goes first.
        board(&mut game, "setblock 3 -60 2 redstone_lamp");
        let place =
            format!("setblock 2 -60 2 test_block[mode=start]{{mode:\"start\",powered:{powered}}}");
        board(&mut game, &place);
        assert_eq!(game.world.block(lamp).get(LIT), Some(powered));
        board(&mut game, "setblock 2 -60 3 redstone_block");
        assert_eq!(data(&game, POS).bool("powered"), Some(powered));
        board(&mut game, "fill 2 -60 2 3 -60 3 air");
    }
}

#[test]
fn debug_queries_check_permission_each_time_and_only_reply_to_known_entities() {
    use glowberry_protocol::Reader;
    use play::QueryTarget;
    let (_dir, mut game, mut packets) = joined_game();
    entity_chunks::tests::load(&mut game, ChunkPos::of_block(POS));
    board(
        &mut game,
        "setblock 2 -60 2 command_block{Command:'say secret'}",
    );
    let player = game.players[0].entity_id;
    let mut ask = |game: &mut Game, target| {
        game.handle_packet(
            0,
            play::Serverbound::TagQuery {
                transaction: 723,
                target,
            },
        );
        std::iter::from_fn(|| packets.try_recv().ok()).find_map(|body| {
            let mut r = Reader::new(&body);
            if r.varint().unwrap() != play::TagQuery::ID {
                return None;
            }
            assert_eq!(r.varint().unwrap(), 723);
            Some(
                glowberry_nbt::read_network_optional(
                    r.bytes(r.remaining()).unwrap(),
                    glowberry_nbt::Limits::network(),
                )
                .unwrap(),
            )
        })
    };
    stand(&mut game, 2, GameMode::Creative);
    let reply = ask(&mut game, QueryTarget::Block(POS)).flatten().unwrap();
    let tag = reply.as_compound().unwrap();
    assert_eq!(tag.str("Command"), Some("say secret"));
    assert!(!tag.contains("id") && !tag.contains("x"));
    assert_eq!(
        ask(&mut game, QueryTarget::Block(POS.offset([0, 1, 0]))),
        Some(None)
    );
    assert!(
        ask(&mut game, QueryTarget::Entity(player))
            .flatten()
            .is_some()
    );
    assert!(ask(&mut game, QueryTarget::Entity(i32::MAX)).is_none());
    for (level, mode) in [(2, GameMode::Survival), (1, GameMode::Creative)] {
        stand(&mut game, level, mode);
        assert!(ask(&mut game, QueryTarget::Block(POS)).is_none());
        assert!(ask(&mut game, QueryTarget::Entity(player)).is_none());
    }
}

fn instance_packet(action: u8, size: [i32; 3], turn: u8) -> play::Serverbound {
    use glowberry_data::packets::play::serverbound;
    use glowberry_protocol::WriteExt;
    let mut body = Vec::new();
    body.put_varint(serverbound::TEST_INSTANCE_BLOCK_ACTION);
    body.extend(POS.packed().to_be_bytes());
    body.extend([action, 1, 11]);
    body.extend(b"always_pass");
    for side in size {
        body.put_varint(side);
    }
    body.extend([turn, 1, 0, 0]);
    play::Serverbound::decode(&body).unwrap()
}

#[test]
fn instance_edits_and_waiting_resets_require_a_builder() {
    let (dir, mut game, mut packets) = joined_game();
    near(&mut game);
    board(&mut game, "setblock 2 -60 2 test_instance_block");
    for (level, mode) in [(1, GameMode::Creative), (2, GameMode::Survival)] {
        stand(&mut game, level, mode);
        game.handle_packet(0, instance_packet(2, [2, 3, 4], 1));
        game.handle_packet(0, instance_packet(1, [2, 3, 4], 1));
        assert!(game.later.is_empty());
        assert!(!told(&mut packets, "test_instance.description"));
        assert_eq!(game.world.instance(POS).unwrap().test, None);
    }
    stand(&mut game, 2, GameMode::Creative);
    for size in [[-1, 1, 1], [i32::MAX; 3], [256, 1, 1], [49, 48, 48]] {
        game.handle_packet(0, instance_packet(4, size, 0));
        assert!(game.later.is_empty());
        assert_eq!(game.world.instance(POS).unwrap().test, None);
    }
    board(&mut game, "setblock 2 -59 3 gold_block");
    game.handle_packet(0, instance_packet(3, [2, 3, 4], 1));
    assert!(!game.later.is_empty());
    stand(&mut game, 2, GameMode::Survival);
    settle(&mut game);
    assert_eq!(game.world.block(POS.offset([0, 1, 1])), block::GOLD_BLOCK);
    assert!(!told(&mut packets, "reset_success"));

    // The vanilla editor saves the pack probe's wide, shallow template.
    stand(&mut game, 2, GameMode::Creative);
    game.handle_packet(0, instance_packet(4, [49, 1, 1], 0));
    settle(&mut game);
    assert_eq!(game.world.instance(POS).unwrap().size, [49, 1, 1]);
    assert!(
        dir.0
            .join("generated/minecraft/structure/empty.nbt")
            .is_file()
    );
}

#[test]
fn instance_save_and_reset_use_the_registered_structure_and_turned_box() {
    let (dir, mut game, mut packets) = joined_game();
    near(&mut game);
    stand(&mut game, 2, GameMode::Creative);
    board(&mut game, "setblock 2 -60 2 test_instance_block");
    board(&mut game, "setblock 2 -59 3 gold_block");
    board(&mut game, "setblock 3 -59 6 diamond_block");
    game.handle_packet(0, instance_packet(4, [2, 3, 4], 0));
    settle(&mut game);
    assert!(
        dir.0
            .join("generated/minecraft/structure/empty.nbt")
            .is_file()
    );
    game.world.structures().reload();
    board(&mut game, "setblock 2 -59 3 air");
    board(&mut game, "setblock 5 -59 4 emerald_block");
    game.handle_packet(0, instance_packet(3, [2, 3, 4], 1));
    settle(&mut game);
    assert!(told(&mut packets, "test_instance_block.reset_success"));
    assert_eq!(game.world.block(POS.offset([3, 1, 1])), block::GOLD_BLOCK);
    assert_eq!(
        game.world.block(POS.offset([0, 1, 2])),
        block::DIAMOND_BLOCK
    );
    assert_eq!(game.world.block(POS.offset([3, 1, 2])), block::AIR);
    assert_eq!(
        game.world.block(POS.offset([1, 1, 4])),
        block::DIAMOND_BLOCK
    );
    game.shutdown();
    let mut game = open_game(&dir.0);
    near(&mut game);
    let nbt = data(&game, POS);
    let instance = nbt.compound("data").unwrap();
    assert_eq!(instance.str("test"), Some("minecraft:always_pass"));
    assert_eq!(instance.str("rotation"), Some("clockwise_90"));
    assert_eq!(instance.int_array("size"), Some([2, 3, 4].as_slice()));
    assert_eq!(instance.bool("ignore_entities"), Some(true));
    game.shutdown();
}

#[test]
fn instance_errors_keep_translations_but_never_forward_commands() {
    let (_dir, mut game, _packets) = joined_game();
    entity_chunks::tests::load(&mut game, ChunkPos::of_block(POS));
    for (message, visible) in [
        (r#"{translate:"test.error.tick",with:["probe",1]}"#, true),
        (
            r#"{text:"bad",click_event:{action:"run_command",command:"/say secret"}}"#,
            false,
        ),
    ] {
        board(&mut game, "setblock 2 -60 2 air");
        board(
            &mut game,
            &format!(
                r#"setblock 2 -60 2 test_instance_block{{data:{{size:[I;3,1,1],rotation:"none",ignore_entities:0b,status:"finished",error_message:{message}}}}}"#
            ),
        );
        let entity = &game.world.block_entity(POS).unwrap().data;
        let saved = entity.save_nbt(POS, 0);
        assert!(saved.compound("data").unwrap().contains("error_message"));
        let (_, update) = entity.power_update().unwrap();
        let sent = update.as_compound().unwrap().compound("data").unwrap();
        assert_eq!(sent.contains("error_message"), visible);
    }
}

#[test]
fn instance_half_turn_and_unknown_fields_survive_a_save() {
    use crate::block_entity::{BlockEntityData, structure::INSTANCE};
    use glowberry_nbt::{Compound, Tag};
    use glowberry_structures::transform::Rotation;

    let fields = Compound::new()
        .with("test", "minecraft:always_pass")
        .with("size", Tag::int_array([3, 2, 1]))
        .with("rotation", "180")
        .with("ignore_entities", true)
        .with("status", "finished")
        .with("future", 42);
    let tag = Compound::new()
        .with("id", INSTANCE)
        .with("custom", "kept")
        .with("data", fields);
    let entity = BlockEntityData::from_nbt(Box::new(tag));
    let BlockEntityData::Instance(block) = &entity else {
        panic!()
    };
    assert_eq!(block.rotation, Rotation::Half);
    let saved = entity.save_nbt(POS, 0);
    assert_eq!(saved.str("custom"), Some("kept"));
    let fields = saved.compound("data").unwrap();
    assert_eq!(fields.int("future"), Some(42));
    assert_eq!(fields.str("test"), Some("minecraft:always_pass"));
    assert_eq!(fields.str("rotation"), Some("180"));
    let (_, packet) = entity.power_update().unwrap();
    let update = packet.as_compound().unwrap();
    assert!(!update.contains("custom"));
    let fields = update.compound("data").unwrap();
    assert!(!fields.contains("future"));
    assert_eq!(fields.str("rotation"), Some("180"));
}

#[test]
fn instance_reset_loads_the_chunk_across_the_turned_edge() {
    let (_dir, mut game, mut packets) = joined_game();
    near(&mut game);
    stand(&mut game, 2, GameMode::Creative);
    board(&mut game, "setblock 0 -60 2 test_instance_block");
    board(&mut game, "summon armor_stand 0.0 -59 3.5 {NoGravity:1b}");
    // The last block is at 47, but a point on the near face turns to 48.
    for action in [4, 3] {
        let play::Serverbound::TestInstance(mut edit) = instance_packet(action, [48, 2, 1], 2)
        else {
            unreachable!()
        };
        edit.pos.x = 0;
        edit.ignore_entities = false;
        game.handle_packet(0, play::Serverbound::TestInstance(edit));
        settle(&mut game);
        game.world.structures().reload();
    }
    assert!(told(&mut packets, "test_instance_block.reset_success"));
    entity_chunks::tests::load(&mut game, ChunkPos { x: 3, z: 0 });
    let stands = game
        .entities
        .stand_slots()
        .map(|slot| game.entities.stand(slot).pos);
    assert!(stands.eq([[48., -59., 3.5]]));
    game.shutdown();
}

#[test]
fn instance_reset_refuses_outlying_blocks_before_clearing() {
    use glowberry_structures::saved::Capture;
    let (_dir, mut game, mut packets) = joined_game();
    near(&mut game);
    stand(&mut game, 2, GameMode::Creative);
    board(&mut game, "setblock 2 -60 2 test_instance_block");
    board(&mut game, "setblock 2 -59 3 gold_block");
    let mut model = Capture::new([1; 3]);
    model.block([1, 0, 0], block::STONE, true, None);
    game.world
        .structures()
        .remember("minecraft:empty", model.finish(), "");
    game.handle_packet(0, instance_packet(3, [1; 3], 0));
    settle(&mut game);
    assert!(told(
        &mut packets,
        "test_instance_block.error.no_test_structure"
    ));
    assert_eq!(game.world.block(POS.offset([0, 1, 1])), block::GOLD_BLOCK);
    assert_eq!(game.world.block(POS.offset([1, 1, 1])), block::AIR);
    game.shutdown();
}
