//! Tests for block behaviour. The ignored ones check against dumps from
//! vanilla's own classes. The dumps come from a
//! local harness run against Mojang's server jar, which can't be committed,
//! so these tests are ignored and read `GLOWBERRY_VANILLA_DUMP` (a directory)
//! when run by hand.

use glowberry_block_updates::block::nearest_directions;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    path::PathBuf,
};

use glowberry_data::{BlockId, BlockState, ItemId, StaticRegistry, block};
use glowberry_protocol::{
    item::ItemStack,
    packets::block::{BlockHit, BlockPos, DIRECTIONS_3D},
};

use glowberry_data::property::{AXIS, Axis, Direction};

use super::{
    Actor, Behaviour, BlockWorld, Changes, Effect, NeighbourChange, Rules, Support, UseResult,
    horizontal_facing, level::Blocks, player_break, portal, use_item_on, vanilla::*,
};

fn dump(name: &str) -> String {
    let dir = std::env::var("GLOWBERRY_VANILLA_DUMP").expect("set GLOWBERRY_VANILLA_DUMP");
    fs::read_to_string(PathBuf::from(dir).join(name)).expect("readable dump")
}

/// Per state: which faces hold up what, and whether it counts as solid.
/// Each line is `state bits solid`, with bit `face * 3 + support` set for
/// faces in protocol order and supports full, centre, rim.
#[test]
#[ignore = "needs a vanilla dump"]
fn support_matches_vanilla() {
    let rules = Rules::vanilla();
    let mut wrong = BTreeMap::<&str, (usize, String)>::new();
    for line in dump("state_props.txt").lines() {
        let [state, bits, solid] = line
            .split_whitespace()
            .map(|v| v.parse::<u32>().unwrap())
            .collect::<Vec<_>>()[..]
        else {
            continue;
        };
        let state = BlockState(state as u16);
        let mut ours = 0;
        for (face, direction) in DIRECTIONS_3D.into_iter().enumerate() {
            for (kind, support) in [Support::Full, Support::Centre, Support::Rim]
                .into_iter()
                .enumerate()
            {
                if rules.face_supports(state, direction, support) {
                    ours |= 1 << (face * 3 + kind);
                }
            }
        }
        let our_solid = u32::from(rules.counts_as_solid(state));
        if ours != bits || our_solid != solid {
            let entry = wrong.entry(state.block().name()).or_default();
            entry.0 += 1;
            entry.1 = format!("{bits:018b} solid {solid}, ours {ours:018b} solid {our_solid}");
        }
    }
    for (name, (count, example)) in &wrong {
        println!("{name}: {count} states, e.g. {example}");
    }
    assert!(wrong.is_empty(), "{} blocks differ", wrong.len());
}

/// Check both directions: each block belongs to the expected family, and
/// each shared family claims only blocks with that behaviour in vanilla.
#[test]
#[ignore = "needs a vanilla dump"]
fn families_match_vanilla() {
    let rules = Rules::vanilla();
    let blocks = StaticRegistry::get("minecraft:block").unwrap();
    let reference = dump("block_families.txt");
    let mut ancestry = HashMap::new();
    for line in reference.lines() {
        let mut fields = line.split_whitespace();
        let name = fields.next().expect("block id");
        let ids: Vec<_> = fields.collect();
        assert!(
            ancestry.insert(name, ids).is_none(),
            "duplicate block {name}"
        );
    }
    assert_eq!(ancestry.len(), blocks.entries.len());

    // Representative block ids and the ancestor depth of each family in the
    // vanilla probe. More specific behaviour comes first. `None` marks blocks
    // with specialised rules that should fall outside these shared families.
    let family_examples: &[(&str, usize, Option<Family>)] = &[
        ("bubble_column", 0, Some(Family::BubbleColumn)),
        ("nether_portal", 0, Some(Family::Portal)),
        ("acacia_stairs", 0, Some(Family::Stairs)),
        ("acacia_slab", 0, Some(Family::Slab)),
        ("acacia_fence_gate", 0, Some(Family::FenceGate)),
        ("acacia_fence", 0, Some(Family::Fence)),
        ("iron_bars", 0, Some(Family::Pane)),
        ("cobblestone_wall", 0, Some(Family::Wall)),
        ("acacia_trapdoor", 0, Some(Family::Trapdoor)),
        ("acacia_door", 0, Some(Family::Door)),
        ("wall_torch", 0, Some(Family::WallTorch)),
        ("redstone_wall_torch", 0, Some(Family::RedstoneWallTorch)),
        ("redstone_torch", 0, Some(Family::RedstoneTorch)),
        ("torch", 1, Some(Family::Torch)),
        ("acacia_wall_sign", 0, Some(Family::WallSign)),
        ("acacia_sign", 0, Some(Family::StandingSign)),
        ("acacia_wall_hanging_sign", 0, Some(Family::WallHangingSign)),
        ("acacia_hanging_sign", 0, Some(Family::CeilingHangingSign)),
        ("black_wall_banner", 0, Some(Family::WallBanner)),
        ("black_banner", 0, Some(Family::Banner)),
        ("wither_skeleton_skull", 0, None),
        ("wither_skeleton_wall_skull", 0, None),
        ("creeper_wall_head", 0, Some(Family::WallSkull)),
        ("creeper_head", 0, Some(Family::Skull)),
        ("grindstone", 0, Some(Family::Grindstone)),
        ("lever", 0, Some(Family::Lever)),
        ("stone_button", 0, Some(Family::StoneButton)),
        ("oak_button", 0, Some(Family::Button)),
        ("ladder", 0, Some(Family::Ladder)),
        ("lantern", 0, Some(Family::Lantern)),
        ("moss_carpet", 0, Some(Family::Carpet)),
        ("snow", 0, Some(Family::SnowLayer)),
        ("grass_block", 1, Some(Family::Turf)),
        ("podzol", 0, Some(Family::Snowy)),
        ("anvil", 0, Some(Family::Anvil)),
        ("campfire", 0, Some(Family::Campfire)),
        ("hopper", 0, Some(Family::Hopper)),
        ("repeater", 0, Some(Family::Repeater)),
        ("comparator", 0, Some(Family::Comparator)),
        ("rail", 1, Some(Family::Rail)),
        ("trapped_chest", 0, Some(Family::TrappedChest)),
        ("chest", 0, Some(Family::Chest)),
        ("bell", 0, Some(Family::Bell)),
        ("white_bed", 1, Some(Family::Bed)),
        ("tall_seagrass", 0, None),
        ("pitcher_crop", 0, None),
        ("small_dripleaf", 0, None),
        ("large_fern", 0, Some(Family::DoublePlant)),
        ("dead_brain_coral_wall_fan", 0, Some(Family::CoralWallFan)),
        ("brain_coral", 1, Some(Family::Coral)),
        ("wither_rose", 0, Some(Family::WitherRose)),
        ("azalea", 0, Some(Family::Azalea)),
        ("black_candle", 0, Some(Family::Candle)),
        ("amethyst_cluster", 0, Some(Family::Amethyst)),
        ("mangrove_propagule", 0, None),
        ("open_eyeblossom", 0, Some(Family::Eyeblossom)),
        ("allium", 0, Some(Family::Vegetation)),
        ("pink_petals", 0, Some(Family::FlowerBed)),
        ("firefly_bush", 0, Some(Family::Vegetation)),
        ("sweet_berry_bush", 0, Some(Family::Bush)),
        ("acacia_sapling", 0, Some(Family::Sapling)),
        ("fern", 0, Some(Family::Vegetation)),
        ("bush", 0, Some(Family::Vegetation)),
        ("oak_log", 0, Some(Family::Pillar)),
        ("infested_deepslate", 0, Some(Family::Pillar)),
        ("observer", 0, Some(Family::Observer)),
        ("black_shulker_box", 0, Some(Family::ShulkerBox)),
        ("end_rod", 0, Some(Family::ClickedFace)),
        ("lightning_rod", 1, Some(Family::Rod)),
    ];

    let families: Vec<_> = family_examples
        .iter()
        .map(|&(example, depth, family)| (ancestry[example][depth], family))
        .collect();
    let mut wrong = Vec::new();
    for (id, name) in blocks.entries.iter().enumerate() {
        let name = name.strip_prefix("minecraft:").unwrap();
        let expected = families
            .iter()
            .find(|(kind, family)| {
                // Vanilla uses one class for both button timings.
                ancestry[name].contains(kind)
                    && (*family != Some(Family::StoneButton)
                        || glowberry_data::tags::block::STONE_BUTTONS.contains(id as u16))
            })
            .and_then(|&(_, family)| family);
        let ours = rules.behaviour(BlockId(id as u16).default_state());
        let claimed = families
            .iter()
            .any(|&(_, family)| family == Some(ours.family));
        if expected.map_or(claimed, |family| family != ours.family) {
            wrong.push(name);
        }
    }
    assert!(wrong.is_empty(), "blocks in the wrong family: {wrong:?}");
}

