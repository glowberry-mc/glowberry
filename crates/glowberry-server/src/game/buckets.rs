//! Items that use an eye ray, including buckets and water surface plants.

use glowberry_data::{BlockState, ItemId, SoundEventId, block as blocks, property::WATERLOGGED};
use glowberry_protocol::packets::{
    block::{LevelEvent, UseItem},
    entity::HandSwing,
};

use super::*;
use crate::{
    block::HeldItemChange,
    inventory::{HOTBAR, MAIN, OFF_HAND, same_kind},
};

use super::ray;
use crate::entity::mob::{MobRegistry, vanilla::aquatic};

const NEUTRAL_SOUNDS: i32 = 6;
const PLAYER_SOUNDS: i32 = 7;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Bucket {
    Empty,
    Water,
    Lava,
    Animal(aquatic::Bucket),
}

impl Bucket {
    fn from_item(item: ItemId, mobs: &MobRegistry) -> Option<Self> {
        Some(match item.name() {
            "minecraft:bucket" => Self::Empty,
            "minecraft:water_bucket" => Self::Water,
            "minecraft:lava_bucket" => Self::Lava,
            _ => Self::Animal(mobs.bucket(item)?.1),
        })
    }

    fn contents(self) -> BlockState {
        if self == Self::Lava {
            blocks::LAVA
        } else {
            blocks::WATER
        }
    }

    fn empty_sound(self) -> &'static str {
        match self {
            Self::Water => "minecraft:item.bucket.empty",
            Self::Lava => "minecraft:item.bucket.empty_lava",
            Self::Animal(kind) => kind.empty,
            Self::Empty => unreachable!(),
        }
    }
}

pub(super) fn is_liquid_bucket(item: ItemId, mobs: &MobRegistry) -> bool {
    Bucket::from_item(item, mobs).is_some_and(|bucket| bucket != Bucket::Empty)
}

fn stack(name: &str) -> ItemStack {
    ItemStack::new(
        ItemId::from_name(name).expect("vanilla bucket item"),
        1,
        None,
    )
}

pub(super) fn empty_bucket() -> ItemStack {
    stack("minecraft:bucket")
}

impl Game {
    /// Protects the configured Overworld spawn radius. With an empty operator list
    /// nobody can bypass protection, so vanilla leaves spawn open.
    pub(super) fn spawn_protects(&self, index: usize, pos: BlockPos) -> bool {
        let [x, _, z] = self.world.spawn().pos;
        let radius = self.shared.config.spawn_protection;
        if radius == 0
            || self.world.dimension() != crate::world::Dimension::Overworld
            || pos.x.abs_diff(x).max(pos.z.abs_diff(z)) > radius
        {
            return false;
        }
        let admin = self.shared.admin.read().expect("admin lists");
        admin.has_operators() && !admin.is_operator(self.players[index].uuid)
    }

