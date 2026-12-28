//! Swapping in the tables of a `/reload`. `commands/datapacks.rs` decides
//! when.

use super::*;

impl Game {
    /// Puts the tables in use, moves everything numbered by the old ones over
    /// and sends them out.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn swap_tables(&mut self, tables: glowberry_data::reload::Prepared) {
        if !tables.is_current() {
            let books: Vec<_> = self
                .all_players()
                .map(|player| player.inventory.recipe_book().loosen())
                .collect();
            tables.install();
            for (player, book) in self.all_players_mut().zip(books) {
                player.inventory.recipe_book_mut().renumber(book);
                player.progress.renumber();
            }
            self.tick_listeners = None;
            crate::entity::mob::navigation::reset_surfaces();
            self.pathfinder.reset_cells();
            self.world.refresh_recipes();
            for parked in &mut self.parked {
                parked.pathfinder.reset_cells();
                parked.world.refresh_recipes();
            }
        }
        self.resend_tables();
    }

    /// Sends everybody what a reload can change, whether or not it did, as
    /// vanilla does. The advancements follow on each player's next tick.
    pub(super) fn resend_tables(&mut self) {
        let tables = [encode(&play::UpdateTags), encode(&UpdateRecipes)];
        for player in self.all_players_mut() {
            for packet in &tables {
                player.send_bytes(packet.clone());
            }
            let book = player.inventory.recipe_book();
            book.send_all(&mut Player::sink(&player.out));
            player.progress.resend = true;
        }
    }
}
