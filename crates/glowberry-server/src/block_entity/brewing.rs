//! A stand runs in the same ordered inventory pass as its hoppers.
use glowberry_data::{BlockState, ItemId, brewing, tags};
use glowberry_nbt::Compound;
use glowberry_protocol::item::{Component, ComponentValue as V, ItemStack};

use crate::{crafting::crafting_remainder, enchantments::component};

const BREW_TICKS: i32 = 400;
const REAGENT: usize = 3;
const FUEL: usize = 4;

#[derive(Clone, Debug)]
pub struct Progress {
    left: i32,
    total: i32,
    fuel: i32,
    capacity: i32,
    speed: f32,
    ingredient: ItemId,
}

impl Default for Progress {
    fn default() -> Self {
        Self {
            left: 0,
            total: 0,
            fuel: 0,
            capacity: 0,
            speed: 1.0,
            ingredient: ItemId(0),
        }
    }
}

impl Progress {
    pub(super) fn load(nbt: &mut Compound, slots: &[ItemStack; 5]) -> Self {
        let mut count = |key, default| {
            nbt.remove(key)
                .and_then(|v| v.as_int())
                .unwrap_or(default)
                .max(0)
        };
        Self {
            left: count("BrewTime", 0),
            total: count("total_brew_time", BREW_TICKS),
            fuel: count("Fuel", 0),
            capacity: count("total_fuel", 20),
            speed: nbt
                .remove("speed_multiplier")
                .and_then(|v| v.as_float())
                .unwrap_or(1.0),
            ingredient: slots[REAGENT].item(),
        }
    }

    pub(super) fn save(&self, nbt: &mut Compound) {
        nbt.insert("BrewTime", self.left);
        nbt.insert("total_brew_time", self.total);
        nbt.insert("Fuel", self.fuel);
        nbt.insert("total_fuel", self.capacity);
        nbt.insert("speed_multiplier", self.speed);
    }

    pub fn properties(&self) -> [i16; 4] {
        [self.left, self.fuel, self.total, self.capacity].map(|v| v as i16)
    }

    pub fn active(&self, slots: &[ItemStack; 5]) -> bool {
        self.left > 0
            || if self.fuel == 0 {
                fuel(&slots[FUEL]).is_some()
            } else {
                can_brew(slots)
            }
    }

    pub fn tick(&mut self, slots: &mut [ItemStack; 5]) -> Tick {
        let mut change = Tick::default();
        if self.fuel == 0
            && let Some(fuel) = fuel(&slots[FUEL])
        {
            self.fuel = fuel.uses;
            self.capacity = fuel.uses;
            self.speed = fuel.speed;
            slots[FUEL] = slots[FUEL].with_count(slots[FUEL].count() - 1);
            change.changed = true;
        }
        let ingredient = slots[REAGENT].item();
        // The last tick uses whatever reagent is in the stand at that point.
        let interrupted = self.left > 1 && self.ingredient != ingredient;
        if self.left == 0 {
            if self.fuel > 0 && can_brew(slots) {
                self.ingredient = ingredient;
                self.fuel -= 1;
                self.total = (BREW_TICKS as f32 / self.speed).ceil().max(1.0) as i32;
                self.left = self.total;
            }
        } else if interrupted || !can_brew(slots) {
            self.left = 0;
        } else {
            self.left -= 1;
            if self.left == 0 {
                for bottle in &mut slots[..REAGENT] {
                    if let Some(product) = result(bottle, ingredient) {
                        *bottle = assemble(product);
                    }
                }
                let remaining = slots[REAGENT].count() - 1;
                slots[REAGENT] = slots[REAGENT].with_count(remaining);
                if let Some(id) = crafting_remainder(ingredient) {
                    let empty = ItemStack::new(id, 1, None);
                    if remaining == 0 {
                        slots[REAGENT] = empty;
                    } else {
                        change.drop = empty;
                    }
                }
                change.changed = true;
                change.finished = true;
            }
        }
        change
    }
}

#[derive(Default)]
pub struct Tick {
    pub changed: bool,
    pub finished: bool,
    pub drop: ItemStack,
}

fn assemble(product: brewing::Product) -> ItemStack {
    match product {
        brewing::Product::Bottle(item, potion) => crate::potion::bottle(item, potion),
        brewing::Product::Stack(bytes) => {
            let tag = glowberry_nbt::read_network(bytes, glowberry_nbt::Limits::unlimited())
                .expect("baked brewing stack");
            ItemStack::from_nbt(tag.as_compound().unwrap()).expect("valid brewing result")
        }
    }
}

fn result(bottle: &ItemStack, reagent: ItemId) -> Option<brewing::Product> {
    brewing::brew(reagent, bottle.item(), crate::potion::base(bottle))
}

fn can_brew(slots: &[ItemStack; 5]) -> bool {
    !slots[REAGENT].is_empty()
        && slots[..REAGENT]
            .iter()
            .any(|b| result(b, slots[REAGENT].item()).is_some())
}

fn fuel(stack: &ItemStack) -> Option<brewing::Fuel> {
    let Some(value) = component(stack, "minecraft:brewing_fuel") else {
        return brewing::fuel(stack.item());
    };
    let Component::Other(V::Record(fields)) = value? else {
        return None;
    };
    let [V::Record(uses), V::Record(speed)] = fields.as_ref() else {
        return None;
    };
    let default = || brewing::fuel(ItemId::from_name("minecraft:blaze_powder")?);
    let uses = match uses.as_ref() {
        [V::Bool(true), V::Int(n)] => *n,
        [V::Bool(false), V::String(name)] if name.as_ref() == "minecraft:brewing/uses_default" => {
            default()?.uses
        }
        _ => return None,
    };
    let speed = match speed.as_ref() {
        [V::Bool(true), V::Float(bits)] => f32::from_bits(*bits),
        [V::Bool(false), V::String(name)] if name.as_ref() == "minecraft:brewing/speed_default" => {
            default()?.speed
        }
        _ => return None,
    };
    (uses > 0 && speed > 0.0).then_some(brewing::Fuel { uses, speed })
}

pub fn accepts(slot: usize, stack: &ItemStack) -> bool {
    match slot {
        0..=2 => tags::item::BREWING_POTION_INPUTS.contains(stack.item().0),
        REAGENT => brewing::is_reagent(stack.item()),
        FUEL => fuel(stack).is_some(),
        _ => false,
    }
}

pub fn bottle_state(mut state: BlockState, slots: &[ItemStack; 5]) -> BlockState {
    use glowberry_data::property::{HAS_BOTTLE_0, HAS_BOTTLE_1, HAS_BOTTLE_2};
    for (key, bottle) in [HAS_BOTTLE_0, HAS_BOTTLE_1, HAS_BOTTLE_2]
        .into_iter()
        .zip(slots)
    {
        state = state.with(key, !bottle.is_empty()).unwrap_or(state);
    }
    state
}