    pub(super) fn use_raycast_item(&mut self, index: usize, packet: UseItem) {
        self.acknowledge(index, packet.sequence);
        if packet.sequence < 0 {
            return;
        }
        let player = &mut self.players[index];
        let hand = packet.hand;
        let held = if hand == Hand::Off {
            player.inventory.off_hand()
        } else {
            player.inventory.main_hand()
        };
        let bottle = held.item() == glowberry_data::GLASS_BOTTLE;
        let bucket = Bucket::from_item(held.item(), self.world.mob_registry());
        let surface_plant = matches!(
            self.rules.item(held.item()),
            block::ItemPlacement::OnWater(_)
        );
        let boat = crate::entity::boat::Kind::parse(held.item().name());
        if bucket.is_none() && !surface_plant && !bottle && boat.is_none() {
            return;
        }
        if !(player.game_mode.may_build() || (bottle && player.game_mode == GameMode::Adventure))
            || player.vitals.is_dead()
            || player.awaiting_teleport.is_some()
            || !packet.yaw.is_finite()
            || !packet.pitch.is_finite()
        {
            return;
        }
        // A click can carry a newer view direction than the last movement.
        player.yaw = packet.yaw % 360.0;
        player.pitch = packet.pitch.clamp(-90.0, 90.0);
        let actor = player.actor();
        let ray = ray::Ray::from_actor(&actor);
        if let Some(kind) = boat {
            if let Some((block, at)) = ray.boat_target(&self.world)
                && !self.spawn_protects(index, block)
            {
                self.place_boat(index, hand, kind, at);
            }
            return;
        }
        let Some((hit, face)) = ray.target(
            &self.world,
            bottle || surface_plant || bucket == Some(Bucket::Empty),
        ) else {
            return;
        };
        if self.spawn_protects(index, hit) {
            self.players[index].send(&play::SystemChat {
                text: &spawn_protection_message(hit),
                overlay: true,
            });
            return;
        }

        let player = &self.players[index];
        let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
        if bottle {
            if level.is_water_source(hit) {
                bucket_sound(
                    &mut level,
                    player.entity_id,
                    player.position,
                    PLAYER_SOUNDS,
                    "minecraft:item.bottle.fill",
                );
                let effects = level.effects;
                self.apply_effects(effects);
                self.finish_bucket(index, hand, crate::potion::water_bottle());
            }
            return;
        }
        let Some(bucket) = bucket else {
            let obstacles: Vec<Aabb> = self.players.iter().map(Player::hitbox).collect();
            let actor = player.actor();
            let item = if hand == Hand::Off {
                actor.off_hand
            } else {
                actor.main_hand
            };
            let result = block::place_on_water(&mut level, &actor, item, hit, &obstacles);
            let effects = level.effects;
            if matches!(result, UseResult::Placed(_)) {
                self.players[index].inventory.consume(hand == Hand::Off, 1);
            }
            self.apply_effects(effects);
            return;
        };
        let mut release = None;
        let result = if bucket == Bucket::Empty {
            pick_up(&mut level, hit).map(|(item, sound)| {
                bucket_sound(
                    &mut level,
                    player.entity_id,
                    player.position,
                    PLAYER_SOUNDS,
                    sound,
                );
                item
            })
        } else {
            pour(&mut level, bucket, hit, face, player.sneaking).map(|pos| {
                if let Bucket::Animal(_) = bucket {
                    let held = player.inventory.slot(super::bows::hand_slot(player, hand));
                    release = Some((pos, held.clone()));
                }
                let centre = [pos.x, pos.y, pos.z].map(|v| f64::from(v) + 0.5);
                let category = if matches!(bucket, Bucket::Water | Bucket::Lava) {
                    Sound::BLOCKS
                } else {
                    NEUTRAL_SOUNDS
                };
                bucket_sound(
                    &mut level,
                    player.entity_id,
                    centre,
                    category,
                    bucket.empty_sound(),
                );
                empty_bucket()
            })
        };
        let Some(result) = result else {
            return;
        };
        let effects = level.effects;
        self.apply_effects(effects);
        if let Some((pos, stack)) = release {
            self.release_bucket(pos, &stack);
        }
        self.finish_bucket(index, hand, result);
    }

    pub(super) fn release_bucket(&mut self, pos: BlockPos, stack: &ItemStack) {
        let registry = self.world.mob_registry();
        if let Some(mut mob) = aquatic::release(stack, pos, registry, &mut self.rng) {
            mob.id = self.next_entity_id;
            self.next_entity_id += 1;
            self.entities.add_mob(mob, registry);
        }
    }

    pub(super) fn finish_bucket(&mut self, index: usize, hand: Hand, result: ItemStack) {
        let player = &mut self.players[index];
        exchange(&mut player.inventory, hand, result);
        self.finish_item_exchange(index, hand);
    }

    pub(super) fn change_held_item(&mut self, index: usize, hand: Hand, change: HeldItemChange) {
        let player = &mut self.players[index];
        match change {
            HeldItemChange::Give(stack) => {
                player.inventory.add_or_throw(stack);
            }
            HeldItemChange::Replace(stack) => {
                let slot = super::bows::hand_slot(player, hand);
                player.inventory.set_slot(slot, stack);
            }
            HeldItemChange::Exchange {
                result,
                duplicate_in_creative,
            } => {
                exchange_stack(&mut player.inventory, hand, result, duplicate_in_creative);
            }
        }
        self.finish_item_exchange(index, hand);
    }

