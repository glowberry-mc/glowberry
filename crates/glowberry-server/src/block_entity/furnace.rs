use glowberry_data::{
    ItemId,
    recipes::{
        COOKING_FUEL_PROVIDERS, COOKING_FUELS, COOKING_SPEEDS, CookingKind, CookingRecipe,
        cooking_recipe, find_cooking_recipe,
    },
};
use glowberry_nbt::Compound;
use glowberry_protocol::item::{Component, ComponentType, ComponentValue, ItemStack};

use super::{load_items, save_items};
use crate::{crafting::crafting_remainder, inventory::same_kind, rng::Rng};

pub const INPUT: usize = 0;
pub const FUEL: usize = 1;
pub const OUTPUT: usize = 2;
pub const SLOTS: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FurnaceKind {
    Furnace,
    BlastFurnace,
    Smoker,
}

impl FurnaceKind {
    pub fn from_id(id: &str) -> Option<Self> {
        match id.strip_prefix("minecraft:").unwrap_or(id) {
            "furnace" => Some(Self::Furnace),
            "blast_furnace" => Some(Self::BlastFurnace),
            "smoker" => Some(Self::Smoker),
            _ => None,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Furnace => "minecraft:furnace",
            Self::BlastFurnace => "minecraft:blast_furnace",
            Self::Smoker => "minecraft:smoker",
        }
    }

    pub fn recipe(self, item: ItemId) -> Option<&'static CookingRecipe> {
        let kind = match self {
            Self::Furnace => CookingKind::Smelting,
            Self::BlastFurnace => CookingKind::Blasting,
            Self::Smoker => CookingKind::Smoking,
        };
        find_cooking_recipe(kind, item)
    }

    fn fuel(self, stack: &ItemStack) -> Option<(i32, f32)> {
        use ComponentValue::{Bool, Float, Int, Record, String};
        let mode = usize::from(self != Self::Furnace);
        let ty = ComponentType::from_name("minecraft:cooking_fuel").unwrap();
        match stack.patch().and_then(|patch| patch.get(ty)) {
            None => {
                let i = COOKING_FUELS
                    .binary_search_by_key(&stack.item(), |&(item, _)| item)
                    .ok()?;
                Some((i32::from(COOKING_FUELS[i].1[mode]), COOKING_SPEEDS[mode]))
            }
            Some(Some(Component::Other(Record(fields)))) => {
                let [Record(time), Record(speed)] = fields.as_ref() else {
                    return None;
                };
                let time = match time.as_ref() {
                    [Bool(true), Int(ticks)] => *ticks,
                    [Bool(false), String(id)] => COOKING_FUEL_PROVIDERS
                        .binary_search_by_key(&id.as_ref(), |&(name, _)| name)
                        .ok()
                        .map_or(0, |i| i32::from(COOKING_FUEL_PROVIDERS[i].1[mode])),
                    _ => 0,
                };
                let speed = match speed.as_ref() {
                    [Bool(true), Float(bits)] => f32::from_bits(*bits),
                    [Bool(false), String(id)] => match id.as_ref() {
                        "minecraft:cooking/speed_default" => COOKING_SPEEDS[mode],
                        "minecraft:cooking/fast_speed_multiplier" => COOKING_SPEEDS[1],
                        _ => COOKING_SPEEDS[0],
                    },
                    _ => 1.0,
                };
                Some((time.max(0), speed))
            }
            _ => None,
        }
    }

    pub fn is_fuel(self, stack: &ItemStack) -> bool {
        self.fuel(stack).is_some()
    }
}

#[derive(Clone, Debug)]
pub struct Furnace {
    pub kind: FurnaceKind,
    pub items: [ItemStack; SLOTS],
    burn: i32,
    burn_total: i32,
    progress: i32,
    duration: i32,
    speed: f32,
    recipe: Option<&'static CookingRecipe>,
    recipes_used: Compound,
    extra: Compound,
}

#[derive(Default)]
pub struct Tick {
    pub changed: bool,
    pub lit: Option<bool>,
    pub remainder: ItemStack,
}

impl Furnace {
    pub fn new(kind: FurnaceKind) -> Self {
        Self {
            kind,
            items: Default::default(),
            burn: 0,
            burn_total: 0,
            progress: 0,
            duration: 0,
            speed: 1.0,
            recipe: None,
            recipes_used: Compound::new(),
            extra: Compound::new(),
        }
    }

