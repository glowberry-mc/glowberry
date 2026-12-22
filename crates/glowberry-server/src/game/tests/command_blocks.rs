use super::*;
use glowberry_data::block;
use glowberry_protocol::packets::block::{BlockHit, CommandMode, SetCommandBlock};

const POS: BlockPos = BlockPos::new(2, -60, 2);
const SECRET: &str = "say the hidden word";

fn board(game: &mut Game, command: &str) {
    commands::console(game, command);
}

fn rank(game: &Game, level: u8) {
    let mut admin = game.shared.admin.write().unwrap();
    let uuid = game.players[0].uuid;
    admin.deop(uuid);
    admin.grant(uuid, "alice".into(), level);
}

fn edit(command: &str) -> play::Serverbound {
    play::Serverbound::SetCommandBlock(SetCommandBlock {
        pos: POS,
        command: command.into(),
        mode: CommandMode::Impulse,
        track_output: true,
        conditional: false,
        always_active: false,
    })
}

/// Whether anything sent to a player has the command in it.
fn told(packets: &mut OutboundReceiver) -> bool {
    std::iter::from_fn(|| packets.try_recv().ok())
        .filter(|body| {
            body.windows(SECRET.len())
                .any(|part| part == SECRET.as_bytes())
        })
        .count()
        > 0
}

/// Every way a player has to a command, for each who may not have it.
#[test]
fn only_operators_in_creative_reach_a_command() {
    let (_dir, mut game, mut packets) = joined_game();
    for z in -1..=1 {
        for x in -1..=1 {
            entity_chunks::tests::load(&mut game, ChunkPos { x, z });
        }
    }
    board(&mut game, "gamerule spawn_mobs false");
    for (level, mode, allowed) in [
        (0, GameMode::Creative, false),
        (1, GameMode::Creative, false),
        (2, GameMode::Survival, false),
        (2, GameMode::Creative, true),
    ] {
        let case = format!("level {level} in {mode:?}");
        board(&mut game, "setblock 2 -60 2 air");
        board(
            &mut game,
            &format!("setblock 2 -60 2 command_block{{Command:\"{SECRET}\"}}"),
        );
        board(&mut game, "kill @e[type=command_block_minecart]");
        board(
            &mut game,
            &format!("summon command_block_minecart 3.5 -60 3.5 {{Command:\"{SECRET}\"}}"),
        );
        rank(&game, level);
        let player = &mut game.players[0];
        player.position = [2.5, -60., 0.5];
        player.awaiting_teleport = None;
        player.game_mode = mode;
        player
            .inventory
            .set_creative_mode(mode == GameMode::Creative);
        player.tracking.clear();
        player.view.radius = 4;
        player.chunks.sent.insert(ChunkPos { x: 0, z: 0 });
        let cart = {
            let mut slots = game.entities.all_slots();
            slots.find(|slot| slot.pool() == crate::entity::CARTS)
        }
        .unwrap();
        let entity = game.entities.identity(cart).0;
        while packets.try_recv().is_ok() {}

        game.sync_entities();
        assert_eq!(told(&mut packets), level >= 2, "{case} meets a cart");
        game.use_item_on(
            0,
            UseItemOn {
                hand: Hand::Main,
                sequence: 1,
                hit: BlockHit {
                    pos: POS,
                    face: Direction::Up,
                    cursor: [0.5, 1., 0.5],
                    inside: false,
                    world_border: false,
                },
            },
        );
        assert_eq!(told(&mut packets), allowed, "{case} clicks");
        if mode == GameMode::Creative {
            game.players[0].inventory.take_all();
            game.handle_packet(
                0,
                play::Serverbound::PickItemFromBlock(PickItemFromBlock {
                    pos: POS,
                    include_data: true,
                }),
            );
            assert_eq!(told(&mut packets), allowed, "{case} copies the block");
        }
        game.handle_packet(0, edit("say mine"));
        game.handle_packet(
            0,
            play::Serverbound::SetCommandMinecart {
                entity,
                command: "say mine".into(),
                track_output: true,
            },
        );
        let expected = if allowed { "say mine" } else { SECRET };
        assert_eq!(
            &*game.world.command_block(POS).unwrap().orders.command,
            expected,
            "{case} edits the block"
        );
        let cart = game.entities.by_id(entity).unwrap();
        let data = game.entities.cart(cart).data().unwrap();
        assert_eq!(data.str("Command"), Some(expected), "{case} edits the cart");

        let broke = game.destroy_block(0, POS);
        assert_eq!(broke, allowed, "{case} breaks it");
    }
    game.shutdown();
}

