use super::*;
use crate::game::entity_chunks::tests::{join_probe, open_game};
use glowberry_protocol::packets::block::{BlockHit, UseItemOn};

#[test]
fn invalid_registry_ids_clear_all_output_words() {
    for invalid in [-1, i32::MAX] {
        let mut state = [123; 6];
        let mut damage = 123;
        unsafe {
            assert_eq!(
                cb_get_block_state_info(
                    ptr::null_mut(),
                    invalid,
                    state.as_mut_ptr(),
                    ptr::null_mut(),
                    0
                ),
                0
            );
            assert_eq!(
                cb_lookup_registry(
                    ptr::null_mut(),
                    3,
                    ptr::null(),
                    invalid,
                    &mut damage,
                    ptr::null_mut(),
                    0
                ),
                0
            );
        }
        assert_eq!((state, damage), ([0; 6], 0));
    }
}

#[test]
fn world_callbacks_do_not_open_dimensions_or_alias_the_overworld() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    join_probe(&mut game, [0.0; 3]);
    for id in [2, 1, -1, 3] {
        let mut call = CallCtx {
            game: Some(&mut game),
            deferred: None,
            first_join: None,
        };
        let ctx = ptr::from_mut(&mut call).cast();
        unsafe {
            assert_eq!(cb_get_block_state(ctx, id, 0, 0, 0), 0);
            assert_eq!(cb_may_interact(ctx, 1, id, 0, 0, 0), 0);
            cb_spawn_xp_orb(ctx, id, 1.0, 2.0, 3.0, 1);
        }
        assert!(!game.is_open(Dimension::Nether));
        assert!(!game.is_open(Dimension::End));
        assert_eq!(game.dimension(), Dimension::Overworld);
    }
}

// Exercise actual game callbacks, including moving an earlier player out of
// the vector while the next player's click is in progress.
unsafe extern "C" fn travel(_: *mut c_void, ctx: *mut c_void, conn: i64) -> i32 {
    unsafe { cb_teleport_player(ctx, conn, 1, 0.0, 64.0, 0.0, 0.0, 0.0) }
}

fn travelling_guest() -> Box<Guest> {
    unsafe extern "C" fn click(
        _: *mut c_void,
        ctx: *mut c_void,
        _: i64,
        _: i32,
        _: i32,
        _: i32,
        _: i32,
        _: i32,
        _: i32,
    ) -> i32 {
        unsafe { travel(ptr::null_mut(), ctx, 1) }
    }
    extern "C" fn noop(_: *mut c_void, _: *mut c_void) -> i32 {
        0
    }
    extern "C" fn stop(_: *mut c_void) -> i32 {
        0
    }
    extern "C" fn join(
        _: *mut c_void,
        _: *mut c_void,
        _: i64,
        _: i64,
        _: i64,
        _: *const c_char,
        _: i32,
    ) -> i32 {
        0
    }
    extern "C" fn tree(_: *mut c_void, _: *mut c_char, _: i32) -> i32 {
        0
    }
    extern "C" fn exec(
        _: *mut c_void,
        _: *mut c_void,
        _: i64,
        _: i32,
        _: *const c_char,
        _: i32,
    ) -> i32 {
        0
    }
    unsafe extern "C" fn complete(
        _: *mut c_void,
        ctx: *mut c_void,
        conn: i64,
        _: i32,
        _: *const c_char,
        _: i32,
        out: *mut c_char,
        cap: i32,
    ) -> i32 {
        let json = format!(
            r#"{{"start":1,"length":0,"matches":["{}"]}}"#,
            "w".repeat(20_000)
        );
        unsafe {
            travel(ptr::null_mut(), ctx, conn);
            write_str(&json, out, cap);
        }
        json.len() as i32
    }
    extern "C" fn payload(
        _: *mut c_void,
        _: *mut c_void,
        _: i64,
        _: *const c_char,
        _: i32,
        _: *const u8,
        _: i32,
    ) -> i32 {
        0
    }
    Box::new(Guest {
        deferred: Vec::new(),
        isolate_thread: ptr::null_mut(),
        tear_down: stop,
        event_mask: EVENT_PLAYER_DEATH | EVENT_USE_BLOCK,
        server_started: noop,
        server_stopping: noop,
        tick_start: noop,
        tick_end: noop,
        on_join: join,
        on_leave: noop_conn,
        on_death: travel,
        on_use_block: click,
        on_payload: payload,
        on_break: click,
        get_command_tree: tree,
        execute_command: exec,
        complete_command: complete,
        handle_stats: None,
    })
}
extern "C" fn noop_conn(_: *mut c_void, _: *mut c_void, _: i64) -> i32 {
    0
}

