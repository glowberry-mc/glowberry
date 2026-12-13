//! Explosion colours differ from leather colours. Both lists follow dye id.
use super::{CraftingRecipe, ItemStack, V, dyes, set, value};

const TINTS: [i32; 16] = [
    0xf0f0f0, 0xeb8844, 0xc354cd, 0x6689d3, 0xdecf2a, 0x41cd34, 0xd88198, 0x434343, 0xababab,
    0x287697, 0x7b2fbe, 0x253192, 0x51301a, 0x3b511a, 0xb3312c, 0x1e1b1b,
];
const EXPLOSION: &str = "minecraft:firework_explosion";

fn explosion(shape: i32, colours: Vec<V>, trail: bool, twinkle: bool) -> V {
    V::Record(
        [
            V::VarInt(shape),
            V::List(colours.into()),
            V::List(Box::default()),
            V::Bool(trail),
            V::Bool(twinkle),
        ]
        .into(),
    )
}

pub(super) fn star(
    recipe: &CraftingRecipe,
    grid: &[ItemStack],
    result: ItemStack,
) -> Option<ItemStack> {
    let [fuel, dye, trail, twinkle, shapes @ ..] = recipe.ingredients::<9>();
    let mut powder = false;
    let mut streak = false;
    let mut glitter = false;
    let mut shape = None;
    let mut colours = Vec::new();
    for stack in grid.iter().filter(|s| !s.is_empty()) {
        let item = Some(stack.item());
        if dye.matches(item) {
            colours.push(V::Int(TINTS[dyes::colour(stack)?]));
        } else if !powder && fuel.matches(item) {
            powder = true;
        } else if !streak && trail.matches(item) {
            streak = true;
        } else if !glitter && twinkle.matches(item) {
            glitter = true;
        } else if shape.is_none() {
            shape = Some(shapes.iter().position(|s| s.matches(item))? as i32);
        } else {
            return None;
        }
    }
    if !powder || colours.is_empty() {
        return None;
    }
    Some(set(
        &result,
        EXPLOSION,
        explosion(shape.unwrap_or(0), colours, streak, glitter),
    ))
}

pub(super) fn fade<'a>(
    result: ItemStack,
    dyes: impl Iterator<Item = &'a ItemStack>,
) -> Option<ItemStack> {
    let mut effect = match value(&result, EXPLOSION) {
        Some(v) => v.clone(),
        None => explosion(0, Vec::new(), false, false),
    };
    let V::Record(fields) = &mut effect else {
        return None;
    };
    fields[2] = V::List(
        dyes.map(|s| Some(V::Int(TINTS[dyes::colour(s)?])))
            .collect::<Option<_>>()?,
    );
    Some(set(&result, EXPLOSION, effect))
}

pub(super) fn rocket(
    recipe: &CraftingRecipe,
    grid: &[ItemStack],
    result: ItemStack,
) -> Option<ItemStack> {
    let [shell, fuel, star] = recipe.ingredients();
    let mut paper = false;
    let mut duration = 0;
    let mut effects = Vec::new();
    for stack in grid.iter().filter(|s| !s.is_empty()) {
        let item = Some(stack.item());
        if !paper && shell.matches(item) {
            paper = true;
        } else if duration < 3 && fuel.matches(item) {
            duration += 1;
        } else if star.matches(item) {
            if let Some(effect) = value(stack, EXPLOSION) {
                effects.push(effect.clone());
            }
        } else {
            return None;
        }
    }
    if !paper || duration == 0 {
        return None;
    }
    // Flight one with no explosions is already on the rocket prototype.
    if result.item().name() == "minecraft:firework_rocket" && duration == 1 && effects.is_empty() {
        return Some(result);
    }
    Some(set(
        &result,
        "minecraft:fireworks",
        V::Record([V::VarInt(duration), V::List(effects.into())].into()),
    ))
}
