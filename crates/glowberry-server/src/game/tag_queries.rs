//! Debug screen requests use the same snapshots as /data, in the viewer's
//! own dimension. A missing target never starts a chunk read.

use super::*;
use glowberry_nbt::Tag;
use play::QueryTarget;

impl Game {
    pub(super) fn answer_query(&self, index: usize, transaction: i32, target: QueryTarget) {
        // Even an ordinary chest or passenger tree may contain a command.
        if !self.is_builder(index) {
            return;
        }
        let data = match target {
            QueryTarget::Block(pos) => self.world.block_data(pos).map(|mut data| {
                for key in ["id", "x", "y", "z"] {
                    data.remove(key);
                }
                data
            }),
            QueryTarget::Entity(id) => {
                let data = if let Some(player) = self.players.iter().find(|p| p.entity_id == id) {
                    self.snapshot_player(player.conn)
                } else {
                    self.entities
                        .by_id(id)
                        .and_then(|slot| self.entities.snapshot_data(slot))
                };
                let Some(data) = data else { return };
                Some(data)
            }
        };
        let reply = encode(&play::TagQuery {
            transaction,
            data: data.map(Tag::compound),
        });
        // Leave room for framing and compression even for a large passenger tree.
        if reply.len() <= 1024 * 1024 {
            self.players[index].send_bytes(reply);
        }
    }
}
