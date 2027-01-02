//! A camera follows an entity id, never a reusable pool slot or player index.
use super::*;

impl Player {
    pub(super) fn loads_chunks(&self, spectators_generate_chunks: bool) -> bool {
        !self.body_gone() && (spectators_generate_chunks || self.game_mode != GameMode::Spectator)
    }
}

impl Game {
    pub(super) fn spectators_generate_chunks(&self) -> bool {
        self.world
            .game_rules()
            .get_bool("minecraft:spectators_generate_chunks", true)
    }

    pub(super) fn aim_camera(&mut self, index: usize, id: i32) {
        let viewer = &self.players[index];
        if viewer.game_mode != GameMode::Spectator || viewer.vitals.is_dead() {
            return;
        }
        let bounds = if viewer.peers.contains(&id) {
            self.players
                .iter()
                .find(|p| p.entity_id == id)
                .map(Player::hitbox)
        } else if viewer.tracking.contains(&id) {
            self.entities
                .by_id(id)
                .and_then(|slot| self.entities.bounds(slot))
        } else {
            None
        };
        if bounds.is_some_and(|b| viewer.reaches(b)) {
            self.attach_camera(index, id);
        }
    }

    pub(super) fn camera_pose(&self, id: i32) -> Option<([f64; 3], [f32; 2])> {
        if let Some(slot) = self.entities.by_id(id) {
            if self.entities.removed(slot)
                || slot.pool() == crate::entity::PROPS && self.entities.prop(slot).is_marker()
                || slot.is_mob() && self.entities.mob(slot).health <= 0.
            {
                return None;
            }
            return Some((self.entities.identity(slot).2, self.entities.rotation(slot)));
        }
        let p = self.players.iter().find(|p| p.entity_id == id)?;
        (!p.vitals.is_dead() && !p.credits_pending).then_some((p.position, [p.yaw, p.pitch]))
    }

    pub(super) fn attach_camera(&mut self, index: usize, id: i32) -> bool {
        let Some((pos, rot)) = self.camera_pose(id) else {
            return false;
        };
        let viewer = &self.players[index];
        if viewer.game_mode != GameMode::Spectator
            || viewer.vitals.is_dead()
            || viewer.entity_id == id
        {
            return false;
        }
        if viewer.camera != Some(id) {
            self.teleport_player(index, pos, rot, [false; 5]);
            self.players[index].camera = Some(id);
            self.players[index].chunks.peer_view = None;
            // A command may move the viewer beyond the chunks already sent.
            // In that case pairing sends the camera after the spawn packet.
            let viewer = &self.players[index];
            if viewer.peers.contains(&id)
                || viewer.tracking.contains(&self.entities.tracking_id(id))
            {
                viewer.send(&play::SetCamera(id));
            }
        }
        true
    }

    pub(super) fn release_camera(&mut self, index: usize) {
        if self.players[index].camera.take().is_some() {
            self.restore_camera(index);
        }
    }

    pub(super) fn restore_camera(&mut self, index: usize) {
        self.players[index].chunks.peer_view = None;
        let p = &self.players[index];
        let (id, pos, rot) = (p.entity_id, p.position, [p.yaw, p.pitch]);
        self.teleport_player(index, pos, rot, [false; 5]);
        self.players[index].send(&play::SetCamera(id));
    }

    pub(super) fn follow_camera(&mut self, index: usize) {
        let Some((pos, [yaw, pitch])) = self.players[index]
            .camera
            .and_then(|id| self.camera_pose(id))
        else {
            self.release_camera(index);
            return;
        };
        let viewer = &mut self.players[index];
        viewer.moved |= viewer.position != pos || viewer.yaw != yaw || viewer.pitch != pitch;
        viewer.position = pos;
        viewer.yaw = yaw;
        viewer.pitch = pitch;
        self.update_view_centre(index);
    }

