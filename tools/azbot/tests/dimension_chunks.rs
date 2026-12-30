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

#[test]
fn initial_config_packets_are_sent_before_finishing_configuration() {
    use std::sync::{Arc, Mutex};

    use azalea::{
        InConfigState, LocalPlayerBundle,
        auth::game_profile::GameProfile,
        connection::RawConnection,
        ecs::prelude::*,
        entity::metadata::PlayerMetadataBundle,
        local_player::WorldHolder,
        packet::{config::SendConfigPacketEvent, login::InLoginState},
        protocol::packets::{
            config::{
                ClientboundFinishConfiguration, ClientboundSelectKnownPacks,
                ServerboundConfigPacket,
            },
            login::{ClientboundLoginFinished, c_apply_options::ConnectionOptions},
        },
    };

    let _log = init();
    let mut client = Simulation::new(ConnectionProtocol::Configuration);
    let entity = client.entity;
    let world = client.world();

    let sent = Arc::new(Mutex::new(Vec::<(bool, ServerboundConfigPacket)>::new()));
    let recorded = sent.clone();
    client.app.add_observer(
        move |event: On<SendConfigPacketEvent>, in_config: Query<Option<&InConfigState>>| {
            if event.sent_by == entity {
                let active = in_config.get(entity).ok().flatten().is_some();
                recorded
                    .lock()
                    .unwrap()
                    .push((active, event.packet.clone()));
            }
        },
    );

    let login_finished = ClientboundLoginFinished {
        game_profile: GameProfile::new(Default::default(), "alice".into()),
        session_id: Default::default(),
        options: ConnectionOptions {
            encryption: false,
            compression: false,
        },
    };

    // Exercise both the initial join and a rejoin after disconnect on the same entity.
    for _ in 0..2 {
        client.disconnect();
        client.tick();

        let world_holder = WorldHolder::new(entity, world.clone());
        client.app.world_mut().entity_mut(entity).insert((
            LocalPlayerBundle {
                raw_connection: RawConnection::new_networkless(ConnectionProtocol::Login),
                world_holder,
                metadata: PlayerMetadataBundle::default(),
            },
            InLoginState,
        ));
        client
            .app
            .world_mut()
            .entity_mut(entity)
            .remove::<InConfigState>();
        sent.lock().unwrap().clear();

        // Drain login finish, known packs and finish configuration in one update,
        // before the Update schedule gets a chance to run.
        client.receive_packet(login_finished.clone());
        client.receive_packet(ClientboundSelectKnownPacks {
            known_packs: vec![],
        });
        client.receive_packet(ClientboundFinishConfiguration);
        client.tick();

        let packets = sent.lock().unwrap();
        assert!(
            packets.iter().all(|(in_config, _)| *in_config),
            "sent a configuration packet outside configuration state: {packets:?}"
        );
        let kinds: Vec<&str> = packets
            .iter()
            .map(|(_, packet)| match packet {
                ServerboundConfigPacket::CustomPayload(p) => p.identifier.path(),
                ServerboundConfigPacket::ClientInformation(_) => "client_information",
                ServerboundConfigPacket::SelectKnownPacks(_) => "select_known_packs",
                ServerboundConfigPacket::FinishConfiguration(_) => "finish_configuration",
                _ => "other",
            })
            .collect();
        assert_eq!(
            kinds,
            vec![
                "brand",
                "mod_list",
                "client_information",
                "select_known_packs",
                "finish_configuration",
            ]
        );
        assert!(!client.has_component::<InLoginState>());
        assert!(!client.has_component::<InConfigState>());
    }
}
