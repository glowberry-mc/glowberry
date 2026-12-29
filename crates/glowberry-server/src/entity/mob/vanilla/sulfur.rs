//! The sulphur cube: a small cube that swallows a block and then behaves
//! like it. An empty one owns no heap.

use super::*;
use glowberry_data::archetypes::{Archetype, archetype};
use glowberry_protocol::item::{Component, ComponentType, ComponentValue, ItemStack};

pub const NAME: &str = "minecraft:sulfur_cube";
const BODY: &str = "body";
const PICKS_UP: &str = "CanPickUpLoot";

/// What sets one cube apart from any other. The block itself stays in the
/// saved equipment, where commands and other mods look for it.
#[derive(Clone)]
pub struct Cargo {
    /// Follows the saved block at once.
    item: ItemId,
    /// What the block turns the cube into, which it only finds out on its
    /// next turn. Until then the last one holds.
    pub archetype: Option<&'static Archetype>,
    pub unsettled: bool,
    /// Ticks until it blows up, or -1.
    pub fuse: i32,
    /// What the fuse started from, which is all a client is told.
    wick: i32,
    /// Ticks until it takes in another block by itself.
    pub sated: i32,
    /// Ticks until a shove makes a sound again.
    pub hushed: u8,
    pub from_bucket: bool,
    freeze: bool,
}

const EMPTY: Cargo = Cargo {
    item: ItemId(0),
    archetype: None,
    unsettled: false,
    fuse: -1,
    wick: -1,
    sated: 0,
    hushed: 0,
    from_bucket: false,
    freeze: false,
};

const HOP: Hop = Hop {
    delay_factor: 1,
    jump_per_size: 0.,
    // It never bites.
    smallest_attacker: i32::MAX,
    damage_bonus: 0.,
    jump: [
        "minecraft:entity.small_sulfur_cube.jump",
        "minecraft:entity.sulfur_cube.jump",
    ],
    land: [
        "minecraft:entity.small_sulfur_cube.squish",
        "minecraft:entity.sulfur_cube.squish",
    ],
    laden_land: "minecraft:entity.sulfur_cube.bounce",
    random_size: false,
};

const WIDTH: f64 = 0.49_f32 as f64;
const EYES: f64 = 0.175_f32 as f64;