    fn finish_item_exchange(&mut self, index: usize, hand: Hand) {
        let player = &self.players[index];
        let swing = encode(&HandSwing {
            stab_ticks: None,
            entity_id: player.entity_id,
            hand,
        });
        let chunk = ChunkPos::containing(player.position[0], player.position[2]);
        let entity_id = player.entity_id;
        for other in &self.players {
            if other.entity_id != entity_id && other.chunks.sent.contains(&chunk) {
                other.send_bytes(swing.clone());
            }
        }
        self.throw_from_inventory(index);
    }
}

fn bucket_sound(
    level: &mut BlockWorld<'_>,
    player: i32,
    position: [f64; 3],
    source: i32,
    name: &str,
) {
    let sound = SoundEventId::from_name(name).expect("vanilla bucket sound");
    level.emit(Effect::Sound {
        except: Some(player),
        sound: Sound {
            sound,
            source,
            position,
            volume: 1.0,
            pitch: 1.0,
            seed: 0,
        },
    });
}

fn exchange(inventory: &mut Inventory, hand: Hand, result: ItemStack) {
    let duplicate = result.item().name() != "minecraft:bucket";
    if !inventory.creative() || duplicate {
        exchange_stack(inventory, hand, result, true);
    }
}

fn exchange_stack(inventory: &mut Inventory, hand: Hand, result: ItemStack, duplicate: bool) {
    let slot = match hand {
        Hand::Main => HOTBAR.start + inventory.selected(),
        Hand::Off => OFF_HAND,
    };
    let held = inventory.slot(slot);
    if inventory.creative() {
        if !duplicate {
            inventory.add_or_throw(result);
        } else if !MAIN
            .chain(HOTBAR)
            .chain([OFF_HAND])
            .any(|i| same_kind(inventory.slot(i), &result))
        {
            inventory.add(result);
        }
    } else if held.count() == 1 {
        inventory.set_slot(slot, result);
    } else {
        inventory.set_slot(slot, held.with_count(held.count() - 1));
        inventory.add_or_throw(result);
    }
}

fn pick_up(level: &mut BlockWorld<'_>, pos: BlockPos) -> Option<(ItemStack, &'static str)> {
    let state = level.block(pos);
    let powder_snow = state == blocks::POWDER_SNOW;
    let dry = state
        .with(WATERLOGGED, false)
        .filter(|&after| after != state);
    let water_source = state == blocks::WATER || block::bubble::drag(state).is_some();
    let (item, sound) = if water_source || dry.is_some() {
        ("minecraft:water_bucket", "minecraft:item.bucket.fill")
    } else if state == blocks::LAVA {
        ("minecraft:lava_bucket", "minecraft:item.bucket.fill_lava")
    } else if powder_snow {
        (
            "minecraft:powder_snow_bucket",
            "minecraft:item.bucket.fill_powder_snow",
        )
    } else {
        return None;
    };
    if !level.set_block(pos, dry.unwrap_or(blocks::AIR), flags::DEFAULT) {
        return None;
    }
    if powder_snow {
        level.level_event(None, LevelEvent::DESTROY_BLOCK, pos, i32::from(state.id()));
    } else if let Some(dry) = dry
        && !(level.rules.behaviour(dry).supported)(level, pos, dry)
    {
        level.set_block(pos, blocks::AIR, flags::DEFAULT);
        level.level_event(None, LevelEvent::DESTROY_BLOCK, pos, i32::from(dry.id()));
        level.effects.push(Effect::Drops { pos, state: dry });
    }
    Some((stack(item), sound))
}

/// Returns the placement position, including a container filled in place.
fn pour(
    level: &mut BlockWorld<'_>,
    bucket: Bucket,
    hit: BlockPos,
    face: Direction,
    sneaking: bool,
) -> Option<BlockPos> {
    let source = bucket.contents();
    let adjacent = block::relative(hit, face);
    // Water is offered to the clicked container first. Sneaking skips that
    // offer and tries the block on the other side of the face instead.
    let mut pos = adjacent;
    if source == blocks::WATER && !sneaking && level.block(hit).get(WATERLOGGED).is_some() {
        pos = hit;
    }
    block::interactions::pour_at(level, pos, source)
}

#[cfg(test)]
mod tests {
    use glowberry_data::property::LEVEL;

    use super::*;

    #[derive(Default)]
    struct Scratch(HashMap<BlockPos, BlockState>);

