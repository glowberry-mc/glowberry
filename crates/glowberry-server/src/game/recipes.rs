//! Recipe book packets and the unlocks that need the world.

use glowberry_data::{
    Aabb,
    recipe_book::{BOOK_RECIPES, BookDisplay, BookMenu, book_recipe},
};
use glowberry_protocol::{
    encode,
    packets::{
        block::BlockPos,
        inventory::{PlaceGhostRecipe, PlaceRecipe, RecipeBookChangeSettings},
        play::GameMode,
    },
};

use super::{Game, Player};
use crate::{container::BlockEntityStore, recipe_book::Placed, world::World};

/// Whether the hitbox, shrunk a hair as vanilla's block checks shrink it,
/// overlaps a water block. Waterlogged blocks don't count: the unlocks ask
/// for the water block itself.
pub(super) fn touches_water(world: &World, hitbox: Aabb) -> bool {
    const INSET: f64 = 1.0e-5f32 as f64;
    let low = hitbox.min.map(|v| (v + INSET).floor() as i32);
    let high = hitbox.max.map(|v| (v - INSET).floor() as i32);
    (low[0]..=high[0]).any(|x| {
        (low[1]..=high[1]).any(|y| {
            (low[2]..=high[2])
                .any(|z| world.block(BlockPos::new(x, y, z)).block().name() == "minecraft:water")
        })
    })
}

impl Game {
    /// A click on a recipe in the book: fill the open grid from the
    /// inventory, or show the recipe as a ghost if the items aren't there.
    pub(super) fn place_recipe(&mut self, index: usize, packet: PlaceRecipe) {
        let player = &mut self.players[index];
        if player.game_mode == GameMode::Spectator {
            return;
        }
        let open_id = player.open_container.as_ref().map_or(0, |c| c.id());
        if packet.container_id != open_id {
            return;
        }
        if let Some(container) = &player.open_container {
            let world = &self.world;
            if !container.still_valid(player.position, |pos| world.block(pos)) {
                return;
            }
        }
        let Some(display) = BookDisplay::get(packet.display) else {
            return;
        };
        if !player.inventory.recipe_book().knows(display.recipe) {
            return;
        }
        let recipe = &BOOK_RECIPES[usize::from(display.recipe)];
        let menu = player
            .open_container
            .as_ref()
            .map_or(BookMenu::Crafting, |c| c.book_menu());
        if recipe.menu != menu || recipe.menu == BookMenu::None {
            return;
        }
        let Player {
            inventory,
            open_container,
            ..
        } = player;
        let placed = match open_container {
            Some(container) => {
                container.place_recipe(recipe, packet.use_max_items, inventory, &mut self.world)
            }
            None => {
                let placed = inventory.place_recipe(recipe, None, packet.use_max_items);
                inventory.refresh_result();
                placed
            }
        };
        if placed == Placed::Ghost {
            player.send_bytes(encode(&PlaceGhostRecipe {
                container_id: packet.container_id,
                display,
            }));
        }
        self.throw_from_inventory(index);
    }

    pub(super) fn change_book_settings(&mut self, index: usize, packet: RecipeBookChangeSettings) {
        self.players[index]
            .inventory
            .recipe_book_mut()
            .settings
            .set(packet.book, packet.open, packet.filtering);
    }

    /// The player looked at an entry the book highlighted as new.
    pub(super) fn seen_recipe(&mut self, index: usize, display: i32) {
        if let Some(display) = BookDisplay::get(display) {
            self.players[index]
                .inventory
                .recipe_book_mut()
                .seen(display.recipe);
        }
    }

    /// Taking a furnace's output teaches the recipes it smelted.
    pub(super) fn award_smelted(&mut self, index: usize, pos: BlockPos) {
        let Some(furnace) = BlockEntityStore::furnace(&self.world, pos) else {
            return;
        };
        let recipes: Vec<u16> = furnace.recipes_used().filter_map(book_recipe).collect();
        let book = self.players[index].inventory.recipe_book_mut();
        for recipe in recipes {
            book.award(recipe);
        }
    }
}
