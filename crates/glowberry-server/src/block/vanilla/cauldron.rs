//! Cauldrons keep their contents in the block state, including when a drip is pending.

use glowberry_data::{
    Aabb, BlockState, ItemId, block, custom_stat as stat,
    property::{Direction, LEVEL},
    tags,
};
use glowberry_protocol::{
    item::{Component, ComponentType, ComponentValue, ItemStack},
    packets::block::{BlockHit, BlockPos, Hand},
};

use super::dripstone;
use crate::{
    block::{
        Actor, Behaviour, BlockWorld, Effect, HeldItemChange, InsideAction, InsideEffect,
        Precipitation, Rules, flags, relative,
    },
    rng::Rng,
};

pub static CAULDRON: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::Cauldron,
    interact_item,
    precipitation: Some(precipitation),
    scheduled_tick: receive_drip,
    interior_effect: Some(interior_effect),
    ..Behaviour::DEFAULT
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Contents {
    Empty,
    Water(u8),
    Lava,
    Snow(u8),
}

impl Contents {
    fn of(state: BlockState) -> Option<Self> {
        let id = state.block();
        if id == block::CAULDRON.block() {
            Some(Self::Empty)
        } else if id == block::WATER_CAULDRON.block() {
            Some(Self::Water(state.get(LEVEL)?))
        } else if id == block::LAVA_CAULDRON.block() {
            Some(Self::Lava)
        } else if id == block::POWDER_SNOW_CAULDRON.block() {
            Some(Self::Snow(state.get(LEVEL)?))
        } else {
            None
        }
    }

    fn state(self) -> BlockState {
        match self {
            Self::Empty | Self::Water(0) | Self::Snow(0) => block::CAULDRON,
            Self::Water(level) => block::WATER_CAULDRON.with(LEVEL, level).unwrap(),
            Self::Lava => block::LAVA_CAULDRON,
            Self::Snow(level) => block::POWDER_SNOW_CAULDRON.with(LEVEL, level).unwrap(),
        }
    }
}

fn interior_effect(state: BlockState) -> Option<InsideEffect> {
    let (height, action) = match Contents::of(state)? {
        Contents::Empty => return None,
        Contents::Lava => (15.0 / 16.0, InsideAction::Lava),
        Contents::Water(level) | Contents::Snow(level) => (
            (6.0 + 3.0 * f64::from(level)) / 16.0,
            InsideAction::Extinguish(extinguish),
        ),
    };
    Some(InsideEffect {
        shape: Aabb {
            min: [0.125, 0.25, 0.125],
            max: [0.875, height, 0.875],
        },
        action,
    })
}

fn stack(name: &str) -> ItemStack {
    ItemStack::new(
        ItemId::from_name(name).expect("vanilla cauldron item"),
        1,
        None,
    )
}

fn exchange(result: ItemStack) -> HeldItemChange {
    HeldItemChange::Exchange {
        result,
        duplicate_in_creative: true,
    }
}

fn wash(item: &ItemStack) -> Option<(HeldItemChange, u16)> {
    let id = item.item();
    if tags::item::CAULDRON_CAN_REMOVE_DYE.contains(id.0) {
        let kind = ComponentType::from_name("minecraft:dyed_color").unwrap();
        item.patch()?.get(kind)??;
        return Some((
            HeldItemChange::Replace(item.with_component(kind, None)),
            stat::CLEAN_ARMOR,
        ));
    }

    let (result, award) = if tags::item::BANNERS.contains(id.0) {
        let kind = ComponentType::from_name("minecraft:banner_patterns").unwrap();
        let Component::Other(ComponentValue::List(layers)) = item.patch()?.get(kind)?? else {
            return None;
        };
        let (_, remaining) = layers.split_last()?;
        let layers = (!remaining.is_empty())
            .then(|| Component::Other(ComponentValue::List(remaining.into())));
        (
            item.with_count(1).with_component(kind, layers),
            stat::CLEAN_BANNER,
        )
    } else if id.name() != "minecraft:shulker_box" && tags::item::SHULKER_BOXES.contains(id.0) {
        (
            ItemStack::new(
                ItemId::from_name("shulker_box").unwrap(),
                1,
                item.patch().cloned(),
            ),
            stat::CLEAN_SHULKER_BOX,
        )
    } else {
        return None;
    };
    Some((
        HeldItemChange::Exchange {
            result,
            duplicate_in_creative: false,
        },
        award,
    ))
}

