//! Warm, repeated matches against one recipe. Grid construction, candidate
//! traversal and the server's crafting work are outside the timed batches.

use std::{
    hint::black_box,
    time::{Duration, Instant},
};

use glowberry_bake::{MemorySource, bake_loose};
use serde_json::json;

use super::*;
use crate::{bake, generation::BAKED, tags};

const IRON: &str = "test:reinforced_planks";
const OAK: &str = "test:oak_required";

// Bake the extra recipes alongside vanilla's without installing new global tables.
fn recipes() -> View<CraftingRoot> {
    let sources = bake::section_data(|root| root.sources);
    let source = MemorySource::unpack(sources.slice(*sources.root())).unwrap();
    let mut docs = bake::recipe_docs(&source).unwrap();
    for (id, last) in [
        (IRON, "minecraft:iron_ingot"),
        (OAK, "minecraft:oak_planks"),
    ] {
        let mut ingredients = ["#minecraft:planks"; 9];
        ingredients[8] = last;
        docs.push((
            id.into(),
            json!({
                "type": "minecraft:crafting_shapeless",
                "ingredients": ingredients,
                "result": {"id": "minecraft:shield"}
            }),
        ));
    }
    let files = bake::RecipeFiles {
        docs: &docs,
        tags: &BAKED,
    };
    let root = bake_loose("recipes", |out| {
        let (sections, _) = bake::bake_recipes(&source, files, out)?;
        Ok(sections)
    })
    .unwrap()
    .keep();
    root.image().section(root.crafting)
}

#[test]
#[ignore = "release timing of individual shapeless recipe matches"]
fn bench_shapeless() {
    let root = recipes();
    let measure = |id: &str, items: &[ItemId], expected: bool| {
        let recipe = root
            .slice(root.recipes)
            .iter()
            .find(|recipe| root.str(recipe.id) == id)
            .unwrap();
        assert_eq!(recipe.kind(), CraftingKind::Shapeless);
        assert_eq!(recipe.pattern.len(), items.len());
        let mut slots = [None; 9];
        for (i, &item) in items.iter().enumerate() {
            slots[i] = Some(item);
        }
        let grid = GridBox::new(3, 3, &slots).unwrap();
        let image = root.image();
        assert_eq!(grid.matches(image, recipe), expected, "{id} {items:?}");

        let batch = |iterations: u32| {
            let start = Instant::now();
            for _ in 0..iterations {
                black_box(black_box(&grid).matches(image, black_box(recipe)));
            }
            start.elapsed()
        };
        let mut iterations = 1;
        while iterations < 1 << 24 && batch(iterations) < Duration::from_millis(50) {
            iterations *= 2;
        }
        let samples = [(); 7].map(|_| batch(iterations).as_nanos());
        let mut sorted = samples;
        sorted.sort_unstable();
        let median = sorted[sorted.len() / 2] as f64 / f64::from(iterations);
        let outcome = if expected { "hit" } else { "miss" };
        println!(
            "{id} {outcome}: median {median:.2} ns/match, {iterations} matches/batch, batch ns {samples:?}"
        );
    };

    let item = |name: &str| ItemId::from_name(name).unwrap();
    let ids = tags::item::PLANKS.ids();
    let mut planks = ids.first_chunk::<9>().unwrap().map(ItemId);
    // The first plank must be saved for the last ingredient in the oak recipe.
    assert_eq!(planks[0], item("oak_planks"));
    measure(IRON, &planks, false);
    measure(OAK, &planks, true);
    planks[4] = item("iron_ingot");
    measure(IRON, &planks, true);

    measure("minecraft:oak_planks", &[item("oak_log")], true);
    measure("minecraft:oak_planks", &[item("birch_log")], false);
    let mut bamboo = [item("bamboo"); 9];
    measure("minecraft:bamboo_block", &bamboo, true);
    bamboo[8] = item("dirt");
    measure("minecraft:bamboo_block", &bamboo, false);
}