#[test]
fn looking_order_matches_vanilla() {
    // Straight ahead to the south, slightly down: south first, down next.
    assert_eq!(
        nearest_directions(0.0, 10.0),
        [
            Direction::South,
            Direction::Down,
            Direction::West,
            Direction::East,
            Direction::Up,
            Direction::North
        ]
    );
    // Looking steeply up while facing east.
    assert_eq!(
        nearest_directions(-90.0, -80.0)[..2],
        [Direction::Up, Direction::East]
    );
    assert_eq!(horizontal_facing(-90.0), Direction::East);
    assert_eq!(horizontal_facing(180.0), Direction::North);
    assert_eq!(horizontal_facing(44.9), Direction::South);
    assert_eq!(horizontal_facing(45.0), Direction::West);
}

/// Blocks in a map, for replaying vanilla's scenarios. Anything unset is air.
#[derive(Default)]
struct Scratch(HashMap<BlockPos, BlockState>);

impl Blocks<crate::world::World> for Scratch {
    fn block(&self, pos: BlockPos) -> BlockState {
        self.0.get(&pos).copied().unwrap_or(block::AIR)
    }

    fn set_block(&mut self, pos: BlockPos, state: BlockState) -> Option<BlockState> {
        let old = match state.data().is_air() {
            true => self.0.remove(&pos),
            false => self.0.insert(pos, state),
        };
        Some(old.unwrap_or(block::AIR))
    }
}

/// A state as `name[key=value,...]`, for reading failures.
fn describe(state: BlockState) -> String {
    let props: Vec<String> = state
        .properties()
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    format!("{}[{}]", state.block().name(), props.join(","))
}

/// One click (and maybe a break) as vanilla ran it.
#[derive(Default)]
struct Scenario {
    name: String,
    before: Vec<(BlockPos, BlockState)>,
    after: BTreeMap<(i32, i32, i32), BlockState>,
    player: ([f64; 3], f32, f32, bool),
    item: u16,
    hit: Option<BlockHit>,
    done: bool,
    broken: Option<BlockPos>,
}

fn scenarios(text: &str) -> Vec<Scenario> {
    let mut all = Vec::new();
    let mut current = Scenario::default();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let tag = parts.next().unwrap_or_default();
        let rest: Vec<&str> = parts.collect();
        let int = |i: usize| rest[i].parse::<i32>().unwrap();
        let pos = || BlockPos {
            x: int(0),
            y: int(1),
            z: int(2),
        };
        match tag {
            "S" => current.name = rest[1].to_owned(),
            "B" => current.before.push((pos(), BlockState(int(3) as u16))),
            "A" => {
                current
                    .after
                    .insert((int(0), int(1), int(2)), BlockState(int(3) as u16));
            }
            "P" => {
                let f = |i: usize| rest[i].parse::<f64>().unwrap();
                current.player = (
                    [f(0), f(1), f(2)],
                    f(3) as f32,
                    f(4) as f32,
                    rest[5] == "true",
                );
            }
            "I" => current.item = int(0) as u16,
            "H" => {
                let f = |i: usize| rest[i].parse::<f32>().unwrap();
                current.hit = Some(BlockHit {
                    pos: pos(),
                    face: DIRECTIONS_3D[int(3) as usize],
                    cursor: [f(4), f(5), f(6)],
                    inside: false,
                    world_border: false,
                });
            }
            "R" => current.done = rest[0] == "done",
            "X" => current.broken = Some(pos()),
            "E" => all.push(std::mem::take(&mut current)),
            _ => {}
        }
    }
    all
}

/// Items whose blocks have placement rules of their own that aren't modelled
/// yet, so the replay skips them.
const UNMODELLED: &[&str] = &[
    "bamboo",
    "big_dripleaf",
    "small_dripleaf",
    "cactus",
    "sugar_cane",
    "kelp",
    "seagrass",
    "sea_pickle",
    "mangrove_propagule",
    "pink_petals",
    "pointed_dripstone",
    "scaffolding",
    "vine",
    "glow_lichen",
    "sculk_vein",
];

