//! Last values sent to one operator. The client discards them when it
//! forgets a chunk or stops tracking an entity.
use std::collections::{HashMap, VecDeque};

use glowberry_data::property::HONEY_LEVEL;
use glowberry_protocol::packets::{
    block::BlockPos,
    play::{
        BeeValue, BrainValue, BreezeValue, DebugBee, DebugBrain, DebugBreeze, DebugHive,
        DebugIntersection, DebugPath, DebugRaids, DebugStructure, DebugStructures,
        DebugSubscriptions, DebugVillage, HiveValue, Intersection, PathValue,
    },
};

use crate::{
    block_entity::{BlockEntityData, LocalPos},
    entity::mob::{
        AttackGoal, FlightGoal, Mob,
        vanilla::{bee, breeze::Phase},
    },
    game::{Game, Player},
    world::{FastSet, World, chunk::ChunkPos},
};

#[derive(Default)]
pub(super) struct Values {
    listeners: VecDeque<(ChunkPos, LocalPos)>,
    structures: FastSet<ChunkPos>,
    raid_chunks: FastSet<ChunkPos>,
    raids: HashMap<ChunkPos, Vec<BlockPos>>,
    hives: HashMap<BlockPos, HiveValue>,
    bees: HashMap<i32, BeeValue>,
    paths: HashMap<i32, PathValue>,
    brains: HashMap<i32, BrainValue>,
    villages: FastSet<BlockPos>,
    breezes: HashMap<i32, BreezeValue>,
}

impl Values {
    pub(super) fn sent_chunk(&mut self, pos: ChunkPos) {
        self.listeners.push_back((pos, LocalPos::from_index(0)));
    }

    pub(super) fn keep(&mut self, request: DebugSubscriptions) {
        if !request.listeners {
            self.listeners = VecDeque::new();
        }
        if !request.raids {
            self.raid_chunks = FastSet::default();
            self.raids = HashMap::new();
        }
        if !request.structures {
            self.structures = FastSet::default();
        }
        if !request.hives {
            self.hives = HashMap::new();
        }
        if !request.bees {
            self.bees = HashMap::new();
        }
        if !request.paths {
            self.paths = HashMap::new();
        }
        if !request.brains {
            self.brains = HashMap::new();
        }
        if !request.villages {
            self.villages = FastSet::default();
        }
        if !request.breezes {
            self.breezes = HashMap::new();
        }
    }