#[test]
fn death_hook_cannot_invalidate_the_dying_players_index() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    join_probe(&mut game, [0.0; 3]);
    game.guest = Some(travelling_guest());
    game.acknowledge_spawn(0);
    game.kill(0);
    assert_eq!(game.players.len(), 1);
    game.finish_guest_transfers();
    assert!(game.players.is_empty());
    assert_eq!(game.all_players().count(), 1);
}

#[test]
fn click_follows_the_original_player_when_another_moves() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    join_probe(&mut game, [0.0; 3]);
    join_probe(&mut game, [0.0; 3]);
    game.players[1].awaiting_teleport = None;
    let (out, mut packets) = crate::net::play_channel();
    game.players[1].out = out;
    game.guest = Some(travelling_guest());
    game.use_item_on(
        1,
        UseItemOn {
            hand: Hand::Main,
            sequence: 1,
            hit: BlockHit {
                pos: BlockPos::new(0, 0, 0),
                face: glowberry_data::property::Direction::Up,
                cursor: [0.5; 3],
                inside: false,
                world_border: false,
            },
        },
    );
    assert_eq!(game.players[0].conn, 2);
    assert!(packets.try_recv().is_ok()); // departing player
    assert!(packets.try_recv().is_ok()); // clicked block
    assert!(packets.try_recv().is_ok()); // adjacent block
}

#[test]
fn large_completions_reach_the_requester_after_travel() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    join_probe(&mut game, [0.0; 3]);
    let (out, mut packets) = crate::net::play_channel();
    game.players[0].out = out;
    game.guest = Some(travelling_guest());
    game.guest_complete_command(0, 0, 42, "/home ");
    assert!(game.players.is_empty());
    assert!(std::iter::from_fn(|| packets.try_recv().ok()).any(|p| p.len() >= 20_000));
}

#[test]
fn failed_callbacks_restore_the_original_world() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    let mut call = CallCtx {
        game: Some(&mut game),
        deferred: None,
        first_join: None,
    };
    let result = with_context(Some(&mut call), -1, |call| {
        call.game.as_deref_mut().unwrap().enter(Dimension::Nether);
        panic!("failed callback");
    });
    assert_eq!(result, -1);
    assert_eq!(game.dimension(), Dimension::Overworld);
}

#[test]
fn command_data_rejects_overflow_and_a_growing_retry() {
    assert_eq!(guest_json(16, 128, |_| i32::MAX), None);
    assert_eq!(guest_json(16, 128, |buf| buf.len() as i32 + 1), None);
}

#[test]
fn invalid_guest_values_leave_the_player_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    join_probe(&mut game, [0.0; 3]);
    let mut call = CallCtx {
        game: Some(&mut game),
        deferred: None,
        first_join: None,
    };
    let ctx = ptr::from_mut(&mut call).cast();
    unsafe {
        cb_give_xp(ctx, 1, -1);
        for value in [f64::NAN, f64::INFINITY, f64::MAX] {
            cb_add_exhaustion(ctx, 1, value);
            assert_eq!(cb_teleport_player(ctx, 1, 1, 0.0, 0.0, 0.0, value, 0.0), 0);
        }
    }
    let player = &game.players[0];
    assert_eq!(player.vitals.exhaustion, 0.0);
    assert_eq!(player.experience.progress, 0.0);
    assert!(!game.is_open(Dimension::Nether));
}

#[test]
fn lethal_hit_follows_the_victim_after_a_death_hook_reorders_players() {
    unsafe extern "C" fn reorder(_: *mut c_void, ctx: *mut c_void, _: i64) -> i32 {
        let call = unsafe { &mut *ctx.cast::<CallCtx<'_>>() };
        call.game.as_deref_mut().unwrap().players.swap(0, 1);
        0
    }
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    join_probe(&mut game, [0.; 3]);
    join_probe(&mut game, [0.; 3]);
    let mut guest = travelling_guest();
    guest.on_death = reorder;
    game.guest = Some(guest);
    game.players[0].game_mode = crate::game::GameMode::Survival;
    game.players[0].spawn_protection = 0;
    game.hurt_from(
        0,
        crate::vitals::DamageKind::MobAttack,
        100.,
        Some((999, [0., 0., -1.])),
    );
    assert!(game.players[1].vitals.is_dead());
    assert_eq!(game.players[0].motion.velocity(), [0.; 3]);
    assert_eq!(game.players[1].motion.velocity[2], 0.4);
    game.shutdown();
}