pub(super) const CUBE: MobType = MobType {
    attributes: &[(Attribute::TemptRange, 8.)],
    riding: &Riding {
        despawn_when_far: Some(|_| true),
        leash_when: Some(laden),
        boat_offset: 0.,
        ..Riding::ANIMAL
    },
    translation: "entity.minecraft.sulfur_cube",
    max_health: 8.,
    width: WIDTH,
    height: WIDTH,
    eye_height: EYES,
    speed: 0.4_f32 as f64,
    navigation: &navigation::WILD_GROUND,
    follow_range: 16.,
    panic_speed: 0.,
    tempt_speed: 0.,
    breeding: None,
    hostile: None,
    natural_spawn: Some(NaturalSpawn::AnyLightMonster),
    food: Some(tags::item::SULFUR_CUBE_FOOD),
    tempt_item: None,
    tracking_range: 128.,
    descent_scale: None,
    appearance: None,
    voice: None,
    // Size 2, or whatever a baby is given.
    initial_state: [2, 0, 0, 0, 0],
    sounds: &MobSounds {
        ambient: "",
        hurt: "minecraft:entity.sulfur_cube.hurt",
        death: "minecraft:entity.sulfur_cube.death",
        ..MobSounds::BLOCK
    },
    hooks: MobHooks {
        comfort: Some(Comfort::Anywhere),
        spawn_scale: 2.,
        scaled_attributes: &[
            ("minecraft:movement_speed", |mob| {
                f64::from(0.2_f32 + 0.1_f32 * cube::size(mob) as f32)
            }),
            ("minecraft:max_health", |mob| f64::from(4 * cube::size(mob))),
        ],
        baby_dimensions: Some([WIDTH, WIDTH, EYES]),
        treads: Some(|mob| 0.2 * mob.dimensions()[1]),
        scale: Some(|mob| cube::size(mob) as f32),
        sound: Some(|mob, action| match action {
            MobSound::Hurt if cube::size(mob) == 1 => "minecraft:entity.small_sulfur_cube.hurt",
            MobSound::Death if cube::size(mob) == 1 => "minecraft:entity.small_sulfur_cube.death",
            _ => mob.ty.sounds.get(action),
        }),
        metadata: Some(|mob, values| {
            values.push((18, EntityData::VarInt(cube::size(mob))));
            if primed(mob) {
                values.push((19, EntityData::VarInt(cargo(mob).wick)));
            }
            if cargo(mob).from_bucket {
                values.push((20, EntityData::Bool(true)));
            }
        }),
        read_field: Some(read),
        write_fields: Some(write),
        attack: Some(AttackGoal::Hop(&HOP)),
        split: Some(Split {
            count: |mob, _| {
                if cube::size(mob) > 1 && !primed(mob) {
                    2
                } else {
                    0
                }
            },
            child: |parent, child, index, rng| {
                cube::split_child(parent, child, index, rng);
                child.age = BABY_AGE;
            },
        }),
        born: Some(|mob| cube::set_size(mob, 1)),
        holds_breath: Some(laden),
        grown: Some(|mob| {
            if cube::size(mob) == 1 {
                cube::set_size(mob, 2);
            }
        }),
        experience: Some(|mob, rng| {
            if mob.age < 0 {
                0
            } else {
                1 + rng.below(2) as i32
            }
        }),
        young_chance: 0.,
        idle_young_roll: true,
        picks_up_loot: true,
        equipment_pickup: EquipmentPickup::None,
        body_items: Some(tags::item::SULFUR_CUBE_SWALLOWABLE),
        dressed: Some(dressed),
        edited: Some(edited),
        persistent: Some(|mob| laden(mob) || cargo(mob).from_bucket),
        ballast: Some(|mob| {
            let kind = cargo(mob).archetype;
            // A command can give it a load without any modifiers.
            (kind.is_some() || laden(mob) && !cargo(mob).unsettled).then(|| Ballast {
                modifiers: kind.map_or(&[][..], |kind| &kind.modifiers),
                buoyant: kind.is_some_and(|kind| kind.buoyant),
            })
        }),
        frost: Some(frost),
        shrugs_off: Some(|mob, kind| {
            laden(mob) && kind.has(tags::damage_type::SULFUR_CUBE_WITH_BLOCK_IMMUNE_TO)
        }),
        scoop: Some(&SCOOP),
        item_use: Some(ItemUse::Game(crate::game::mobs::sulfur::use_item)),
        // Fire can light the fuse this turn. Only a fuse already lit at
        // the start of the turn loses a tick.
        before_tick: Some(|mob| {
            if cargo(mob).fuse > 0 {
                change(mob, |cargo| cargo.fuse -= 1);
            }
            None
        }),
        goal: Some(crate::game::mobs::sulfur::goal),
        after_move: Some(crate::game::mobs::sulfur::after_move),
        launch: Some(crate::game::mobs::sulfur::launch),
        kindled: Some(crate::game::mobs::sulfur::kindled),
        dispensed: Some(crate::game::mobs::sulfur::dispensed),
        ..MobHooks::DEFAULT
    },
};

static SCOOP: Scoop = Scoop {
    bucket: aquatic::Bucket {
        item: "minecraft:sulfur_cube_bucket",
        wet: false,
        fill: "minecraft:item.bucket.fill_sulfur_cube",
        empty: "minecraft:item.bucket.empty_sulfur_cube",
        release: "",
        dry_release: "",
    },
    ready: |mob| mob.age >= 0 && !primed(mob),
    pack: |mob, data, contents| {
        // This one keeps its age under other names than a fish does.
        data.insert("age", mob.age);
        data.insert("age_locked", mob.flags.age_locked());
        let kept = |nbt: &Arc<Compound>| nbt.bool("PersistenceRequired") == Some(true);
        if mob.extra.as_ref().is_some_and(kept) {
            data.insert("PersistenceRequired", true);
        }
        if laden(mob) {
            let block = ComponentValue::Stack(body(mob).with_count(1));
            contents.push((
                ComponentType::from_name(CONTENT).unwrap(),
                Some(Component::Other(block)),
            ));
        }
    },
    unpack: |mob, stack, data| {
        if data.bool("PersistenceRequired") == Some(true) {
            mob.persist();
        }
        mob.age = data.int("age").unwrap_or(0).max(0);
        if data.bool("age_locked") == Some(true) {
            mob.flags.load(&Compound::new().with("AgeLocked", true));
        }
        let content = stack
            .patch()
            .and_then(|patch| patch.get(ComponentType::from_name(CONTENT)?)?);
        if let Some(Component::Other(ComponentValue::Stack(block))) = content {
            swallow(mob, &block.with_count(1));
        }
        change(mob, |cargo| cargo.from_bucket = true);
    },
};
const CONTENT: &str = "minecraft:sulfur_cube_content";

pub fn cargo(mob: &Mob) -> &Cargo {
    mob.data().unwrap_or(&EMPTY)
}

/// Edits the record, which only exists while it says something.
pub fn change(mob: &mut Mob, edit: impl FnOnce(&mut Cargo)) {
    if mob.data.is_none() {
        mob.data = Some(Box::new(EMPTY));
    }
    let cargo = mob.data_mut::<Cargo>().expect("only cargo rides in a cube");
    edit(cargo);
    if cargo.item == EMPTY.item
        && !cargo.unsettled
        && cargo.fuse == EMPTY.fuse
        && cargo.sated == 0
        && cargo.hushed == 0
        && !cargo.from_bucket
    {
        mob.data = None;
    }
}