/// Replays vanilla's random placements and breaks (`placement.txt`) and
/// checks every block around them ends up the same.
#[test]
#[ignore = "needs a vanilla dump"]
fn placement_matches_vanilla() {
    let rules = Rules::vanilla();
    let empty = ItemStack::EMPTY;
    let mut wrong = BTreeMap::<String, (usize, String)>::new();
    let all = scenarios(&dump("placement.txt"));
    for scenario in all
        .iter()
        .filter(|s| !UNMODELLED.contains(&s.name.as_str()))
    {
        let mut store = Scratch::default();
        for &(pos, state) in &scenario.before {
            store.set_block(pos, state);
        }
        let mut changes = Changes::default();
        let mut level = BlockWorld::new(&mut store, &rules, &mut changes);
        let item = ItemStack::new(ItemId(scenario.item), 1, None);
        let (position, yaw, pitch, sneaking) = scenario.player;
        let actor = Actor {
            entity_id: 1,
            position,
            yaw,
            pitch,
            sneaking,
            eye_height: if sneaking { 1.27 } else { 1.62 },
            main_hand: &item,
            off_hand: &empty,
            creative: true,
            reach: 5.0,
            hungry: false,
            may_build: true,
            can_edit: true,
            operator: false,
            text_filtering: false,
        };
        let result = use_item_on(
            &mut level,
            &actor,
            &item,
            glowberry_protocol::packets::block::Hand::Main,
            scenario.hit.unwrap(),
            &[],
        );
        let mut key = format!("place {}", scenario.name);
        if let Some(pos) = scenario.broken {
            key = format!("break {}", level.block(pos).block().name());
            player_break(&mut level, &actor, pos, true);
        }
        let ours: BTreeMap<_, _> = store.0.iter().map(|(p, &s)| ((p.x, p.y, p.z), s)).collect();
        let mut diff = Vec::new();
        for pos in ours
            .keys()
            .chain(scenario.after.keys())
            .collect::<BTreeSet<_>>()
        {
            let (a, b) = (scenario.after.get(pos), ours.get(pos));
            if a != b {
                let show = |s: Option<&BlockState>| s.map_or("air".into(), |&s| describe(s));
                diff.push(format!("{pos:?} vanilla {} ours {}", show(a), show(b)));
            }
        }
        let done = matches!(
            result,
            UseResult::Done | UseResult::DefaultAction | UseResult::Placed(_)
        );
        if done != scenario.done && scenario.broken.is_none() {
            diff.push(format!("vanilla done {}, ours {result:?}", scenario.done));
        }
        if !diff.is_empty() {
            let entry = wrong.entry(key).or_default();
            entry.0 += 1;
            entry.1 = format!("scenario {}: {}", scenario.name, diff.join("; "));
        }
    }
    for (key, (count, example)) in &wrong {
        println!("{key}: {count} wrong, e.g. {example}");
    }
    let failures: usize = wrong.values().map(|(count, _)| count).sum();
    assert_eq!(failures, 0, "{failures} of {} scenarios differ", all.len());
}

fn state(text: &str) -> BlockState {
    text.parse().unwrap_or_else(|e| panic!("{text}: {e}"))
}

fn at(x: i32, y: i32, z: i32) -> BlockPos {
    BlockPos { x, y, z }
}

/// A creative player at the origin, looking along `yaw` and `pitch`.
struct Player {
    yaw: f32,
    pitch: f32,
    sneaking: bool,
}

const LOOKING_SOUTH: Player = Player {
    yaw: 0.0,
    pitch: 30.0,
    sneaking: false,
};
const LOOKING_NORTH: Player = Player {
    yaw: 180.0,
    ..LOOKING_SOUTH
};

impl Player {
    fn actor<'a>(&self, item: &'a ItemStack, empty: &'a ItemStack) -> Actor<'a> {
        Actor {
            entity_id: 7,
            position: [0.5, 0.0, 3.5],
            yaw: self.yaw,
            pitch: self.pitch,
            sneaking: self.sneaking,
            eye_height: if self.sneaking { 1.27 } else { 1.62 },
            main_hand: item,
            off_hand: empty,
            creative: true,
            reach: 5.0,
            hungry: false,
            may_build: true,
            can_edit: true,
            operator: false,
            text_filtering: false,
        }
    }

    /// Clicks `face` of the block at `pos` holding `item` (empty handed if
    /// `""`), with the cursor at `cursor` within that block.
    fn click(
        &self,
        store: &mut Scratch,
        item: &str,
        pos: BlockPos,
        face: Direction,
        cursor: [f32; 3],
    ) -> UseResult {
        let rules = Rules::vanilla();
        let mut changes = Changes::default();
        let mut level = BlockWorld::new(store, &rules, &mut changes);
        let item = match item {
            "" => ItemStack::EMPTY,
            name => ItemStack::new(ItemId::from_name(name).unwrap(), 1, None),
        };
        let empty = ItemStack::EMPTY;
        let hit = BlockHit {
            pos,
            face,
            cursor,
            inside: false,
            world_border: false,
        };
        use_item_on(
            &mut level,
            &self.actor(&item, &empty),
            &item,
            glowberry_protocol::packets::block::Hand::Main,
            hit,
            &[],
        )
    }
}

fn world(blocks: &[(BlockPos, &str)]) -> Scratch {
    let mut store = Scratch::default();
    for &(pos, text) in blocks {
        store.set_block(pos, state(text));
    }
    store
}

const TOP: [f32; 3] = [0.5, 1.0, 0.5];

#[test]
fn slab_placed_into_a_bottom_slab_makes_a_double() {
    let mut store = world(&[(at(0, 0, 0), "stone_slab[type=bottom]")]);
    let result = LOOKING_SOUTH.click(
        &mut store,
        "stone_slab",
        at(0, 0, 0),
        Direction::Up,
        [0.5, 0.5, 0.5],
    );
    assert_eq!(result, UseResult::Placed(at(0, 0, 0)));
    assert_eq!(store.block(at(0, 0, 0)), state("stone_slab[type=double]"));
}

#[test]
fn stair_turns_an_outer_corner_against_a_sideways_stair_ahead() {
    let mut store = world(&[
        (at(0, -1, 0), "stone"),
        (at(0, 0, -1), "oak_stairs[facing=east]"),
    ]);
    LOOKING_NORTH.click(&mut store, "oak_stairs", at(0, -1, 0), Direction::Up, TOP);
    assert_eq!(
        store.block(at(0, 0, 0)),
        state("oak_stairs[facing=north,shape=outer_right]")
    );
    assert_eq!(store.block(at(0, 0, -1)), state("oak_stairs[facing=east]"));
}

#[test]
fn fence_joins_stone_but_not_a_pumpkin() {
    let mut store = world(&[
        (at(0, -1, 0), "stone"),
        (at(1, 0, 0), "stone"),
        (at(-1, 0, 0), "carved_pumpkin"),
    ]);
    LOOKING_SOUTH.click(&mut store, "oak_fence", at(0, -1, 0), Direction::Up, TOP);
    assert_eq!(store.block(at(0, 0, 0)), state("oak_fence[east=true]"));
}

