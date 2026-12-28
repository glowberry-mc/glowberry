use super::{Behaviour, redstone};

pub(in crate::block::vanilla) static VEGETATION: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::Vegetation,
    use_item: super::plants::feed_plant,
    ..Behaviour::VEGETATION
};
pub(in crate::block::vanilla) static AZALEA: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::Azalea,
    use_item: super::plants::fertilise,
    ..Behaviour::AZALEA
};
pub(in crate::block::vanilla) static CANDLE: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::Candle,
    interact_item: |level, hit, state, actor, _, item| {
        item.is_empty()
            && actor.may_build
            && super::interactions::snuff(level, hit.pos, state, true)
    },
    ..Behaviour::CANDLE
};
pub(in crate::block::vanilla) static SNOW_LAYER: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::SnowLayer,
    random_tick: |level, pos, _, _| {
        if level
            .world()
            .is_some_and(|world| world.block_light(pos) > 11)
        {
            level.clear_block(pos);
        }
    },
    ..Behaviour::SNOW_LAYER
};
pub(in crate::block::vanilla) static CAMPFIRE: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::Campfire,
    interact_item: super::interactions::cook,
    ..Behaviour::CAMPFIRE
};
pub(in crate::block::vanilla) static HOPPER: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::Hopper,
    on_write: |level, pos, state, old| {
        if old.block() != state.block() {
            if let Some(world) = level.world_mut() {
                use crate::block_entity::{BlockEntityData, StorageBlockEntity, StorageKind};
                world.set_block_entity(
                    pos,
                    BlockEntityData::Storage(StorageBlockEntity::new(StorageKind::Hopper)),
                );
            }
            redstone::hopper_changed(level, pos, state);
        }
    },
    ..Behaviour::HOPPER
};

/// A carrier left without a moving block clears on use. A live piston
/// passes the click through to the held item.
pub(super) static MOVING_PISTON: Behaviour = Behaviour {
    interact: |level, pos, _, _| level.moving_block(pos).is_none() && level.clear_block(pos),
    ..Behaviour::DEFAULT
};
