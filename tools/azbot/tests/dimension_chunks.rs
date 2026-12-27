use azalea::{
    BlockPos, Identifier,
    core::position::ChunkPos,
    protocol::packets::{ConnectionProtocol, game::ClientboundBlockUpdate},
    registry::{builtin::BlockKind, data::DimensionKind},
    test_utils::prelude::*,
};

#[test]
fn chunks_either_side_of_a_respawn_use_their_own_dimension() {
    let _log = init();
    let mut client = Simulation::new(ConnectionProtocol::Game);
    client.receive_packet(make_basic_login_packet(
        DimensionKind::TheNether,
        Identifier::new("the_nether"),
    ));
    client.tick();

    let old = ChunkPos::new(0, 0);
    let pos = BlockPos::new(16, 64, 0);
    let shared = ChunkPos::from(pos);
    for (dimension, name, from, to) in [
        (DimensionKind::Overworld, "overworld", 256, 384),
        (DimensionKind::TheNether, "the_nether", 384, 256),
    ] {
        // One client update can span the last batch, the respawn and the next batch.
        client.receive_packet(make_basic_empty_chunk(old, from / 16));
        client.receive_packet(make_basic_empty_chunk(shared, from / 16));
        client.receive_packet(ClientboundBlockUpdate {
            pos,
            block_state: BlockKind::Stone.into(),
        });
        client.receive_packet(make_basic_respawn_packet(dimension, Identifier::new(name)));
        client.receive_packet(make_basic_empty_chunk(shared, to / 16));
        client.tick();

        assert!(client.chunk(old).is_none());
        assert_eq!(client.chunk(shared).unwrap().read().sections.len(), to / 16);
        assert_eq!(client.get_block_state(pos), Some(BlockKind::Air.into()));
    }
}

#[test]
fn a_teleport_waits_for_terrain_before_falling() {
    use azalea::{
        Vec3,
        entity::{HasClientLoaded, Position},
        protocol::{
            common::movements::{PositionMoveRotation, RelativeMovements},
            packets::game::ClientboundPlayerPosition,
        },
    };

    let _log = init();
    let mut client = Simulation::new(ConnectionProtocol::Game);
    client.receive_packet(default_login_packet());
    client.tick();
    let teleport = |id, x| ClientboundPlayerPosition {
        id,
        change: PositionMoveRotation {
            pos: Vec3::new(x, 65., 0.5),
            delta: Vec3::ZERO,
            look_direction: Default::default(),
        },
        relative: RelativeMovements::all_absolute(),
    };
    client.receive_packet(make_basic_empty_chunk(ChunkPos::new(0, 0), 24));
    client.receive_packet(teleport(1, 0.5));
    client.tick();
    assert!(client.has_component::<HasClientLoaded>());

    client.receive_packet(teleport(2, 32.5));
    for _ in 0..10 {
        client.tick();
    }
    assert_eq!(client.component::<Position>().y, 65.);

    client.receive_packet(make_basic_empty_chunk(ChunkPos::new(2, 0), 24));
    client.receive_packet(ClientboundBlockUpdate {
        pos: BlockPos::new(32, 63, 0),
        block_state: BlockKind::Stone.into(),
    });
    for _ in 0..10 {
        client.tick();
    }
    assert_eq!(client.component::<Position>().y, 64.);
}