#[test]
fn wall_between_walls_drops_its_post_and_grows_tall_under_a_block() {
    let walls = [
        (at(0, -1, 0), "stone"),
        (at(-1, 0, 0), "cobblestone_wall"),
        (at(1, 0, 0), "cobblestone_wall"),
    ];
    let mut open = world(&walls);
    LOOKING_SOUTH.click(
        &mut open,
        "cobblestone_wall",
        at(0, -1, 0),
        Direction::Up,
        TOP,
    );
    assert_eq!(
        open.block(at(0, 0, 0)),
        state("cobblestone_wall[east=low,west=low,up=false]")
    );
    // The neighbours turn to meet it, keeping their posts at the ends.
    assert_eq!(
        open.block(at(1, 0, 0)),
        state("cobblestone_wall[west=low,up=true]")
    );

    let mut covered = world(&walls);
    covered.set_block(at(0, 1, 0), state("stone"));
    LOOKING_SOUTH.click(
        &mut covered,
        "cobblestone_wall",
        at(0, -1, 0),
        Direction::Up,
        TOP,
    );
    assert_eq!(
        covered.block(at(0, 0, 0)),
        state("cobblestone_wall[east=tall,west=tall,up=false]")
    );
}

/// The probe changes the block above every possible wall connection pattern.
#[test]
#[ignore = "needs tools/block-probe output"]
fn wall_posts_match_vanilla() {
    let rules = Rules::vanilla();
    let mut store = world(&[]);
    let mut changes = Changes::default();
    let level = BlockWorld::new(&mut store, &rules, &mut changes);
    let dump = dump("wall_posts.txt");
    assert!(!dump.is_empty());
    for line in dump.lines() {
        let [wall, above, expected] = line.split_whitespace().collect::<Vec<_>>()[..] else {
            panic!("invalid wall probe row {line}");
        };
        let wall = BlockState(wall.parse().unwrap());
        let above = BlockState(above.parse().unwrap());
        let update = NeighbourChange {
            pos: at(0, 0, 0),
            state: wall,
            direction: Direction::Up,
            neighbour: above,
        };
        let actual = (Behaviour::WALL.reshape)(&level, update);
        assert_eq!(
            actual.get(glowberry_data::property::UP),
            Some(expected.parse::<bool>().unwrap()),
            "wall {}, above {}",
            describe(wall),
            describe(above),
        );
    }
}

#[test]
fn chest_pairs_with_a_lone_chest_alongside() {
    let mut store = world(&[
        (at(0, -1, 0), "stone"),
        (at(1, 0, 0), "chest[facing=north]"),
    ]);
    LOOKING_SOUTH.click(&mut store, "chest", at(0, -1, 0), Direction::Up, TOP);
    assert_eq!(
        store.block(at(0, 0, 0)),
        state("chest[facing=north,type=left]")
    );
    assert_eq!(
        store.block(at(1, 0, 0)),
        state("chest[facing=north,type=right]")
    );
}

#[test]
fn torch_clicked_on_a_side_goes_on_the_wall() {
    let mut store = world(&[(at(0, 0, 0), "stone")]);
    LOOKING_SOUTH.click(
        &mut store,
        "torch",
        at(0, 0, 0),
        Direction::East,
        [1.0, 0.5, 0.5],
    );
    assert_eq!(store.block(at(1, 0, 0)), state("wall_torch[facing=east]"));
}

#[test]
fn snow_needs_a_full_top() {
    let mut store = world(&[(at(0, 0, 0), "oak_fence"), (at(2, 0, 0), "stone")]);
    let fence = LOOKING_SOUTH.click(&mut store, "snow", at(0, 0, 0), Direction::Up, TOP);
    assert_eq!(fence, UseResult::Refused);
    LOOKING_SOUTH.click(&mut store, "snow", at(2, 0, 0), Direction::Up, TOP);
    assert_eq!(store.block(at(2, 1, 0)), state("snow[layers=1]"));
}

#[test]
fn door_places_both_halves_and_breaks_as_one() {
    let mut store = world(&[(at(0, -1, 0), "stone")]);
    // A click left of centre, seen from behind, hinges the door on the right.
    LOOKING_SOUTH.click(
        &mut store,
        "oak_door",
        at(0, -1, 0),
        Direction::Up,
        [0.25, 1.0, 0.5],
    );
    let lower = state("oak_door[facing=south,half=lower,hinge=right]");
    assert_eq!(store.block(at(0, 0, 0)), lower);
    assert_eq!(
        store.block(at(0, 1, 0)),
        state("oak_door[facing=south,half=upper,hinge=right]")
    );

    let rules = Rules::vanilla();
    let mut changes = Changes::default();
    let mut level = BlockWorld::new(&mut store, &rules, &mut changes);
    let (hand, empty) = (ItemStack::EMPTY, ItemStack::EMPTY);
    let actor = LOOKING_SOUTH.actor(&hand, &empty);
    assert!(player_break(&mut level, &actor, at(0, 1, 0), true).is_some());
    // As in vanilla: the lower half goes first, without drops, which knocks
    // out the upper half for everyone; then the breaker's own events, which
    // their client already showed.
    let events: Vec<_> = level
        .effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Event { except, event } => Some((*except, event.data)),
            _ => None,
        })
        .collect();
    let id = |text| i32::from(state(text).id());
    let upper = id("oak_door[facing=south,half=upper,hinge=right]");
    assert_eq!(
        events,
        [
            (None, upper),
            (Some(7), id("oak_door[facing=south,half=lower,hinge=right]")),
            (Some(7), upper)
        ]
    );
    assert_eq!(store.block(at(0, 0, 0)), block::AIR);
    assert_eq!(store.block(at(0, 1, 0)), block::AIR);
}

#[test]
fn breaking_the_upper_half_in_survival_can_drop_the_lower_half() {
    let rules = Rules::vanilla();
    let hand = ItemStack::EMPTY;
    let actor = Actor {
        creative: false,
        reach: 5.0,
        ..LOOKING_SOUTH.actor(&hand, &hand)
    };
    let base = at(0, 0, 0);
    let top = at(0, 1, 0);
    for (lower, upper) in [
        ("oak_door[half=lower]", "oak_door[half=upper]"),
        ("lilac[half=lower]", "lilac[half=upper]"),
    ] {
        let mut store = world(&[(at(0, -1, 0), "dirt"), (base, lower), (top, upper)]);
        let mut changes = Changes::default();
        let mut level = BlockWorld::new(&mut store, &rules, &mut changes);

        assert_eq!(
            player_break(&mut level, &actor, top, true),
            Some((state(upper), true))
        );
        assert_eq!(level.block(base), block::AIR);
        assert_eq!(level.block(top), block::AIR);
        assert!(level.effects.iter().any(|effect| matches!(
            effect,
            Effect::Drops { pos, state: broken } if *pos == base && *broken == state(lower)
        )));
    }
}