    pub(super) fn send(&mut self, request: DebugSubscriptions, player: &Player, game: &Game) {
        let world = &game.world;
        let entities = &game.entities;
        let mut budget = 512;
        // A listener appears after the chunk packet and before its hive
        // values. Resume large chunks at the first unsent block entity.
        self.listeners
            .retain(|(pos, _)| player.chunks.sent.contains(pos));
        while let Some((pos, next)) = self.listeners.front_mut() {
            if let Some(chunk) = world.loaded(*pos) {
                let entries = chunk.block_entities();
                let start = entries.partition_point(|e| e.pos < *next);
                for entry in &entries[start..] {
                    let at = entry.pos.world_pos(*pos);
                    if let Some(listener) =
                        crate::world::DebugEvents::block_listener(at, world.block(at), &entry.data)
                    {
                        if budget == 0 || !player.out.can_send_bulk() {
                            *next = entry.pos;
                            return;
                        }
                        player.send(&listener);
                        budget -= 1;
                    }
                }
            }
            self.listeners.pop_front();
        }
        if request.paths || request.bees || request.brains || request.breezes {
            self.paths.retain(|id, _| player.tracking.contains(id));
            self.bees.retain(|id, _| player.tracking.contains(id));
            self.brains.retain(|id, _| player.tracking.contains(id));
            self.breezes.retain(|id, _| player.tracking.contains(id));
            for &id in &player.tracking {
                let Some(slot) = entities.by_id(id).filter(|s| s.is_mob()) else {
                    continue;
                };
                let mob = entities.mob(slot);
                if request.paths {
                    if budget == 0 || !player.out.can_send_bulk() {
                        return;
                    }
                    if let Some(value) = path_update(&mut self.paths, id, mob) {
                        player.send(&DebugPath(id, value));
                        budget -= 1;
                    }
                }
                if request.bees && mob.ty.hooks.flight == Some(FlightGoal::Pollinate) {
                    let value = BeeValue {
                        home: bee::home(mob),
                        flower: bee::flower(mob),
                        travel: if bee::has(mob, bee::NECTAR) && !bee::has(mob, bee::STUNG) {
                            bee::Flight::of(mob).progress
                        } else {
                            0
                        },
                    };
                    if self.bees.get(&id) != Some(&value) {
                        if budget == 0 || !player.out.can_send_bulk() {
                            return;
                        }
                        player.send(&DebugBee(id, value));
                        self.bees.insert(id, value);
                        budget -= 1;
                    }
                }
                if request.brains
                    && let Some(value) = brain(mob, world)
                    && self.brains.get(&id) != Some(&value)
                {
                    if budget == 0 || !player.out.can_send_bulk() {
                        return;
                    }
                    player.send(&DebugBrain(id, &value));
                    self.brains.insert(id, value);
                    budget -= 1;
                }
                if !request.breezes || mob.ty.hooks.attack != Some(AttackGoal::Gusts) {
                    continue;
                }
                let value = BreezeValue {
                    target: (mob.goal_target != 0).then_some(mob.goal_target),
                    jump: matches!(mob.breeze_phase(), Phase::Inhaling | Phase::Jumping)
                        .then(|| mob.breeze_destination()),
                };
                if self.breezes.get(&id) != Some(&value) {
                    if budget == 0 || !player.out.can_send_bulk() {
                        return;
                    }
                    player.send(&DebugBreeze(id, value));
                    self.breezes.insert(id, value);
                    budget -= 1;
                }
            }
        }
        if request.villages {
            let sections = village_sections(game, player);
            self.villages.retain(|&pos| {
                if !player.chunks.sent.contains(&ChunkPos::of_block(pos)) {
                    return false;
                }
                if !sections.contains(&pos) && budget > 0 && player.out.can_send_bulk() {
                    player.send(&DebugVillage(pos, false));
                    budget -= 1;
                    return false;
                }
                true
            });
            for pos in sections {
                if budget == 0 || !player.out.can_send_bulk() {
                    return;
                }
                if self.villages.insert(pos) {
                    player.send(&DebugVillage(pos, true));
                    budget -= 1;
                }
            }
        }
        if request.raids {
            self.raid_chunks
                .retain(|pos| player.chunks.sent.contains(pos));
            self.raids.retain(|pos, _| player.chunks.sent.contains(pos));
            for &pos in &player.chunks.sent {
                let centres = world
                    .raids
                    .list
                    .iter()
                    .map(|raid| raid.centre)
                    .filter(|&centre| ChunkPos::of_block(centre) == pos);
                if self.raid_chunks.contains(&pos)
                    && centres
                        .clone()
                        .eq(self.raids.get(&pos).into_iter().flatten().copied())
                {
                    continue;
                }
                if budget == 0 || !player.out.can_send_bulk() {
                    return;
                }
                let centres: Vec<_> = centres.collect();
                player.send(&DebugRaids {
                    x: pos.x,
                    z: pos.z,
                    centres: &centres,
                });
                self.raid_chunks.insert(pos);
                if centres.is_empty() {
                    self.raids.remove(&pos);
                } else {
                    self.raids.insert(pos, centres);
                }
                budget -= 1;
            }
        }
        if request.structures {
            self.structures
                .retain(|pos| player.chunks.sent.contains(pos));
            for &pos in &player.chunks.sent {
                if self.structures.contains(&pos) {
                    continue;
                }
                if budget == 0 || !player.out.can_send_bulk() {
                    return;
                }
                let Some(chunk) = world.loaded(pos) else {
                    continue;
                };
                if let Some(starts) = chunk.structure_starts()
                    && let Some(packet) = structures(pos, starts)
                {
                    player.send(&packet);
                    budget -= 1;
                }
                self.structures.insert(pos);
            }
        }
        if request.hives {
            budget = self.send_hives(player, world, budget);
        }
        if request.intersections && budget > 0 {
            intersections(game, player, budget);
        }
    }

    fn send_hives(&mut self, player: &Player, world: &World, mut budget: usize) -> usize {
        // Forget unloaded chunks silently. Only advance the cache when the
        // packet fits, so the next tick retries any outstanding changes.
        self.hives.retain(|&pos, _| {
            if !player.chunks.sent.contains(&ChunkPos::of_block(pos))
                || world.loaded(ChunkPos::of_block(pos)).is_none()
            {
                return false;
            }
            if world.block(pos).get(HONEY_LEVEL).is_none()
                && budget > 0
                && player.out.can_send_bulk()
            {
                player.send(&DebugHive(pos, None));
                budget -= 1;
                return false;
            }
            true
        });
        for &chunk in &player.chunks.sent {
            let Some(loaded) = world.loaded(chunk) else {
                continue;
            };
            if budget == 0 || !player.out.can_send_bulk() {
                return budget;
            }
            // Empty hives can consist solely of a block state. Check the
            // palette before visiting individual blocks in a section.
            loaded.find_blocks(
                world.min_y()..=world.max_y(),
                |state| state.get(HONEY_LEVEL).is_some(),
                |x, y, z| {
                    if budget == 0 || !player.out.can_send_bulk() {
                        return;
                    }
                    let pos = BlockPos::new(chunk.x * 16 + x as i32, y, chunk.z * 16 + z as i32);
                    let state = loaded.block(x, y, z);
                    let occupants = match world.block_entity(pos).map(|be| &be.data) {
                        Some(BlockEntityData::Hive(hive)) => hive.occupants().len(),
                        _ => 0,
                    };
                    let value = HiveValue {
                        block: state.block().0,
                        occupants,
                        honey: state.get(HONEY_LEVEL).expect("selected hive"),
                        smoked: crate::block::hive::smoke_from(pos, |at| world.block(at)),
                    };
                    if self.hives.get(&pos) != Some(&value) {
                        player.send(&DebugHive(pos, Some(value)));
                        self.hives.insert(pos, value);
                        budget -= 1;
                    }
                },
            );
        }
        budget
    }
}

