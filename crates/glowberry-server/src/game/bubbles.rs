use glowberry_data::StaticRegistry;
use glowberry_protocol::{
    encode,
    packets::play::{GameMode, LevelParticles},
};

use crate::entity::physics::{BubbleContact, BubbleSurfaces};

use super::Game;

impl Game {
    pub(super) fn tick_player_bubbles(&mut self, index: usize) {
        let player = &mut self.players[index];
        if player.game_mode == GameMode::Spectator || player.flying || player.vitals.is_dead() {
            return;
        }
        // The client moves its own player through the column. The server
        // still applies the fall reset and sends surface particles.
        let mut vertical_speed = 0.0;
        let contact =
            BubbleContact::apply(&self.world, player.hitbox(), [0.0; 3], &mut vertical_speed);
        if contact.submerged {
            player.vitals.fall_distance = 0.0;
        }
        self.bubble_particles(contact.surfaces);
    }

    pub(super) fn bubble_particles(&mut self, surfaces: BubbleSurfaces) {
        if surfaces.is_empty() || self.players.is_empty() {
            return;
        }
        let particles = StaticRegistry::get("minecraft:particle_type").expect("vanilla particles");
        let splash = particles
            .id_of("minecraft:splash")
            .expect("splash particle");
        let bubble = particles
            .id_of("minecraft:bubble")
            .expect("bubble particle");
        for pos in surfaces {
            // Both kinds are emitted twice at independent points on the surface.
            for (id, y_spread, speed) in [(splash, 0.0, 1.0), (bubble, 0.01, 0.2)]
                .into_iter()
                .cycle()
                .take(4)
            {
                let position = [
                    f64::from(pos.x) + self.rng.next_f64(),
                    f64::from(pos.y) + 1.0,
                    f64::from(pos.z) + self.rng.next_f64(),
                ];
                let mut packet = None;
                for player in &self.players {
                    let distance: f64 = player
                        .position
                        .iter()
                        .zip(position)
                        .map(|(from, to)| (from.floor() + 0.5 - to).powi(2))
                        .sum();
                    if distance < 32.0 * 32.0 {
                        let body = packet.get_or_insert_with(|| {
                            encode(&LevelParticles {
                                particle_id: id as i32,
                                override_limiter: false,
                                always_show: false,
                                uniform: false,
                                position,
                                delta: [0.0, y_spread, 0.0],
                                speed,
                                count: 1,
                            })
                        });
                        player.send_bytes(body.clone());
                    }
                }
            }
        }
    }
}
