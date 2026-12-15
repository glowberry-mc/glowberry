use super::Behaviour;

pub(in crate::block::vanilla) static DOUBLE_PLANT: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::DoublePlant,
    use_item: super::plants::feed_plant,
    ..Behaviour::DOUBLE_PLANT
};
