use super::*;

fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

fn receive(game: &mut Game, id: i32, hex: &str) {
    let mut packet = BytesMut::new();
    packet.put_varint(id);
    packet.extend_from_slice(&bytes(hex));
    game.handle_packet(0, play::Serverbound::decode(&packet).unwrap());
}

fn check_stack(actual: &ItemStack, wire: &str, snbt: &str) {
    let mut encoded = Vec::new();
    actual.encode_optional(&mut encoded, StackCodec::Trusted);
    let expected = commands::probe_tag(snbt);
    let saved = |stack: &ItemStack| stack.to_nbt(|ty| panic!("lost {}", ty.name())).unwrap();
    assert_eq!(saved(actual), expected);
    let loaded = ItemStack::from_nbt(&expected).unwrap();
    assert!(loaded.patch().unwrap().kept().is_empty());
    assert_eq!(saved(&loaded), expected);
    // Network compounds can have different key orders.
    for data in [encoded, bytes(wire)] {
        let mut reader = Reader::new(&data);
        let item = ItemStack::decode_optional(&mut reader, StackCodec::Trusted).unwrap();
        assert_eq!(reader.remaining(), 0);
        assert_eq!(saved(&item), expected);
    }
}

fn accepts(field: &str, n: usize) -> bool {
    let mut packet = BytesMut::new();
    if field == "line" {
        packet.put_varint(serverbound::SIGN_UPDATE);
        packet.extend_from_slice(&[0; 8]);
        packet.put_string(&"a".repeat(n));
        packet.extend_from_slice(&[0; 4]);
    } else {
        packet.put_varint(serverbound::EDIT_BOOK);
        packet.put_varint(0);
        let pages = if field == "pages" { n } else { 1 };
        packet.put_varint(pages as i32);
        for _ in 0..pages {
            packet.put_string(&"a".repeat(if field == "page_length" { n } else { 1 }));
        }
        packet.put_varint(i32::from(field == "title"));
        if field == "title" {
            packet.put_string(&"a".repeat(n));
        }
    }
    play::Serverbound::decode(&packet).is_ok()
}