#[test]
fn breaking_a_bed_foot_in_survival_drops_the_bed() {
    let rules = Rules::vanilla();
    let hand = ItemStack::EMPTY;
    let actor = Actor {
        creative: false,
        reach: 5.0,
        ..LOOKING_SOUTH.actor(&hand, &hand)
    };
    let dropped = |level: &BlockWorld<'_>, at_pos| {
        level
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::Drops { pos, .. } if *pos == at_pos))
    };

    // Only a bed's head has loot, so breaking the foot must leave the head to
    // break, and drop, through the neighbour update.
    let (foot, head) = (at(0, 0, 0), at(0, 0, 1));
    let mut store = world(&[
        (foot, "white_bed[facing=south,part=foot]"),
        (head, "white_bed[facing=south,part=head]"),
    ]);
    let mut changes = Changes::default();
    let mut level = BlockWorld::new(&mut store, &rules, &mut changes);
    assert!(player_break(&mut level, &actor, foot, true).is_some());
    assert_eq!(level.block(head), block::AIR);
    assert!(dropped(&level, head));
}

/// Compare the state immediately after the pre-break hook and again after
/// vanilla's full break, so clearing both blocks in a different order fails.
#[test]
#[ignore = "needs tools/block-probe output"]
fn tall_breaks_match_vanilla() {
    let rules = Rules::vanilla();
    let base = at(0, 0, 0);
    let top = at(0, 1, 0);
    let hand = ItemStack::EMPTY;
    let dump = dump("tall_breaks.txt");
    assert!(!dump.is_empty());
    for line in dump.lines() {
        let [
            mode,
            lower,
            upper,
            hits_top,
            after_hook,
            final_lower,
            final_upper,
        ] = line.split_whitespace().collect::<Vec<_>>()[..]
        else {
            panic!("invalid tall block probe row {line}");
        };
        let parse_state = |value: &str| BlockState(value.parse().unwrap());
        let (lower, upper) = (parse_state(lower), parse_state(upper));
        let clicked = if hits_top.parse::<bool>().unwrap() {
            top
        } else {
            base
        };
        let actor = Actor {
            creative: mode == "creative",
            reach: 5.0,
            ..LOOKING_SOUTH.actor(&hand, &hand)
        };
        let fixture = || {
            Scratch(HashMap::from([
                (at(0, -1, 0), state("dirt")),
                (base, lower),
                (top, upper),
            ]))
        };
        let mut changes = Changes::default();
        let mut store = fixture();
        let mut level = BlockWorld::new(&mut store, &rules, &mut changes);
        let hit = level.block(clicked);
        (rules.behaviour(hit).before_break)(&mut level, clicked, hit, &actor);
        assert_eq!(level.block(base), parse_state(after_hook), "{line}");

        let mut store = fixture();
        let mut level = BlockWorld::new(&mut store, &rules, &mut changes);
        assert!(
            player_break(&mut level, &actor, clicked, true).is_some(),
            "{line}"
        );
        assert_eq!(level.block(base), parse_state(final_lower), "{line}");
        assert_eq!(level.block(top), parse_state(final_upper), "{line}");
    }
}

#[test]
fn torch_comes_away_with_the_block_under_it() {
    let mut store = world(&[(at(0, 0, 0), "stone"), (at(0, 1, 0), "torch")]);
    let rules = Rules::vanilla();
    let mut changes = Changes::default();
    let mut level = BlockWorld::new(&mut store, &rules, &mut changes);
    let (hand, empty) = (ItemStack::EMPTY, ItemStack::EMPTY);
    player_break(
        &mut level,
        &LOOKING_SOUTH.actor(&hand, &empty),
        at(0, 0, 0),
        true,
    );
    assert_eq!(store.block(at(0, 1, 0)), block::AIR);
}

#[test]
fn doors_and_gates_swing_on_a_click_unless_iron_or_sneaking() {
    let mut store = world(&[
        (at(0, 0, 0), "oak_door[half=lower]"),
        (at(0, 1, 0), "oak_door[half=upper]"),
        (at(2, 0, 0), "iron_door[half=lower]"),
        (at(2, 1, 0), "iron_door[half=upper]"),
        (at(4, 0, 0), "oak_fence_gate[facing=north]"),
    ]);
    let side = [0.5, 0.5, 0.0];
    let result = LOOKING_SOUTH.click(&mut store, "", at(0, 1, 0), Direction::North, side);
    assert_eq!(result, UseResult::DefaultAction);
    assert_eq!(
        store.block(at(0, 0, 0)),
        state("oak_door[half=lower,open=true]")
    );
    assert_eq!(
        store.block(at(0, 1, 0)),
        state("oak_door[half=upper,open=true]")
    );

    // Iron only answers to redstone, so an empty hand does nothing.
    let result = LOOKING_SOUTH.click(&mut store, "", at(2, 0, 0), Direction::North, side);
    assert_eq!(result, UseResult::Ignored);
    assert_eq!(store.block(at(2, 0, 0)), state("iron_door[half=lower]"));

    // A closed gate facing the player swings round to open away from them.
    LOOKING_SOUTH.click(&mut store, "", at(4, 0, 0), Direction::North, side);
    let gate = state("oak_fence_gate[facing=south,open=true]");
    assert_eq!(store.block(at(4, 0, 0)), gate);

    // Sneaking with something in hand skips the door and places against it.
    let sneaking = Player {
        sneaking: true,
        ..LOOKING_SOUTH
    };
    sneaking.click(&mut store, "stone", at(0, 0, 0), Direction::North, side);
    assert_eq!(store.block(at(0, 0, -1)), state("stone"));
    assert_eq!(
        store.block(at(0, 0, 0)),
        state("oak_door[half=lower,open=true]")
    );
}