    pub fn from_nbt(kind: FurnaceKind, mut nbt: Compound) -> Self {
        let mut furnace = Self::new(kind);
        load_items(nbt.remove("Items"), &mut furnace.items);
        furnace.recipe = kind.recipe(furnace.items[INPUT].item());
        let mut counter = |key| {
            nbt.remove(key)
                .and_then(|tag| tag.as_int())
                .unwrap_or(0)
                .max(0)
        };
        furnace.burn = counter("lit_time_remaining");
        furnace.burn_total = counter("lit_total_time");
        furnace.progress = counter("cooking_time_spent");
        furnace.duration = counter("cooking_total_time");
        furnace.speed = nbt
            .remove("speed_multiplier")
            .and_then(|tag| tag.as_float())
            .unwrap_or(1.0);
        furnace.recipes_used = nbt
            .remove("RecipesUsed")
            .and_then(|tag| tag.into_compound())
            .unwrap_or_default();
        for key in ["id", "x", "y", "z", "keepPacked"] {
            nbt.remove(key);
        }
        furnace.extra = nbt;
        furnace
    }

    pub fn write_nbt(&self, nbt: &mut Compound) {
        for (key, tag) in self.extra.iter() {
            nbt.insert(key, tag.clone());
        }
        nbt.insert("lit_time_remaining", self.burn);
        nbt.insert("lit_total_time", self.burn_total);
        nbt.insert("cooking_time_spent", self.progress);
        nbt.insert("cooking_total_time", self.duration);
        nbt.insert("speed_multiplier", self.speed);
        nbt.insert("RecipesUsed", self.recipes_used.clone());
        save_items(nbt, &self.items);
        if nbt.get("Items").is_none() {
            nbt.insert("Items", glowberry_nbt::Tag::list(Vec::new()));
        }
    }

    pub fn title(&self) -> glowberry_protocol::Text {
        self.extra.get("CustomName").cloned().map_or_else(
            || {
                glowberry_protocol::Text::translate(
                    match self.kind {
                        FurnaceKind::Furnace => "container.furnace",
                        FurnaceKind::BlastFurnace => "container.blast_furnace",
                        FurnaceKind::Smoker => "container.smoker",
                    },
                    [],
                )
            },
            glowberry_protocol::Text::from_nbt,
        )
    }

    pub fn properties(&self) -> [i16; 4] {
        [self.burn, self.burn_total, self.progress, self.duration].map(|v| v as i16)
    }

    pub fn set_slot(&mut self, slot: usize, stack: ItemStack) {
        if slot == INPUT && (stack.is_empty() || !same_kind(&self.items[slot], &stack)) {
            self.recipe = self.kind.recipe(stack.item());
            self.duration = self.recipe.map_or(200, |recipe| self.cook_time(recipe));
            self.progress = 0;
        }
        self.items[slot] = stack;
    }

    fn cook_time(&self, recipe: &CookingRecipe) -> i32 {
        if self.speed > 0.0 {
            (recipe.ticks as f32 / self.speed).ceil() as i32
        } else {
            recipe.ticks
        }
    }

    /// What the input would smelt into, if the output slot has room for it.
    fn smeltable(&self) -> Option<(&'static CookingRecipe, ItemStack)> {
        let recipe = self.recipe?;
        let output = &self.items[OUTPUT];
        let result = ItemStack::new(recipe.result, i32::from(recipe.count), None);
        let fits = output.is_empty()
            || (same_kind(output, &result)
                && output.count() + result.count() <= i32::from(result.max_stack_size()));
        fits.then_some((recipe, result))
    }

    /// Whether a tick would leave the furnace exactly as it is: out, with
    /// no progress to lose and nothing it could start on. The world only
    /// looks at such a furnace (see `World::tick_inventory`).
    pub fn is_at_rest(&self) -> bool {
        self.burn == 0
            && self.progress == 0
            && (self.items[FUEL].is_empty()
                || self.items[INPUT].is_empty()
                || self.smeltable().is_none())
    }

    pub fn tick(&mut self) -> Tick {
        let mut change = Tick::default();
        let burning = self.burn > 0;
        if burning {
            self.burn -= 1;
            change.changed = true;
        }
        if self.burn == 0 && (self.items[FUEL].is_empty() || self.items[INPUT].is_empty()) {
            let before = self.progress;
            self.progress = (self.progress - 2).clamp(0, self.duration);
            change.changed |= self.progress != before;
        } else if self.items[INPUT].is_empty() {
            change.changed |= self.progress != 0;
            self.progress = 0;
        } else if self.recipe.is_some() {
            if let Some((recipe, result)) = self.smeltable() {
                if self.burn == 0 {
                    let (time, speed) = self.kind.fuel(&self.items[FUEL]).unwrap_or((0, 1.0));
                    change.changed |= self.burn_total != time || self.speed != speed;
                    self.burn = time;
                    self.burn_total = time;
                    self.speed = speed;
                    if self.duration > 0 && self.progress < self.duration {
                        let new_duration = self.cook_time(recipe);
                        change.changed |= self.duration != new_duration;
                        self.progress = (self.progress as f32 / self.duration as f32
                            * new_duration as f32)
                            .ceil() as i32;
                        self.duration = new_duration;
                    }
                    if time > 0 {
                        change.remainder = self.spend_fuel();
                    }
                }
                if self.burn > 0 {
                    change.changed = true;
                    self.progress += 1;
                    if self.progress >= self.duration {
                        self.finish_recipe(recipe, result);
                    }
                } else {
                    change.changed |= self.progress != 0;
                    self.progress = 0;
                }
            } else {
                change.changed |= self.progress != 0;
                self.progress = 0;
            }
        }
        let now_burning = self.burn > 0;
        change.lit = (burning != now_burning).then_some(now_burning);
        change
    }