    pub(super) fn spectator_jump(&mut self, index: usize, uuid: Uuid) {
        let viewer = &self.players[index];
        if viewer.game_mode != GameMode::Spectator || viewer.vitals.is_dead() {
            return;
        }
        // Joining announces every connected player in the tab list. The
        // client's listing preference only controls the server status ping.
        let destination = self.entity_sets().find_map(|(dim, players, _)| {
            let p = players
                .iter()
                .find(|p| p.uuid == uuid && !p.credits_pending && !p.vitals.is_dead())?;
            Some((dim, p.position, [p.yaw, p.pitch]))
        });
        if let Some((dim, pos, rot)) = destination {
            self.release_camera(index);
            if dim == self.dimension() {
                self.teleport_player(index, pos, rot, [false; 5]);
            } else {
                self.change_dimension(index, dim, pos, rot, false);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::tests::{join_reader, joined_game};

    #[test]
    fn camera_needs_a_visible_nearby_target_and_follows_until_shift() {
        let (_dir, mut game, _alice) = joined_game();
        let _bob = join_reader(&mut game, 2, "Bob");
        let id = game.players[1].entity_id;
        let action = || play::Serverbound::SpectatorAction(Some(id));
        game.players[0].peers.insert(id);
        game.handle_packet(0, action());
        assert_eq!(game.players[0].camera, None);
        game.set_game_mode(0, GameMode::Spectator);
        game.players[0].peers.clear();
        game.handle_packet(0, action());
        assert_eq!(game.players[0].camera, None);
        game.players[0].peers.insert(id);
        game.players[1].position = game.players[0].position;
        game.players[1].position[0] += 12.;
        game.handle_packet(0, action());
        assert_eq!(game.players[0].camera, None);
        game.players[1].position[0] -= 11.;
        game.handle_packet(0, action());
        assert_eq!(game.players[0].camera, Some(id));
        game.players[1].position[0] += 32.;
        game.follow_camera(0);
        assert_eq!(game.players[0].position, game.players[1].position);
        game.handle_packet(
            0,
            play::Serverbound::PlayerInput(glowberry_protocol::packets::block::PlayerInput(32)),
        );
        assert_eq!(game.players[0].camera, None);
    }

    #[test]
    fn spectate_releases_the_camera_when_the_target_leaves_the_pool() {
        let (_dir, mut game, _alice) = joined_game();
        commands::console(&mut game, "gamerule spawn_mobs false");
        let pos = [4.5, 140., 6.5];
        entity_chunks::tests::load(&mut game, ChunkPos::containing(pos[0], pos[2]));
        let slot = game
            .summon("minecraft:pig", pos, commands::probe_tag("{}"))
            .unwrap();
        let id = game.entities.identity(slot).0;
        game.set_game_mode(0, GameMode::Spectator);
        commands::console(&mut game, "spectate @e[type=pig,limit=1] alice");
        assert_eq!(game.players[0].camera, Some(id));
        game.entities.remove_where(|_, candidate| candidate == slot);
        game.follow_camera(0);
        assert_eq!(game.players[0].camera, None);
        assert_eq!(game.players[0].position, pos);
    }

    #[test]
    fn watching_a_mob_cross_worlds_restores_the_camera_at_its_destination() {
        let (_dir, mut game, _alice) = joined_game();
        let pos = [4.5, 140., 6.5];
        entity_chunks::tests::load(&mut game, ChunkPos::containing(pos[0], pos[2]));
        let slot = game
            .summon("minecraft:pig", pos, commands::probe_tag("{}"))
            .unwrap();
        let id = game.entities.identity(slot).0;
        game.set_game_mode(0, GameMode::Spectator);
        assert!(game.attach_camera(0, id));
        let exit = [10.5, 80., 0.5];
        game.move_entity(id, Dimension::Nether, exit).unwrap();
        assert_eq!(game.dimension(), Dimension::Nether);
        assert_eq!(game.players[0].position, exit);
        assert_eq!(game.players[0].camera, None);
    }

    #[test]
    fn a_spectator_can_view_a_crafting_table_without_moving_items() {
        use glowberry_protocol::packets::block::BlockHit;
        let (_dir, mut game, _alice) = joined_game();
        let pos = BlockPos::new(4, 140, 4);
        entity_chunks::tests::load(&mut game, ChunkPos::of_block(pos));
        game.world
            .set_block(pos, glowberry_data::block::CRAFTING_TABLE);
        game.players[0].position = [4.5, 140., 6.5];
        game.players[0].awaiting_teleport = None;
        game.set_game_mode(0, GameMode::Spectator);
        game.use_item_on(
            0,
            UseItemOn {
                hand: Hand::Main,
                sequence: 1,
                hit: BlockHit {
                    pos,
                    face: Direction::Up,
                    cursor: [0.5; 3],
                    inside: false,
                    world_border: false,
                },
            },
        );
        assert!(game.players[0].open_container.is_some());
        let stack = ItemStack::new(
            glowberry_data::ItemId::from_name("minecraft:stone").unwrap(),
            1,
            None,
        );
        game.players[0].inventory.set_slot(36, stack);
        crate::game::tests::storage::click(
            &mut game,
            0,
            37,
            glowberry_protocol::packets::inventory::ContainerInput::Pickup,
        );
        assert_eq!(game.players[0].inventory.slot(36).count(), 1);
        assert_ne!(game.players[0].shared_flags() & 32, 0);
    }

    #[test]
    fn death_and_respawn_leave_the_viewer_on_their_own_camera() {
        let (_dir, mut game, _alice) = joined_game();
        let _bob = join_reader(&mut game, 2, "bob");
        game.set_game_mode(0, GameMode::Spectator);
        let bob = game.players[1].entity_id;
        assert!(game.attach_camera(0, bob));
        game.acknowledge_spawn(0);
        game.kill(0);
        assert!(game.players[0].vitals.is_dead());
        assert_eq!(game.players[0].camera, None);
        assert!(!game.attach_camera(0, bob));
        let spawn = [4.5, 140., 6.5];
        game.finish_respawn(0, Dimension::Overworld, spawn, [0.; 2]);
        assert!(!game.players[0].vitals.is_dead());
        assert_eq!(game.players[0].camera, None);
        assert_eq!(game.players[0].position, spawn);
    }

    #[test]
    fn refused_marker_does_not_take_the_viewer_across_dimensions() {
        let (_dir, mut game, _alice) = joined_game();
        game.set_game_mode(0, GameMode::Spectator);
        let start = game.players[0].position;
        game.enter(Dimension::Nether);
        game.summon("minecraft:marker", [2., 80., 2.], commands::probe_tag("{}"))
            .unwrap();
        commands::console(
            &mut game,
            "execute in the_nether run spectate @e[type=marker,limit=1] alice",
        );
        game.enter(Dimension::Overworld);
        assert_eq!(game.players[0].camera, None);
        assert_eq!(game.players[0].position, start);
    }

    #[test]
    fn jumping_between_worlds_clears_the_packet_cause_in_both() {
        let (_dir, mut game, _alice) = joined_game();
        let _bob = join_reader(&mut game, 2, "bob");
        game.set_game_mode(0, GameMode::Spectator);
        let bob = game.players[1].uuid;
        game.change_dimension(1, Dimension::Nether, [2., 80., 2.], [0.; 2], false);
        game.enter(Dimension::Overworld);
        game.apply_packet(0, play::Serverbound::TeleportToEntity(bob));
        assert_eq!(game.dimension(), Dimension::Nether);
        for world in game.open_worlds() {
            assert_eq!(world.blame(Cause::default()), Cause::default());
        }
    }

    #[test]
    fn a_spectator_can_inspect_cargo_without_boarding_or_generating_loot() {
        use glowberry_protocol::{
            Clientbound, Reader,
            item::StackCodec,
            packets::inventory::{ContainerInput, ContainerSetContent},
        };
        let (_dir, mut game, mut alice) = joined_game();
        let pos = [4.5, 140., 6.5];
        entity_chunks::tests::load(&mut game, ChunkPos::containing(pos[0], pos[2]));
        game.players[0].position = pos;
        game.set_game_mode(0, GameMode::Spectator);
        for (kind, data, opens) in [
            ("oak_chest_boat", "{}", true),
            (
                "chest_minecart",
                "{Items:[{Slot:0b,id:'minecraft:diamond',count:3}]}",
                true,
            ),
            ("hopper_minecart", "{}", true),
            ("oak_boat", "{}", false),
            (
                "chest_minecart",
                "{LootTable:'minecraft:chests/simple_dungeon'}",
                false,
            ),
        ] {
            let slot = game
                .summon(&format!("minecraft:{kind}"), pos, commands::probe_tag(data))
                .unwrap();
            let id = game.entities.identity(slot).0;
            game.players[0].tracking.insert(id);
            game.interact_mob(0, id, Hand::Main);
            assert_eq!(game.players[0].open_container.is_some(), opens, "{kind}");
            assert_eq!(game.players[0].controls.vehicle, 0);
            if kind == "chest_minecart" && opens {
                while alice.try_recv().is_ok() {}
                crate::game::tests::storage::click(&mut game, 0, 0, ContainerInput::Pickup);
                let packet = std::iter::from_fn(|| alice.try_recv().ok())
                    .find(|body| Reader::new(body).varint().unwrap() == ContainerSetContent::ID)
                    .unwrap();
                let mut r = Reader::new(&packet);
                for _ in 0..4 {
                    r.varint().unwrap();
                }
                let stack = ItemStack::decode_optional(&mut r, StackCodec::Trusted).unwrap();
                assert_eq!(stack.item().name(), "minecraft:diamond");
                assert_eq!(stack.count(), 3);
            } else if kind == "chest_minecart" {
                assert_eq!(
                    game.entities.cargo(slot).data().unwrap().str("LootTable"),
                    Some("minecraft:chests/simple_dungeon")
                );
            }
            game.close_open_container(0, false);
        }
    }

    #[test]
    fn vanished_body_does_not_request_pending_chunks() {
        let (_dir, mut game, _alice) = joined_game();
        game.acknowledge_spawn(0);
        game.teleport_player(0, [16000., 90., 0.], [0.; 2], [false; 5]);
        let centre = game.players[0].view.center;
        game.kill(0);
        for _ in 0..20 {
            game.tick_player_effects(0);
        }
        assert!(game.players[0].body_gone());
        game.send_chunks(0, &mut Vec::new());
        assert!(!game.world.is_loading(centre));
        game.finish_respawn(0, Dimension::Overworld, [16000., 90., 0.], [0.; 2]);
        game.send_chunks(0, &mut Vec::new());
        assert!(game.world.is_loading(centre));
    }

    #[test]
    fn spectator_chunk_requests_obey_the_rule() {
        let (_dir, mut game, _alice) = joined_game();
        game.set_game_mode(0, GameMode::Spectator);
        let rule = glowberry_anvil::gamerules::find_rule("spectators_generate_chunks").unwrap();
        game.apply_game_rule(rule, glowberry_anvil::RuleValue::Bool(false));
        game.teleport_player(0, [16000., 90., 0.], [0.; 2], [false; 5]);
        game.send_chunks(0, &mut Vec::new());
        let centre = game.players[0].view.center;
        assert!(!game.world.is_loading(centre));
        entity_chunks::tests::load(&mut game, centre);
        game.unload_chunks();
        assert!(game.world.loaded(centre).is_none());
        game.set_game_mode(0, GameMode::Survival);
        game.send_chunks(0, &mut Vec::new());
        assert!(game.world.is_loading(centre));
    }

    #[test]
    fn only_spectators_can_jump_and_only_to_players_in_the_tab_list() {
        let (_dir, mut game, _alice) = joined_game();
        let _bob = join_reader(&mut game, 2, "Bob");
        let uuid = game.players[1].uuid;
        let start = game.players[0].position;
        game.players[1].position[0] += 150.;
        game.spectator_jump(0, uuid);
        assert_eq!(game.players[0].position, start);
        game.set_game_mode(0, GameMode::Spectator);
        game.players[1].credits_pending = true;
        game.spectator_jump(0, uuid);
        assert_eq!(game.players[0].position, start);
        game.players[1].credits_pending = false;
        game.spectator_jump(0, uuid);
        assert_eq!(game.players[0].position, game.players[1].position);
    }
}
