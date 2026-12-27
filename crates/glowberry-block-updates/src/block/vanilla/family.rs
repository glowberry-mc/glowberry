//! Classify once at registration. The id follows the behaviour even when a
//! mod registers it for another block or a host adds inventory callbacks.
use super::{Behaviour, Host};
use glowberry_data::{
    BlockId,
    property::{AXIS, DOUBLE_BLOCK_HALF, Direction, FACE, FACING, PART, WATERLOGGED},
};
macro_rules! families {
    ($($id:ident => $base:ident),* $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Family { Plain, $($id,)* }
        impl Family {
            pub fn behaviour<W: Host>(self) -> &'static Behaviour<W> {
                match self {
                    Self::Plain => &Behaviour::DEFAULT,
                    $(Self::$id => &Behaviour { family: Self::$id, ..Behaviour::$base },)*
                }
            }
        }
    };
}
families! {
    Lever => LEVER,
    Button => BUTTON,
    StoneButton => STONE_BUTTON,
    Wire => WIRE,
    RedstoneTorch => REDSTONE_TORCH,
    RedstoneWallTorch => REDSTONE_WALL_TORCH,
    Repeater => REPEATER,
    Comparator => COMPARATOR,
    RedstoneBlock => REDSTONE_BLOCK,
    Bulb => BULB,
    Lamp => LAMP,
    Detector => DETECTOR,
    Tnt => TNT,
    TrappedChest => TRAPPED_CHEST,
    Rod => ROD,
    Target => TARGET,
    Sensor => SENSOR,
    Shrieker => SHRIEKER,
    Catalyst => CATALYST,
    Tripwire => TRIPWIRE,
    Hook => HOOK,
    Plate => PLATE,
    Dispenser => DISPENSER,
    Crafter => CRAFTER,
    NoteBlock => NOTE_BLOCK,
    ImpulseCommand => COMMAND,
    RepeatingCommand => COMMAND,
    ChainCommand => COMMAND,
    Structure => STRUCTURE,
    Jigsaw => JIGSAW,
    Test => TEST,
    TestInstance => TEST_INSTANCE,
    Piston => PISTON,
    Observer => OBSERVER,
    Kelp => GROWING_COLUMN,
    KelpBody => GROWING_COLUMN,
    CaveVines => CAVE_VINES,
    CaveVinesBody => CAVE_VINES,
    NetherTip => GROWING_COLUMN,
    NetherStem => GROWING_COLUMN,
    SugarCane => SUGAR_CANE,
    Cactus => CACTUS,
    CactusFlower => CACTUS_FLOWER,
    Bamboo => BAMBOO,
    BambooSapling => BAMBOO_SAPLING,
    Vine => VINE,
    GlowLichen => GLOW_LICHEN,
    Multiface => MULTIFACE,
    HangingMoss => HANGING_MOSS,
    Turf => SNOWY,
    Nylium => DEFAULT,
    Ground => DEFAULT,
    Eyeblossom => VEGETATION,
    PottedBlossom => DEFAULT,
    Crop => CROP,
    Stem => STEM,
    Bush => VEGETATION,
    AttachedStem => ATTACHED_STEM,
    PitcherCrop => PITCHER_CROP,
    Mushroom => MUSHROOM,
    Fungus => FUNGUS,
    CrimsonRoots => CRIMSON_ROOTS,
    WarpedRoots => WARPED_ROOTS,
    NetherSprouts => NETHER_SPROUTS,
    NetherWart => NETHER_WART,
    DryPlant => DRY_PLANT,
    DryGrass => DRY_GRASS,
    Cocoa => COCOA,
    FlowerBed => FLOWER_BED,
    LeafLitter => LEAF_LITTER,
    MangrovePropagule => MANGROVE_PROPAGULE,
    SporeBlossom => SPORE_BLOSSOM,
    HangingRoots => HANGING_ROOTS,
    Seagrass => SEAGRASS,
    TallSeagrass => TALL_SEAGRASS,
    SeaPickle => SEA_PICKLE,
    LilyPad => LILY_PAD,
    Frogspawn => FROGSPAWN,
    TurtleEgg => TURTLE_EGG,
    SnifferEgg => SNIFFER_EGG,
    DriedGhast => DRIED_GHAST,
    SmallDripleaf => SMALL_DRIPLEAF,
    BigDripleaf => BIG_DRIPLEAF,
    BigDripleafStem => BIG_DRIPLEAF_STEM,
    ChorusPlant => CHORUS_PLANT,
    ChorusFlower => CHORUS_FLOWER,
    PaleMossCarpet => PALE_MOSS_CARPET,
    Cake => CAKE,
    ShelfMushroom => SHELF_MUSHROOM,
    PointedDripstone => POINTED_DRIPSTONE,
    Icicle => ICICLE,
    Spike => SPIKE,
    Scaffolding => SCAFFOLDING,
    Farmland => FARMLAND,
    Earth => EARTH,
    Portal => PORTAL,
    PistonHead => PISTON_HEAD,
    PotentSulfur => POTENT_SULFUR,
    HugeMushroom => HUGE_MUSHROOM,
    MangroveLeaves => MANGROVE_LEAVES,
    Leaves => LEAVES,
    Statue => STATUE,
    Heart => PILLAR,
    Hive => HORIZONTAL_AWAY,
    Frame => FRAME,
    Pumpkin => HORIZONTAL_AWAY,
    Pot => DEFAULT,
    Ore => DEFAULT,
    Fire => FIRE,
    Lava => DEFAULT,
    SoulFire => SOUL_FIRE,
    Torch => TORCH,
    Cauldron => DEFAULT,
    BubbleColumn => BUBBLE_COLUMN,
    ColumnWater => COLUMN_WATER,
    Ladder => LADDER,
    SnowLayer => SNOW_LAYER,
    Ice => DEFAULT,
    FrostedIce => DEFAULT,
    Sponge => SPONGE,
    WetSponge => WET_SPONGE,
    BrittleIce => DEFAULT,
    IceCrystal => ICE_CRYSTAL,
    Anvil => ANVIL,
    Gravity => GRAVITY,
    DragonEgg => DRAGON_EGG,
    Gateway => GATEWAY,
    ConcretePowder => CONCRETE_POWDER,
    Campfire => CAMPFIRE,
    Hopper => HOPPER,
    Composter => COMPOSTER,
    Rail => RAIL,
    Chest => CHEST,
    EnderChest => ENDER_CHEST,
    Bell => BELL,
    Azalea => AZALEA,
    WitherRose => WITHER_ROSE,
    Candle => CANDLE,
    Budding => DEFAULT,
    Amethyst => AMETHYST,
    Snowy => SNOWY,
    Lectern => LECTERN,
    Anchor => DEFAULT,
    Grindstone => GRINDSTONE,
    Pane => PANE,
    LookingAway => LOOKING_AWAY,
    ClickedFace => CLICKED_FACE,
    WallTorch => WALL_TORCH,
    CoralBlock => CORAL_BLOCK,
    CoralWallFan => CORAL_WALL_FAN,
    Coral => CORAL,
    Stairs => STAIRS,
    Slab => SLAB,
    FenceGate => FENCE_GATE,
    Fence => FENCE,
    WallHangingSign => WALL_HANGING_SIGN,
    CeilingHangingSign => CEILING_HANGING_SIGN,
    WallSign => WALL_SIGN,
    WallBanner => WALL_BANNER,
    WallSkull => WALL_SKULL,
    Wall => WALL,
    Trapdoor => TRAPDOOR,
    Door => DOOR,
    StandingSign => STANDING_SIGN,
    Banner => BANNER,
    Skull => SKULL,
    Carpet => CARPET,
    Lantern => LANTERN,
    ShulkerBox => SHULKER_BOX,
    Bed => BED,
    DoublePlant => DOUBLE_PLANT,
    Sapling => VEGETATION,
    Vegetation => VEGETATION,
    Pillar => PILLAR,
    HorizontalAway => HORIZONTAL_AWAY,
    Waterloggable => WATERLOGGABLE,
}
/// The vanilla family a block belongs to, from its name and properties.
pub fn family(name: &str, block: BlockId) -> Option<Family> {
    let state = block.default_state();
    let ends = |suffix: &str| name.ends_with(suffix);
    Some(match name {
        "lever" => Family::Lever,
        "stone_button" | "polished_blackstone_button" => Family::StoneButton,
        _ if name.ends_with("_button") => Family::Button,
        "redstone_wire" => Family::Wire,
        "redstone_torch" => Family::RedstoneTorch,
        "redstone_wall_torch" => Family::RedstoneWallTorch,
        "repeater" => Family::Repeater,
        "comparator" => Family::Comparator,
        "redstone_block" => Family::RedstoneBlock,
        _ if state.with_copper_finish(0) == Some(glowberry_data::block::COPPER_BULB) => {
            Family::Bulb
        }
        "redstone_lamp" => Family::Lamp,
        "daylight_detector" => Family::Detector,
        "tnt" => Family::Tnt,
        "trapped_chest" => Family::TrappedChest,
        _ if name.ends_with("lightning_rod") => Family::Rod,
        "target" => Family::Target,
        "sculk_sensor" | "calibrated_sculk_sensor" => Family::Sensor,
        "sculk_shrieker" => Family::Shrieker,
        "sculk_catalyst" => Family::Catalyst,
        "tripwire" => Family::Tripwire,
        "tripwire_hook" => Family::Hook,
        _ if name.ends_with("_pressure_plate") => Family::Plate,
        "dispenser" | "dropper" => Family::Dispenser,
        "crafter" => Family::Crafter,
        "note_block" => Family::NoteBlock,
        "command_block" => Family::ImpulseCommand,
        "repeating_command_block" => Family::RepeatingCommand,
        "chain_command_block" => Family::ChainCommand,
        "structure_block" => Family::Structure,
        "jigsaw" => Family::Jigsaw,
        "test_block" => Family::Test,
        "test_instance_block" => Family::TestInstance,
        "piston" | "sticky_piston" => Family::Piston,

        "observer" => Family::Observer,

        "kelp" => Family::Kelp,
        "kelp_plant" => Family::KelpBody,
        "cave_vines" => Family::CaveVines,
        "cave_vines_plant" => Family::CaveVinesBody,
        "weeping_vines" | "twisting_vines" => Family::NetherTip,
        "weeping_vines_plant" | "twisting_vines_plant" => Family::NetherStem,
        "sugar_cane" => Family::SugarCane,
        "cactus" => Family::Cactus,
        "cactus_flower" => Family::CactusFlower,
        "bamboo" => Family::Bamboo,
        "bamboo_sapling" => Family::BambooSapling,

        "vine" => Family::Vine,
        "glow_lichen" => Family::GlowLichen,
        "sculk_vein" | "resin_clump" => Family::Multiface,
        "pale_hanging_moss" => Family::HangingMoss,

        "grass_block" | "mycelium" => Family::Turf,
        "crimson_nylium" | "warped_nylium" => Family::Nylium,
        "rooted_dirt" | "netherrack" | "moss_block" | "pale_moss_block" => Family::Ground,
        "open_eyeblossom" | "closed_eyeblossom" => Family::Eyeblossom,
        "potted_open_eyeblossom" | "potted_closed_eyeblossom" => Family::PottedBlossom,
        "wheat" | "carrots" | "potatoes" | "beetroots" | "torchflower_crop" => Family::Crop,
        "melon_stem" | "pumpkin_stem" => Family::Stem,
        "sweet_berry_bush" => Family::Bush,
        "attached_melon_stem" | "attached_pumpkin_stem" => Family::AttachedStem,
        "pitcher_crop" => Family::PitcherCrop,
        "red_mushroom" | "brown_mushroom" => Family::Mushroom,
        "crimson_fungus" | "warped_fungus" => Family::Fungus,
        "crimson_roots" => Family::CrimsonRoots,
        "warped_roots" => Family::WarpedRoots,
        "nether_sprouts" => Family::NetherSprouts,
        "nether_wart" => Family::NetherWart,
        "dead_bush" => Family::DryPlant,
        "short_dry_grass" | "tall_dry_grass" => Family::DryGrass,
        "cocoa" => Family::Cocoa,
        "pink_petals" | "wildflowers" => Family::FlowerBed,
        "leaf_litter" => Family::LeafLitter,
        "mangrove_propagule" => Family::MangrovePropagule,
        "spore_blossom" => Family::SporeBlossom,
        "hanging_roots" => Family::HangingRoots,
        "seagrass" => Family::Seagrass,
        "tall_seagrass" => Family::TallSeagrass,
        "sea_pickle" => Family::SeaPickle,
        "lily_pad" => Family::LilyPad,
        "frogspawn" => Family::Frogspawn,
        "turtle_egg" => Family::TurtleEgg,
        "sniffer_egg" => Family::SnifferEgg,
        "dried_ghast" => Family::DriedGhast,
        "small_dripleaf" => Family::SmallDripleaf,
        "big_dripleaf" => Family::BigDripleaf,
        "big_dripleaf_stem" => Family::BigDripleafStem,
        "chorus_plant" => Family::ChorusPlant,
        "chorus_flower" => Family::ChorusFlower,
        "pale_moss_carpet" => Family::PaleMossCarpet,

        "cake" => Family::Cake,
        "shelf_mushroom" => Family::ShelfMushroom,

        "pointed_dripstone" => Family::PointedDripstone,
        "icicle" => Family::Icicle,
        "sulfur_spike" => Family::Spike,
        "scaffolding" => Family::Scaffolding,
        "farmland" => Family::Farmland,
        "dirt_path" => Family::Earth,
        "nether_portal" => Family::Portal,
        "piston_head" => Family::PistonHead,
        "potent_sulfur" => Family::PotentSulfur,
        "mushroom_stem" | "red_mushroom_block" | "brown_mushroom_block" => Family::HugeMushroom,
        _ if name.ends_with("_candle_cake") || name == "candle_cake" => Family::Cake,
        "mangrove_leaves" => Family::MangroveLeaves,
        _ if name.ends_with("_leaves") => Family::Leaves,

        _ if ends("copper_golem_statue") => Family::Statue,
        "creaking_heart" => Family::Heart,
        "beehive" | "bee_nest" => Family::Hive,
        "end_portal_frame" => Family::Frame,
        "jack_o_lantern" | "carved_pumpkin" => Family::Pumpkin,
        "sea_lantern" | "moving_piston" => {
            return None;
        }
        "flower_pot" => Family::Pot,
        _ if name.starts_with("potted_") => Family::Pot,
        "redstone_ore" | "deepslate_redstone_ore" => Family::Ore,
        "fire" => Family::Fire,
        "lava" => Family::Lava,
        "soul_fire" => Family::SoulFire,
        "torch" | "soul_torch" | "copper_torch" => Family::Torch,
        "cauldron" | "water_cauldron" | "lava_cauldron" | "powder_snow_cauldron" => {
            Family::Cauldron
        }
        "bubble_column" => Family::BubbleColumn,
        "water" => Family::ColumnWater,
        "ladder" => Family::Ladder,
        "snow" => Family::SnowLayer,
        "ice" => Family::Ice,
        "frosted_ice" => Family::FrostedIce,
        "sponge" => Family::Sponge,
        "wet_sponge" => Family::WetSponge,
        "brittle_ice" => Family::BrittleIce,
        "ice_crystal" => Family::IceCrystal,
        "anvil" | "chipped_anvil" | "damaged_anvil" => Family::Anvil,
        "sand" | "red_sand" | "gravel" | "suspicious_sand" | "suspicious_gravel" => Family::Gravity,
        "dragon_egg" => Family::DragonEgg,
        "end_gateway" => Family::Gateway,
        _ if ends("_concrete_powder") => Family::ConcretePowder,
        "campfire" | "soul_campfire" => Family::Campfire,
        "hopper" => Family::Hopper,
        "composter" => Family::Composter,
        "rail" | "powered_rail" | "detector_rail" | "activator_rail" => Family::Rail,
        "chest" => Family::Chest,
        "ender_chest" => Family::EnderChest,
        _ if ends("copper_chest") => Family::Chest,
        "bell" => Family::Bell,
        "azalea" | "flowering_azalea" => Family::Azalea,
        "wither_rose" => Family::WitherRose,
        "candle" => Family::Candle,
        _ if ends("_candle") => Family::Candle,
        "budding_amethyst" => Family::Budding,
        "amethyst_cluster" => Family::Amethyst,
        _ if ends("_amethyst_bud") => Family::Amethyst,
        "podzol" => Family::Snowy,

        "lectern" => Family::Lectern,
        "respawn_anchor" => Family::Anchor,
        "grindstone" => Family::Grindstone,
        "iron_bars" => Family::Pane,
        "barrel" => Family::LookingAway,
        "end_rod" => Family::ClickedFace,
        _ if ends("_wall_torch") || name == "wall_torch" => Family::WallTorch,
        _ if ends("_coral_block") && !name.starts_with("dead_") => Family::CoralBlock,
        _ if ends("_coral_wall_fan") => Family::CoralWallFan,
        _ if ends("_coral_fan") || ends("_coral") && state.get(WATERLOGGED).is_some() => {
            Family::Coral
        }
        _ if ends("_stairs") => Family::Stairs,
        _ if ends("_slab") => Family::Slab,
        _ if ends("_fence_gate") => Family::FenceGate,
        _ if ends("_fence") => Family::Fence,
        _ if ends("_pane") || ends("_bars") => Family::Pane,
        _ if ends("_wall_hanging_sign") => Family::WallHangingSign,
        _ if ends("_hanging_sign") => Family::CeilingHangingSign,
        _ if ends("_wall_sign") => Family::WallSign,
        _ if ends("_wall_banner") => Family::WallBanner,
        _ if ends("_wall_skull") || ends("_wall_head") => Family::WallSkull,
        _ if ends("_wall") => Family::Wall,
        _ if ends("_trapdoor") => Family::Trapdoor,
        _ if ends("_door") => Family::Door,
        _ if ends("_sign") => Family::StandingSign,
        _ if ends("_banner") => Family::Banner,
        _ if ends("_skull") || ends("_head") => Family::Skull,

        _ if ends("_carpet") => Family::Carpet,
        _ if ends("lantern") => Family::Lantern,
        _ if ends("_shulker_box") || name == "shulker_box" => Family::ShulkerBox,
        _ if ends("_bed") && state.get(PART).is_some() => Family::Bed,
        _ if state.get(DOUBLE_BLOCK_HALF).is_some()
            && matches!(
                name,
                "tall_grass"
                    | "large_fern"
                    | "pitcher_plant"
                    | "sunflower"
                    | "lilac"
                    | "rose_bush"
                    | "peony"
            ) =>
        {
            Family::DoublePlant
        }
        _ if ends("_sapling") => Family::Sapling,
        _ if is_small_plant(name) => Family::Vegetation,
        // Logs, pillars and chains: only an axis, and perhaps water.
        _ if state.get(AXIS).is_some() && only_properties(block, &["axis", "waterlogged"]) => {
            Family::Pillar
        }
        // Families not modelled yet fall back on what most of vanilla's
        // directional blocks do: face away from the player.
        _ if state.get(FACE).is_some() => return None,
        _ if state.with(FACING, Direction::Up).is_some() => Family::LookingAway,
        _ if state.get(FACING).is_some() => Family::HorizontalAway,
        // Light can hold water, but placing it displaces the source.
        "light" => return None,
        _ if state.get(WATERLOGGED).is_some() => Family::Waterloggable,
        _ => return None,
    })
}

fn is_small_plant(name: &str) -> bool {
    matches!(
        name,
        "dandelion"
            | "golden_dandelion"
            | "torchflower"
            | "poppy"
            | "blue_orchid"
            | "allium"
            | "azure_bluet"
            | "red_tulip"
            | "orange_tulip"
            | "white_tulip"
            | "pink_tulip"
            | "oxeye_daisy"
            | "cornflower"
            | "lily_of_the_valley"
            | "short_grass"
            | "fern"
            | "bush"
            | "firefly_bush"
            | "red_shrub"
    )
}

fn only_properties(block: BlockId, allowed: &[&str]) -> bool {
    block
        .default_state()
        .properties()
        .all(|(name, _)| allowed.contains(&name))
}
