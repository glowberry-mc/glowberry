//! Items that use an eye ray, including buckets and water surface plants.

use glowberry_data::{ItemId, SoundEventId, property::WATERLOGGED};
use glowberry_protocol::packets::{block::UseItem, entity::HandSwing};

use super::*;
use crate::{
    block::{
        HeldItemChange,
        interactions::{Bucket, pick_up},
    },
    entity::mob::{MobRegistry, vanilla::aquatic},
    inventory::{HOTBAR, MAIN, OFF_HAND, same_kind},
};

const PLAYER_SOUNDS: i32 = 7;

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
        let radius = self.shared.config.spawn_protection.get();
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
        let egg = self.rules.item_action(held.item()) == Some(block::ItemAction::SpawnEgg);
        let bottle = held.item() == glowberry_data::GLASS_BOTTLE;
        let bucket = Bucket::from_item(held.item(), self.world.mob_registry());
        let surface_plant = matches!(
            self.rules.item(held.item()),
            block::ItemPlacement::OnWater(_)
        );
        let boat = crate::entity::boat::Kind::parse(held.item().name());
        if bucket.is_none() && !surface_plant && !bottle && !egg && boat.is_none() {
            return;
        }
        if player.game_mode == GameMode::Spectator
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
        if bottle {
            let body = player.hitbox();
            let reach = glowberry_data::Aabb {
                min: body.min.map(|v| v - 2.),
                max: body.max.map(|v| v + 2.),
            };
            // Ownership decides even while the cloud is waiting or has no custom particle.
            let found = self.entities.clouds_in(reach).find_map(|(slot, cloud)| {
                if cloud.owner == 0 {
                    return None;
                }
                let owner = self.entities.find_mob_by_uuid(cloud.owner)?;
                Some((slot, self.entities.mob(owner).ty.hooks.bottled_cloud?))
            });
            if let Some((slot, (item, sound))) = found {
                let cloud = self.entities.cloud_mut(slot);
                cloud.radius = (cloud.radius - 0.5).max(0.);
                let pos = player.position;
                let cloud_id = cloud.id;
                let bottle = held.clone();
                self.entity_sound(sound, pos, 1., 1.);
                self.trigger(
                    index,
                    "minecraft:player_interacted_with_entity",
                    super::advancements::Event {
                        item: Some(&bottle),
                        source_id: Some(cloud_id),
                        ..Default::default()
                    },
                );
                self.world.game_event(
                    &self.rules,
                    glowberry_data::game_event::FLUID_PICKUP,
                    pos,
                    false,
                    None,
                );
                self.send_cloud_size(slot);
                self.finish_bucket(index, hand, stack(item));
                return;
            }
        }
        let actor = player.actor();
        let ray = ray::Ray::from_actor(&actor);
        if let Some(kind) = boat {
            if let Some((block, at)) = ray.boat_target(&self.world)
                && player.can_place(&self.world, block, held)
                && !self.spawn_protects(index, block)
            {
                self.place_boat(index, hand, kind, at);
            }
            return;
        }
        let Some((hit, face)) = ray.target(
            &self.world,
            egg || bottle || surface_plant || bucket == Some(Bucket::Empty),
        ) else {
            return;
        };
        // Eggs share their permission check with the direct block click.
        if !bottle && !egg && !player.can_place(&self.world, hit, held) {
            return;
        }
        if self.spawn_protects(index, hit) {
            self.players[index].send(&play::SystemChat {
                text: &spawn_protection_message(hit),
                overlay: true,
            });
            return;
        }

        if egg {
            self.use_egg(index, hand, hit, None);
            return;
        }
        let player = &self.players[index];
        let mut level = blocks!(self);
        if bottle {
            if level.is_water_source(hit) {
                pickup_sound(&mut level, player, "minecraft:item.bottle.fill");
                let effects = level.effects;
                self.apply_effects(effects);
                self.finish_bucket(index, hand, crate::potion::water_bottle());
            }
            return;
        }
        let Some(bucket) = bucket else {
            let obstacles = super::obstacles(&self.players, &self.entities, hit);
            let actor = player.actor();
            let item = if hand == Hand::Off {
                actor.off_hand
            } else {
                actor.main_hand
            };
            let result = block::place_on_water(&mut level, &actor, item, hit, &obstacles);
            let effects = level.effects;
            if matches!(result, UseResult::Placed(_)) {
                let used = item.item();
                self.players[index].statistics.used(used);
                self.players[index].inventory.consume(hand == Hand::Off, 1);
            }
            self.apply_effects(effects);
            return;
        };
        let mut release = None;
        let result = if bucket == Bucket::Empty {
            pick_up(&mut level, hit).map(|(item, sound)| {
                level.emit_game_event(
                    hit,
                    glowberry_data::game_event::FLUID_PICKUP,
                    level.block(hit),
                );
                pickup_sound(&mut level, player, sound);
                item
            })
        } else {
            pour(
                &mut level,
                bucket,
                hit,
                face,
                player.sneaking,
                player.entity_id,
            )
            .map(|pos| {
                if !matches!(bucket, Bucket::Animal(kind) if !kind.wet) {
                    level.emit_game_event(
                        pos,
                        glowberry_data::game_event::FLUID_PLACE,
                        level.block(pos),
                    );
                }
                if let Bucket::Animal(_) = bucket {
                    let held = player.inventory.slot(super::bows::hand_slot(player, hand));
                    release = Some((pos, held.clone()));
                }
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
            // A land animal let out into a wall goes on top of it.
            if mob.ty.hooks.scoop.is_some() && self.rules.counts_as_solid(self.world.block(pos)) {
                mob.pos[1] += 1.;
                mob.sync.base = mob.pos;
            }
            mob.id = self.next_entity_id;
            self.next_entity_id += 1;
            self.entities.add_mob(mob, registry);
        }
    }

    pub(super) fn finish_bucket(&mut self, index: usize, hand: Hand, result: ItemStack) {
        let player = &mut self.players[index];
        let slot = super::bows::hand_slot(player, hand);
        player.statistics.used(player.inventory.slot(slot).item());
        self.exchange_bucket(index, hand, result);
    }

    /// Catching an animal doesn't count as using the bucket.
    pub(super) fn exchange_bucket(&mut self, index: usize, hand: Hand, result: ItemStack) {
        if !result.is_empty() && result.item().name().ends_with("_bucket") {
            self.trigger(
                index,
                "minecraft:filled_bucket",
                super::advancements::Event {
                    item: Some(&result),
                    ..Default::default()
                },
            );
        }
        exchange(&mut self.players[index].inventory, hand, result);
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
        let swing = encode(&HandSwing::whack(player.entity_id, hand));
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

fn pickup_sound(level: &mut BlockWorld<'_>, player: &Player, name: &str) {
    let sound = SoundEventId::from_name(name).expect("vanilla bucket sound");
    level.play_sound_at(
        Some(player.entity_id),
        player.position,
        sound,
        PLAYER_SOUNDS,
        1.,
        1.,
    );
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

/// Returns the placement position, including a container filled in place.
fn pour(
    level: &mut BlockWorld<'_>,
    bucket: Bucket,
    hit: BlockPos,
    face: Direction,
    sneaking: bool,
    player: i32,
) -> Option<BlockPos> {
    let adjacent = block::relative(hit, face);
    // Water is offered to the clicked container first. Sneaking skips that
    // offer and tries the block on the other side of the face instead.
    let mut pos = adjacent;
    if bucket != Bucket::Lava && !sneaking && level.block(hit).get(WATERLOGGED).is_some() {
        pos = hit;
    }
    block::interactions::pour_at(level, pos, bucket, Some(player))
}

#[cfg(test)]
mod tests {
    use glowberry_data::block as blocks;
    use glowberry_data::{BlockState, property::LEVEL};

    use super::*;

    #[derive(Default)]
    struct Scratch(HashMap<BlockPos, BlockState>);

    impl block::Blocks<crate::world::World> for Scratch {
        fn block(&self, pos: BlockPos) -> BlockState {
            self.0.get(&pos).copied().unwrap_or(blocks::AIR)
        }

        fn set_block(&mut self, pos: BlockPos, state: BlockState) -> Option<BlockState> {
            Some(self.0.insert(pos, state).unwrap_or(blocks::AIR))
        }
    }

    fn fill(game: &mut Game) -> &'static str {
        game.players[0]
            .inventory
            .set_slot(HOTBAR.start, stack("minecraft:glass_bottle"));
        game.use_equipped_item(
            0,
            UseItem {
                hand: Hand::Main,
                sequence: 1,
                yaw: 0.,
                pitch: 0.,
            },
        );
        game.players[0].inventory.main_hand().item().name()
    }

    #[test]
    fn dragon_breath_reach_matches_vanilla() {
        use crate::entity::{cloud, mob::vanilla::dragon, saved};
        use crate::game::entity_chunks::tests::{join_probe, load, open_game};
        use glowberry_nbt::Compound;
        let Some(path) = std::env::var_os("GLOWBERRY_SHULKER_TRACE") else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let mut game = open_game(dir.path());
        load(&mut game, ChunkPos { x: 0, z: 0 });
        let at = [8.5, 100., 4.5];
        join_probe(&mut game, at);
        game.players[0].awaiting_teleport = None;
        let owner = game.summon(dragon::NAME, at, Compound::new()).unwrap();
        let id = game.entities.mob(owner).uuid.as_u128();
        let mut rows = 0;
        for line in std::fs::read_to_string(path).unwrap().lines() {
            let Some(row) = line.strip_prefix("reach ") else {
                continue;
            };
            let (gap, radius) = row.split_once(' ').unwrap();
            let pos = [at[0] + gap.parse::<f64>().unwrap(), at[1], at[2]];
            let slot = game
                .summon(
                    cloud::NAME,
                    pos,
                    Compound::new().with("Owner", saved::uuid_words(id)),
                )
                .unwrap();
            fill(&mut game);
            let cloud = game.entities.cloud_mut(slot);
            assert_eq!(
                cloud.radius,
                radius.trim_end_matches('f').parse::<f32>().unwrap(),
                "{line}"
            );
            cloud.removed = true;
            rows += 1;
        }
        assert_eq!(rows, 4);
    }

    #[test]
    fn dragon_breath_needs_a_dragon_owner_even_before_the_first_dose() {
        use crate::entity::{cloud, mob::vanilla::dragon};
        use crate::game::entity_chunks::tests::{join_probe, load, open_game};
        use glowberry_nbt::Compound;
        let dir = tempfile::tempdir().unwrap();
        let mut game = open_game(dir.path());
        load(&mut game, ChunkPos { x: 0, z: 0 });
        let at = [8.5, 100., 4.5];
        join_probe(&mut game, at);
        game.players[0].awaiting_teleport = None;
        let owner = game.summon(dragon::NAME, at, Compound::new()).unwrap();
        let id = game.entities.mob(owner).uuid.as_u128();
        let mut mist = cloud::Cloud::new(37, at, 0, ItemStack::EMPTY);
        mist.breath = true;
        let slot = game.entities.add_cloud(mist);
        assert_eq!(fill(&mut game), "minecraft:glass_bottle");
        let mist = game.entities.cloud_mut(slot);
        mist.breath = false;
        mist.owner = id;
        game.world.trace = Some(Vec::new());
        assert_eq!(fill(&mut game), "minecraft:dragon_breath");
        assert!(game.world.trace.as_ref().unwrap().iter().any(|entry|
            matches!(entry, crate::world::Traced::Criterion(_, name) if name.as_ref() == "minecraft:player_interacted_with_entity")
        ));
        assert_eq!(game.entities.cloud(slot).radius, 2.5);
        game.players[0].inventory.set_creative_mode(true);
        game.players[0].game_mode = GameMode::Creative;
        game.entities.cloud_mut(slot).radius = 0.4;
        assert_eq!(fill(&mut game), "minecraft:glass_bottle");
        assert_eq!(game.entities.cloud(slot).radius, 0.);
        assert!(!game.entities.cloud(slot).removed);
        assert!(
            HOTBAR
                .chain(MAIN)
                .any(|i| game.players[0].inventory.slot(i).item().name()
                    == "minecraft:dragon_breath")
        );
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
            eye_height: 1.62,
            main_hand: &empty,
            off_hand: &empty,
            creative: false,
            reach: 4.5,
            hungry: false,
            may_build: true,
            can_edit: true,
            operator: false,
            text_filtering: false,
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
            pour(&mut level, Bucket::Water, slab, Direction::West, false, 1),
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
                true,
                1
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
                false,
                1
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
            eye_height: 1.62,
            main_hand: &bucket,
            off_hand: &ItemStack::EMPTY,
            creative: false,
            reach: 4.5,
            hungry: false,
            may_build: true,
            can_edit: true,
            operator: false,
            text_filtering: false,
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
            pour(&mut level, Bucket::Lava, hit, Direction::West, false, 1),
            Some(west)
        );
        assert_eq!(level.block(west), blocks::OBSIDIAN);
        assert_eq!(
            pour(&mut level, Bucket::Lava, hit, Direction::East, false, 1),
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