    fn spend_fuel(&mut self) -> ItemStack {
        let fuel = &mut self.items[FUEL];
        let remainder = crafting_remainder(fuel.item())
            .map_or(ItemStack::EMPTY, |item| ItemStack::new(item, 1, None));
        *fuel = fuel.with_count(fuel.count() - 1);
        if fuel.is_empty() {
            *fuel = remainder;
            ItemStack::EMPTY
        } else {
            remainder
        }
    }

    fn finish_recipe(&mut self, recipe: &CookingRecipe, result: ItemStack) {
        self.progress = 0;
        self.duration = self.cook_time(recipe);
        self.items[OUTPUT] = result.with_count(self.items[OUTPUT].count() + result.count());
        if self.items[INPUT].item().name() == "minecraft:wet_sponge"
            && self.items[FUEL].item().name() == "minecraft:bucket"
        {
            self.items[FUEL] = ItemStack::new(ItemId::from_name("water_bucket").unwrap(), 1, None);
        }
        self.items[INPUT] = self.items[INPUT].with_count(self.items[INPUT].count() - 1);
        if self.items[INPUT].is_empty() {
            self.recipe = None;
        }
        let count = self
            .recipes_used
            .int(recipe.id)
            .unwrap_or(0)
            .saturating_add(1);
        self.recipes_used.insert(recipe.id, count);
    }

    /// Recipes smelted since the output was last taken, which taking it
    /// teaches the player.
    pub fn recipes_used(&self) -> impl Iterator<Item = &str> {
        self.recipes_used.iter().map(|(id, _)| id)
    }

    pub fn take_experience(&mut self, rng: &mut Rng) -> Vec<i32> {
        std::mem::take(&mut self.recipes_used)
            .into_iter()
            .filter_map(|(id, count)| {
                let recipe = cooking_recipe(&id)?;
                let exact = count.as_int()?.max(0) as f32 * recipe.experience;
                Some((exact as i32).saturating_add(i32::from(
                    exact.fract() > 0.0 && rng.next_f32() < exact.fract(),
                )))
            })
            .filter(|&points| points > 0)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stack(name: &str, count: i32) -> ItemStack {
        ItemStack::new(ItemId::from_name(name).unwrap(), count, None)
    }

    #[test]
    fn cooking_uses_vanilla_fuel_and_recipe_times() {
        for (kind, input, output, time, burn) in [
            (
                FurnaceKind::Furnace,
                "raw_iron",
                "minecraft:iron_ingot",
                200,
                1600,
            ),
            (
                FurnaceKind::BlastFurnace,
                "raw_iron",
                "minecraft:iron_ingot",
                100,
                800,
            ),
            (
                FurnaceKind::Smoker,
                "beef",
                "minecraft:cooked_beef",
                100,
                800,
            ),
        ] {
            let mut furnace = Furnace::new(kind);
            furnace.set_slot(INPUT, stack(input, 1));
            furnace.set_slot(FUEL, stack("coal", 1));
            assert_eq!(furnace.tick().lit, Some(true));
            assert_eq!(furnace.properties(), [burn, burn, 1, time]);
            for _ in 1..time - 1 {
                furnace.tick();
            }
            assert!(furnace.items[OUTPUT].is_empty());
            furnace.tick();
            assert_eq!(furnace.items[OUTPUT].item().name(), output);
            assert!(furnace.items[INPUT].is_empty());
            assert!(furnace.items[FUEL].is_empty());
            for _ in time..burn {
                assert_eq!(furnace.tick().lit, None);
            }
            assert_eq!(furnace.tick().lit, Some(false));
        }
    }

    #[test]
    fn lava_bucket_leaves_a_container_for_wet_sponge() {
        let mut furnace = Furnace::new(FurnaceKind::Furnace);
        furnace.set_slot(INPUT, stack("wet_sponge", 1));
        furnace.set_slot(FUEL, stack("lava_bucket", 1));
        furnace.tick();
        assert_eq!(furnace.properties(), [20000, 20000, 1, 200]);
        assert_eq!(furnace.items[FUEL].item().name(), "minecraft:bucket");
        for _ in 1..200 {
            furnace.tick();
        }
        assert_eq!(furnace.items[FUEL].item().name(), "minecraft:water_bucket");
        assert_eq!(furnace.items[OUTPUT].item().name(), "minecraft:sponge");
    }
}
