//! Allays fetch more of whatever they are handed. One with nothing to
//! remember keeps to the mob's inline state and takes no memory of its own.

use super::{bee::flight, happy_ghast::Drifter, *};
use crate::{
    entity::{
        mob::navigation::{Destinations, Edges, Navigation, View},
        physics::Terrain,
        saved,
    },
    inventory,
    world::{Dimension, vibrations::Flight},
};
use glowberry_protocol::{
    item::{ComponentType, ItemStack},
    packets::{
        block::BlockPos,
        play::{ENTITY_NO_GRAVITY, EntityData},
    },
};
use smallvec::{SmallVec, smallvec};

pub const NAME: &str = "minecraft:allay";

/// How far it hears a note block.
pub const EARSHOT: u8 = 16;
/// How long it takes its things to a note block after hearing it.
pub const TUNE: u16 = 600;
/// How long it leaves items alone after a throw.
pub const THROW_REST: u8 = 60;
/// How long before it can be copied again, and its copy too.
pub const COPY_REST: u16 = 6000;

/// Where the inline state keeps things.
const COPY: std::ops::Range<usize> = 0..2;
const REST: usize = 2;
const STROLL: usize = 3;

/// Where it is off to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Errand {
    /// An item it wants, by network id.
    Fetch(i32),
    /// Its pocket is for whoever, or whatever, it brings things to.
    Deliver,
    Follow,
    /// Somebody it is curious about.
    Visit(i32),
}

#[derive(Clone, Debug, Default)]
pub struct Allay {
    pub pocket: ItemStack,
    /// The player who gave it the item it holds.
    pub friend: u128,
    /// The note block it brings things to instead.
    pub note: Option<(Dimension, BlockPos)>,
    /// One more than the ticks left. Zero has run out.
    pub tune: u16,
    pub tired: u8,
    pub flight: Option<Flight>,
    /// The jukebox it dances to.
    pub jukebox: Option<BlockPos>,
    pub errand: Option<Errand>,
    /// The last item it saw and wanted, by network id.
    pub spotted: i32,
    /// Where that item was last. It heads there until its next look around,
    /// even once the item has gone.
    pub lay: BlockPos,
    /// Turns into a delivery, or zero.
    pub round: u8,
}

impl Allay {
    fn is_blank(&self) -> bool {
        self.pocket.is_empty()
            && self.friend == 0
            && self.note.is_none()
            && self.tune == 0
            && self.tired == 0
            && self.flight.is_none()
            && self.jukebox.is_none()
            && self.errand.is_none()
            && self.spotted == 0
            && self.round == 0
    }
}

pub(crate) fn mind(mob: &Mob) -> Option<&Allay> {
    mob.data()
}

/// Its memory, made on first use. Whoever changes it last calls [`tidy`].
pub(crate) fn mind_mut(mob: &mut Mob) -> &mut Allay {
    mob.data.get_or_insert_with(|| Box::<Allay>::default());
    mob.data_mut().expect("an allay's memory")
}

/// Lets go of a memory with nothing in it.
pub(crate) fn tidy(mob: &mut Mob) {
    if mind(mob).is_some_and(Allay::is_blank) {
        mob.data = None;
    }
}

pub(crate) fn dancing(mob: &Mob) -> bool {
    mind(mob).is_some_and(|mind| mind.jukebox.is_some())
}

/// Ticks until it can be copied again.
pub(crate) fn copy_rest(mob: &Mob) -> u16 {
    u16::from_le_bytes([mob.state[COPY.start], mob.state[COPY.start + 1]])
}

pub(crate) fn set_copy_rest(mob: &mut Mob, ticks: u16) {
    mob.sync.dirty |= (copy_rest(mob) == 0) != (ticks == 0);
    mob.state[COPY].copy_from_slice(&ticks.to_le_bytes());
}

/// Counts down to its next idle move and says whether that is due.
pub(crate) fn rested(mob: &mut Mob) -> bool {
    mob.state[REST] = mob.state[REST].saturating_sub(1);
    mob.state[REST] == 0
}

pub(crate) fn rest(mob: &mut Mob, ticks: u8) {
    mob.state[REST] = ticks;
}

/// Asks for a stroll at the next route search.
pub(crate) fn stroll(mob: &mut Mob, wanted: bool) {
    mob.state[STROLL] = wanted.into();
}

pub(crate) fn wants_stroll(mob: &Mob) -> bool {
    mob.state[STROLL] != 0
}