#[test]
fn levers_flip_buttons_spring_back_and_chests_take_the_click() {
    let mut store = world(&[
        (at(0, 0, 0), "stone"),
        (at(0, 1, 0), "lever[face=floor]"),
        (at(2, 1, 0), "stone_button[face=floor]"),
        (at(4, 0, 0), "chest"),
    ]);
    let rules = Rules::vanilla();
    let mut changes = Changes::default();
    let mut level = BlockWorld::new(&mut store, &rules, &mut changes);
    let (hand, empty) = (ItemStack::EMPTY, ItemStack::EMPTY);
    let actor = LOOKING_SOUTH.actor(&hand, &empty);
    let lever = level.block(at(0, 1, 0));
    assert!((rules.interact(lever))(
        &mut level,
        at(0, 1, 0),
        lever,
        &actor
    ));
    assert_eq!(
        level.block(at(0, 1, 0)),
        state("lever[face=floor,powered=true]")
    );

    // A stone button stays in for 20 ticks, then its tick lets it out.
    let button = level.block(at(2, 1, 0));
    assert!((rules.interact(button))(
        &mut level,
        at(2, 1, 0),
        button,
        &actor
    ));
    let pressed = level.block(at(2, 1, 0));
    assert_eq!(pressed, state("stone_button[face=floor,powered=true]"));
    assert!(level.effects.iter().any(|e| matches!(
        e,
        Effect::ScheduleTick { pos, delay: 20, .. } if *pos == at(2, 1, 0)
    )));
    (rules.behaviour(pressed).scheduled_tick)(&mut level, at(2, 1, 0), pressed);
    assert_eq!(level.block(at(2, 1, 0)), state("stone_button[face=floor]"));
    drop(level);

    // The held block isn't placed against a chest unless the player sneaks.
    let top = [0.5, 1.0, 0.5];
    let result = LOOKING_SOUTH.click(&mut store, "stone", at(4, 0, 0), Direction::Up, top);
    assert_eq!(result, UseResult::DefaultAction);
    assert_eq!(store.block(at(4, 1, 0)), block::AIR);
    let sneaking = Player {
        sneaking: true,
        ..LOOKING_SOUTH
    };
    let result = sneaking.click(&mut store, "stone", at(4, 0, 0), Direction::Up, top);
    assert_eq!(result, UseResult::Placed(at(4, 1, 0)));
    assert_eq!(store.block(at(4, 1, 0)), state("stone"));
}

#[test]
fn end_portal_needs_twelve_eyes_facing_in() {
    let mut store = Scratch::default();
    for along in -1..=1 {
        for (pos, facing) in [
            (at(along, 0, -2), "south"),
            (at(along, 0, 2), "north"),
            (at(-2, 0, along), "east"),
            (at(2, 0, along), "west"),
        ] {
            store.set_block(
                pos,
                state(&format!("end_portal_frame[eye=true,facing={facing}]")),
            );
        }
    }
    let last = at(-2, 0, 1);
    let wrong = at(0, 0, 2);
    store.set_block(last, state("end_portal_frame[eye=false,facing=east]"));
    store.set_block(wrong, state("end_portal_frame[eye=true,facing=south]"));
    let click = |store: &mut Scratch| {
        LOOKING_SOUTH.click(store, "ender_eye", last, Direction::Up, [0.5, 0.8125, 0.5])
    };
    assert_eq!(click(&mut store), UseResult::Consumed);
    assert_eq!(
        store.block(last),
        state("end_portal_frame[eye=true,facing=east]")
    );
    assert_eq!(store.block(at(0, 0, 0)), block::AIR);

    store.set_block(wrong, state("end_portal_frame[eye=true,facing=north]"));
    store.set_block(last, state("end_portal_frame[eye=false,facing=east]"));
    store.set_block(at(0, 0, 0), block::STONE);
    assert_eq!(click(&mut store), UseResult::Consumed);
    for x in -1..=1 {
        for z in -1..=1 {
            assert_eq!(store.block(at(x, 0, z)), block::END_PORTAL);
        }
    }

    let rules = Rules::vanilla();
    let mut changes = Changes::default();
    let mut level = BlockWorld::new(&mut store, &rules, &mut changes);
    let mut actor = LOOKING_SOUTH.actor(&ItemStack::EMPTY, &ItemStack::EMPTY);
    actor.creative = false;
    assert!(super::player_break(&mut level, &actor, last, true).is_none());
    assert!(super::player_break(&mut level, &actor, at(0, 0, 0), true).is_none());
}

/// The columns in the vanilla probe lose exactly one segment per block
/// tick. The drop is rolled from the segment that actually broke.
#[test]
fn plant_columns_break_one_segment_per_tick() {
    use crate::{
        loot::{Breaking, block_drops},
        rng::Rng,
    };

    let rules = Rules::vanilla();
    let mut random = Rng::seeded(1);
    for (bottom, middle, tip, base, drop, fluid) in [
        (
            "sugar_cane",
            "sugar_cane",
            "sugar_cane",
            "sand",
            "minecraft:sugar_cane",
            block::AIR,
        ),
        (
            "cactus",
            "cactus",
            "cactus",
            "sand",
            "minecraft:cactus",
            block::AIR,
        ),
        (
            "kelp_plant",
            "kelp_plant",
            "kelp",
            "stone",
            "minecraft:kelp",
            block::WATER,
        ),
        (
            "bamboo",
            "bamboo",
            "bamboo",
            "dirt",
            "minecraft:bamboo",
            block::AIR,
        ),
    ] {
        let base_at = at(0, 0, 0);
        let column = [at(0, 1, 0), at(0, 2, 0), at(0, 3, 0)];
        let expected = [state(bottom), state(middle), state(tip)];
        let mut store = world(&[
            (base_at, base),
            (at(0, 0, 1), "water"),
            (column[0], bottom),
            (column[1], middle),
            (column[2], tip),
        ]);
        let mut changes = Changes::default();
        let mut level = BlockWorld::new(&mut store, &rules, &mut changes);
        level.set_block(base_at, block::AIR, super::flags::DEFAULT);
        assert_eq!(column.map(|pos| level.block(pos)), expected);
        for (i, pos) in column.into_iter().enumerate() {
            let ticks: Vec<_> = std::mem::take(&mut level.effects)
                .into_iter()
                .filter_map(|effect| match effect {
                    Effect::ScheduleTick { pos, block, delay } => Some((pos, block, delay)),
                    Effect::Drops { .. } => panic!("plant dropped before its tick"),
                    _ => None,
                })
                .collect();
            assert_eq!(ticks, [(pos, expected[i].block(), 1)]);
            (rules.behaviour(expected[i]).scheduled_tick)(&mut level, pos, expected[i]);
            let drops: Vec<_> = level
                .effects
                .iter()
                .filter_map(|effect| {
                    if let Effect::Drops { pos, state } = *effect {
                        Some((pos, state))
                    } else {
                        None
                    }
                })
                .collect();
            assert_eq!(drops, [(pos, expected[i])]);
            level
                .effects
                .retain(|effect| !matches!(effect, Effect::Drops { .. }));
            let loot = block_drops(
                &Breaking {
                    pos,
                    state: expected[i],
                    tool: &ItemStack::EMPTY,
                    metadata: None,
                    breaker: false,
                    luck: 0.0,
                    explosion_radius: None,
                    block_at: &|at| level.block(at),
                    stage: None,
                },
                &mut random,
            );
            assert_eq!(loot.len(), 1);
            assert_eq!(loot[0].item().name(), drop);
            assert_eq!(loot[0].count(), 1);
            assert_eq!(level.block(pos), fluid);
            assert_eq!(
                column[i + 1..]
                    .iter()
                    .map(|&pos| level.block(pos))
                    .collect::<Vec<_>>(),
                expected[i + 1..],
            );
        }
    }
}