#[test]
fn writing_matches_vanilla() {
    let Some(file) = std::env::var_os("GLOWBERRY_WRITING_PROBE") else {
        return;
    };
    let recording = std::fs::read_to_string(file).unwrap();
    let rows = |kind: &str| {
        recording
            .lines()
            .filter_map(|line| {
                let (name, row) = line.split_once('\t')?;
                (name == kind).then(|| row.split('\t').collect::<Vec<_>>())
            })
            .collect::<Vec<_>>()
    };
    let loads = rows("load");
    assert_eq!(loads.len(), 4);
    for row in loads {
        let (dir, mut game, _) = readers();
        let data = commands::probe_tag(row[1]);
        if data.str("id") == Some("minecraft:lectern") {
            game.world
                .set_block(POS, block::LECTERN.with_str("has_book", "true").unwrap());
        }
        game.world
            .set_block_entity(POS, BlockEntityData::from_nbt(Box::new(data)));
        game.world.shutdown();
        let mut game = open_game(&dir.0);
        let _reader = match row[0] {
            "empty" => None,
            "online" => Some(join_reader(&mut game, 2, "Reader")),
            stage => panic!("unexpected load stage {stage}"),
        };
        entity_chunks::tests::load(&mut game, ChunkPos::of_block(POS));
        assert_eq!(unsaved(&game), row[3].parse::<bool>().unwrap(), "{row:?}");
        game.tick_dimension();
        assert_eq!(round_trip(&game), commands::probe_tag(row[2]), "{row:?}");
    }

    let (dir, mut game, [mut packets, mut reader]) = readers();
    for (i, front) in [false, true].into_iter().enumerate() {
        game.open_sign(0, POS, front);
        let mut expected = BytesMut::new();
        expected.put_varint(play::OpenSignEditor::ID);
        expected.extend_from_slice(&bytes(rows("editor")[i][0]));
        assert!(std::iter::from_fn(|| packets.try_recv().ok()).any(|packet| packet == expected));
        receive(&mut game, serverbound::SIGN_UPDATE, rows("update")[i][0]);
        assert_eq!(round_trip(&game), commands::probe_tag(rows("sign")[i][0]));
        assert_eq!(
            sign(&game).update(),
            Tag::compound(commands::probe_tag(rows("view")[i][0]))
        );
    }

    game.open_sign(0, POS, true);
    receive(&mut game, serverbound::SIGN_UPDATE, rows("update")[1][0]);
    assert_eq!(round_trip(&game), commands::probe_tag(rows("noop")[0][0]));

    for row in rows("orientation") {
        game.world
            .set_block(POS, block::OAK_SIGN.with_str("rotation", row[0]).unwrap());
        game.players[0].position = [
            0.5 + row[1].parse::<f64>().unwrap(),
            140.0,
            0.5 + row[2].parse::<f64>().unwrap(),
        ];
        game.use_sign(0, POS, Hand::Main);
        let (_, front) = game.world.sign_editors.remove(&POS).unwrap();
        assert_eq!(front, row[3] == "FRONT", "{row:?}");
    }
    game.world
        .set_block(POS, block::OAK_SIGN.with_str("rotation", "0").unwrap());
    game.players[0].position[0] = 0.5;
    for row in rows("limit") {
        assert_eq!(
            accepts(row[0], row[1].parse().unwrap()),
            row[2] == "true",
            "{row:?}"
        );
    }
    for row in rows("distance") {
        game.players[0].position[2] = 0.5 + row[0].parse::<f64>().unwrap();
        game.open_sign(0, POS, true);
        assert_eq!(
            game.world.sign_editors.remove(&POS).is_none(),
            row[1] == "true",
            "{row:?}"
        );
    }
    game.players[0].position[2] = 2.5;
    for row in rows("treat") {
        game.players[0]
            .inventory
            .set_slot(HOTBAR.start, stack(row[0]));
        game.use_sign(0, POS, Hand::Main);
        assert_eq!(
            game.players[0].inventory.main_hand().count().to_string(),
            row[1]
        );
        assert_eq!(round_trip(&game), commands::probe_tag(row[2]));
    }
    submit(&mut game, 0, true, "changed");
    assert_eq!(round_trip(&game), commands::probe_tag(rows("noop")[1][0]));

    while packets.try_recv().is_ok() {}
    place_on_wall(&mut game);
    let mut editor = BytesMut::new();
    editor.put_varint(play::OpenSignEditor::ID);
    editor.extend_from_slice(&bytes(rows("editor")[2][0]));
    assert!(std::iter::from_fn(|| packets.try_recv().ok()).any(|packet| packet == editor));
    game.world.set_block(BlockPos::new(0, 139, 0), block::STONE);
    game.players[0]
        .inventory
        .set_slot(HOTBAR.start, stack("writable_book"));
    for (i, label) in ["draft", "signed"].into_iter().enumerate() {
        receive(&mut game, serverbound::EDIT_BOOK, rows("edit")[i][0]);
        let sample = &rows(label)[0];
        check_stack(game.players[0].inventory.main_hand(), sample[0], sample[1]);
    }
    let signed = game.players[0].inventory.main_hand().clone();
    let custom = ItemStack::from_nbt(&commands::probe_tag(rows("before")[0][1])).unwrap();
    for (i, (label, level)) in [
        ("opened", 0),
        ("after", 0),
        ("op1", 1),
        ("op2", 2),
        ("op4", 4),
    ]
    .into_iter()
    .enumerate()
    {
        let index = usize::from(level > 0);
        let player = &mut game.players[index];
        if i > 0 {
            player.inventory.set_slot(HOTBAR.start, custom.clone());
        }
        if level > 0 {
            reader_level(&dir, &game, level);
        }
        game.open_book(index, HOTBAR.start, Hand::Main);
        let mut expected = BytesMut::new();
        expected.put_varint(play::OpenBook::ID);
        expected.extend_from_slice(&bytes(rows("open")[i][0]));
        let queue = if index == 0 {
            &mut packets
        } else {
            &mut reader
        };
        assert!(std::iter::from_fn(|| queue.try_recv().ok()).any(|packet| packet == expected));
        let sample = &rows(label)[0];
        check_stack(
            game.players[index].inventory.main_hand(),
            sample[0],
            sample[1],
        );
    }
    game.shared
        .admin
        .write()
        .unwrap()
        .op(game.players[0].uuid, "Author".into());
    game.world.set_block(POS, block::LECTERN);
    game.players[0].inventory.set_slot(HOTBAR.start, custom);
    game.put_book(0, POS, Hand::Main);
    let desk = game.world.block_entity(POS).unwrap().lectern().unwrap();
    let sample = &rows("on_desk")[0];
    check_stack(&desk.book, sample[0], sample[1]);
    commands::execute(
        &mut game,
        0,
        "setblock 0 140 0 birch_sign{allow_op_features:1b,front_text:{messages:[{selector:'@p'},'','','']}}",
    );
    assert_eq!(
        round_trip(&game),
        commands::probe_tag(rows("resolved")[0][0])
    );
    assert_eq!(
        sign(&game).update(),
        Tag::compound(commands::probe_tag(rows("visible")[0][0]))
    );

    let target = BlockPos::new(4, 140, 0);
    game.world.set_block(target, block::CHEST);
    game.world.set_block_entity(
        target,
        BlockEntityData::from_nbt(Box::new(Compound::new().with("id", "minecraft:chest"))),
    );
    let sample = ItemStack::from_nbt(&commands::probe_tag(rows("sample")[0][1])).unwrap();
    for (kind, held) in [("nbt", signed.clone()), ("custom", sample)] {
        game.players[0].inventory.set_slot(HOTBAR.start, held);
        for data in rows(kind) {
            commands::execute(
                &mut game,
                0,
                &format!("setblock 0 140 0 oak_sign{}", data[0]),
            );
            assert_eq!(
                round_trip(&game),
                commands::probe_tag(data[1]),
                "{}",
                data[0]
            );
        }
    }
    game.players[0]
        .inventory
        .set_slot(HOTBAR.start, ItemStack::EMPTY);
    for row in rows("command") {
        game.world.set_block(target, block::AIR);
        let command = format!(
            "setblock 0 140 0 birch_sign[rotation=0]{{allow_op_features:{},is_waxed:{},front_text:{{messages:[{{text:'x',click_event:{{action:'run_command',command:'/setblock 4 140 0 stone'}}}},'','','']}}}}",
            row[0], row[1]
        );
        commands::execute(&mut game, 0, &command);
        if row[1] == "false" {
            let dye = rows("dye")
                .into_iter()
                .find(|data| data[0] == row[0])
                .unwrap();
            game.players[0]
                .inventory
                .set_slot(HOTBAR.start, stack("red_dye"));
            game.use_sign(0, POS, Hand::Main);
            assert_eq!(
                game.players[0].inventory.main_hand().count().to_string(),
                dye[1]
            );
            assert_eq!(
                game.world.block(target) == block::STONE,
                dye[2] == "Block{minecraft:stone}"
            );
            assert_eq!(round_trip(&game), commands::probe_tag(dye[3]));
            game.world.set_block(target, block::AIR);
        }
        game.use_sign(0, POS, Hand::Main);
        assert_eq!(
            game.world.block(target) == block::STONE,
            row[2] == "Block{minecraft:stone}"
        );
    }
    let mut original = signed.clone();
    for sample in rows("copy").into_iter().chain(std::iter::once(vec![])) {
        let mut grid = [
            original,
            stack("writable_book"),
            stack("writable_book"),
            ItemStack::EMPTY,
        ];
        let result = crafting::evaluate_grid(2, 2, &grid, game.players[0].inventory.recipe_book());
        if sample.is_empty() {
            assert!(result.is_empty());
            break;
        }
        check_stack(&result, sample[0], sample[1]);
        crafting::consume_grid(
            &mut grid,
            game.players[0].inventory.recipe_book_mut(),
            &mut |_| panic!("unexpected remainder"),
        );
        assert!(grid[1..].iter().all(ItemStack::is_empty));
        assert_eq!(grid[0].count(), 1);
        original = result.with_count(1);
    }
    open_desk(&mut game, signed);
    for row in rows("read") {
        button(&mut game, 0, row[0].parse().unwrap());
        assert_eq!(round_trip(&game), commands::probe_tag(row[3]));
        let desk = game.world.block_entity(POS).unwrap().lectern().unwrap();
        if !desk.book.is_empty() {
            assert_eq!(desk.output().to_string(), row[2]);
            let page = row[1].parse().unwrap();
            check_readers(&mut game, page);
        }
    }
    for (name, queue) in [("Author", &mut packets), ("Reader", &mut reader)] {
        let pages = std::iter::from_fn(|| queue.try_recv().ok())
            .filter_map(|body| {
                let mut wire = Reader::new(&body);
                if wire.varint().unwrap()
                    != glowberry_protocol::packets::inventory::ContainerSetData::ID
                {
                    return None;
                }
                let _container = wire.varint().unwrap();
                assert_eq!(wire.u16().unwrap(), 0);
                Some(wire.u16().unwrap())
            })
            .collect::<Vec<_>>();
        assert_eq!(
            pages,
            rows("page")
                .iter()
                .filter(|row| row[0] == name)
                .map(|row| row[1].parse::<u16>().unwrap())
                .collect::<Vec<_>>(),
            "{name}"
        );
    }
}