/// Whether it has something to match items against, without reading it.
pub(crate) fn holding(mob: &Mob) -> bool {
    mob.extra
        .as_ref()
        .and_then(|extra| extra.compound("equipment"))
        .is_some_and(|equipment| equipment.contains("mainhand"))
}

/// Whether `stack` is more of what it holds and fits in its pocket. The
/// caller reads `held` from its hand once for all the items it looks at. Names,
/// wear and enchantments don't matter to it, but what is in a bottle does.
pub(crate) fn wants(mob: &Mob, held: &ItemStack, stack: &ItemStack) -> bool {
    let bottled = |stack: &ItemStack| {
        let kind = ComponentType::from_name("minecraft:potion_contents")?;
        let contents = stack.patch()?.get(kind)??.clone();
        Some(ItemStack::new(stack.item(), 1, None).with_component(kind, Some(contents)))
    };
    !held.is_empty()
        && held.item() == stack.item()
        && match (bottled(held), bottled(stack)) {
            (None, None) => true,
            (Some(a), Some(b)) => inventory::same_kind(&a, &b),
            _ => false,
        }
        && mind(mob).is_none_or(|mind| {
            mind.pocket.is_empty()
                || inventory::same_kind(&mind.pocket, stack)
                    && mind.pocket.count() < inventory::max_size(stack)
        })
}

pub(super) static ALLAY: MobType = MobType {
    attributes: &[
        (Attribute::AttackDamage, 2.),
        (Attribute::FlyingSpeed, 0.1_f32 as f64),
    ],
    translation: "entity.minecraft.allay",
    max_health: 20.,
    width: 0.35_f32 as f64,
    height: 0.6_f32 as f64,
    eye_height: 0.36_f32 as f64,
    speed: 0.1_f32 as f64,
    riding: &Riding {
        rider_offset: SPRITE_RIDER.rider_offset,
        boat_offset: 0.,
        ..Riding::ANIMAL
    },
    navigation: &Air {
        home: |_| None,
        lofty: false,
    },
    panic_speed: 2.5,
    tempt_speed: 1.,
    breeding: None,
    hostile: None,
    natural_spawn: None,
    food: None,
    tempt_item: None,
    appearance: None,
    voice: None,
    tracking_range: 128.,
    sounds: &MobSounds {
        ambient: "minecraft:entity.allay.ambient_without_item",
        hurt: "minecraft:entity.allay.hurt",
        death: "minecraft:entity.allay.death",
        ..MobSounds::SILENT
    },
    hooks: MobHooks {
        alights: true,
        experience: Some(|_, _| 0),
        flight: Some(FlightGoal::Fetch),
        wingbeat: Some(|_, _| Some(Tread::Flap(None))),
        flees_from: Some(tags::damage_type::PANIC_CAUSES),
        item_use: Some(ItemUse::Game(crate::game::mobs::allay::offer)),
        after_move: Some(crate::game::mobs::allay::after_move),
        partial_visits: true,
        route_range: 48.,
        forced_stroll: Some(|mob| std::mem::take(&mut mob.state[STROLL]) != 0),
        equipment_pickup: EquipmentPickup::None,
        voice_volume: 0.4,
        trusts: Some(|mob, player| mind(mob).is_some_and(|mind| mind.friend == player)),
        belongings: Some(|mob| {
            let mut stacks = SmallVec::new();
            if mind(mob).is_some_and(|mind| !mind.pocket.is_empty()) {
                stacks.push(std::mem::take(&mut mind_mut(mob).pocket));
            }
            let held = mob.equipment("mainhand");
            if !held.is_empty() && !crate::loot::vanishes(&held) {
                stacks.push(held);
                mob.hold(&ItemStack::EMPTY);
            }
            stacks
        }),
        sound: Some(|mob, action| match action {
            MobSound::Ambient if holding(mob) => "minecraft:entity.allay.ambient_with_item",
            _ => ALLAY.sounds.get(action),
        }),
        metadata: Some(|mob, values| {
            // It gives up gravity on its first flight, long after its viewers
            // were sent the flags that never change.
            if mob.flags.no_gravity() && !values.iter().any(|(id, _)| *id == ENTITY_NO_GRAVITY) {
                values.push((ENTITY_NO_GRAVITY, EntityData::Bool(true)));
            }
            values.extend([
                (16, EntityData::Bool(dancing(mob))),
                (17, EntityData::Bool(copy_rest(mob) == 0)),
            ]);
        }),
        tick: Some(|mob, _| {
            if mob.ticks.is_multiple_of(10) {
                mob.health = (mob.health + 1.).min(mob.max_health());
            }
            let left = copy_rest(mob);
            if left > 0 {
                set_copy_rest(mob, left - 1);
            }
            None
        }),
        read_field: Some(read),
        write_fields: Some(write),
        write_memories: Some(write_memories),
        ..MobHooks::DEFAULT
    },
    ..bee::BEE
};