#[test]
fn vine_loses_only_the_unsupported_face_then_breaks_its_column() {
    let stem = at(0, 2, 0);
    let lower = at(0, 1, 0);
    let north = at(0, 2, -1);
    let west = at(-1, 2, 0);
    let mut store = world(&[
        (stem, "vine[north=true,west=true]"),
        (lower, "vine[north=true]"),
        (north, "stone"),
        (west, "stone"),
    ]);
    let rules = Rules::vanilla();
    let mut changes = Changes::default();
    let mut level = BlockWorld::new(&mut store, &rules, &mut changes);
    level.set_block(west, block::AIR, super::flags::DEFAULT);
    assert_eq!(level.block(stem), state("vine[north=true]"));
    assert_eq!(level.block(lower), state("vine[north=true]"));
    level.set_block(north, block::AIR, super::flags::DEFAULT);
    assert_eq!(level.block(stem), block::AIR);
    assert_eq!(level.block(lower), block::AIR);
    assert!(
        !level
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::ScheduleTick { .. }))
    );
}

#[test]
fn waterlogged_roots_and_last_lichen_face_leave_a_source() {
    let roots = at(0, 1, 0);
    let lichen = at(2, 1, 0);
    let ceiling = at(0, 2, 0);
    let east = at(3, 1, 0);
    let mut store = world(&[
        (roots, "hanging_roots[waterlogged=true]"),
        (lichen, "glow_lichen[east=true,waterlogged=true]"),
        (ceiling, "stone"),
        (east, "stone"),
    ]);
    let rules = Rules::vanilla();
    let mut changes = Changes::default();
    let mut level = BlockWorld::new(&mut store, &rules, &mut changes);
    level.set_block(ceiling, block::AIR, super::flags::DEFAULT);
    level.set_block(east, block::AIR, super::flags::DEFAULT);
    assert_eq!(level.block(roots), block::WATER);
    assert_eq!(level.block(lichen), block::WATER);
}

fn place_rose(soil: &str) -> bool {
    let base = at(0, 0, 0);
    let mut store = world(&[(base, soil)]);
    let placed = LOOKING_SOUTH.click(&mut store, "wither_rose", base, Direction::Up, TOP);
    placed == UseResult::Placed(at(0, 1, 0)) && store.block(at(0, 1, 0)) == block::WITHER_ROSE
}

#[test]
fn wither_roses_take_root_on_soul_sand() {
    assert!(place_rose("soul_sand"));
    assert!(!place_rose("stone"));
}

#[test]
fn wither_soils_match_vanilla() {
    let Ok(file) = std::env::var("GLOWBERRY_WITHER_OUTCOMES") else {
        return;
    };
    for line in fs::read_to_string(file).unwrap().lines() {
        if let Some(row) = line.strip_prefix("soil ") {
            let (soil, planted) = row.split_once(' ').unwrap();
            assert_eq!(place_rose(soil), planted.parse::<bool>().unwrap(), "{soil}");
        }
    }
}

#[test]
fn plant_placement_checks_soil_and_water() {
    let bare = at(0, 0, 0);
    let crop = at(1, 0, 0);
    let sand = at(2, 0, 0);
    let mut store = world(&[(bare, "stone"), (crop, "farmland"), (sand, "sand")]);
    for (item, pos, want) in [
        ("wheat_seeds", bare, UseResult::Refused),
        ("wheat_seeds", crop, UseResult::Placed(at(1, 1, 0))),
        ("sugar_cane", sand, UseResult::Refused),
        ("kelp", bare, UseResult::Refused),
    ] {
        assert_eq!(
            LOOKING_SOUTH.click(&mut store, item, pos, Direction::Up, TOP),
            want
        );
    }
    store.set_block(at(2, 0, 1), block::WATER);
    assert_eq!(
        LOOKING_SOUTH.click(&mut store, "sugar_cane", sand, Direction::Up, TOP),
        UseResult::Placed(at(2, 1, 0))
    );
    store.set_block(at(0, 1, 0), block::WATER);
    assert_eq!(
        LOOKING_SOUTH.click(&mut store, "kelp", bare, Direction::Up, TOP),
        UseResult::Placed(at(0, 1, 0))
    );
}

#[test]
fn decoration_fluid_writes_keep_the_existing_support_rules() {
    let ground = at(0, 0, 0);
    let kelp = at(0, 1, 0);
    let mut store = world(&[(ground, "sand"), (kelp, "kelp")]);
    let rules = Rules::vanilla();
    let mut changes = Changes::default();
    let mut level = BlockWorld::for_generation(&mut store, &rules, &mut changes);
    level.set_block(ground, block::WATER, super::flags::SEND);
    assert_eq!(level.block(kelp).block(), block::KELP.block());
    assert!(!level.effects.iter().any(|effect| match effect {
        Effect::ScheduleTick { pos, .. } | Effect::ScheduleFluid { pos, .. } => *pos == kelp,
        _ => false,
    }));
}

/// Obsidian around `width` by `height` blocks of air, without corners,
/// standing along `axis` with the inside's lowest block at 1, 1, 0.
fn portal_frame(axis: Axis, width: i32, height: i32) -> Scratch {
    let mut store = Scratch::default();
    for across in 0..=width + 1 {
        for y in 0..=height + 1 {
            let side = across == 0 || across == width + 1;
            let level = y == 0 || y == height + 1;
            if side != level {
                store.set_block(
                    portal::along(axis, at(1, y, 0), across - 1),
                    block::OBSIDIAN,
                );
            }
        }
    }
    store
}

/// Strikes flint and steel on the frame's floor and returns how many
/// portal blocks there are.
fn light(store: &mut Scratch) -> usize {
    LOOKING_SOUTH.click(store, "flint_and_steel", at(1, 0, 0), Direction::Up, TOP);
    store.0.values().filter(|&&s| portal::is_portal(s)).count()
}

