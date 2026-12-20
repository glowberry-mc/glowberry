use super::Behaviour;

pub(in crate::block::vanilla) static STANDING_SIGN: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::StandingSign,
    interact: super::usable::sign_default,
    interact_item: super::usable::sign_item,
    ..Behaviour::STANDING_SIGN
};
pub(in crate::block::vanilla) static WALL_SIGN: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::WallSign,
    interact: super::usable::sign_default,
    interact_item: super::usable::sign_item,
    ..Behaviour::WALL_SIGN
};
pub(in crate::block::vanilla) static CEILING_HANGING_SIGN: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::CeilingHangingSign,
    interact: super::usable::sign_default,
    interact_item: super::usable::sign_item,
    ..Behaviour::CEILING_HANGING_SIGN
};
pub(in crate::block::vanilla) static WALL_HANGING_SIGN: Behaviour = Behaviour {
    family: glowberry_block_updates::block::vanilla::Family::WallHangingSign,
    interact: super::usable::sign_default,
    interact_item: super::usable::sign_item,
    ..Behaviour::WALL_HANGING_SIGN
};