    impl block::Blocks for Scratch {
        fn block(&self, pos: BlockPos) -> BlockState {
            self.0.get(&pos).copied().unwrap_or(blocks::AIR)
        }

        fn set_block(&mut self, pos: BlockPos, state: BlockState) -> Option<BlockState> {
            Some(self.0.insert(pos, state).unwrap_or(blocks::AIR))
        }
    }

    #[test]
    fn bottles_match_vanilla() {
        let Some(path) = std::env::var_os("GLOWBERRY_BOTTLE_TRACE") else {
            return;
        };
        let rules = block::Rules::vanilla();
        let pos = BlockPos::new(0, 0, 0);
        let potion = crate::potion::water_bottle();
        let mut actor = super::super::redstone::builder(pos, &potion);
        actor.position = [0.5, 2.0, 0.5];
        actor.pitch = 90.0;
        actor.creative = false;
        let mut checked = 0;
        let trace = std::fs::read_to_string(path).unwrap();
        let (states, adventure) = trace.trim_end().rsplit_once('\n').unwrap();
        for line in states.lines() {
            let mut parts = line.split_whitespace();
            let state = BlockState(parts.next().unwrap().parse().unwrap());
            let filled = parts.next().unwrap() == "true";
            let face = match parts.next().unwrap() {
                "down" => Direction::Down,
                "up" => Direction::Up,
                "north" => Direction::North,
                "south" => Direction::South,
                "west" => Direction::West,
                "east" => Direction::East,
                _ => unreachable!(),
            };
            let expected = BlockState(parts.next().unwrap().parse().unwrap());
            let mut world = Scratch(HashMap::from([(pos, state)]));
            let hit = ray::Ray::from_actor(&actor).target(&world, true);
            let mut changes = block::Changes::default();
            let mut level = BlockWorld::new(&mut world, &rules, &mut changes);
            assert_eq!(
                hit.is_some_and(|(at, _)| level.is_water_source(at)),
                filled,
                "{line}"
            );
            let hit = glowberry_protocol::packets::block::BlockHit {
                pos,
                face,
                cursor: [0.5; 3],
                inside: false,
                world_border: false,
            };
            block::use_item_on(&mut level, &actor, &potion, Hand::Main, hit, &[]);
            assert_eq!(level.block(pos), expected, "{line}");
            assert_eq!(
                level
                    .effects
                    .iter()
                    .any(|e| matches!(e, Effect::ChangeHeldItem { .. })),
                parts.next() == Some("minecraft:air"),
                "{line}"
            );
            checked += 1;
        }
        assert_eq!(checked, 60);

        use super::super::entity_chunks::tests::{join_probe, load, open_game};
        let dir = tempfile::tempdir().unwrap();
        let mut game = open_game(dir.path());
        load(&mut game, crate::world::chunk::ChunkPos { x: 0, z: 0 });
        join_probe(&mut game, [8.5, 82.0, 8.5]);
        game.world.set_block(BlockPos::new(8, 80, 8), blocks::WATER);
        let player = &mut game.players[0];
        player.awaiting_teleport = None;
        player.game_mode = GameMode::Adventure;
        player
            .inventory
            .set_slot(HOTBAR.start, stack("minecraft:glass_bottle"));
        game.use_equipped_item(
            0,
            UseItem {
                hand: Hand::Main,
                sequence: 1,
                yaw: 0.0,
                pitch: 90.0,
            },
        );
        let filled = same_kind(game.players[0].inventory.main_hand(), &potion);
        assert_eq!(adventure, format!("adventure {filled}"));
    }

    #[test]
    fn a_bucket_removes_a_bubble_block_and_fills_with_water() {
        let lower = BlockPos::new(0, 0, 0);
        let upper = BlockPos::new(0, 1, 0);
        let column = block::bubble::column(true);
        let mut world = Scratch(HashMap::from([(lower, column), (upper, column)]));
        let rules = block::Rules::vanilla();
        let mut changes = block::Changes::default();
        let mut level = BlockWorld::new(&mut world, &rules, &mut changes);
        let (bucket, _) = pick_up(&mut level, lower).unwrap();
        assert_eq!(bucket.item().name(), "minecraft:water_bucket");
        assert_eq!(level.block(lower), blocks::AIR);
        assert_eq!(level.block(upper), column);
        assert!(level.effects.iter().any(|effect| matches!(
            effect,
            block::Effect::ScheduleTick { pos, delay: 5, .. } if *pos == upper
        )));
    }