const FRIEND: &str = "minecraft:liked_player";
const NOTE: &str = "minecraft:liked_noteblock";
const TUNE_LEFT: &str = "minecraft:liked_noteblock_cooldown_ticks";
const TIRED: &str = "minecraft:item_pickup_cooldown_ticks";

fn read(mob: &mut Mob, key: &str, tag: &Tag) -> bool {
    match key {
        // Written again from what it holds.
        "CanPickUpLoot" => true,
        "DuplicationCooldown" => {
            let ticks = tag.as_long().unwrap_or_default();
            set_copy_rest(mob, ticks.clamp(0, u16::MAX.into()) as u16);
            true
        }
        "Inventory" => {
            let stacks = tag.as_list().unwrap_or_default();
            let Some(first) = stacks.first() else {
                return true;
            };
            let Some(stack) = first
                .as_compound()
                .and_then(|stack| ItemStack::from_nbt(stack).ok())
            else {
                return false;
            };
            if !stack.is_empty() {
                mind_mut(mob).pocket = stack;
            }
            true
        }
        "listener" => {
            let flight = tag
                .as_compound()
                .and_then(|data| Flight::load(data, EARSHOT.into()));
            if flight.is_some() {
                mind_mut(mob).flight = flight;
            }
            true
        }
        "Brain" => {
            let Some(memories) = tag
                .as_compound()
                .and_then(|brain| brain.compound("memories"))
            else {
                return false;
            };
            read_memories(mob, memories);
            memories
                .iter()
                .all(|(name, _)| [FRIEND, NOTE, TUNE_LEFT, TIRED].contains(&name))
        }
        _ => false,
    }
}

fn read_memories(mob: &mut Mob, memories: &Compound) {
    let memory = |name| memories.compound(name);
    if let Some(friend) = memory(FRIEND).and_then(|memory| saved::read_uuid(memory, "value")) {
        mind_mut(mob).friend = friend;
    }
    let place = memory(NOTE).and_then(|memory| {
        let place = memory.compound("value")?;
        let &[x, y, z] = place.int_array("pos")? else {
            return None;
        };
        let dimension = Dimension::from_id(place.str("dimension")?)?;
        Some((dimension, BlockPos::new(x, y, z)))
    });
    if place.is_some() {
        mind_mut(mob).note = place;
    }
    let left = |name, most: u16| {
        let ticks = memory(name)?.int("value")?;
        Some(ticks.clamp(0, most.into()) as u16 + 1)
    };
    if let Some(ticks) = left(TUNE_LEFT, TUNE) {
        mind_mut(mob).tune = ticks;
    }
    if let Some(ticks) = left(TIRED, THROW_REST.into()) {
        mind_mut(mob).tired = ticks as u8;
    }
}

fn write(mob: &Mob, nbt: &mut Compound) {
    let mind = mind(mob);
    let pocket = mind
        .filter(|mind| !mind.pocket.is_empty())
        .and_then(|mind| mind.pocket.to_nbt(|_| {}));
    nbt.insert("CanPickUpLoot", holding(mob));
    nbt.insert("DuplicationCooldown", i64::from(copy_rest(mob)));
    nbt.insert(
        "Inventory",
        Tag::list(pocket.map(Tag::compound).into_iter().collect::<Vec<_>>()),
    );
    nbt.insert(
        "listener",
        Flight::save(mind.and_then(|mind| mind.flight.as_ref())),
    );
}

fn write_memories(mob: &Mob, nbt: &mut Compound) {
    let Some(memories) = nbt
        .compound_mut("Brain")
        .and_then(|brain| brain.compound_mut("memories"))
    else {
        return;
    };
    let blank = Allay::default();
    let mind = mind(mob).unwrap_or(&blank);
    let left = |ticks: u16| ticks.checked_sub(1).map(|ticks| Tag::Int(ticks.into()));
    for (name, value) in [
        (
            FRIEND,
            (mind.friend != 0).then(|| Tag::int_array(saved::uuid_words(mind.friend))),
        ),
        (
            NOTE,
            mind.note.map(|(dimension, at)| {
                Tag::compound(
                    Compound::new()
                        .with("dimension", dimension.id())
                        .with("pos", Tag::int_array([at.x, at.y, at.z])),
                )
            }),
        ),
        (TUNE_LEFT, left(mind.tune)),
        (TIRED, left(mind.tired.into())),
    ] {
        if let Some(value) = value {
            memories.insert(name, Compound::new().with("value", value));
        } else {
            memories.remove(name);
        }
    }
}