#[test]
fn frames_light_from_two_by_three_to_twenty_one_a_side() {
    for (width, height, lights) in [
        (2, 3, true),
        (21, 21, true),
        (1, 3, false),
        (2, 2, false),
        (22, 3, false),
        (2, 22, false),
    ] {
        for axis in [Axis::X, Axis::Z] {
            let mut store = portal_frame(axis, width, height);
            let lit = if lights { width * height } else { 0 };
            assert_eq!(light(&mut store), lit as usize, "{width} by {height}");
            let inside = store.block(at(1, 1, 0));
            if lights {
                assert_eq!(inside.get(AXIS), Some(axis));
            } else {
                // The fire burns on the obsidian all the same.
                assert_eq!(inside.block(), block::FIRE.block());
            }
        }
    }
}

#[test]
fn a_frame_with_something_in_it_stays_dark() {
    let mut store = portal_frame(Axis::X, 2, 3);
    store.set_block(at(2, 3, 0), state("cobweb"));
    assert_eq!(light(&mut store), 0);
}

#[test]
fn a_portal_goes_out_with_its_frame_but_not_with_what_is_in_front() {
    let mut store = portal_frame(Axis::X, 3, 4);
    assert_eq!(light(&mut store), 12);
    let gate = portal::Gate::around(|pos| store.block(pos), at(3, 4, 0));
    assert_eq!(
        gate,
        Some(portal::Gate {
            axis: Axis::X,
            corner: at(1, 1, 0),
            width: 3,
            height: 4
        })
    );

    let rules = Rules::vanilla();
    let mut changes = Changes::default();
    let mut level = BlockWorld::new(&mut store, &rules, &mut changes);
    level.set_block(at(2, 2, 1), block::STONE, super::flags::DEFAULT);
    level.set_block(at(2, 2, 1), block::AIR, super::flags::DEFAULT);
    assert!(portal::is_portal(level.block(at(2, 2, 0))));
    level.set_block(at(0, 3, 0), block::AIR, super::flags::DEFAULT);
    assert!(store.0.values().all(|&s| s == block::OBSIDIAN));
}

fn build_portal(store: &mut Scratch, origin: BlockPos, layers: (i32, i32)) -> portal::Gate {
    let rules = Rules::vanilla();
    let block_at = |pos| store.block(pos);
    let site = portal::site(
        block_at,
        &rules,
        origin,
        Axis::X,
        layers,
        |_, _| 64,
        [[-i32::MAX, i32::MAX]; 2],
    )
    .expect("room for a portal");
    let mut changes = Changes::default();
    let mut level = BlockWorld::new(store, &rules, &mut changes);
    portal::raise(&mut level, site, Axis::X)
}

#[test]
fn a_new_portal_prefers_ground_with_room_in_front_and_behind() {
    // A ledge one block wide under the traveller, and a wider one beyond.
    let mut store = Scratch::default();
    for x in -8..=8 {
        for z in [0, 5, 6, 7, 8, 9] {
            store.set_block(at(x, 63, z), block::STONE);
        }
    }
    let mut ledge_only = Scratch(
        store
            .0
            .iter()
            .filter(|(pos, _)| pos.z == 0)
            .map(|(&pos, &state)| (pos, state))
            .collect(),
    );
    let gate = build_portal(&mut ledge_only, at(0, 80, 0), (0, 127));
    assert_eq!(gate.corner, at(0, 64, 0));

    let gate = build_portal(&mut store, at(0, 80, 0), (0, 127));
    assert_eq!(gate.corner, at(0, 64, 6));
    assert_eq!(store.block(at(-1, 66, 6)), block::OBSIDIAN);
    assert_eq!(store.block(at(1, 66, 6)), state("nether_portal[axis=x]"));
    assert_eq!(store.block(at(1, 67, 6)), block::OBSIDIAN);
}

#[test]
fn a_new_portal_with_nowhere_to_stand_brings_its_own_platform() {
    // In the open: a platform under it and nothing else.
    let mut store = Scratch::default();
    let gate = build_portal(&mut store, at(0, 80, 0), (0, 127));
    assert_eq!(gate.corner, at(-1, 80, 0));
    assert_eq!(store.block(at(0, 79, 1)), block::OBSIDIAN);
    let obsidian = store.0.values().filter(|&&s| s == block::OBSIDIAN).count();
    // Six for the platform and fourteen for the frame, sharing two.
    assert_eq!(obsidian, 18);
    assert_eq!(store.0.len(), 18 + 6);

    // In solid rock below y 70: lifted to 70, with room carved to step out.
    let mut store = Scratch::default();
    for x in -20..=20 {
        for y in 60..=64 {
            for z in -20..=20 {
                store.set_block(at(x, y, z), block::STONE);
            }
        }
    }
    for y in 65..=75 {
        for (x, z) in [(-1, -1), (-1, 1), (0, -1), (0, 1)] {
            store.set_block(at(x, y, z), block::STONE);
        }
    }
    let gate = build_portal(&mut store, at(0, 20, 0), (60, 127));
    assert_eq!(gate.corner, at(-1, 70, 0));
    assert_eq!(store.block(at(0, 69, 1)), block::OBSIDIAN);
    assert_eq!(store.block(at(0, 72, 1)), block::AIR);
    assert_eq!(store.block(at(0, 73, 1)), block::STONE);
}

#[test]
fn exit_at_the_positive_border_keeps_both_columns_inside() {
    let rules = Rules::vanilla();
    let site = portal::site(
        |pos| {
            if pos.y < -60 {
                block::STONE
            } else {
                block::AIR
            }
        },
        &rules,
        at(7, 100, 7),
        Axis::Z,
        (-64, 319),
        |_, _| -60,
        [[-8, 8]; 2],
    )
    .unwrap();
    let mut store = Scratch::default();
    let mut changes = Changes::default();
    let mut level = BlockWorld::new(&mut store, &rules, &mut changes);
    let gate = portal::raise(&mut level, site, Axis::Z);
    assert_eq!(gate.corner, at(7, -60, 6));
}

#[test]
fn a_traveller_keeps_their_place_from_one_portal_to_the_next() {
    let from = portal::Gate {
        axis: Axis::X,
        corner: at(0, 64, 0),
        width: 2,
        height: 3,
    };
    let to = portal::Gate {
        axis: Axis::Z,
        corner: at(100, 30, -8),
        width: 4,
        height: 5,
    };
    let near = |got: [f64; 3], want: [f64; 3]| {
        assert!((0..3).all(|i| (got[i] - want[i]).abs() < 1e-9), "{got:?}");
    };
    // Against the frame, on the floor, a quarter of a block in front.
    let standing = from.standing([0.3, 64.0, 0.75], 0.6, 1.8);
    near(standing, [0.0, 0.0, 0.25]);
    near(to.position(standing, 0.6, 1.8), [100.75, 30.0, -7.7]);
    // In the middle with their head against the top.
    let standing = from.standing([1.0, 65.2, 0.5], 0.6, 1.8);
    near(to.position(standing, 0.6, 1.8), [100.5, 33.2, -6.0]);
}