fn path_update<'a>(
    paths: &'a mut HashMap<i32, PathValue>,
    id: i32,
    mob: &Mob,
) -> Option<Option<&'a PathValue>> {
    let Some((route, cursor, target, remaining)) = mob.debug_route() else {
        return paths.remove(&id).map(|_| None);
    };
    let tolerance = mob.waypoint_tolerance();
    if let Some(path) = paths.get_mut(&id)
        && path.target == target
        && path
            .nodes
            .iter()
            .map(|n| n.0.packed())
            .eq(route.iter().copied())
    {
        if path.cursor == cursor && path.remaining == remaining && path.tolerance == tolerance {
            return None;
        }
        path.cursor = cursor;
        path.remaining = remaining;
        path.tolerance = tolerance;
    } else {
        let mut distance = 0.;
        let mut previous = None;
        let nodes = route
            .iter()
            .map(|&cell| {
                let pos = BlockPos::from_packed(cell);
                if let Some(from) = previous.replace(pos) {
                    distance += mob.ty.navigation.length(from, pos);
                }
                (pos, distance)
            })
            .collect();
        paths.insert(
            id,
            PathValue {
                target,
                cursor,
                nodes,
                tolerance,
                flying: mob.ty.hooks.flight.is_some(),
                remaining,
            },
        );
    }
    Some(paths.get(&id))
}

fn brain(mob: &Mob, world: &World) -> Option<BrainValue> {
    let v = mob.villager()?;
    let memory = &v.memories;
    let here = |site: crate::entity::mob::villager::Place| {
        (site.dimension == world.dimension() as u8).then_some(site.pos)
    };
    let mut memories = Vec::new();
    for (key, value) in [
        ("last_slept", memory.last_slept),
        ("last_woken", memory.last_woken),
        ("last_worked_at_poi", memory.last_worked_at_poi),
    ] {
        if let Some(tick) = value {
            memories.push(format!("{key}: {tick}"));
        }
    }
    for (key, place) in [
        ("home", memory.home),
        ("job_site", memory.job_site),
        ("meeting_point", memory.meeting_point),
        ("potential_job_site", memory.potential_job_site),
    ] {
        if let Some(pos) = place.and_then(here) {
            memories.push(format!("{key}: {}, {}, {}", pos.x, pos.y, pos.z));
        }
    }
    let inventory = v
        .inventory
        .slots()
        .iter()
        .filter(|s| !s.is_empty())
        .map(|s| format!("{} {}", s.count(), s.item().name()))
        .collect::<Vec<_>>()
        .join(", ");
    let activity = glowberry_data::villagers::activity(world.day_time(), mob.age < 0);
    Some(BrainValue {
        name: mob.uuid.to_string(),
        profession: v.profession_name(),
        xp: v.xp,
        health: mob.health,
        max_health: mob.max_health(),
        inventory,
        wants_golem: mob.wants_golem(world.game_time()),
        activity: format!("schedule: {activity:?}"),
        memories,
        gossips: v
            .gossips
            .iter()
            .map(|g| {
                format!(
                    "{}: {:?} {}",
                    uuid::Uuid::from_u128(g.target),
                    g.kind,
                    g.value
                )
            })
            .collect(),
        sites: [memory.home, memory.job_site, memory.meeting_point]
            .into_iter()
            .flatten()
            .filter_map(here)
            .collect(),
        potential: memory.potential_job_site.and_then(here),
    })
}

fn village_sections(game: &Game, player: &Player) -> FastSet<BlockPos> {
    let mut sites = Vec::new();
    // Check the claim, not its neighbours. A village can extend below the floor.
    let height = game.world.min_y()..=game.world.max_y();
    game.claimed_sites(&mut sites, |site| height.contains(&site.y));
    let mut sections = FastSet::default();
    for site in sites {
        for dx in -1..=1 {
            for dz in -1..=1 {
                let chunk = ChunkPos {
                    x: (site.x >> 4) + dx,
                    z: (site.z >> 4) + dz,
                };
                if !player.chunks.sent.contains(&chunk) {
                    continue;
                }
                for dy in -1..=1 {
                    sections.insert(BlockPos::new(
                        chunk.x * 16 + 8,
                        ((site.y >> 4) + dy) * 16 + 8,
                        chunk.z * 16 + 8,
                    ));
                }
            }
        }
    }
    sections
}