    #[test]
    fn empty_bucket_rays_pass_flowing_water_but_stop_at_sources_and_solid_faces() {
        let flowing = BlockPos::new(0, 0, 1);
        let source = BlockPos::new(0, 0, 2);
        let end = BlockPos::new(0, 0, 3);
        let mut world = Scratch(HashMap::from([
            (flowing, blocks::WATER.with(LEVEL, 2).unwrap()),
            (source, blocks::WATER),
            (end, blocks::STONE),
        ]));
        let empty = ItemStack::EMPTY;
        let actor = Actor {
            entity_id: 1,
            position: [0.5, 0.5 - f64::from(1.62f32), 0.5],
            yaw: 0.0,
            pitch: 0.0,
            sneaking: false,
            crouching: false,
            main_hand: &empty,
            off_hand: &empty,
            creative: false,
            hungry: false,
            may_build: true,
        };
        let ray = ray::Ray::from_actor(&actor);
        assert_eq!(ray.target(&world, true), Some((source, Direction::North)));
        assert_eq!(ray.target(&world, false), Some((end, Direction::North)));

        world.0.insert(flowing, blocks::STONE);
        assert_eq!(ray.target(&world, true), Some((flowing, Direction::North)));
        world.0.insert(flowing, blocks::POWDER_SNOW);
        assert_eq!(ray.target(&world, true), Some((flowing, Direction::North)));

        let above_source = Actor {
            position: [0.5, 0.95 - f64::from(1.62f32), 0.5],
            ..actor
        };
        world.0.remove(&flowing);
        assert_eq!(
            ray::Ray::from_actor(&above_source).target(&world, true),
            Some((end, Direction::North))
        );
        world.0.insert(BlockPos::new(0, 1, 2), blocks::WATER);
        assert_eq!(
            ray::Ray::from_actor(&above_source).target(&world, true),
            Some((source, Direction::North))
        );
    }

    #[test]
    fn waterlogs_the_clicked_slab_and_sneaking_pours_on_the_clicked_side() {
        let slab = BlockPos::new(2, 0, 0);
        let side = BlockPos::new(1, 0, 0);
        let rules = Rules::vanilla();
        let mut changes = Changes::default();
        let mut world = Scratch(HashMap::from([(slab, blocks::OAK_SLAB)]));
        let mut level = BlockWorld::new(&mut world, &rules, &mut changes);
        assert_eq!(
            pour(&mut level, Bucket::Water, slab, Direction::West, false),
            Some(slab)
        );
        assert_eq!(level.block(slab).get(WATERLOGGED), Some(true));
        assert_eq!(level.block(side), blocks::AIR);
        let (bucket, _) = pick_up(&mut level, slab).unwrap();
        assert_eq!(bucket.item().name(), "minecraft:water_bucket");
        assert_eq!(level.block(slab), blocks::OAK_SLAB);

        assert_eq!(
            pour(
                &mut level,
                Bucket::from_item(
                    ItemId::from_name("axolotl_bucket").unwrap(),
                    &MobRegistry::vanilla()
                )
                .unwrap(),
                slab,
                Direction::West,
                true
            ),
            Some(side)
        );
        assert_eq!(level.block(side), blocks::WATER);
        assert_eq!(level.block(slab), blocks::OAK_SLAB);
    }

    #[test]
    fn a_blocked_fish_bucket_keeps_its_contents() {
        let floor = BlockPos::new(1, 0, 0);
        let above = BlockPos::new(1, 1, 0);
        let rules = Rules::vanilla();
        let mut changes = Changes::default();
        let mut world = Scratch(HashMap::from([
            (floor, blocks::STONE),
            (above, blocks::GLASS),
        ]));
        let mut level = BlockWorld::new(&mut world, &rules, &mut changes);
        assert_eq!(
            pour(
                &mut level,
                Bucket::from_item(
                    ItemId::from_name("cod_bucket").unwrap(),
                    &MobRegistry::vanilla()
                )
                .unwrap(),
                floor,
                Direction::Up,
                false
            ),
            None
        );
        assert_eq!(level.block(above), blocks::GLASS);
        assert!(level.effects.is_empty());
    }