/// An item's data reaches the block or cart only from an operator's hand.
#[test]
fn a_crafted_item_carries_no_command_for_others() {
    let (_dir, mut game, _packets) = joined_game();
    for z in -1..=1 {
        for x in -1..=1 {
            entity_chunks::tests::load(&mut game, ChunkPos { x, z });
        }
    }
    board(&mut game, "setblock 2 -61 2 stone");
    board(&mut game, "setblock 2 -60 2 rail");
    board(
        &mut game,
        "give alice minecart[entity_data={id:\"command_block_minecart\",Command:\"say\"}]",
    );
    assert!(!game.players[0].inventory.main_hand().is_empty());
    for (level, kind) in [
        (1, crate::entity::cart::Kind::Rideable),
        (2, crate::entity::cart::Kind::Command),
    ] {
        rank(&game, level);
        game.players[0].game_mode = GameMode::Creative;
        game.entities.remove_where(|_, _| true);
        assert!(game.place_cart(0, POS, Hand::Main));
        let slot = game.entities.all_slots().next().unwrap();
        let cart = game.entities.cart(slot);
        assert_eq!(cart.kind, kind);
        let command = cart.data().and_then(|data| data.str("Command"));
        assert_eq!(command, (level == 2).then_some("say"));
    }
    game.shutdown();
}

/// The rest of a chain waits for a command that has to load chunks.
#[test]
fn a_chain_waits_for_its_command() {
    let (_dir, mut game, _packets) = joined_game();
    for z in -1..=1 {
        for x in -1..=1 {
            entity_chunks::tests::load(&mut game, ChunkPos { x, z });
        }
    }
    for command in [
        "summon pig 8 -60 8 {NoAI:1b}",
        "setblock 2 -60 2 command_block[facing=east]{Command:\"spreadplayers 9000 9000 0 50 false @e[type=pig]\",auto:1b}",
        "setblock 3 -60 2 chain_command_block[facing=east,conditional=true]{Command:\"setblock ~ ~2 ~ stone\",auto:1b}",
    ] {
        board(&mut game, command);
    }
    let above = BlockPos::new(3, -58, 2);
    game.world.tick();
    game.run_scheduled_ticks();
    assert_eq!(game.posts.len(), 1);
    assert_eq!(game.world.block(above), block::AIR);
    let started = game.world.game_time();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while !game.posts.is_empty() {
        assert!(std::time::Instant::now() < deadline, "the chain hangs");
        game.tick();
    }
    assert_eq!(game.world.block(above), block::STONE);
    let head = &game.world.command_block(POS).unwrap().orders;
    assert_eq!((head.successes, head.last_run), (1, Some(started)));
    assert!(head.output.is_some());
    game.shutdown();
}

/// A chain that runs off the loaded chunks brings each next one in.
#[test]
fn a_chain_loads_the_chunks_it_reaches() {
    let (_dir, mut game, _packets) = joined_game();
    board(&mut game, "scoreboard objectives add n dummy");
    board(&mut game, "forceload add 992 0 1055 0");
    let run = |game: &mut Game, done: &dyn Fn(&Game) -> bool| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !done(game) {
            assert!(std::time::Instant::now() < deadline, "it hangs");
            game.tick();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    };
    let far = ChunkPos::of_block(BlockPos::new(1050, -60, 2));
    run(&mut game, &|game| game.world.loaded(far).is_some());
    for command in [
        "fill 1000 -60 2 1050 -60 2 chain_command_block[facing=east]{Command:\"scoreboard players add z n 1\",auto:1b}",
        "setblock 999 -60 2 command_block[facing=east]{Command:\"scoreboard players add x n 1\"}",
        "forceload remove all",
        "forceload add 999 2",
    ] {
        board(&mut game, command);
    }
    run(&mut game, &|game| game.world.loaded(far).is_none());
    board(&mut game, "data merge block 999 -60 2 {auto:1b}");
    // How long the far chunk takes to come back is the disk's business.
    run(&mut game, &|game| {
        game.world
            .command_block(BlockPos::new(1050, -60, 2))
            .is_some_and(|last| last.orders.successes == 1)
    });
    assert!(game.posts.is_empty());
    game.shutdown();
}