/// A bucket or bottle exchange shared by vanilla and registered blocks.
pub struct CauldronExchange {
    pub next: BlockState,
    pub result: ItemStack,
    pub sound: &'static str,
    pub accepts: fn(&ItemStack) -> bool,
    pub blocked_underwater: bool,
    pub fills_cauldron: bool,
}

pub(super) fn register_exchanges(rules: &mut Rules) {
    use Contents::{Empty, Lava, Snow, Water};

    const ALL: &[Contents] = &[
        Empty,
        Water(1),
        Water(2),
        Water(3),
        Lava,
        Snow(1),
        Snow(2),
        Snow(3),
    ];

    struct Row {
        item: &'static str,
        states: &'static [Contents],
        next: fn(BlockState) -> BlockState,
        result: &'static str,
        sound: &'static str,
    }

    static ROWS: &[Row] = &[
        Row {
            item: "water_bucket",
            states: ALL,
            next: |_| Water(3).state(),
            result: "bucket",
            sound: "minecraft:item.bucket.empty",
        },
        Row {
            item: "lava_bucket",
            states: ALL,
            next: |_| Lava.state(),
            result: "bucket",
            sound: "minecraft:item.bucket.empty_lava",
        },
        Row {
            item: "powder_snow_bucket",
            states: ALL,
            next: |_| Snow(3).state(),
            result: "bucket",
            sound: "minecraft:item.bucket.empty_powder_snow",
        },
        Row {
            item: "bucket",
            states: &[Water(3)],
            next: |_| Empty.state(),
            result: "water_bucket",
            sound: "minecraft:item.bucket.fill",
        },
        Row {
            item: "bucket",
            states: &[Lava],
            next: |_| Empty.state(),
            result: "lava_bucket",
            sound: "minecraft:item.bucket.fill_lava",
        },
        Row {
            item: "bucket",
            states: &[Snow(3)],
            next: |_| Empty.state(),
            result: "powder_snow_bucket",
            sound: "minecraft:item.bucket.fill_powder_snow",
        },
        Row {
            item: "glass_bottle",
            states: &[Water(1), Water(2), Water(3)],
            next: |state| Water(state.get(LEVEL).unwrap() - 1).state(),
            result: "potion",
            sound: "minecraft:item.bottle.fill",
        },
        Row {
            item: "potion",
            states: &[Empty, Water(1), Water(2)],
            next: |state| Water(state.get(LEVEL).unwrap_or(0) + 1).state(),
            result: "glass_bottle",
            sound: "minecraft:item.bottle.empty",
        },
    ];

    for row in ROWS {
        let item = ItemId::from_name(row.item).expect("vanilla cauldron item");
        let result = if row.result == "potion" {
            crate::potion::water_bottle()
        } else {
            stack(row.result)
        };
        let accepts: fn(&ItemStack) -> bool = if row.item == "potion" {
            crate::potion::is_water
        } else {
            |_| true
        };
        for &contents in row.states {
            let state = contents.state();
            rules.register_cauldron_exchange(
                state,
                item,
                CauldronExchange {
                    next: (row.next)(state),
                    result: result.clone(),
                    sound: row.sound,
                    accepts,
                    fills_cauldron: row.result == "bucket",
                    blocked_underwater: matches!(row.item, "lava_bucket" | "powder_snow_bucket"),
                },
            );
        }
    }
}