    #[test]
    fn lava_mixes_and_only_sources_or_powder_snow_fill_a_bucket() {
        let west = BlockPos::new(1, 0, 0);
        let hit = BlockPos::new(2, 0, 0);
        let east = BlockPos::new(3, 0, 0);
        let rules = Rules::vanilla();
        let mut changes = Changes::default();
        let mut world = Scratch(HashMap::from([
            (hit, blocks::STONE),
            (west, blocks::POWDER_SNOW),
            (east, blocks::LAVA.with(LEVEL, 1).unwrap()),
            (BlockPos::new(1, 0, 1), blocks::WATER),
        ]));
        let mut level = BlockWorld::new(&mut world, &rules, &mut changes);
        assert!(pick_up(&mut level, east).is_none());
        let (bucket, _) = pick_up(&mut level, west).unwrap();
        assert_eq!(bucket.item().name(), "minecraft:powder_snow_bucket");
        assert_eq!(level.block(west), blocks::AIR);

        let actor = Actor {
            entity_id: 1,
            position: [0.5, 0.0, 0.5],
            yaw: -90.0,
            pitch: 0.0,
            sneaking: false,
            crouching: false,
            main_hand: &bucket,
            off_hand: &ItemStack::EMPTY,
            creative: false,
            hungry: false,
            may_build: true,
        };
        let powdered = glowberry_protocol::packets::block::BlockHit {
            pos: hit,
            face: Direction::West,
            cursor: [0.0, 0.5, 0.5],
            inside: false,
            world_border: false,
        };
        assert_eq!(
            block::use_item_on(&mut level, &actor, &bucket, Hand::Main, powdered, &[]),
            UseResult::Placed(west)
        );
        assert_eq!(level.block(west), blocks::POWDER_SNOW);
        assert!(pick_up(&mut level, west).is_some());

        assert_eq!(
            pour(&mut level, Bucket::Lava, hit, Direction::West, false),
            Some(west)
        );
        assert_eq!(level.block(west), blocks::OBSIDIAN);
        assert_eq!(
            pour(&mut level, Bucket::Lava, hit, Direction::East, false),
            Some(east)
        );
        let (bucket, _) = pick_up(&mut level, east).unwrap();
        assert_eq!(bucket.item().name(), "minecraft:lava_bucket");
        assert_eq!(level.block(east), blocks::AIR);
    }

    #[test]
    fn stacked_offhand_buckets_fill_inventory_then_drop_and_creative_keeps_the_hand() {
        let mut inventory = Inventory::new();
        let water = stack("minecraft:water_bucket");
        inventory.set_slot(OFF_HAND, empty_bucket().with_count(3));
        exchange(&mut inventory, Hand::Off, water.clone());
        assert!(same_kind(inventory.main_hand(), &water));
        assert_eq!(inventory.off_hand().count(), 2);

        for slot in MAIN.chain(HOTBAR) {
            inventory.set_slot(slot, stack("minecraft:stone").with_count(64));
        }
        exchange(&mut inventory, Hand::Off, water.clone());
        assert_eq!(inventory.off_hand().count(), 1);
        assert!(same_kind(&inventory.take_thrown()[0], &water));

        exchange(&mut inventory, Hand::Off, water.clone());
        assert!(same_kind(inventory.off_hand(), &water));
        exchange(&mut inventory, Hand::Off, empty_bucket());
        assert!(same_kind(inventory.off_hand(), &empty_bucket()));

        inventory.set_creative_mode(true);
        inventory.set_slot(HOTBAR.start, ItemStack::EMPTY);
        inventory.set_slot(HOTBAR.start + 1, ItemStack::EMPTY);
        exchange(&mut inventory, Hand::Off, water.clone());
        exchange(&mut inventory, Hand::Off, water.clone());
        assert!(same_kind(inventory.off_hand(), &empty_bucket()));
        assert!(same_kind(inventory.main_hand(), &water));
        assert!(inventory.slot(HOTBAR.start + 1).is_empty());

        exchange(&mut inventory, Hand::Main, empty_bucket());
        assert!(same_kind(inventory.main_hand(), &water));
    }
}