// Crossing on the ground freezes water on the following tick. A cube
// that crosses in the air can slide straight off the edge instead.
fn frost(mob: &mut Mob, before: [f64; 3]) -> f32 {
    let next = mob.health > 0.
        && mob.vehicle == 0
        && mob.on_ground
        && block_at(before) != block_at(mob.pos);
    let Some(load) = mob.data_mut::<Cargo>() else {
        return 0.;
    };
    let radius = load.archetype.map_or(0., |kind| kind.frost);
    let due = std::mem::replace(&mut load.freeze, next && radius > 0.);
    if due && mob.health > 0. && mob.vehicle == 0 {
        radius
    } else {
        0.
    }
}

pub fn laden(mob: &Mob) -> bool {
    cargo(mob).item != EMPTY.item
}

pub fn primed(mob: &Mob) -> bool {
    cargo(mob).fuse >= 0
}

pub fn light(mob: &mut Mob, fuse: i32) {
    change(mob, |cargo| [cargo.fuse, cargo.wick] = [fuse; 2]);
}

pub fn body(mob: &Mob) -> ItemStack {
    mob.equipment(BODY)
}

/// Puts a block inside, in place of any other.
pub fn swallow(mob: &mut Mob, block: &ItemStack) {
    mob.set_equipment(BODY, block, Some(2.));
}

/// Takes the block out for good. Its drop chance stays behind.
pub fn empty(mob: &mut Mob) -> ItemStack {
    let block = body(mob);
    mob.strip([6]);
    block
}

/// Learns what the block does, a turn after it went in or came out.
pub fn settle(mob: &mut Mob) {
    if cargo(mob).unsettled {
        change(mob, |cargo| {
            cargo.archetype = archetype(cargo.item);
            cargo.unsettled = false;
        });
    }
}

/// Keeps up with the saved block.
fn dressed(mob: &mut Mob) {
    let worn = mob
        .extra
        .as_ref()
        .and_then(|nbt| nbt.compound("equipment")?.compound(BODY)?.str("id"));
    let held = cargo(mob).item;
    let item = match worn {
        Some(name) if held.name() == name => return,
        Some(name) => {
            let item = ItemId::from_name(name).unwrap_or(EMPTY.item);
            // A command can leave the namespace out.
            if item != EMPTY.item && !name.contains(':') {
                let extra = Arc::make_mut(mob.extra.as_mut().expect("read above"));
                let worn = extra.compound_mut("equipment").expect("read above");
                let block = worn.compound_mut(BODY).expect("read above");
                block.insert("id", item.name());
            }
            item
        }
        None => EMPTY.item,
    };
    if item == held {
        return;
    }
    change(mob, |cargo| {
        cargo.item = item;
        cargo.freeze = false;
        cargo.unsettled = true;
    });
    // A full cube leaves whatever lies on the ground.
    let extra = Arc::make_mut(mob.extra.get_or_insert_with(Default::default));
    if item == EMPTY.item {
        extra.remove(PICKS_UP);
        if extra.is_empty() {
            mob.extra = None;
        }
    } else {
        extra.insert(PICKS_UP, false);
    }
}

/// The cube has yet to have a turn with whatever a command put inside.
fn edited(mob: &mut Mob, was: Option<Box<dyn MobData>>) {
    let was = was.as_deref().map(|data| data as &dyn std::any::Any);
    if let Some(was) = was.and_then(|data| data.downcast_ref::<Cargo>()) {
        change(mob, |cargo| {
            cargo.archetype = was.archetype;
            cargo.hushed = was.hushed;
            cargo.unsettled = true;
        });
    }
}

fn read(mob: &mut Mob, key: &str, value: &Tag) -> bool {
    match (key, value.as_int()) {
        // The body slot alone decides whether the cube can take a block.
        (PICKS_UP, _) => {}
        ("fuse", Some(fuse)) => light(mob, fuse.max(-1)),
        ("pickup_timer", Some(ticks)) => change(mob, |cargo| cargo.sated = ticks.max(0)),
        ("from_bucket", _) => {
            let caught = value.as_bool() == Some(true);
            change(mob, |cargo| cargo.from_bucket = caught);
        }
        _ => return cube::read(mob, key, value),
    }
    true
}

fn write(mob: &Mob, nbt: &mut Compound) {
    let cargo = cargo(mob);
    cube::write(mob, nbt);
    nbt.insert("fuse", cargo.fuse);
    nbt.insert("pickup_timer", cargo.sated);
    nbt.insert("from_bucket", cargo.from_bucket);
}
