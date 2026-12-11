use super::BookMenu;
use crate::{
    ItemId,
    recipes::{CookingKind, Ingredient},
};

mod old {
    use super::*;
    #[derive(Debug)]
    pub struct CraftingRecipe {
        pub id: &'static str,
        pub kind: CraftingKind,
        pub result: ItemId,
        pub count: u8,
    }

    #[derive(Debug)]
    pub enum CraftingKind {
        Shaped {
            width: u8,
            height: u8,
            /// Row-major `width * height` ingredients, trimmed to the minimal box.
            pattern: &'static [Ingredient],
        },
        Shapeless {
            ingredients: &'static [Ingredient],
        },
        Transmute {
            input: Ingredient,
            material: Ingredient,
        },
    }

    #[derive(Debug)]
    pub struct CookingRecipe {
        pub id: &'static str,
        pub kind: CookingKind,
        pub ingredient: Ingredient,
        pub result: ItemId,
        pub count: u8,
        pub ticks: i32,
        pub experience: f32,
    }

    #[derive(Debug)]
    pub struct BookRecipe {
        pub id: &'static str,
        /// First display id and how many displays follow it. Most recipes have
        /// one; a transmute with a range of materials has one per count.
        pub displays: (u16, u8),
        /// Whether unlocking it shows a toast.
        pub notify: bool,
        pub menu: BookMenu,
        /// Width and height for shaped recipes. Others fill the grid row by row.
        pub shape: Option<(u8, u8)>,
        /// Where each ingredient goes: one entry per cell for shaped recipes,
        /// with `Ingredient::Empty` for a gap, else the ingredients in order.
        pub pattern: &'static [Ingredient],
    }

    include!(concat!(env!("OUT_DIR"), "/recipes.rs"));
    include!(concat!(env!("OUT_DIR"), "/recipe_book.rs"));

    pub fn items() -> (&'static [u32], &'static [u16]) {
        (UNLOCK_STARTS, UNLOCKS_BY_ITEM)
    }
}

use super::{
    BookDisplay, book, book_recipe_at, learnable_recipe_count, unlocked_by_item, unlocked_in_water,
    unlocked_on_tick, unlocked_with_occupied,
};
use crate::{
    StaticRegistry, SyncedRegistry,
    bake::book::{self as encoder, Ids},
    recipes::{
        CraftingRecipe, cooking, cooking_fuel, cooking_fuel_time, cooking_speed, crafting,
        find_cooking_recipe,
    },
};

#[test]
fn every_matching_recipe_and_fuel_matches_the_static_tables() {
    let view = crafting();
    let recipes = view.slice(view.recipes);
    assert_eq!(recipes.len(), old::CRAFTING_RECIPES.len());
    let mut by_slots = [
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
    ];
    for (i, (actual, expected)) in recipes.iter().zip(old::CRAFTING_RECIPES).enumerate() {
        assert_eq!(
            (actual.id(), actual.result, actual.count),
            (expected.id, expected.result, expected.count)
        );
        let pattern: Vec<_> = view
            .slice(actual.pattern)
            .iter()
            .map(|cell| cell.decode(view.image()))
            .collect();
        match expected.kind {
            old::CraftingKind::Shaped {
                width,
                height,
                pattern: expected,
            } => {
                assert_eq!(
                    (actual.kind, actual.width, actual.height),
                    (CraftingRecipe::SHAPED, width, height)
                );
                assert_eq!(pattern, expected);
            }
            old::CraftingKind::Shapeless { ingredients } => {
                assert_eq!(actual.kind, CraftingRecipe::SHAPELESS);
                assert_eq!(pattern, ingredients);
            }
            old::CraftingKind::Transmute { input, material } => {
                assert_eq!(actual.kind, CraftingRecipe::TRANSMUTE);
                assert_eq!(pattern, [input, material]);
            }
        }
        let slots = pattern.iter().filter(|&&i| i != Ingredient::Empty).count();
        by_slots[slots - 1].push(i as u16);
    }
    for (span, expected) in view.by_slots.into_iter().zip(by_slots) {
        assert_eq!(view.slice(span), expected);
    }

    let view = cooking();
    let recipes = view.slice(view.recipes);
    assert_eq!(recipes.len(), old::COOKING_RECIPES.len());
    for (actual, expected) in recipes.iter().zip(old::COOKING_RECIPES) {
        assert_eq!(
            (actual.id(), actual.kind, actual.result, actual.count),
            (
                expected.id,
                expected.kind as u8,
                expected.result,
                expected.count
            )
        );
        assert_eq!(actual.ingredient.decode(view.image()), expected.ingredient);
        assert_eq!(actual.ticks, expected.ticks);
        assert_eq!(actual.experience.to_bits(), expected.experience.to_bits());
    }
    assert_eq!(view.fuels.len(), old::COOKING_FUELS.len());
    assert_eq!(view.providers.len(), old::COOKING_FUEL_PROVIDERS.len());
    for fast in [false, true] {
        let mode = usize::from(fast);
        assert_eq!(cooking_speed(fast), old::COOKING_SPEEDS[mode]);
        for &(item, times) in old::COOKING_FUELS {
            assert_eq!(
                cooking_fuel(item, fast),
                Some((i32::from(times[mode]), old::COOKING_SPEEDS[mode]))
            );
        }
        for &(id, times) in old::COOKING_FUEL_PROVIDERS {
            assert_eq!(cooking_fuel_time(id, fast), Some(i32::from(times[mode])));
        }
    }
    let items = StaticRegistry::get("minecraft:item").unwrap().entries;
    for index in 0..items.len() {
        let item = ItemId(index as u16);
        for kind in [
            CookingKind::Smelting,
            CookingKind::Blasting,
            CookingKind::Smoking,
        ] {
            let expected = old::COOKING_RECIPES
                .iter()
                .find(|r| r.kind == kind && r.ingredient.matches(Some(item)));
            assert_eq!(
                find_cooking_recipe(kind, item).map(|r| r.id()),
                expected.map(|r| r.id)
            );
        }
    }
}