/// The same air as a bee's, with strolls and flights from danger of its own.
pub(super) struct Air {
    /// The home it stays near, which also draws its strolls a little nearer.
    pub home: fn(&Mob) -> Option<&Drifter>,
    /// Minds skimming the ground, as a bee does, and likes to stop a block
    /// above it.
    pub lofty: bool,
}

impl Air {
    /// Somewhere it might stroll or flee to.
    fn draw(&self, mob: &Mob, rng: &mut Rng, panic: bool) -> Option<BlockPos> {
        let start = block_at(mob.pos);
        let (sin, cos) = f64::from(mob.yaw).to_radians().sin_cos();
        let (reach, down, up) = if panic { (5, -4, 4) } else { (10, -9, 5) };
        let [dx, dz] = [0; 2].map(|_| rng.between(-reach, reach) as i32);
        // An idle one carries on more or less the way it faces.
        if !panic && f64::from(dz) * cos - f64::from(dx) * sin < 0. {
            return None;
        }
        let dy = rng.between(down, up) as i32;
        let mut at = BlockPos::new(start.x + dx, start.y + dy, start.z + dz);
        let home = (self.home)(mob);
        if let Some(Drifter { home, .. }) = home {
            for (to, from, home) in [
                (&mut at.x, mob.pos[0], home.x),
                (&mut at.z, mob.pos[2], home.z),
            ] {
                let nudge = rng.below(reach as u32 / 2) as i32;
                *to += if from > f64::from(home) {
                    -nudge
                } else {
                    nudge
                };
            }
        }
        (at != start && home.is_none_or(|drifter| drifter.allows(at))).then_some(at)
    }
}

impl Navigation for Air {
    fn can_plan(&self, terrain: &dyn Terrain, mob: &Mob) -> bool {
        flight::Air.can_plan(terrain, mob)
    }

    fn start(&self, view: &mut View<'_>, mob: &Mob) -> Option<BlockPos> {
        flight::Air.start(view, mob)
    }

    /// Somebody standing in a slab or an item lying on one is reached from
    /// the cell above.
    fn project(&self, view: &mut View<'_>, target: BlockPos) -> Option<BlockPos> {
        [target, BlockPos::new(target.x, target.y + 1, target.z)]
            .into_iter()
            .find(|&at| flight::open(view, at))
    }

    fn edges(&self, view: &mut View<'_>, mob: &Mob, from: BlockPos) -> Edges {
        let mut edges = flight::Air.edges(view, mob, from);
        if !self.lofty {
            for (_, penalty) in &mut edges {
                *penalty = 0.;
            }
        }
        edges
    }

    fn waypoint(&self, terrain: &dyn Terrain, mob: &Mob, node: BlockPos) -> [f64; 3] {
        flight::Air.waypoint(terrain, mob, node)
    }

    fn sample(&self, view: &mut View<'_>, mob: &Mob, rng: &mut Rng, panic: bool) -> Destinations {
        const TRIES: usize = 10;
        let below = |at: BlockPos, depth| BlockPos::new(at.x, at.y - depth, at.z);
        if self.lofty && !panic {
            let mut draws = (0..TRIES).filter_map(|_| self.draw(mob, rng, panic));
            let over_ground = draws.find(|&at| {
                flight::open(view, at)
                    && flight::open(view, below(at, 1))
                    && !flight::open(view, below(at, 2))
            });
            if let Some(at) = over_ground {
                return smallvec![at];
            }
        }
        let mut draws = (0..TRIES).filter_map(|_| self.draw(mob, rng, panic));
        let place = draws.find_map(|mut at| {
            // A place inside the ground becomes the one on top of it, however
            // far up that is.
            while view.loaded(at) && !view.terrain.block(at).data().collision.boxes().is_empty() {
                at.y += 1;
            }
            flight::open(view, at).then_some(at)
        });
        place.into_iter().collect()
    }

    fn step_height(&self) -> f64 {
        0.6
    }
}