// Vanilla refreshes these ephemeral markers even for stationary bodies.
fn intersections(game: &Game, player: &Player, limit: usize) {
    let mut sent = 0;
    let players = game
        .players
        .iter()
        .filter(|p| p.conn == player.conn || player.tracking.contains(&p.entity_id))
        .map(Player::hitbox);
    let entities = player
        .tracking
        .iter()
        .filter_map(|&id| game.entities.bounds(game.entities.by_id(id)?));
    for bounds in players.chain(entities) {
        let [x0, y0, z0] = bounds.min.map(|n| (n + 1e-7).floor() as i32);
        let [x1, y1, z1] = bounds.max.map(|n| (n - 1e-7).floor() as i32);
        let y0 = y0.max(game.world.min_y());
        let y1 = y1.min(game.world.max_y());
        if y0 > y1 {
            continue;
        }

        // A saved interaction can span millions of chunks. Bound the search
        // by the viewer's sent set, with a single lookup for small bodies.
        let first = ChunkPos {
            x: x0 >> 4,
            z: z0 >> 4,
        };
        let last = ChunkPos {
            x: x1 >> 4,
            z: z1 >> 4,
        };
        let mut visit = |chunk: ChunkPos| {
            let left = chunk.x * 16;
            let back = chunk.z * 16;
            for x in x0.max(left)..=x1.min(left + 15) {
                for y in y0..=y1 {
                    for z in z0.max(back)..=z1.min(back + 15) {
                        if sent == limit || !player.out.can_send_bulk() {
                            return false;
                        }
                        let pos = BlockPos::new(x, y, z);
                        let data = game.world.block(pos).data();
                        let kind = if data.is_air() {
                            Intersection::Air
                        } else if !data.fluid.is_empty() {
                            Intersection::Fluid
                        } else {
                            Intersection::Block
                        };
                        player.send(&DebugIntersection(pos, kind));
                        sent += 1;
                    }
                }
            }
            true
        };
        let chunks = &player.chunks.sent;
        if first == last {
            if chunks.contains(&first) && !visit(first) {
                return;
            }
        } else if !chunks
            .iter()
            .copied()
            .filter(|p| (first.x..=last.x).contains(&p.x) && (first.z..=last.z).contains(&p.z))
            .all(visit)
        {
            return;
        }
    }
}

// Starts belong to their origin chunk. Neighbouring references do not
// produce more boxes, and an empty chunk has no structure packet.
fn structures(pos: ChunkPos, starts: &glowberry_nbt::Compound) -> Option<DebugStructures> {
    let corners = |bounds: glowberry_structures::Bounds| {
        [bounds.min, bounds.max].map(|[x, y, z]| BlockPos::new(x, y, z))
    };
    let starts: Vec<_> = starts
        .iter()
        .filter_map(|(id, tag)| {
            let (bounds, pieces) =
                glowberry_structures::Start::saved_bounds(id, tag.as_compound()?, corners)?;
            Some(DebugStructure {
                bounds: corners(bounds),
                pieces,
            })
        })
        .collect();
    (!starts.is_empty()).then_some(DebugStructures {
        x: pos.x,
        z: pos.z,
        starts,
    })
}

#[cfg(test)]
#[test]
fn nether_structure_matches_vanilla() {
    use glowberry_anvil::{ChunkData, RegionFile};
    use glowberry_protocol::Clientbound;
    let Some(root) = std::env::var_os("GLOWBERRY_OVERLAY_TRACE") else {
        return;
    };
    let root = std::path::Path::new(&root);
    let region = RegionFile::open(
        &root.join("world/dimensions/minecraft/the_nether/region/r.0.0.mca"),
        false,
    )
    .unwrap()
    .unwrap();
    let data = ChunkData::from_bytes(&region.read(0, 0).unwrap().unwrap()).unwrap();
    let starts = data
        .extra
        .compound("structures")
        .unwrap()
        .compound("starts")
        .unwrap();
    let packet = structures(ChunkPos { x: 0, z: 0 }, starts).unwrap();
    let mut body = bytes::BytesMut::new();
    packet.write(&mut body);
    let rows = std::fs::read_to_string(root.join("values.tsv")).unwrap();
    use std::fmt::Write;
    let mut hex = String::new();
    for byte in body {
        write!(hex, "{byte:02x}").unwrap();
    }
    assert!(
        rows.lines()
            .any(|row| row.strip_prefix("dimension\tdebug/chunk_value\t") == Some(hex.as_str()))
    );
}