#[test]
fn every_book_recipe_and_unlock_matches_the_static_tables() {
    assert_eq!(
        usize::from(learnable_recipe_count()),
        old::BOOK_RECIPES.len()
    );
    let root = book();
    for (i, expected) in old::BOOK_RECIPES.iter().enumerate() {
        let actual = book_recipe_at(i as u16);
        assert_eq!(actual.id(), expected.id);
        assert_eq!(
            actual.display_ids(),
            expected.displays.0..expected.displays.0 + u16::from(expected.displays.1)
        );
        assert_eq!(
            (actual.menu(), actual.notify(), actual.shape()),
            (expected.menu, expected.notify, expected.shape)
        );
        assert!(
            actual.pattern().eq(expected.pattern.iter().copied()),
            "{}",
            expected.id
        );
    }
    assert!(
        root.slice(root.other)
            .iter()
            .map(|&s| root.str(s))
            .eq(old::OTHER_RECIPES.iter().copied())
    );

    let (starts, by_item) = old::items();
    assert_eq!(root.slice(root.unlocks.starts), starts);
    for (item, range) in starts.windows(2).enumerate() {
        assert_eq!(
            unlocked_by_item(ItemId(item as u16)),
            &by_item[range[0] as usize..range[1] as usize]
        );
    }
    assert_eq!(unlocked_on_tick(), old::UNLOCK_ON_TICK);
    assert_eq!(unlocked_in_water(), old::UNLOCK_IN_WATER);
    assert!(unlocked_with_occupied().eq(old::UNLOCK_WITH_OCCUPIED.iter().copied()));
}

#[test]
fn every_display_matches_the_previous_baker() {
    use glowberry_bake::{DirSource, Source, resource_path};

    let root = std::env::var_os("GLOWBERRY_DATA_DIR").map_or_else(
        || std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/generated"),
        std::path::PathBuf::from,
    );
    let source = DirSource::new(&root).unwrap();
    let registry = |name: &str| {
        StaticRegistry::get(name)
            .unwrap()
            .entries
            .iter()
            .copied()
            .zip(0..)
            .collect()
    };
    let read = |kind: &str, id: &str| source.json(&resource_path(kind, id)).unwrap();
    let ids = Ids {
        items: registry("minecraft:item"),
        slot_display: registry("minecraft:slot_display"),
        recipe_display: registry("minecraft:recipe_display"),
        category: registry("minecraft:recipe_book_category"),
        component: registry("minecraft:data_component_type"),
        mob_effect: registry("minecraft:mob_effect"),
        trim_pattern: &SyncedRegistry::get("minecraft:trim_pattern")
            .unwrap()
            .entries
            .iter()
            .map(|id| (*id).to_owned())
            .zip(0..)
            .collect(),
        read: &read,
    };
    let recipes: Vec<_> = old::BOOK_RECIPES
        .iter()
        .map(|r| encoder::learnable(&ids, r.id, &read("recipe", r.id)).unwrap())
        .collect();
    let (bytes, spans) = encoder::encode(&ids, &recipes);
    assert_eq!(book().displays.len(), spans.len());
    for (id, span) in spans.iter().enumerate() {
        let actual = BookDisplay::get(id as i32).unwrap();
        assert_eq!(actual.recipe, span.recipe);
        assert_eq!(
            actual.entry(),
            &bytes[span.entry.0 as usize..span.entry.1 as usize]
        );
        assert_eq!(
            actual.display(),
            &bytes[span.display.0 as usize..span.display.1 as usize]
        );
    }
}