fn interact_item(
    level: &mut BlockWorld<'_>,
    BlockHit { pos, .. }: BlockHit,
    state: BlockState,
    actor: &Actor<'_>,
    hand: Hand,
    item: &ItemStack,
) -> bool {
    if item.is_empty() {
        return false;
    }
    use glowberry_data::game_event::{BLOCK_CHANGE, FLUID_PICKUP, FLUID_PLACE};
    let level_of = |state: BlockState| state.get(LEVEL).unwrap_or(0);
    let (next, change, exchange_event) = if let Some(row) =
        level.rules.cauldron_exchange(state, item.item())
        && (row.accepts)(item)
    {
        if row.blocked_underwater && level.is_water(relative(pos, Direction::Up)) {
            return true;
        }
        let event = if row.fills_cauldron || level_of(row.next) > level_of(state) {
            FLUID_PLACE
        } else {
            FLUID_PICKUP
        };
        actor.used(level, item);
        actor.award(
            level,
            if row.fills_cauldron {
                stat::FILL_CAULDRON
            } else {
                stat::USE_CAULDRON
            },
        );
        (
            row.next,
            exchange(row.result.clone()),
            Some((row.sound, event)),
        )
    } else if let Some(Contents::Water(n)) = Contents::of(state)
        && let Some((change, award)) = wash(item)
    {
        actor.award(level, award);
        (Contents::Water(n - 1).state(), change, None)
    } else {
        return false;
    };
    level.set_block(pos, next, flags::DEFAULT);
    // Washing and taking one bottle both lower the water by one level.
    if level_of(next) + 1 == level_of(state) && !matches!(exchange_event, Some((_, FLUID_PLACE))) {
        level.emit_machine_event(pos, BLOCK_CHANGE);
    }
    level.effects.push(Effect::ChangeHeldItem {
        entity_id: actor.entity_id,
        hand,
        change,
    });
    if let Some((sound, event)) = exchange_event {
        level.play_sound(None, pos, sound, 1.0, 1.0);
        level.emit_machine_event(pos, event);
    }
    true
}

fn precipitation(
    level: &mut BlockWorld<'_>,
    pos: BlockPos,
    state: BlockState,
    precipitation: Precipitation,
    rng: &mut Rng,
) {
    let chance = match precipitation {
        Precipitation::Rain => 0.05,
        Precipitation::Snow => 0.1,
    };
    if rng.next_f32() >= chance {
        return;
    }
    let next = match (Contents::of(state), precipitation) {
        (Some(Contents::Empty), Precipitation::Rain) => Contents::Water(1),
        (Some(Contents::Empty), Precipitation::Snow) => Contents::Snow(1),
        (Some(Contents::Water(n @ 1..=2)), Precipitation::Rain) => Contents::Water(n + 1),
        (Some(Contents::Snow(n @ 1..=2)), Precipitation::Snow) => Contents::Snow(n + 1),
        _ => return,
    };
    if level.set_block(pos, next.state(), flags::DEFAULT) {
        level.emit_game_event(pos, glowberry_data::game_event::BLOCK_CHANGE, next.state());
    }
}

pub fn accepts_drip(state: BlockState, lava: bool) -> bool {
    match Contents::of(state) {
        Some(Contents::Empty) => true,
        Some(Contents::Water(_)) => !lava,
        _ => false,
    }
}

fn receive_drip(level: &mut BlockWorld<'_>, pos: BlockPos, state: BlockState) {
    let Some(lava) = dripstone::drip_above(level, pos) else {
        return;
    };
    let next = match (Contents::of(state), lava) {
        (Some(Contents::Empty), true) => Contents::Lava,
        (Some(Contents::Empty), false) => Contents::Water(1),
        (Some(Contents::Water(n @ 1..=2)), false) => Contents::Water(n + 1),
        _ => return,
    };
    if level.set_block(pos, next.state(), flags::DEFAULT) {
        level.level_event(None, if lava { 1046 } else { 1047 }, pos, 0);
        level.emit_game_event(pos, glowberry_data::game_event::BLOCK_CHANGE, next.state());
    }
}

fn extinguish(level: &mut BlockWorld<'_>, pos: BlockPos) {
    if let Some(Contents::Water(n) | Contents::Snow(n)) = Contents::of(level.block(pos)) {
        level.set_block(pos, Contents::Water(n - 1).state(), flags::DEFAULT);
        level.emit_machine_event(pos, glowberry_data::game_event::BLOCK_CHANGE);
    }
}
