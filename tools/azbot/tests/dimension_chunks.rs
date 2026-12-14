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
