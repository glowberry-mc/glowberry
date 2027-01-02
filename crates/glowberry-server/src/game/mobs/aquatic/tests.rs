use super::*;
use crate::{
    game::entity_chunks::tests::{TestWorld, join_probe, load, open_game},
    inventory::HOTBAR,
    rng::Rng,
};
use glowberry_data::{SoundEventId, block, packets::play::clientbound as ids};
use glowberry_features::random::FeatureRandom;
use glowberry_protocol::{
    Reader,
    item::StackCodec,
    packets::block::{BlockPos, Sound},
};

const CENTRE: [f64; 3] = [8.5, 80., 8.5];

fn pool() -> (TestWorld, Game) {
    let dir =
        TestWorld(std::env::temp_dir().join(format!("glowberry-pool-{}", uuid::Uuid::new_v4())));
    let mut game = open_game(&dir.0);
    // Anything within a block of a chunk that isn't loaded counts as dry, so
    // the water needs its neighbours.
    for x in -1..=1 {
        for z in -1..=1 {
            load(&mut game, ChunkPos { x, z });
        }
    }
    game.world
        .set_difficulty(glowberry_anvil::Difficulty::Normal);
    game.rng = Rng::seeded(42);
    for x in 0..16 {
        for z in 0..16 {
            for y in 77..=83 {
                game.world.set_block(
                    BlockPos::new(x, y, z),
                    if y == 77 { block::STONE } else { block::WATER },
                );
            }
            game.world.set_block(BlockPos::new(x, 88, z), block::STONE);
        }
    }
    (dir, game)
}

fn trace() -> Option<String> {
    std::env::var_os("GLOWBERRY_AQUATIC_TRACE").map(|path| std::fs::read_to_string(path).unwrap())
}

fn summon(game: &mut Game, name: &str) -> Slot {
    game.entities.remove_where(|_, _| true);
    game.summon(&format!("minecraft:{name}"), CENTRE, Compound::new())
        .unwrap()
}

fn stack(hex: &str) -> ItemStack {
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect::<Vec<_>>();
    ItemStack::decode_optional(&mut Reader::new(&bytes), StackCodec::Trusted).unwrap()
}

fn saved(item: &ItemStack) -> Compound {
    item.to_nbt(|ty| panic!("unwritable {ty:?}")).unwrap()
}

fn reload(game: &Game, mob: Mob) -> Mob {
    let tag = StoredEntity::Mob(mob).into_nbt().unwrap();
    let StoredEntity::Mob(loaded) =
        StoredEntity::read_counting(tag, game.world.mob_registry(), &mut Default::default())
            .unwrap()
    else {
        panic!("swimmer went dormant")
    };
    loaded
}

#[test]
fn buckets_match_vanilla_wire_items_and_round_trip_through_disk() {
    let Some(reference) = trace() else { return };
    let (_dir, mut game) = pool();
    let mut count = 0;
    for line in reference.lines().filter(|line| line.starts_with("bucket ")) {
        let mut fields = line.split_whitespace().skip(1);
        let name = fields.next().unwrap();
        let vanilla = stack(fields.next().unwrap());
        let mut nbt = Compound::new()
            .with("CustomName", "Bubbles")
            .with("Health", 2_f32)
            .with("NoAI", true)
            .with("Silent", true)
            .with("NoGravity", true)
            .with("Glowing", true);
        if matches!(name, "salmon" | "tropical_fish" | "axolotl") {
            nbt.insert("Invulnerable", true);
        }
        match name {
            "salmon" => {
                nbt.insert("type", "large");
            }
            "axolotl" => {
                nbt.insert("Variant", 4);
                nbt.insert("Age", -1200);
            }
            "tropical_fish" => {
                nbt.insert("Variant", 0x04090300);
            }
            _ => {}
        }
        let slot = game
            .summon(&format!("minecraft:{name}"), CENTRE, nbt)
            .unwrap();
        let caught = vanilla::aquatic::catch(game.entities.mob(slot));
        if vanilla.item().name() == "minecraft:water_bucket" {
            assert!(caught.is_none(), "{name}");
            continue;
        }
        assert_eq!(saved(&caught.unwrap()), saved(&vanilla), "{name}");
        let item = ItemStack::from_nbt(&saved(&vanilla)).unwrap();
        assert!(item.patch().unwrap().kept().is_empty());
        let mob = vanilla::aquatic::release(
            &item,
            BlockPos::new(10, 78, 10),
            game.world.mob_registry(),
            &mut game.rng,
        )
        .unwrap();
        let mob = reload(&game, mob);
        assert_eq!(mob.pos, [10.5, 78., 10.5]);
        assert!(vanilla::aquatic::from_bucket(&mob));
        assert_eq!(
            saved(&vanilla::aquatic::catch(&mob).unwrap()),
            saved(&vanilla),
            "{name}"
        );
        count += 1;
    }
    assert_eq!(count, 6);
}

fn xyz(field: &str) -> [f64; 3] {
    let mut values = field.split(',');
    std::array::from_fn(|_| values.next().unwrap().parse().unwrap())
}

#[test]
fn swimming_drag_air_and_flops_match_vanilla() {
    let Some(reference) = trace() else { return };
    let (_dir, mut game) = pool();
    let mut count = 0;
    let mut slot = None;
    for line in reference.lines() {
        let fields = line.split_whitespace().collect::<Vec<_>>();
        match fields.as_slice() {
            ["swim", name, tick, pos, vel, air, _] => {
                if *tick == "1" {
                    slot = Some(summon(&mut game, name));
                    game.entities.mob_mut(slot.unwrap()).vel = [0.15, 0.01, -0.1];
                }
                let mob = game.entities.mob_mut(slot.unwrap());
                let species = mob.ty.hooks.swimmer.unwrap();
                // Follow the initial glide up to the first random turn.
                let ticks = if species.jet {
                    8
                } else if matches!(*name, "cod" | "tropical_fish") {
                    16
                } else {
                    2
                };
                if tick.parse::<u32>().unwrap() > ticks {
                    continue;
                }
                mob.tick(&game.world, None, None, &mut game.rng);
                for (actual, expected) in mob
                    .pos
                    .into_iter()
                    .chain(mob.vel)
                    .zip(xyz(pos).into_iter().chain(xyz(vel)))
                {
                    assert!(
                        (actual - expected).abs() < 0.00001,
                        "{line} got {actual}, expected {expected}"
                    );
                }
                assert_eq!(mob.air, air.parse::<i16>().unwrap(), "{line}");
            }
            ["dry", name, tick, air, hp, pos, vel] => {
                if *tick == "1" {
                    let fish = summon(&mut game, name);
                    let mob = game.entities.mob_mut(fish);
                    mob.pos[1] = 89.;
                    mob.air = 1;
                    slot = Some(fish);
                    count += 1;
                }
                let fish = slot.unwrap();
                game.tick_mob(fish, 0);
                let mob = game.entities.mob(fish);
                assert_eq!(mob.air, air.parse::<i16>().unwrap(), "{line}");
                assert_eq!(mob.health, hp.parse::<f32>().unwrap(), "{line}");
                let kind = mob.ty.hooks.swimmer.unwrap();
                if kind.flop.is_some() && mob.health > 0. {
                    assert!(
                        (mob.pos[1] - xyz(pos)[1]).abs() < 0.00001,
                        "{line} got {:?}",
                        mob.pos
                    );
                    assert!(
                        (mob.vel[1] - xyz(vel)[1]).abs() < 0.00001,
                        "{line} got {:?}",
                        mob.vel
                    );
                }
            }
            _ => {}
        }
    }
    assert_eq!(count, 10);
}

pub(in crate::game::mobs) fn shore() -> Option<String> {
    std::env::var_os("GLOWBERRY_SHORE_TRACE").map(|path| std::fs::read_to_string(path).unwrap())
}

/// A wildlife recording by the name of the probe mode that made it.
pub(in crate::game::mobs) fn recording(mode: &str) -> Option<String> {
    let folder = std::path::PathBuf::from(std::env::var_os("GLOWBERRY_WILDLIFE_TRACE")?);
    let path = folder.join(format!("{mode}.txt"));
    Some(std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())))
}

#[derive(Default)]
pub(in crate::game::mobs) struct Sample {
    pub n: usize,
    actual: f64,
    reference: f64,
    squares: [f64; 2],
}

impl Sample {
    pub fn record(&mut self, actual: f64, reference: f64) {
        self.n += 1;
        self.actual += actual;
        self.reference += reference;
        self.squares[0] += actual * actual;
        self.squares[1] += reference * reference;
    }

    // The streams are independent, so the variance of the difference is
    // the sum of both variances. Keep the measured movement bias separate
    // from sampling error and cap the total in blocks (or ticks).
    pub fn compare(&self, label: &str, bias: f64, limit: f64) {
        let n = self.n as f64;
        let (actual, reference) = (self.actual / n, self.reference / n);
        let variance = (self.squares[0] / n - actual * actual).max(0.)
            + (self.squares[1] / n - reference * reference).max(0.);
        let error = (variance / (n - 1.)).sqrt();
        let tolerance = (bias + 5. * error).min(limit);
        eprintln!(
            "{label} over {} seeds, Glowberry {actual:.3}, vanilla {reference:.3}, standard error {error:.3}, tolerance {tolerance:.3}",
            self.n
        );
        assert!(
            (actual - reference).abs() <= tolerance,
            "{label}: {actual}, vanilla {reference}, tolerance {tolerance}"
        );
    }
}

#[test]
fn a_follower_swims_away_even_when_its_leader_is_behind_the_player() {
    let (_dir, mut game) = pool();
    let _packets = player(&mut game);
    game.players[0].position = [6.5, 80., 8.5];
    let follower = summon(&mut game, "cod");
    let leader = game
        .summon("minecraft:cod", [4.5, 80., 8.5], Compound::new())
        .unwrap();
    game.entities.mob_mut(follower).goal_target = game.entities.mob(leader).id;
    for _ in 0..6 {
        game.tick_mob(follower, 0);
    }
    assert!(game.entities.mob(follower).pos[0] > CENTRE[0]);
}

#[test]
fn tadpoles_drift_instead_of_fleeing_a_nearby_player() {
    let Some(reference) = trace() else { return };
    let (_dir, mut game) = pool();
    let _packets = player(&mut game);
    for near in [false, true] {
        let prefix = format!("tadpole {near} ");
        game.players[0].position = [6.5, if near { 80. } else { 100. }, 8.5];
        let mut drift = Sample::default();
        for row in reference
            .lines()
            .filter_map(|line| line.strip_prefix(&prefix))
        {
            let (seed, end) = row.split_once(' ').unwrap();
            game.rng = Rng::seeded(seed.parse::<u64>().unwrap() + 1);
            let slot = summon(&mut game, "tadpole");
            for _ in 0..60 {
                game.tick_mob(slot, 0);
            }
            drift.record(
                game.entities.mob(slot).pos[0] - CENTRE[0],
                xyz(end)[0] - CENTRE[0],
            );
        }
        assert_eq!(drift.n, 64);
        drift.compare(&prefix, 0., 1.);
    }
}

#[test]
fn a_tadpole_turns_ten_degrees_a_tick_at_most() {
    let (_dir, mut game) = pool();
    let _packets = player(&mut game);
    game.players[0].position = [6.5, 100., 8.5];
    let slot = summon(&mut game, "tadpole");
    let mut most = 0_f32;
    for _ in 0..400 {
        let before = game.entities.mob(slot).yaw;
        game.tick_mob(slot, 0);
        let turn = game.entities.mob(slot).yaw - before;
        most = most.max(((turn + 180.).rem_euclid(360.) - 180.).abs());
    }
    assert!((most - 10.).abs() < 0.01, "{most}");
}

#[test]
fn schools_keep_vanilla_spacing_across_seeds() {
    let Some(reference) = trace() else { return };
    let (_dir, mut game) = pool();
    let _packets = player(&mut game);
    for scenario in ["school", "idle", "approach"] {
        for name in ["cod", "salmon", "tropical_fish"] {
            let prefix = format!("{scenario} entity.minecraft.{name} ");
            let mut school = Vec::new();
            let mut spacing = Sample::default();
            let mut displacement = Sample::default();
            let mut retreat = Sample::default();
            let mut distance = [0.; 2];
            let start = [5.5, 80., 8.5];
            for line in reference.lines().filter_map(|l| l.strip_prefix(&prefix)) {
                let mut fields = line.split_whitespace();
                let seed = fields.next().unwrap().parse::<i64>().unwrap();
                let tick = fields.next().unwrap().parse::<usize>().unwrap();
                if tick == 1 {
                    game.players[0].position = if scenario == "school" {
                        [2.5, 80., 2.5]
                    } else {
                        [8.5, 100., 8.5]
                    };
                    game.entities.remove_where(|_, _| true);
                    school.clear();
                    let mut group = vanilla::aquatic::Group::default();
                    let mut random = FeatureRandom::new(seed);
                    game.rng = Rng::seeded(seed as u64 + 1);
                    distance = [0.; 2];
                    for i in 0..5 {
                        let slot = game
                            .summon(
                                &format!("minecraft:{name}"),
                                [start[0] + f64::from(i), start[1], start[2]],
                                Compound::new(),
                            )
                            .unwrap();
                        group.join(game.entities.mob_mut(slot), i, &mut random);
                        school.push(slot);
                    }
                }
                if scenario == "approach" && tick == 11 {
                    game.players[0].position = [7.5, 80., 7.5];
                }
                for &fish in &school {
                    game.tick_mob(fish, 0);
                }
                let leader = game.entities.mob(school[0]);
                let mean_distance = |pos| {
                    school[1..]
                        .iter()
                        .map(|&s| distance_squared(pos, game.entities.mob(s).pos).sqrt())
                        .sum::<f64>()
                        / 4.
                };
                distance[0] += mean_distance(leader.pos);
                distance[1] += fields.next().unwrap().parse::<f64>().unwrap();
                if tick == 100 {
                    spacing.record(distance[0] / 100., distance[1] / 100.);
                    displacement.record(
                        distance_squared(start, leader.pos).sqrt(),
                        distance_squared(start, xyz(fields.next().unwrap())).sqrt(),
                    );
                    retreat.record(
                        mean_distance(game.players[0].position),
                        fields.next().unwrap().parse().unwrap(),
                    );
                }
            }
            let label = format!("{scenario} {name}");
            let (bias, limit) = match scenario {
                "idle" => (0., 0.5),
                "approach" => {
                    retreat.compare(&format!("{label} retreat"), 0.4, 0.7);
                    (0.55, 0.8)
                }
                _ => (0., 1.05),
            };
            assert_eq!(spacing.n, 256);
            spacing.compare(&format!("{label} spacing"), 0.1, 0.28);
            displacement.compare(&format!("{label} displacement"), bias, limit);
        }
    }
}

#[test]
fn a_squid_aims_each_escape_stroke_from_its_current_position() {
    let (_dir, mut game) = pool();
    let _packets = player(&mut game);
    game.players[0].position = [6.5, 79., 8.5];
    let slot = summon(&mut game, "squid");
    game.tick_mob(slot, 0);
    let player = &game.players[0];
    let source = (player.entity_id, player.position);
    game.damage_mob(slot, 1., "minecraft:player_attack", Some(source), 0, false);
    game.entities.mob_mut(slot).vel = [0.; 3];
    for _ in 0..30 {
        game.tick_mob(slot, 0);
        if game.entities.mob(slot).vel[0] > 0. {
            break;
        }
    }
    for speed in [0.3, 0.3, 0.345, 0.39] {
        assert!(distance_squared(game.entities.mob(slot).vel, [speed, speed / 2., 0.]) < 1e-10);
        game.tick_mob(slot, 0);
    }
}

#[test]
fn swimming_beyond_the_initial_impulse_matches_vanilla() {
    let Some(reference) = trace() else { return };
    let (_dir, mut game) = pool();
    let _packets = player(&mut game);
    for edge in [-1, 16] {
        for i in 0..16 {
            for y in 78..=85 {
                for pos in [BlockPos::new(edge, y, i), BlockPos::new(i, y, edge)] {
                    game.world.set_block(pos, block::STONE);
                }
            }
        }
    }
    for name in [
        "cod",
        "salmon",
        "tropical_fish",
        "pufferfish",
        "squid",
        "glow_squid",
        "axolotl",
        "tadpole",
    ] {
        for hit in [false, true] {
            if hit && !name.ends_with("squid") {
                continue;
            }
            let mode = if hit { "escape" } else { "roam" };
            let prefix = format!("{mode} {name} ");
            game.players[0].position = [6.5, if hit { 79. } else { 100. }, 8.5];
            let mut progress = [Sample::default(), Sample::default()];
            let mut path = Sample::default();
            let mut ascent = Sample::default();
            let mut lengths = [0.; 2];
            let mut before = [CENTRE; 2];
            let mut slot = None;
            for line in reference.lines().filter_map(|l| l.strip_prefix(&prefix)) {
                let mut fields = line.split_whitespace();
                let seed = fields.next().unwrap().parse::<u64>().unwrap();
                let tick = fields.next().unwrap().parse::<usize>().unwrap();
                if tick == 1 {
                    let fish = summon(&mut game, name);
                    slot = Some(fish);
                    game.rng = Rng::seeded(seed + 1);
                    before = [CENTRE; 2];
                    lengths = [0.; 2];
                    if hit {
                        game.tick_mob(fish, 0);
                        let player = &game.players[0];
                        let source = (player.entity_id, player.position);
                        game.damage_mob(
                            fish,
                            1.,
                            "minecraft:player_attack",
                            Some(source),
                            0,
                            false,
                        );
                        game.entities.mob_mut(fish).vel = [0.; 3];
                    } else {
                        let mob = game.entities.mob_mut(fish);
                        mob.vel = [0.15, 0.01, -0.1];
                        // The probe's own swimmers face any way to begin with.
                        mob.yaw = Rng::seeded(seed).next_f32() * 360.;
                    }
                }
                let fish = slot.unwrap();
                game.tick_mob(fish, 0);
                let after = [game.entities.mob(fish).pos, xyz(fields.next().unwrap())];
                for i in 0..2 {
                    lengths[i] += distance_squared(before[i], after[i]).sqrt();
                }
                before = after;
                if tick == 40 || tick == 100 {
                    let [actual, vanilla] = after.map(|pos| distance_squared(CENTRE, pos).sqrt());
                    progress[usize::from(tick == 100)].record(actual, vanilla);
                    if hit && tick == 40 {
                        assert!(after[0][0] > CENTRE[0]);
                        ascent.record(after[0][1] - CENTRE[1], after[1][1] - CENTRE[1]);
                    }
                }
                if tick == 100 {
                    path.record(lengths[0], lengths[1]);
                }
            }
            let long = matches!(name, "axolotl" | "tadpole");
            assert_eq!(path.n, if long { 1000 } else { 64 });
            // How far ours drift from vanilla after 40 and 100 ticks and along
            // the whole path, no more than measured over seven recordings.
            let bias = match name {
                // Measured +0.41, -0.46 and -0.65.
                "axolotl" => [0.35, 0.4, 0.6],
                // Measured -0.12, +0.68 and +0.66.
                "tadpole" => [0.1, 0.65, 0.65],
                "squid" | "glow_squid" if !hit => [0., 0., 0.35],
                _ => [0.; 3],
            };
            progress[0].compare(&format!("{prefix}40"), bias[0], 1.1);
            if hit {
                progress[1].compare(&format!("{prefix}100"), 0.35, 0.5);
                ascent.compare("rise after hit", 0., 0.35);
            } else {
                progress[1].compare(&format!("{prefix}100"), bias[1], 1.3);
            }
            path.compare(&format!("{prefix}path"), bias[2], 1.25);
        }
    }
}

#[test]
fn stranded_axolotls_walk_to_water_or_food() {
    let Some(reference) = trace() else { return };
    let (_dir, mut game) = pool();
    let _packets = player(&mut game);
    game.players[0].position = [1.5, 89., 8.5];
    for tempt in [false, true] {
        if tempt {
            game.players[0]
                .inventory
                .set_slot(HOTBAR.start, loot::farm_stack("tropical_fish_bucket", 1));
        }
        for x in 11..=14 {
            for z in 5..=11 {
                game.world.set_block(
                    BlockPos::new(x, 89, z),
                    if tempt { block::AIR } else { block::WATER },
                );
            }
        }
        let prefix = format!("land {tempt} ");
        let mut movement = Sample::default();
        let mut arrival = Sample::default();
        let mut first = [None; 2];
        let mut slot = None;
        for line in reference.lines().filter_map(|l| l.strip_prefix(&prefix)) {
            let mut fields = line.split_whitespace();
            let seed = fields.next().unwrap().parse::<u64>().unwrap();
            let tick = fields.next().unwrap().parse::<usize>().unwrap();
            if tick == 1 {
                game.rng = Rng::seeded(seed + 1);
                let animal = summon(&mut game, "axolotl");
                let mob = game.entities.mob_mut(animal);
                mob.pos = [7.5, 89., 8.5];
                mob.on_ground = true;
                slot = Some(animal);
                first = [None; 2];
            }
            let animal = slot.unwrap();
            game.tick_mob(animal, 0);
            let mob = game.entities.mob(animal);
            let pos = xyz(fields.next().unwrap());
            if mob.air == 6000 {
                first[0].get_or_insert(tick);
            }
            if fields.next() == Some("true") {
                first[1].get_or_insert(tick);
            }
            if tick == 120 {
                movement.record(mob.pos[0], pos[0]);
            }
            if tick == 340 && !tempt {
                arrival.record(
                    first[0].expect("stranded axolotl") as f64,
                    first[1].expect("stranded in vanilla") as f64,
                );
            }
        }
        assert_eq!(movement.n, 32);
        movement.compare(&prefix, if tempt { 0.12 } else { 0. }, 0.2);
        if !tempt {
            assert_eq!(arrival.n, 32);
            arrival.compare("ticks to water", 0., 10.);
        }
    }
}

fn player(game: &mut Game) -> crate::net::OutboundReceiver {
    let packets = join_probe(game, CENTRE);
    let player = &mut game.players[0];
    player.game_mode = GameMode::Survival;
    player.awaiting_teleport = None;
    player.spawn_protection = 0;
    packets
}

#[test]
fn inflation_stings_and_ink_match_vanilla() {
    let Some(reference) = trace() else { return };
    let (_dir, mut game) = pool();
    let mut packets = player(&mut game);
    let puff = summon(&mut game, "pufferfish");
    let mut ticks = 0;
    for line in reference.lines().filter(|l| l.starts_with("puff ")) {
        let fields = line.split_whitespace().collect::<Vec<_>>();
        if fields[1] == "50" {
            game.players[0].position = [4.5, 80., 4.5];
        }
        // Threat checks can fall on either phase of the two tick goal update.
        let before = game.entities.mob(puff).dimensions()[0];
        game.inflate(puff);
        game.sting_contacts(puff);
        let mob = game.entities.mob(puff);
        assert!(
            (mob.dimensions()[0] - fields[2].parse::<f64>().unwrap()).abs() < 1e-6
                || (ticks >= 49 && (before - fields[2].parse::<f64>().unwrap()).abs() < 1e-6),
            "{line}"
        );
        let victim = &game.players[0];
        assert_eq!(
            victim.vitals.health,
            fields[4].parse::<f32>().unwrap(),
            "{line}"
        );
        let poison = victim
            .effects
            .iter()
            .find(|e| Some(e.id) == EffectId::named("minecraft:poison"));
        assert_eq!(
            poison
                .map(|effect| format!("poison:{}:{}", effect.duration, effect.amplifier))
                .as_deref(),
            fields.get(5).copied(),
            "{line}"
        );
        ticks += 1;
    }
    assert_eq!(ticks, 175);
    for kind in ["squid", "glow_squid"] {
        let slot = summon(&mut game, kind);
        while packets.try_recv().is_ok() {}
        let source = (game.players[0].entity_id, game.players[0].position);
        assert!(game.damage_mob(slot, 5., "minecraft:player_attack", Some(source), 0, false));
        let registry = StaticRegistry::get("minecraft:particle_type").unwrap();
        let mut inks = 0;
        while let Ok(body) = packets.try_recv() {
            let mut reader = Reader::new(&body);
            if reader.varint().unwrap() == ids::LEVEL_PARTICLES {
                let particle = registry.entries[reader.varint().unwrap() as usize];
                assert_eq!(particle, format!("minecraft:{kind}_ink"));
                inks += 1;
            }
        }
        let prefix = format!("hit entity.minecraft.{kind} 0 ");
        let hit = reference.lines().find(|l| l.starts_with(&prefix)).unwrap();
        assert_eq!(
            inks,
            hit.matches(&format!("particles:{kind}_ink:0")).count()
        );
        let prefix = format!("hurt entity.minecraft.{kind} 0 ");
        for line in reference.lines().filter(|l| l.starts_with(&prefix)) {
            game.entities.mob_mut(slot).pos = CENTRE;
            game.tick_mob(slot, 0);
            let dark = game.entities.mob(slot).state[1];
            let data = if dark == 0 {
                "[]".to_owned()
            } else {
                format!("[18={dark}]")
            };
            assert!(line.contains(&data), "{line} got {data}");
        }
    }
}

#[test]
fn play_dead_frequency_duration_and_recovery_match_vanilla() {
    let Some(reference) = trace() else { return };
    let (_dir, mut game) = pool();
    let slot = summon(&mut game, "axolotl");
    let mut trials = 0;
    for line in reference.lines().filter(|l| l.starts_with("play ")) {
        let fields = line.split_whitespace().collect::<Vec<_>>();
        let health = fields[1].parse::<f32>().unwrap();
        let damage = fields[2].parse::<f32>().unwrap();
        let mut played = 0;
        for _ in 0..512 {
            let mob = game.entities.mob_mut(slot);
            mob.health = health - damage;
            mob.state[1] = 0;
            game.hurt_swimmer(slot, damage, Some((0, CENTRE)));
            if game.entities.mob(slot).state[1] > 0 {
                played += 1;
            }
        }
        assert!(
            (played - fields[3].parse::<i32>().unwrap()).abs() < 44,
            "{line} got {played}"
        );
        trials += 1;
    }
    assert_eq!(trials, 19);
    let mob = game.entities.mob_mut(slot);
    mob.health = 9.;
    mob.state[1] = 0;
    for _ in 0..64 {
        game.hurt_swimmer(slot, 5., Some((0, CENTRE)));
        if game.entities.mob(slot).state[1] != 0 {
            break;
        }
    }
    // Regeneration starts on a separate, randomly phased sensor tick.
    let mut first = None;
    let mut tick = 0;
    for line in reference
        .lines()
        .filter(|l| l.starts_with("hurt entity.minecraft.axolotl 0 "))
    {
        tick += 1;
        game.entities.mob_mut(slot).pos = CENTRE;
        game.tick_mob(slot, 0);
        let mob = game.entities.mob(slot);
        assert_eq!(
            vanilla::aquatic::playing_dead(mob),
            line.contains("19=true"),
            "{line}"
        );
        if mob.effects.level("minecraft:regeneration") > 0 {
            first.get_or_insert(tick);
        }
        if tick == 200 {
            assert_eq!(
                mob.health,
                line.split_whitespace()
                    .nth(4)
                    .unwrap()
                    .parse::<f32>()
                    .unwrap()
            );
        }
    }
    assert_eq!(tick, 210);
    assert!((2..=21).contains(&first.unwrap()));
}

#[test]
fn hunting_delay_survives_bucketing_and_feeding_leaves_water() {
    let (_dir, mut game) = pool();
    let hunter = summon(&mut game, "axolotl");
    let prey = game
        .summon("minecraft:cod", CENTRE, Compound::new().with("NoAI", true))
        .unwrap();
    let mut hits = Vec::new();
    for tick in 1..=60 {
        // As in the probe, hold both in reach so knockback cannot extend the interval.
        for (slot, at) in [(hunter, CENTRE), (prey, [8.7, 80., 8.5])] {
            let before = game.entities.mob(slot).pos;
            game.entities.mob_mut(slot).pos = at;
            game.entities.refile(slot, before);
        }
        let health = game.entities.mob(prey).health;
        game.tick_mob(hunter, 0);
        if game.entities.mob(prey).health < health {
            hits.push(tick);
        }
        game.tick_mob(prey, 0);
        if game.entities.mob(prey).health == 0. {
            break;
        }
    }
    assert_eq!(game.entities.mob(prey).health, 0.);
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[1] - hits[0], 21);
    game.tick_mob(hunter, 0);
    let item = vanilla::aquatic::catch(game.entities.mob(hunter)).unwrap();
    let released = vanilla::aquatic::release(
        &item,
        BlockPos::new(8, 80, 8),
        game.world.mob_registry(),
        &mut game.rng,
    )
    .unwrap();
    let mut released = reload(&game, released);
    assert_eq!(vanilla::aquatic::hunting_delay(&released), 2400);
    let memories = Compound::new().with("example:memory", Compound::new().with("value", true));
    released.extra = Some(
        Compound::new()
            .with("Brain", Compound::new().with("memories", memories))
            .into(),
    );
    vanilla::aquatic::set_hunting_delay(&mut released, 100);
    let loaded = reload(&game, released);
    assert_eq!(vanilla::aquatic::hunting_delay(&loaded), 100);
    assert!(
        loaded
            .extra
            .unwrap()
            .compound("Brain")
            .unwrap()
            .compound("memories")
            .unwrap()
            .contains("example:memory")
    );
    let _packets = player(&mut game);
    let mate = game
        .summon(
            "minecraft:axolotl",
            CENTRE,
            Compound::new().with("Variant", 2),
        )
        .unwrap();
    for slot in [hunter, mate] {
        let food = loot::farm_stack("tropical_fish_bucket", 1);
        let id = food.item();
        game.players[0].inventory.set_slot(HOTBAR.start, food);
        game.feed_mob(0, slot, false, id);
        assert_eq!(
            game.players[0].inventory.main_hand().item().name(),
            "minecraft:water_bucket"
        );
    }
    for _ in 0..70 {
        game.tick_mob(hunter, 0);
        game.tick_mob(mate, 0);
    }
    let young = game
        .entities
        .mob_slots()
        .find(|&s| game.entities.mob(s).age < 0)
        .expect("offspring");
    assert!(game.entities.excluded_from_spawn_caps(young));
    let child = game.entities.mob(young);
    assert!(child.variant == game.entities.mob(hunter).variant || matches!(child.variant, 2 | 4));
}

fn dispense_bucket(game: &mut Game, pos: BlockPos, item: ItemStack) -> ItemStack {
    use crate::block_entity::{BlockEntityData, StorageBlockEntity, StorageKind};
    let mut storage = StorageBlockEntity::new(StorageKind::Dispenser);
    storage.items[0] = item;
    game.world
        .set_block_entity(pos, BlockEntityData::Storage(storage));
    let dispenser = game.world.block(pos);
    let mut level = blocks!(game);
    (level.behaviour(dispenser).scheduled_tick)(&mut level, pos, dispenser);
    let effects = level.effects;
    game.apply_effects(effects);
    game.world
        .block_entity(pos)
        .unwrap()
        .as_storage()
        .unwrap()
        .items[0]
        .clone()
}

fn check_bucket_packets(packets: &mut crate::net::OutboundReceiver, expected: &str) {
    let mut events = expected.split('/');
    while let Ok(body) = packets.try_recv() {
        let mut reader = Reader::new(&body);
        let id = reader.varint().unwrap();
        if !matches!(id, ids::SOUND | ids::LEVEL_EVENT | ids::LEVEL_PARTICLES) {
            continue;
        }
        let event = events.next().expect("unexpected bucket effect");
        match id {
            ids::SOUND => {
                let fields = event.split(':').collect::<Vec<_>>();
                let sound = SoundEventId::from_name(fields[0]).unwrap();
                assert_eq!(reader.varint().unwrap(), i32::from(sound.0) + 1, "{event}");
                let (source, pitch) = match fields[1] {
                    "BLOCKS" => (Sound::BLOCKS, 1.8..=3.4),
                    "NEUTRAL" => (6, 0.8..=1.2),
                    _ => panic!("{event}"),
                };
                assert_eq!(reader.varint().unwrap(), source);
                for coordinate in xyz(fields[2]) {
                    assert_eq!(
                        reader.bytes(4).unwrap(),
                        ((coordinate * 8.) as i32).to_be_bytes()
                    );
                }
                assert_eq!(reader.f32().unwrap(), fields[3].parse::<f32>().unwrap());
                for value in [reader.f32().unwrap(), fields[4].parse().unwrap()] {
                    assert!(pitch.contains(&value), "{value} outside {pitch:?}");
                }
            }
            ids::LEVEL_EVENT => {
                let kind = i32::from_be_bytes(reader.bytes(4).unwrap().try_into().unwrap());
                assert_eq!(
                    BlockPos::from_packed(reader.i64().unwrap()),
                    BlockPos::new(8, 160, 7)
                );
                let data = i32::from_be_bytes(reader.bytes(4).unwrap().try_into().unwrap());
                assert_eq!(event, format!("event:{kind}:{data}"));
            }
            _ => {
                let hex = reader
                    .bytes(reader.remaining())
                    .unwrap()
                    .iter()
                    .map(|v| format!("{v:02x}"))
                    .collect::<String>();
                assert_eq!(event, format!("particles:{hex}"));
            }
        }
    }
    assert_eq!(events.next(), None, "missing bucket effect in {expected}");
}

#[test]
fn nether_buckets_evaporate_and_release_live_animals() {
    use crate::world::Dimension;
    use glowberry_data::{
        ItemId,
        property::{Direction, FACING},
    };
    use glowberry_protocol::packets::block::{Hand, UseItem};

    let Some(reference) = trace() else { return };
    let dir = tempfile::tempdir().unwrap();
    let mut game = open_game(dir.path());
    let mut actor = player(&mut game);
    let mut observer = join_probe(&mut game, CENTRE);
    game.change_dimension(0, Dimension::Nether, [8.5, 161., 8.5], None, false);
    game.enter(Dimension::Overworld);
    game.change_dimension(0, Dimension::Nether, [6.5, 161., 8.5], None, false);
    game.players[0].awaiting_teleport = None;
    game.players[0].inventory.set_creative_mode(false);
    game.world.add_test_chunk(ChunkPos { x: 0, z: 0 }, 0);
    let at = BlockPos::new(8, 160, 8);
    let nozzle = BlockPos::new(8, 160, 7);
    game.world.set_block(BlockPos::new(8, 159, 8), block::STONE);
    game.world.set_block(
        nozzle,
        block::DISPENSER.with(FACING, Direction::South).unwrap(),
    );
    let mut cases = 0;
    for line in reference.lines().filter(|line| line.starts_with("nether ")) {
        let fields = line.split_whitespace().collect::<Vec<_>>();
        let item = ItemStack::new(ItemId::from_name(fields[2]).unwrap(), 1, None);
        game.entities.remove_where(|_, _| true);
        while actor.try_recv().is_ok() {}
        while observer.try_recv().is_ok() {}
        let left = if fields[1] == "true" {
            dispense_bucket(&mut game, nozzle, item)
        } else {
            game.players[0].inventory.set_slot(HOTBAR.start, item);
            game.use_raycast_item(
                0,
                UseItem {
                    hand: Hand::Main,
                    sequence: cases,
                    yaw: 0.,
                    pitch: 90.,
                },
            );
            game.players[0].inventory.main_hand().clone()
        };
        assert_eq!(game.world.block(at).block().name(), fields[3], "{line}");
        assert_eq!(left.item().name(), fields[4], "{line}");
        let mut animals = game.entities.mob_slots();
        if let Some((name, state)) = fields[5].split_once('@') {
            let mob = game.entities.mob(animals.next().expect("missing animal"));
            let (pos, alive) = state.split_once(':').unwrap();
            assert_eq!(mob.type_id.name(), name);
            assert_eq!(mob.pos, xyz(pos));
            assert_eq!(mob.health > 0., alive == "true");
        }
        assert!(animals.next().is_none());
        check_bucket_packets(&mut actor, fields[6]);
        check_bucket_packets(&mut observer, fields[7]);
        cases += 1;
    }
    assert_eq!(cases, 6);
}

#[test]
fn dispenser_only_empties_the_bucket_when_water_fits() {
    use glowberry_data::property::{Direction, FACING};
    let (_dir, mut game) = pool();
    let pos = BlockPos::new(8, 86, 8);
    let front = BlockPos::new(9, 86, 8);
    let dispenser = block::DISPENSER.with(FACING, Direction::East).unwrap();
    game.world.set_block(pos, dispenser);
    let fish = summon(&mut game, "tropical_fish");
    vanilla::aquatic::set_pattern(game.entities.mob_mut(fish), 0x04090300);
    let item = vanilla::aquatic::catch(game.entities.mob(fish)).unwrap();
    game.entities.remove_where(|_, _| true);
    for blocked in [true, false] {
        game.world
            .set_block(front, if blocked { block::STONE } else { block::AIR });
        let left = dispense_bucket(&mut game, pos, item.clone());
        if blocked {
            assert_eq!(game.world.block(front), block::STONE);
            assert!(left.is_empty() && game.entities.has_items());
            assert!(game.entities.mob_slots().next().is_none());
        } else {
            assert_eq!(game.world.block(front), block::WATER);
            assert_eq!(left.item().name(), "minecraft:bucket");
            let slot = game.entities.mob_slots().next().unwrap();
            let released = game.entities.mob(slot);
            assert_eq!(released.pos, [9.5, 86., 8.5]);
            assert_eq!(vanilla::aquatic::pattern(released), 0x04090300);
            assert!(game.entities.excluded_from_spawn_caps(slot));
        }
    }
}

#[test]
fn aquatic_loot_matches_vanilla() {
    use std::collections::BTreeMap;
    let Some(reference) = trace() else { return };
    let (_dir, mut game) = pool();
    let mut types = 0;
    for line in reference
        .lines()
        .filter_map(|l| l.strip_prefix("tracking "))
    {
        let (name, range) = line.split_once(' ').unwrap();
        let slot = summon(&mut game, name);
        let mob = game.entities.mob(slot);
        assert_eq!(mob.ty.tracking_range, 16. * range.parse::<f64>().unwrap());
        let named = reference
            .lines()
            .find_map(|l| l.strip_prefix(&format!("named {name} ")))
            .unwrap();
        let named_slot = game
            .summon(
                &format!("minecraft:{name}"),
                CENTRE,
                Compound::new().with("CustomName", "Bubbles"),
            )
            .unwrap();
        assert_eq!(
            game.entities.excluded_from_spawn_caps(named_slot),
            named == "true",
            "{name}"
        );
        for (trial, looting) in [("drops", 0), ("burning", 0), ("looting", 3)] {
            if trial == "burning" && !matches!(name, "cod" | "salmon")
                || looting > 0 && !name.ends_with("squid")
            {
                continue;
            }
            let mob = game.entities.mob_mut(slot);
            mob.fire = if trial == "burning" { 100 } else { 0 };
            let mut expected = BTreeMap::new();
            let mut actual = BTreeMap::new();
            let mut trials = 0;
            let prefix = format!("{trial} {name} ");
            for row in reference.lines().filter_map(|l| l.strip_prefix(&prefix)) {
                let mut fields = row.split_whitespace().skip(1);
                while let Some(id) = fields.next() {
                    let count = fields.next().unwrap().parse::<i32>().unwrap();
                    *expected.entry((id, count)).or_insert(0_i32) += 1;
                }
                for item in loot::mob_drops(mob, looting, &mut game.rng) {
                    *actual
                        .entry((item.item().name(), item.count()))
                        .or_insert(0_i32) += 1;
                }
                trials += 1;
            }
            assert_eq!(trials, 2048);
            assert!(
                expected.keys().eq(actual.keys()),
                "{prefix}{expected:?} {actual:?}"
            );
            for (key, hits) in expected {
                // Four binomial standard deviations around the loot table rate.
                // At 2,048 kills the lower bound for bone meal is 63, versus 20 at 1%.
                let p = match key.0 {
                    "minecraft:bone_meal" => 0.05,
                    "minecraft:cod" if name == "dolphin" => 0.5,
                    "minecraft:ink_sac" | "minecraft:glow_ink_sac" if looting == 3 => {
                        [1., 3., 5., 5., 3., 1.][key.1 as usize - 1] / 18.
                    }
                    "minecraft:ink_sac" | "minecraft:glow_ink_sac" => 1. / 3.,
                    _ => 1.,
                };
                let mean = f64::from(trials) * p;
                let tolerance = 4. * (mean * (1. - p)).sqrt();
                for count in [hits, actual[&key]] {
                    assert!(
                        (f64::from(count) - mean).abs() <= tolerance,
                        "{prefix}{key:?} {hits} {actual:?}"
                    );
                }
            }
        }
        types += 1;
    }
    assert_eq!(types, 10);
}

#[test]
fn axolotl_recovers_its_remaining_hunting_delay_from_a_vanilla_bucket() {
    let Some(reference) = trace() else { return };
    let (_dir, mut game) = pool();
    let mut hits = Vec::new();
    let mut health = 3.;
    for line in reference.lines().filter_map(|l| l.strip_prefix("hunt ")) {
        let mut fields = line.split_whitespace();
        let tick = fields.next().unwrap().parse::<u16>().unwrap();
        let hp = fields.next().unwrap().parse::<f32>().unwrap();
        if hp != health {
            assert_eq!(hp, (health - 2_f32).max(0.));
            health = hp;
            hits.push(tick);
        }
    }
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[1] - hits[0], 21);
    let hex = reference
        .lines()
        .find_map(|l| l.strip_prefix("hunting_bucket "))
        .unwrap();
    let item = stack(hex);
    let mob = vanilla::aquatic::release(
        &item,
        BlockPos::new(8, 80, 8),
        game.world.mob_registry(),
        &mut game.rng,
    )
    .unwrap();
    let mob = reload(&game, mob);
    assert_eq!(
        vanilla::aquatic::hunting_delay(&mob),
        2400 - (100 - hits[1] - 1)
    );
    assert_eq!(saved(&vanilla::aquatic::catch(&mob).unwrap()), saved(&item));
}

#[test]
fn a_player_touch_sends_only_the_victim_the_sting_event() {
    let Some(reference) = trace() else { return };
    let mut cases = 0;
    for line in reference.lines().filter(|l| l.starts_with("contact ")) {
        let (_dir, mut game) = pool();
        let mut victim = player(&mut game);
        let mut observer = join_probe(&mut game, [4.5, 80., 8.5]);
        let fields = line.split_whitespace().collect::<Vec<_>>();
        let fish = summon(&mut game, "pufferfish");
        let mob = game.entities.mob_mut(fish);
        mob.state[1] = 2;
        mob.pos[1] += fields[1].parse::<f64>().unwrap();
        while victim.try_recv().is_ok() {}
        while observer.try_recv().is_ok() {}
        game.sting_contacts(fish);
        assert_eq!(
            game.players[0].vitals.health,
            fields[2].parse::<f32>().unwrap(),
            "{line}"
        );
        let sting = SoundEventId::from_name("minecraft:entity.puffer_fish.sting").unwrap();
        for (viewer, packets) in [victim, observer].iter_mut().enumerate() {
            let mut events = Vec::new();
            while let Ok(body) = packets.try_recv() {
                let mut reader = Reader::new(&body);
                match reader.varint().unwrap() {
                    ids::GAME_EVENT => events.push(
                        body[1..]
                            .iter()
                            .map(|v| format!("{v:02x}"))
                            .collect::<String>(),
                    ),
                    ids::SOUND => assert_ne!(reader.varint().unwrap(), i32::from(sting.0) + 1),
                    _ => {}
                }
            }
            let expected = fields[3]
                .split('/')
                .filter_map(|part| part.strip_prefix("game:"))
                .filter(|_| viewer == 0)
                .collect::<Vec<_>>();
            assert_eq!(events, expected, "{line}, viewer {viewer}");
        }
        cases += 1;
    }
    assert_eq!(cases, 5);
}

#[test]
fn playing_dead_resumes_from_a_vanilla_save_and_expires() {
    let Some(reference) = trace() else { return };
    let (_dir, mut game) = pool();
    let path = std::path::PathBuf::from(std::env::var_os("GLOWBERRY_AQUATIC_TRACE").unwrap());
    let mut nbt = glowberry_nbt::read_disk_compound(
        std::fs::File::open(path.with_file_name("playing-dead.nbt")).unwrap(),
        glowberry_nbt::Limits::unlimited(),
    )
    .unwrap();
    let key = vanilla::aquatic::PLAY_DEAD_MEMORY;
    let memories = nbt
        .compound_mut("Brain")
        .unwrap()
        .compound_mut("memories")
        .unwrap();
    assert_eq!(memories.compound(key).unwrap().int("value"), Some(160));
    memories.insert("example:memory", Compound::new().with("value", true));
    let StoredEntity::Mob(mut mob) =
        StoredEntity::read_counting(nbt, game.world.mob_registry(), &mut Default::default())
            .unwrap()
    else {
        panic!("missing axolotl")
    };
    mob.id = game.next_entity_id;
    game.next_entity_id += 1;
    let slot = game.entities.add_mob(mob, game.world.mob_registry());
    let mut ticks = 0;
    for line in reference.lines().filter(|l| l.starts_with("reload ")) {
        if ticks != 0 {
            game.tick_mob(slot, 0);
        }
        let mob = game.entities.mob(slot);
        assert_eq!(
            mob.ticks != 0 && vanilla::aquatic::playing_dead(mob),
            line.contains("19=true"),
            "{line}"
        );
        let tag = game.entities.snapshot(slot).unwrap().into_nbt().unwrap();
        let memories = tag.compound("Brain").unwrap().compound("memories").unwrap();
        assert!(memories.contains("example:memory"));
        let expected = line
            .split_once("value:")
            .map(|(_, value)| value.split('}').next().unwrap().parse::<i32>().unwrap());
        assert_eq!(
            memories.compound(key).and_then(|m| m.int("value")),
            expected,
            "{line}"
        );
        ticks += 1;
    }
    assert_eq!(ticks, 206);
}

#[test]
fn helping_an_axolotl_earns_progress_when_it_grants_regeneration() {
    let (_dir, mut game) = pool();
    let _packets = player(&mut game);
    let hunter = summon(&mut game, "axolotl");
    let prey = game
        .summon(
            "minecraft:cod",
            [8.7, 80., 8.5],
            Compound::new().with("NoAI", true),
        )
        .unwrap();
    game.tick_mob(hunter, 0);
    game.players[0].position = CENTRE;
    let source = (game.players[0].entity_id, CENTRE);
    assert!(game.damage_mob(prey, 10., "minecraft:player_attack", Some(source), 0, false));
    let id = glowberry_data::advancements::find("minecraft:husbandry/kill_axolotl_target").unwrap();
    assert!(!game.players[0].progress.done(id));
    game.tick_mob(hunter, 0);
    assert!(game.players[0].progress.done(id));
    game.shutdown();
}

#[test]
fn helpers_recover_on_the_hunters_next_turn() {
    let Some(reference) = trace() else { return };
    let (_dir, mut game) = pool();
    let _packets = player(&mut game);
    let regen = EffectId::named("minecraft:regeneration").unwrap();
    let fatigue = EffectId::named("minecraft:mining_fatigue").unwrap();
    let mut cases = 0;
    for line in reference.lines().filter(|l| l.starts_with("assist ")) {
        let fields = line.split_whitespace().collect::<Vec<_>>();
        let remaining = fields[1].parse::<i32>().unwrap();
        game.clear_effects(Living::Player(0), None);
        game.add_effect(Living::Player(0), Effect::new(fatigue, 600, 0, true));
        if remaining > 0 {
            game.add_effect(Living::Player(0), Effect::new(regen, remaining, 0, true));
        }
        let hunter = summon(&mut game, "axolotl");
        let prey = game
            .summon(
                "minecraft:cod",
                [8.7, 80., 8.5],
                Compound::new().with("NoAI", true),
            )
            .unwrap();
        game.tick_mob(hunter, 0);
        assert_eq!(game.entities.mob(prey).health, 1.);
        let player = &mut game.players[0];
        game.entities.mob_mut(hunter).pos = CENTRE;
        let offset = xyz(fields[2]);
        player.position = std::array::from_fn(|i| CENTRE[i] + offset[i]);
        let source = (player.entity_id, player.position);
        assert!(game.damage_mob(prey, 10., "minecraft:player_attack", Some(source), 0, false));
        assert_eq!(game.players[0].effects.level("minecraft:mining_fatigue"), 1);
        game.tick_mob(hunter, 0);
        let effects = game.players[0]
            .effects
            .iter()
            .map(|e| {
                format!(
                    "{}:{}:{}",
                    e.id.name().trim_start_matches("minecraft:"),
                    e.duration,
                    e.amplifier
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(effects.join(","), fields[3], "{line}");
        cases += 1;
    }
    assert_eq!(cases, 18);
}

#[test]
fn catching_a_leashed_axolotl_returns_the_lead() {
    let Some(reference) = trace() else { return };
    let (_dir, mut game) = pool();
    let _packets = player(&mut game);
    let _other = join_probe(&mut game, CENTRE);
    game.players[1].game_mode = GameMode::Survival;
    let mut cases = 0;
    for line in reference.lines().filter(|l| l.starts_with("leashed ")) {
        let fields = line.split_whitespace().collect::<Vec<_>>();
        let animal = summon(&mut game, "axolotl");
        let id = game.entities.mob(animal).id;
        let holder = usize::from(fields[1] == "false");
        game.players[holder]
            .inventory
            .set_slot(HOTBAR.start, loot::farm_stack("lead", 1));
        assert!(game.lead_interaction(holder, animal, Hand::Main));
        game.players[0].tracking.insert(id);
        game.players[0]
            .inventory
            .set_slot(HOTBAR.start, loot::farm_stack("water_bucket", 1));
        game.interact_mob(0, id, Hand::Main);
        assert_eq!(
            game.players[0].inventory.main_hand().item().name(),
            fields[2],
            "{line}"
        );
        let leads = game
            .entities
            .all_slots()
            .filter(|&s| {
                s.pool() == ITEMS && game.entities.item(s).stack.item().name() == "minecraft:lead"
            })
            .count();
        assert_eq!(leads, fields[3].parse::<usize>().unwrap(), "{line}");
        cases += 1;
    }
    assert_eq!(cases, 2);
}

/// Undoes a guardian's stroll, which could decide what it attacks.
fn put_back(game: &mut Game, slot: Slot) {
    let mob = game.entities.mob_mut(slot);
    let from = std::mem::replace(&mut mob.pos, [4.5, 80., 8.5]);
    game.entities.refile(slot, from);
}

#[test]
fn guardian_attacks_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_GUARDIAN_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let difficulty_of = |name: &str| match name {
        "PEACEFUL" => glowberry_anvil::Difficulty::Peaceful,
        "EASY" => glowberry_anvil::Difficulty::Easy,
        "NORMAL" => glowberry_anvil::Difficulty::Normal,
        "HARD" => glowberry_anvil::Difficulty::Hard,
        _ => panic!("unknown difficulty {name}"),
    };
    let diamond_armour = [
        "minecraft:diamond_helmet",
        "minecraft:diamond_chestplate",
        "minecraft:diamond_leggings",
        "minecraft:diamond_boots",
    ];
    let equip_armour = |game: &mut Game, armoured: bool| {
        for (slot, piece) in crate::inventory::ARMOUR.zip(diamond_armour) {
            let stack = if armoured {
                ItemStack::new(glowberry_data::ItemId::from_name(piece).unwrap(), 1, None)
            } else {
                ItemStack::EMPTY
            };
            game.players[0].inventory.set_slot(slot, stack);
        }
    };
    let has_beam = |mob: &Mob, target_id: i32| {
        let mut values = Metadata::new();
        mob.ty.hooks.metadata.unwrap()(mob, &mut values);
        values.iter().any(|(index, v)| {
            *index == 17 && matches!(v, EntityData::VarInt(id) if *id == target_id)
        })
    };
    let fatigue_id = EffectId::named("minecraft:mining_fatigue").unwrap();

    for name in ["guardian", "elder_guardian"] {
        let (_dir, mut game) = pool();
        let mut packets = player(&mut game);
        game.players[0].position = [12.5, 80., 8.5];
        let source = (game.players[0].entity_id, game.players[0].position);
        let slot = game
            .summon(
                &format!("minecraft:{name}"),
                [4.5, 80., 8.5],
                Compound::new(),
            )
            .unwrap();
        game.entities.mob_mut(slot).goal_target = source.0;
        let mut lander: Option<Slot> = None;
        let mut hit = false;
        let mut beam_tick = 0u32;
        let mut beam_look = None;
        let mut beam_after_rows = 0;
        let mut beam_linger_ticks = 0;
        let mut beam_cleared = false;
        let mut checked_look = false;
        let mut checked_two = false;
        let mut abort_rows = 0;
        let mut abort_shooter: Option<Slot> = None;
        let mut cursed = false;
        let mut curse_cases = 0;
        let mut beam_diffs = 0;
        let mut spike_diffs = 0;
        let mut land_ticks = 0;
        let mut sponge = false;
        let mut checked_xp = false;
        let mut checked_peaceful = false;
        for row in trace.lines() {
            let fields: Vec<_> = row.split_whitespace().collect();
            let for_mob = fields.get(1) == Some(&name)
                || (name == "elder_guardian" && fields[0] == "curse_case");
            if !for_mob {
                continue;
            }
            match fields[0] {
                "type" => {
                    let mob = game.entities.mob(slot);
                    let [w, h, e] = mob.dimensions();
                    for (actual, expected) in [
                        w,
                        h,
                        e,
                        f64::from(mob.health),
                        mob.speed(),
                        mob.follow_range(),
                        mob.registered_attribute("minecraft:attack_damage").unwrap(),
                    ]
                    .into_iter()
                    .zip(&fields[2..9])
                    {
                        assert!(
                            (actual - expected.parse::<f64>().unwrap()).abs() < 1e-6,
                            "{row}: {actual}"
                        );
                    }
                    assert_eq!(mob.excluded_from_spawn_caps(), fields[9] == "true");
                    if let Some(range) = fields.get(10) {
                        assert_eq!(
                            mob.ty.tracking_range,
                            16. * range.parse::<f64>().unwrap(),
                            "{row}"
                        );
                    }
                }
                "beam" => {
                    beam_tick += 1;
                    game.tick_mob(slot, 0);
                    let mob = game.entities.mob(slot);
                    if beam_tick == 50 {
                        beam_look = Some((mob.head_yaw, mob.pitch));
                    }
                    assert_eq!(has_beam(mob, source.0), fields[3] == "true", "{row}");
                    assert_eq!(
                        game.players[0].vitals.health,
                        fields[4].parse::<f32>().unwrap(),
                        "{row}"
                    );
                    if game.players[0].vitals.health < 20. {
                        assert_eq!(mob.goal_target, 0, "{row}: target must drop on hit tick");
                        hit = true;
                    }
                }
                "beam_after" => {
                    let step: u32 = fields[2].parse().unwrap();
                    // New draws can find the target again, so the last row
                    // follows the beam until it clears. `guardian_review`
                    // compares how often that happens.
                    loop {
                        game.tick_mob(slot, 0);
                        let mob = game.entities.mob(slot);
                        let beam = has_beam(mob, source.0);
                        let moving = vanilla::guardian::moving(mob);
                        if step == 1 {
                            assert_eq!(beam, fields[3] == "true", "{row}");
                            assert_eq!(moving, fields[4] == "true", "{row}");
                        }
                        if beam {
                            assert!(!beam_cleared, "{row}: beam returned after clearing");
                            assert!(!moving, "{row}: moving while beam still showing");
                            beam_linger_ticks += 1;
                            assert!(beam_linger_ticks < 50, "{row}: beam never cleared");
                        } else if !beam_cleared {
                            beam_cleared = true;
                            assert!(moving, "{row}: must start swimming when beam clears");
                            // Goals update every other tick, and the id decides which.
                            assert_eq!(beam_linger_ticks % 2, u32::from(mob.id % 2 == 0), "{row}");
                        }
                        if step < 5 || beam_cleared {
                            break;
                        }
                    }
                    beam_after_rows += 1;
                }
                "beam_look" => {
                    let (actual_yaw, actual_pitch) = beam_look.expect("captured at tick 50");
                    let expected_yaw: f32 = fields[2].parse().unwrap();
                    let expected_pitch: f32 = fields[3].parse().unwrap();
                    let yaw_diff =
                        ((actual_yaw - expected_yaw + 180.).rem_euclid(360.) - 180.).abs();
                    assert!(
                        yaw_diff < 0.2,
                        "{row}: got yaw {actual_yaw} (diff {yaw_diff})"
                    );
                    assert!(
                        (actual_pitch - expected_pitch).abs() < 0.2,
                        "{row}: got pitch {actual_pitch}"
                    );
                    checked_look = true;
                }
                "beam_diff" => {
                    game.world.set_difficulty(difficulty_of(fields[2]));
                    let armoured = fields[3] == "true";
                    equip_armour(&mut game, armoured);
                    game.players[0].position = [12.5, 80., 8.5];
                    game.players[0].vitals.health = 20.;
                    game.players[0].vitals.invulnerable_ticks = 0;
                    let shooter = game
                        .summon(
                            &format!("minecraft:{name}"),
                            [4.5, 80., 8.5],
                            Compound::new(),
                        )
                        .unwrap();
                    game.entities.mob_mut(shooter).goal_target = source.0;
                    for _ in 0..100 {
                        game.tick_mob(shooter, 0);
                        if game.players[0].vitals.health < 20. {
                            break;
                        }
                    }
                    let dealt = 20. - game.players[0].vitals.health;
                    let expected = fields[4].parse::<f32>().unwrap();
                    assert!((dealt - expected).abs() < 1e-4, "{row}: got {dealt}");
                    game.entities.mob_mut(shooter).death_ticks = 20;
                    game.sweep_entities();
                    equip_armour(&mut game, false);
                    game.world
                        .set_difficulty(glowberry_anvil::Difficulty::Normal);
                    beam_diffs += 1;
                }
                "acquire_close" => {
                    let close_mob = game
                        .summon(
                            &format!("minecraft:{name}"),
                            [4.5, 80., 8.5],
                            Compound::new(),
                        )
                        .unwrap();
                    game.players[0].position = [6.5, 80., 8.5];
                    let mut acquired = false;
                    for _ in 0..60 {
                        game.tick_mob(close_mob, 0);
                        if game.entities.mob(close_mob).goal_target == source.0 {
                            acquired = true;
                            break;
                        }
                        // The blind spot is only three blocks across.
                        put_back(&mut game, close_mob);
                    }
                    assert_eq!(acquired, fields[2] == "true", "{row}");
                    game.entities.mob_mut(close_mob).death_ticks = 20;
                    game.sweep_entities();
                    game.players[0].position = [12.5, 80., 8.5];
                }
                "acquire_two" => {
                    let (_dir2, mut g2) = pool();
                    let _p1 = player(&mut g2);
                    g2.players[0].position = [6.5, 80., 8.5];
                    let _p2 = join_probe(&mut g2, [12.5, 80., 8.5]);
                    g2.players[1].game_mode = GameMode::Survival;
                    g2.players[1].awaiting_teleport = None;
                    g2.players[1].spawn_protection = 0;
                    let far_id = g2.players[1].entity_id;
                    let two_mob = g2
                        .summon(
                            &format!("minecraft:{name}"),
                            [4.5, 80., 8.5],
                            Compound::new(),
                        )
                        .unwrap();
                    let mut picked = "none";
                    for _ in 0..60 {
                        g2.tick_mob(two_mob, 0);
                        let t = g2.entities.mob(two_mob).goal_target;
                        if t != 0 {
                            picked = if t == far_id { "far" } else { "near" };
                            break;
                        }
                        put_back(&mut g2, two_mob);
                    }
                    assert_eq!(picked, fields[2], "{row}");
                    g2.world.shutdown();
                    checked_two = true;
                }
                "beam_abort" => {
                    let close = fields[2] == "close";
                    let step: u32 = fields[3].parse().unwrap();
                    let expected_beam = fields[4] == "true";
                    let expected_target = fields[5] == "true";
                    let want_even = fields[6] == "0";
                    let shooter = if step == 1 {
                        let mut s = game
                            .summon(
                                &format!("minecraft:{name}"),
                                [4.5, 80., 8.5],
                                Compound::new(),
                            )
                            .unwrap();
                        if (game.entities.mob(s).id % 2 == 0) != want_even {
                            game.entities.mob_mut(s).death_ticks = 20;
                            game.sweep_entities();
                            s = game
                                .summon(
                                    &format!("minecraft:{name}"),
                                    [4.5, 80., 8.5],
                                    Compound::new(),
                                )
                                .unwrap();
                        }
                        game.players[0].position = [12.5, 80., 8.5];
                        game.entities.mob_mut(s).goal_target = source.0;
                        for _ in 0..25 {
                            game.tick_mob(s, 0);
                        }
                        put_back(&mut game, s);
                        if close {
                            game.players[0].position = [6.5, 80., 8.5];
                        } else {
                            for y in 78..=83 {
                                for z in 7..=10 {
                                    game.world.set_block(BlockPos::new(8, y, z), block::STONE);
                                }
                            }
                        }
                        abort_shooter = Some(s);
                        s
                    } else {
                        abort_shooter.unwrap()
                    };
                    game.tick_mob(shooter, 0);
                    let mob = game.entities.mob(shooter);
                    assert_eq!(has_beam(mob, source.0), expected_beam, "{row}");
                    assert_eq!(mob.goal_target != 0, expected_target, "{row}");
                    if step == 2 {
                        if !close {
                            if expected_beam {
                                // One more tick hits the next goal update and drops the beam.
                                game.tick_mob(shooter, 0);
                                let mob = game.entities.mob(shooter);
                                assert!(
                                    !has_beam(mob, source.0),
                                    "{row}: beam must drop by tick 28"
                                );
                                assert!(
                                    vanilla::guardian::moving(mob),
                                    "{row}: must swim after LOS stop"
                                );
                            }
                            for y in 78..=83 {
                                for z in 7..=10 {
                                    game.world.set_block(BlockPos::new(8, y, z), block::WATER);
                                }
                            }
                        }
                        game.entities.mob_mut(shooter).death_ticks = 20;
                        game.sweep_entities();
                        abort_shooter = None;
                        game.players[0].position = [12.5, 80., 8.5];
                    }
                    abort_rows += 1;
                }
                "spikes_diff" => {
                    game.world.set_difficulty(difficulty_of(fields[2]));
                    let spiker = game
                        .summon(
                            &format!("minecraft:{name}"),
                            [4.5, 80., 8.5],
                            Compound::new(),
                        )
                        .unwrap();
                    game.players[0].vitals.health = 20.;
                    game.players[0].vitals.invulnerable_ticks = 0;
                    assert!(game.damage_mob(
                        spiker,
                        1.,
                        "minecraft:player_attack",
                        Some(source),
                        0,
                        false
                    ));
                    assert_eq!(
                        20. - game.players[0].vitals.health,
                        fields[3].parse::<f32>().unwrap(),
                        "{row}"
                    );
                    game.entities.mob_mut(spiker).death_ticks = 20;
                    game.sweep_entities();
                    game.world
                        .set_difficulty(glowberry_anvil::Difficulty::Normal);
                    spike_diffs += 1;
                }
                "spikes" => {
                    let spiker = game
                        .summon(
                            &format!("minecraft:{name}"),
                            [4.5, 80., 8.5],
                            Compound::new(),
                        )
                        .unwrap();
                    game.players[0].vitals.health = 20.;
                    game.players[0].vitals.invulnerable_ticks = 0;
                    assert!(game.damage_mob(
                        spiker,
                        1.,
                        "minecraft:player_attack",
                        Some(source),
                        0,
                        false
                    ));
                    assert_eq!(
                        20. - game.players[0].vitals.health,
                        fields[2].parse::<f32>().unwrap(),
                        "{row}"
                    );
                    game.entities.mob_mut(spiker).death_ticks = 20;
                    game.sweep_entities();
                }
                "spikes_arrow" => {
                    let spiker = game
                        .summon(
                            &format!("minecraft:{name}"),
                            [4.5, 80., 8.5],
                            Compound::new(),
                        )
                        .unwrap();
                    game.players[0].vitals.health = 20.;
                    game.players[0].vitals.invulnerable_ticks = 0;
                    assert!(game.damage_mob(spiker, 1., "minecraft:arrow", Some(source), 0, false));
                    assert_eq!(
                        20. - game.players[0].vitals.health,
                        fields[2].parse::<f32>().unwrap(),
                        "{row}"
                    );
                    game.entities.mob_mut(spiker).death_ticks = 20;
                    game.sweep_entities();
                }
                "spikes_moving" if fields[2] == "true" => {
                    let swimmer = game
                        .summon(
                            &format!("minecraft:{name}"),
                            [4.5, 80., 8.5],
                            Compound::new(),
                        )
                        .unwrap();
                    vanilla::guardian::set_moving(game.entities.mob_mut(swimmer), true);
                    game.players[0].vitals.health = 20.;
                    game.players[0].vitals.invulnerable_ticks = 0;
                    assert!(game.damage_mob(
                        swimmer,
                        1.,
                        "minecraft:player_attack",
                        Some(source),
                        0,
                        false
                    ));
                    assert_eq!(
                        20. - game.players[0].vitals.health,
                        fields[3].parse::<f32>().unwrap(),
                        "{row}"
                    );
                    game.entities.mob_mut(swimmer).death_ticks = 20;
                    game.sweep_entities();
                }
                "spikes_lethal" => {
                    let doomed = game
                        .summon(
                            &format!("minecraft:{name}"),
                            [4.5, 80., 8.5],
                            Compound::new(),
                        )
                        .unwrap();
                    game.players[0].vitals.health = 20.;
                    game.players[0].vitals.invulnerable_ticks = 0;
                    assert!(game.damage_mob(
                        doomed,
                        1000.,
                        "minecraft:player_attack",
                        Some(source),
                        0,
                        false
                    ));
                    assert_eq!(
                        20. - game.players[0].vitals.health,
                        fields[2].parse::<f32>().unwrap(),
                        "{row}"
                    );
                    game.entities.mob_mut(doomed).death_ticks = 20;
                    game.sweep_entities();
                }
                "curse" => {
                    game.players[0].effects.clear(None);
                    while packets.try_recv().is_ok() {}
                    let mob = game.entities.mob_mut(slot);
                    mob.pos = [4.5, 80., 8.5];
                    mob.ticks = 1199 - mob.id as u32 % 1200;
                    game.tick_mob(slot, 0);
                    let effect = game.players[0]
                        .effects
                        .iter()
                        .find(|e| e.id == fatigue_id)
                        .unwrap();
                    assert_eq!(effect.duration.to_string(), fields[2]);
                    assert_eq!(effect.amplifier.to_string(), fields[3]);
                    while let Ok(body) = packets.try_recv() {
                        let mut reader = Reader::new(&body);
                        if reader.varint().unwrap() == ids::GAME_EVENT {
                            let hex = body[body.len() - 5..]
                                .iter()
                                .map(|b| format!("{b:02x}"))
                                .collect::<String>();
                            cursed |= row.contains(&format!("game:{hex}"));
                        }
                    }
                }
                "curse_case" => {
                    let case = fields[1];
                    while packets.try_recv().is_ok() {}
                    game.players[0].effects.clear(None);
                    game.players[0].game_mode = GameMode::Survival;
                    game.players[0].position = [12.5, 80., 8.5];
                    let mut nbt = Compound::new();
                    if case == "silent" {
                        nbt.insert("Silent", true);
                    }
                    let elder = game
                        .summon("minecraft:elder_guardian", [4.5, 80., 8.5], nbt)
                        .unwrap();
                    let player_id = game.players[0].entity_id;
                    match case {
                        "silent" => {}
                        "near_49" => game.players[0].position = [53.5, 80., 8.5],
                        "far_51" => game.players[0].position = [55.5, 80., 8.5],
                        "existing_1199" => {
                            game.players[0]
                                .effects
                                .add(player_id, Effect::new(fatigue_id, 1199, 2, true));
                        }
                        "existing_1200" => {
                            game.players[0]
                                .effects
                                .add(player_id, Effect::new(fatigue_id, 1200, 2, true));
                        }
                        "existing_amp1" => {
                            game.players[0]
                                .effects
                                .add(player_id, Effect::new(fatigue_id, 5000, 1, true));
                        }
                        "creative" => game.players[0].game_mode = GameMode::Creative,
                        "adventure" => game.players[0].game_mode = GameMode::Adventure,
                        _ => panic!("{row}"),
                    }
                    let mob = game.entities.mob_mut(elder);
                    mob.ticks = 2399 - mob.id as u32 % 1200;
                    game.tick_mob(elder, 0);
                    let ef = game.players[0].effects.iter().find(|e| e.id == fatigue_id);
                    let (dur, amp) = ef.map_or((-1, -1), |e| (e.duration, i32::from(e.amplifier)));
                    assert_eq!(dur.to_string(), fields[2], "{row}");
                    assert_eq!(amp.to_string(), fields[3], "{row}");
                    let mut elder_event = None;
                    while let Ok(body) = packets.try_recv() {
                        let mut reader = Reader::new(&body);
                        if reader.varint().unwrap() == ids::GAME_EVENT {
                            let hex = body[body.len() - 5..]
                                .iter()
                                .map(|b| format!("{b:02x}"))
                                .collect::<String>();
                            if hex.starts_with("0a") {
                                elder_event = Some(hex);
                            }
                        }
                    }
                    let expected_event = row.contains("game:0a");
                    assert_eq!(elder_event.is_some(), expected_event, "{row}");
                    if let Some(hex) = elder_event {
                        assert!(row.contains(&format!("game:{hex}")), "{row}: got {hex}");
                    }
                    game.entities.mob_mut(elder).death_ticks = 20;
                    game.sweep_entities();
                    game.players[0].game_mode = GameMode::Survival;
                    game.players[0].position = [12.5, 80., 8.5];
                    curse_cases += 1;
                }
                "land" => {
                    let tick: u32 = fields[2].parse().unwrap();
                    let land_slot = if tick == 0 {
                        let fresh = game
                            .summon(
                                &format!("minecraft:{name}"),
                                [4.5, 89., 8.5],
                                Compound::new(),
                            )
                            .unwrap();
                        let mob = game.entities.mob_mut(fresh);
                        mob.vel = [0.; 3];
                        mob.on_ground = true;
                        lander = Some(fresh);
                        fresh
                    } else {
                        lander.unwrap()
                    };
                    let mob = game.entities.mob_mut(land_slot);
                    mob.tick(&game.world, None, None, &mut game.rng);
                    assert!(
                        (mob.pos[1] - fields[3].parse::<f64>().unwrap()).abs() < 1e-6,
                        "{row}: got y={}",
                        mob.pos[1]
                    );
                    assert!(
                        (mob.vel[1] - fields[4].parse::<f64>().unwrap()).abs() < 1e-6,
                        "{row}: got vy={}",
                        mob.vel[1]
                    );
                    assert_eq!(mob.air.to_string(), fields[5], "{row}");
                    assert_eq!(vanilla::guardian::moving(mob), fields[6] == "true", "{row}");
                    land_ticks += 1;
                }
                "drop" if fields[3] == "minecraft:wet_sponge" => {
                    game.entities.mob_mut(slot).player_damage_ticks = 0;
                    assert!(
                        !loot::mob_drops(game.entities.mob(slot), 0, &mut game.rng)
                            .any(|item| item.item().name() == fields[3])
                    );
                    game.entities.mob_mut(slot).player_damage_ticks = 100;
                    sponge = loot::mob_drops(game.entities.mob(slot), 0, &mut game.rng)
                        .any(|item| item.item().name() == fields[3]);
                }
                "xp" => {
                    let mob = game.entities.mob_mut(slot);
                    mob.player_damage_ticks = 100;
                    let xp = loot::mob_experience(mob, &mut game.rng);
                    assert_eq!(xp.to_string(), fields[2], "{row}");
                    checked_xp = true;
                }
                "peaceful_removed" => {
                    let peaceful = game
                        .summon(
                            &format!("minecraft:{name}"),
                            [4.5, 80., 8.5],
                            Compound::new(),
                        )
                        .unwrap();
                    let id = game.entities.mob(peaceful).id;
                    game.world
                        .set_difficulty(glowberry_anvil::Difficulty::Peaceful);
                    game.tick_mob(peaceful, 0);
                    game.sweep_entities();
                    assert_eq!(
                        game.entities.by_id(id).is_none(),
                        fields[2] == "true",
                        "{row}"
                    );
                    game.world
                        .set_difficulty(glowberry_anvil::Difficulty::Normal);
                    checked_peaceful = true;
                }
                _ => {}
            }
        }
        assert!(hit);
        assert_eq!(beam_after_rows, 5);
        assert!(beam_cleared, "{name}: beam never cleared after hit");
        assert!(checked_look);
        assert!(checked_two);
        assert_eq!(abort_rows, 4);
        assert_eq!(beam_diffs, 6);
        assert_eq!(spike_diffs, 3);
        assert_eq!(land_ticks, 12);
        assert_eq!(cursed, name == "elder_guardian");
        assert_eq!(curse_cases, if name == "elder_guardian" { 8 } else { 0 });
        assert_eq!(sponge, name == "elder_guardian");
        assert!(checked_xp);
        assert!(checked_peaceful);
        game.world.shutdown();
    }
}

#[test]
fn guardian_review_matches_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_GUARDIAN_REVIEW_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game) = pool();
    let mut packets = player(&mut game);
    game.players[0].position = [12.5, 80., 8.5];
    let pid = game.players[0].entity_id;
    let source = (pid, game.players[0].position);
    let summon_at = |game: &mut Game, name: &str, pos: [f64; 3]| {
        game.summon(name, pos, Compound::new()).unwrap()
    };
    let remove = |game: &mut Game, slot: Slot| {
        game.entities.mob_mut(slot).death_ticks = 20;
        game.sweep_entities();
    };
    let rest = |game: &mut Game| {
        game.players[0].vitals.health = 20.;
        game.players[0].vitals.invulnerable_ticks = 0;
    };
    let beam_id = |mob: &Mob| {
        let mut values = Metadata::new();
        mob.ty.hooks.metadata.unwrap()(mob, &mut values);
        values
            .iter()
            .find_map(|(i, v)| match v {
                EntityData::VarInt(id) if *i == 17 => Some(*id),
                _ => None,
            })
            .unwrap_or(0)
    };
    let health = |game: &Game| game.players[0].vitals.health;

    // 1. Seeded idle and hit-triggered swimming (200 seeds per kind).
    game.players[0].game_mode = GameMode::Creative;
    for kind in ["guardian", "elder_guardian"] {
        let mut vanilla_idle_moved = 0usize;
        let mut our_idle_moved = 0usize;
        let mut idle_seeds = 0usize;
        let mut our_idle_trials = 0usize;
        let mut vanilla_hit_fast = 0usize;
        let mut our_hit_fast = 0usize;
        let mut our_hit_moved = 0usize;
        let mut hit_seeds = 0usize;
        for row in trace.lines() {
            let fields: Vec<_> = row.split_whitespace().collect();
            if fields.get(..3) != Some(&["rv", "stroll", kind]) {
                continue;
            }
            let hit = fields[3] == "true";
            let seed: u64 = fields[4].parse().unwrap();
            let v_first: i32 = fields[6].parse().unwrap();
            if hit {
                game.rng = Rng::seeded(seed);
                let mob = summon_at(&mut game, &format!("minecraft:{kind}"), [4.5, 80., 8.5]);
                let mut first = -1;
                for t in 1..=60 {
                    if t == 4 {
                        game.damage_mob(mob, 1., "minecraft:player_attack", Some(source), 0, false);
                    }
                    game.tick_mob(mob, 0);
                    if t >= 4 && first < 0 && vanilla::guardian::moving(game.entities.mob(mob)) {
                        first = t - 4;
                    }
                }
                remove(&mut game, mob);
                vanilla_hit_fast += usize::from((0..=1).contains(&v_first));
                our_hit_fast += usize::from((0..=1).contains(&first));
                our_hit_moved += usize::from(first >= 0);
                hit_seeds += 1;
            } else {
                vanilla_idle_moved += usize::from(v_first >= 0);
                idle_seeds += 1;
                // Run four Glowberry seeds per vanilla seed so our own sampling
                // variance stays small enough to separate stroll=30, 40 and 60.
                for rep in 0..4_u64 {
                    game.rng = Rng::seeded(seed + rep * 1000);
                    let mob = summon_at(&mut game, &format!("minecraft:{kind}"), [4.5, 80., 8.5]);
                    let mut moved = false;
                    for t in 1..=60 {
                        game.tick_mob(mob, 0);
                        if t >= 4 && vanilla::guardian::moving(game.entities.mob(mob)) {
                            moved = true;
                            break;
                        }
                    }
                    remove(&mut game, mob);
                    our_idle_moved += usize::from(moved);
                    our_idle_trials += 1;
                }
            }
        }
        assert_eq!(hit_seeds, 200, "{kind} hit seeds");
        assert_eq!(idle_seeds, 200, "{kind} idle seeds");
        let v_rate = vanilla_idle_moved as f64 / idle_seeds as f64;
        let o_rate = our_idle_moved as f64 / our_idle_trials as f64;
        eprintln!(
            "{kind} hit: ours fast={our_hit_fast}/200 moved={our_hit_moved}/200, vanilla fast={vanilla_hit_fast}/200"
        );
        eprintln!(
            "{kind} idle: ours {our_idle_moved}/{our_idle_trials} ({o_rate:.3}), vanilla {vanilla_idle_moved}/{idle_seeds} ({v_rate:.3})"
        );
        assert!(
            vanilla_hit_fast >= 198,
            "{kind}: unexpected vanilla hit fast count {vanilla_hit_fast}/200"
        );
        assert_eq!(
            our_hit_moved,
            200,
            "{kind}: hit-triggered stroll dropped on {} seeds",
            200 - our_hit_moved
        );
        assert!(
            our_hit_fast >= 198,
            "{kind}: hit-triggered swim started late too often: {our_hit_fast}/200 (vanilla {vanilla_hit_fast}/200)"
        );
        // Tight enough that changing guardian stroll from 40 to 30 or 60,
        // or elder stroll from 200 to 40, fails.
        let se = (v_rate * (1. - v_rate) / idle_seeds as f64
            + o_rate * (1. - o_rate) / our_idle_trials as f64)
            .sqrt();
        let tolerance = 1.8 * se;
        assert!(
            (o_rate - v_rate).abs() <= tolerance,
            "{kind} idle swim rate out of range: ours {o_rate:.3} ({our_idle_moved}/{our_idle_trials}), vanilla {v_rate:.3} ({vanilla_idle_moved}/{idle_seeds}), tolerance {tolerance:.3}"
        );
    }
    game.players[0].game_mode = GameMode::Survival;

    // 2. Two guardians on one player, together and five ticks apart.
    let mut multi_rows = 0;
    for lag in [0, 5] {
        rest(&mut game);
        let a = summon_at(&mut game, "minecraft:guardian", [4.5, 80., 7.5]);
        let b = summon_at(&mut game, "minecraft:guardian", [4.5, 80., 9.5]);
        game.entities.mob_mut(a).goal_target = pid;
        let expected: std::collections::HashMap<i32, f32> = trace
            .lines()
            .filter_map(|line| {
                let f: Vec<_> = line.split_whitespace().collect();
                if f.get(..2) == Some(&["rv", "multi"]) && f[2].parse::<i32>().ok() == Some(lag) {
                    Some((f[3].parse().unwrap(), f[4].parse().unwrap()))
                } else {
                    None
                }
            })
            .collect();
        for t in 1..=110 {
            if t == 1 + lag {
                game.entities.mob_mut(b).goal_target = pid;
            }
            game.tick_mob(a, 0);
            game.tick_mob(b, 0);
            if let Some(&v_hp) = expected.get(&t) {
                assert_eq!(health(&game), v_hp, "rv multi {lag} {t}");
                multi_rows += 1;
            }
        }
        remove(&mut game, a);
        remove(&mut game, b);
    }
    assert_eq!(multi_rows, 52);

    // Counts a tick of beam after its hit, or says that it cleared.
    let lingers = |game: &Game, mob: Slot, target: i32, ticks: &mut u32| {
        let beam = beam_id(game.entities.mob(mob));
        if beam != 0 {
            assert_eq!(beam, target, "the beam switched target");
            *ticks += 1;
            assert!(*ticks < 50, "the beam never cleared");
        }
        beam != 0
    };
    let strafe_to = |game: &mut Game, t: i32| {
        game.players[0].position = [12.5, 80., 8.5 + 3. * (f64::from(t) * 0.3).sin()];
    };

    // 3. Strafing target and leaving follow range mid-charge.
    rest(&mut game);
    let mob = summon_at(&mut game, "minecraft:guardian", [4.5, 80., 8.5]);
    game.entities.mob_mut(mob).goal_target = pid;
    let mut strafe_linger = 0;
    let mut strafe_cleared = false;
    let mut strafe_rows = 0;
    for row in trace.lines().filter(|l| l.starts_with("rv strafe ")) {
        let f: Vec<_> = row.split_whitespace().collect();
        let t: i32 = f[2].parse().unwrap();
        strafe_to(&mut game, t);
        game.tick_mob(mob, 0);
        let m = game.entities.mob(mob);
        let beam = beam_id(m) != 0;
        let has_target = m.goal_target != 0;
        let v_hp: f32 = f[5].parse().unwrap();
        assert_eq!(health(&game), v_hp, "{row}");
        if t <= 90 {
            assert_eq!(beam, f[3] == "true", "{row}");
            assert_eq!(has_target, f[4] == "true", "{row}");
        } else if !strafe_cleared {
            strafe_cleared = !lingers(&game, mob, pid, &mut strafe_linger);
        }
        strafe_rows += 1;
    }
    assert_eq!(strafe_rows, 100);
    for t in 101.. {
        if strafe_cleared {
            break;
        }
        strafe_to(&mut game, t);
        game.tick_mob(mob, 0);
        strafe_cleared = !lingers(&game, mob, pid, &mut strafe_linger);
    }
    remove(&mut game, mob);

    rest(&mut game);
    game.players[0].position = [12.5, 80., 8.5];
    let mob = summon_at(&mut game, "minecraft:guardian", [4.5, 80., 8.5]);
    game.entities.mob_mut(mob).goal_target = pid;
    let mut away_dropped = false;
    let mut away_rows = 0;
    let away_map: std::collections::HashMap<i32, (bool, bool, f32)> = trace
        .lines()
        .filter_map(|l| {
            let f: Vec<_> = l.split_whitespace().collect();
            if f.get(..2) == Some(&["rv", "away"]) {
                Some((
                    f[2].parse().unwrap(),
                    (f[3] == "true", f[4] == "true", f[5].parse().unwrap()),
                ))
            } else {
                None
            }
        })
        .collect();
    for t in 1..=40 {
        if t == 30 {
            game.players[0].position = [24.5, 80., 8.5];
        }
        game.tick_mob(mob, 0);
        if let Some(&(_, _, v_hp)) = away_map.get(&t) {
            let m = game.entities.mob(mob);
            assert_eq!(health(&game), v_hp, "rv away {t}");
            if t < 30 {
                assert!(beam_id(m) != 0 && m.goal_target != 0, "rv away {t}");
            } else if t >= 31 {
                assert!(beam_id(m) == 0 && m.goal_target == 0, "rv away {t}");
                away_dropped = true;
            }
            away_rows += 1;
        }
    }
    assert_eq!(away_rows, 13);
    assert!(away_dropped);
    remove(&mut game, mob);
    game.players[0].position = [12.5, 80., 8.5];

    // 4. Squid target held still with NoAI.
    game.players[0].game_mode = GameMode::Creative;
    let squid = game
        .summon(
            "minecraft:squid",
            [12.5, 80., 8.5],
            Compound::new().with("NoAI", true),
        )
        .unwrap();
    let squid_id = game.entities.mob(squid).id;
    let mob = summon_at(&mut game, "minecraft:guardian", [4.5, 80., 8.5]);
    game.entities.mob_mut(mob).goal_target = squid_id;
    let mut squid_linger = 0;
    let mut squid_cleared = false;
    let mut squid_rows = 0;
    for row in trace.lines().filter(|l| l.starts_with("rv squid ")) {
        let f: Vec<_> = row.split_whitespace().collect();
        let t: i32 = f[2].parse().unwrap();
        game.tick_mob(mob, 0);
        let m = game.entities.mob(mob);
        let beam = beam_id(m) == squid_id;
        let has_target = m.goal_target == squid_id;
        assert_eq!(
            game.entities.mob(squid).health,
            f[5].parse::<f32>().unwrap(),
            "{row}"
        );
        if t <= 90 {
            assert_eq!(beam, f[3] == "true", "{row}");
            assert_eq!(has_target, f[4] == "true", "{row}");
        } else if !squid_cleared {
            squid_cleared = !lingers(&game, mob, squid_id, &mut squid_linger);
        }
        squid_rows += 1;
    }
    assert_eq!(squid_rows, 100);
    while !squid_cleared {
        game.tick_mob(mob, 0);
        squid_cleared = !lingers(&game, mob, squid_id, &mut squid_linger);
    }
    remove(&mut game, mob);
    remove(&mut game, squid);

    // How long the beam outlasts its hit. Each goal update, every other tick,
    // has one chance in five of finding the target again, so there is no
    // longest wait. Vanilla's own seeds reach past any short range.
    // Its seeds never change, so ten times as many keep one unlucky sample
    // from leaning on every night's result.
    let rng = std::mem::replace(&mut game.rng, Rng::seeded(0));
    for kind in ["strafe", "squid"] {
        let strafe = kind == "strafe";
        game.players[0].game_mode = if strafe {
            GameMode::Survival
        } else {
            GameMode::Creative
        };
        // For vanilla and for us: draws that found the target again, and seeds
        // where one did at least once and at least twice.
        let mut again = [0_u32; 2];
        let mut once = [0_u32; 2];
        let mut twice = [0_u32; 2];
        let mut seeds = [0_u32; 2];
        for row in trace.lines() {
            let f: Vec<_> = row.split_whitespace().collect();
            if f.get(..3) != Some(&["rv", "linger", kind]) {
                continue;
            }
            let mut count = |side: usize, even: bool, linger: u32| {
                assert!(linger < 50, "{kind} {side} {row}: never cleared");
                // Goals update every other tick, and the id decides which.
                assert_eq!(linger % 2, u32::from(even), "{kind} {side} {row}");
                let found = linger / 2;
                seeds[side] += 1;
                again[side] += found;
                once[side] += u32::from(found >= 1);
                twice[side] += u32::from(found >= 2);
            };
            count(0, f[4] == "0", f[5].parse().unwrap());
            let seed: u64 = f[3].parse().unwrap();
            if seed >= 3000 {
                continue;
            }
            rest(&mut game);
            game.players[0].position = [12.5, 80., 8.5];
            let squid = (!strafe).then(|| {
                let still = Compound::new().with("NoAI", true);
                game.summon("minecraft:squid", [12.5, 80., 8.5], still)
                    .unwrap()
            });
            let target = squid.map_or(pid, |squid| game.entities.mob(squid).id);
            let mob = summon_at(&mut game, "minecraft:guardian", [4.5, 80., 8.5]);
            game.entities.mob_mut(mob).goal_target = target;
            game.rng = Rng::seeded(seed);
            let mut linger = 0;
            for t in 1.. {
                if strafe {
                    strafe_to(&mut game, t);
                }
                game.tick_mob(mob, 0);
                if t > 90 && !lingers(&game, mob, target, &mut linger) {
                    break;
                }
            }
            count(1, game.entities.mob(mob).id % 2 == 0, linger);
            while packets.try_recv().is_ok() {}
            remove(&mut game, mob);
            if let Some(squid) = squid {
                remove(&mut game, squid);
            }
        }
        assert_eq!(seeds, [30_000, 3000], "{kind}");
        for (what, hits, trials) in [
            (
                "draws finding it again",
                again,
                [again[0] + seeds[0], again[1] + seeds[1]],
            ),
            ("seeds finding it again", once, seeds),
            ("seeds finding it twice", twice, seeds),
        ] {
            let (hits, trials) = (hits.map(f64::from), trials.map(f64::from));
            let [vanilla, ours] = std::array::from_fn(|side| hits[side] / trials[side]);
            let pooled = (hits[0] + hits[1]) / (trials[0] + trials[1]);
            // Four standard errors of the difference between the two samples.
            let tolerance =
                4. * (pooled * (1. - pooled) * (1. / trials[0] + 1. / trials[1])).sqrt();
            let said = format!(
                "{kind} {what}: ours {ours:.3}, vanilla {vanilla:.3}, tolerance {tolerance:.3}"
            );
            eprintln!("{said}");
            assert!((ours - vanilla).abs() <= tolerance, "{said}");
        }
    }
    game.rng = rng;
    game.players[0].position = [12.5, 80., 8.5];
    game.players[0].game_mode = GameMode::Survival;

    // 5. Elder curse against stronger fatigue and spectators.
    let fatigue = EffectId::named("minecraft:mining_fatigue").unwrap();
    let mut curse_rows = 0;
    for row in trace.lines().filter(|l| l.starts_with("rv curse ")) {
        let f: Vec<_> = row.split_whitespace().collect();
        let kind = f[2];
        let elder = summon_at(&mut game, "minecraft:elder_guardian", [4.5, 80., 8.5]);
        game.players[0].effects.clear(None);
        match kind {
            "amp3_100" => {
                game.players[0]
                    .effects
                    .add(pid, Effect::new(fatigue, 100, 3, true));
            }
            "amp3_5000" => {
                game.players[0]
                    .effects
                    .add(pid, Effect::new(fatigue, 5000, 3, true));
            }
            "amp2_inf" => {
                game.players[0]
                    .effects
                    .add(pid, Effect::new(fatigue, -1, 2, true));
            }
            "spectator" => game.players[0].game_mode = GameMode::Spectator,
            _ => panic!("{row}"),
        }
        while packets.try_recv().is_ok() {}
        let m = game.entities.mob_mut(elder);
        m.ticks = 2399 - m.id as u32 % 1200;
        game.tick_mob(elder, 0);
        let ef = game.players[0].effects.iter().find(|e| e.id == fatigue);
        let (d, a) = ef.map_or((-9, -9), |e| (e.duration, i32::from(e.amplifier)));
        assert_eq!(d.to_string(), f[3], "{row}");
        assert_eq!(a.to_string(), f[4], "{row}");
        let mut events = Vec::new();
        while let Ok(body) = packets.try_recv() {
            let mut reader = Reader::new(&body);
            if reader.varint().unwrap() == ids::GAME_EVENT {
                let hex: String = body[body.len() - 5..]
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect();
                if hex.starts_with("0a") {
                    events.push(format!("game:{hex}"));
                }
            }
        }
        assert_eq!(format!("[{}]", events.join(", ")), f[5], "{row}");
        game.players[0].game_mode = GameMode::Survival;
        game.players[0].effects.clear(None);
        remove(&mut game, elder);
        curse_rows += 1;
    }
    assert_eq!(curse_rows, 4);

    // 6. Thorns X armour against beam and spikes.
    let chest = crate::game::bows::tests::enchanted("diamond_chestplate", "thorns", 10);
    game.players[0]
        .inventory
        .set_slot(crate::inventory::ARMOUR.start + 1, chest);
    for row in trace.lines().filter(|l| l.starts_with("rv thorns_")) {
        let f: Vec<_> = row.split_whitespace().collect();
        rest(&mut game);
        let mob = summon_at(&mut game, "minecraft:guardian", [4.5, 80., 8.5]);
        let expected_hurt = f[2] == "true";
        let expected_dmg: f32 = f[3].parse().unwrap();
        if f[1] == "thorns_beam" {
            game.entities.mob_mut(mob).goal_target = pid;
            for _ in 0..100 {
                game.tick_mob(mob, 0);
                if health(&game) < 20. {
                    break;
                }
            }
            assert_eq!(game.entities.mob(mob).health < 30., expected_hurt, "{row}");
        } else {
            game.damage_mob(mob, 1., "minecraft:player_attack", Some(source), 0, false);
            assert_eq!(game.entities.mob(mob).health < 29., expected_hurt, "{row}");
        }
        assert!((20. - health(&game) - expected_dmg).abs() < 1e-4, "{row}");
        remove(&mut game, mob);
    }
    game.players[0]
        .inventory
        .set_slot(crate::inventory::ARMOUR.start + 1, ItemStack::EMPTY);

    // 7. Flopping on land in rain.
    let mut rain_lander: Option<Slot> = None;
    let mut rain_rows = 0;
    for row in trace.lines().filter(|l| l.starts_with("rv rain ")) {
        let f: Vec<_> = row.split_whitespace().collect();
        let tick: u32 = f[2].parse().unwrap();
        let slot = if tick == 0 {
            let fresh = summon_at(&mut game, "minecraft:guardian", [4.5, 89., 8.5]);
            let mob = game.entities.mob_mut(fresh);
            mob.vel = [0.; 3];
            mob.on_ground = true;
            rain_lander = Some(fresh);
            fresh
        } else {
            rain_lander.unwrap()
        };
        let mob = game.entities.mob_mut(slot);
        mob.tick(&game.world, None, None, &mut game.rng);
        assert!(
            (mob.pos[1] - f[3].parse::<f64>().unwrap()).abs() < 1e-6,
            "{row}"
        );
        assert!(
            (mob.vel[1] - f[4].parse::<f64>().unwrap()).abs() < 1e-6,
            "{row}"
        );
        assert_eq!(mob.air.to_string(), f[5], "{row}");
        assert_eq!(vanilla::guardian::moving(mob), f[6] == "true", "{row}");
        rain_rows += 1;
    }
    assert_eq!(rain_rows, 12);
    if let Some(slot) = rain_lander {
        remove(&mut game, slot);
    }

    // 8. Follow-up melee hits after spikes trigger swimming (player stays in survival).
    let mut rehit_rows = 0;
    for row in trace.lines().filter(|l| l.starts_with("rv rehit ")) {
        let f: Vec<_> = row.split_whitespace().collect();
        let gap: u32 = f[2].parse().unwrap();
        let expected_first: f32 = f[3].parse().unwrap();
        let expected_moving = f[4] == "true";
        let expected_second: f32 = f[5].parse().unwrap();
        let expected_hp: f32 = f[6].parse().unwrap();
        // A survival player 8 blocks away can be acquired during a 12-tick gap
        // (~75% of seeds in vanilla too). Keep the player in survival and run
        // seeds until we observe untargeted swimming matching the vanilla row,
        // while also checking that an acquired guardian re-extends its spikes.
        let mut matched_untargeted = 0usize;
        for seed in 43..75_u64 {
            rest(&mut game);
            game.rng = Rng::seeded(seed);
            game.players[0].position = [12.5, 80., 8.5];
            game.players[0].game_mode = GameMode::Survival;
            let mob = summon_at(&mut game, "minecraft:guardian", [4.5, 80., 8.5]);
            game.damage_mob(mob, 1., "minecraft:player_attack", Some(source), 0, false);
            let first = 20. - health(&game);
            assert_eq!(first, expected_first, "{row} seed={seed}");
            for _ in 0..gap {
                game.tick_mob(mob, 0);
                let v = &mut game.players[0].vitals;
                v.invulnerable_ticks = v.invulnerable_ticks.saturating_sub(1);
            }
            let targeted = game.entities.mob(mob).goal_target != 0;
            let moving = vanilla::guardian::moving(game.entities.mob(mob));
            let before = health(&game);
            game.damage_mob(mob, 1., "minecraft:player_attack", Some(source), 0, false);
            let second = before - health(&game);
            if !targeted {
                assert_eq!(moving, expected_moving, "{row} seed={seed}");
                assert_eq!(second, expected_second, "{row} seed={seed}");
                assert_eq!(
                    game.entities.mob(mob).health,
                    expected_hp,
                    "{row} seed={seed}"
                );
                matched_untargeted += 1;
            } else {
                assert!(
                    !moving,
                    "{row} seed={seed}: targeted guardian must extend spikes"
                );
                if gap >= 10 {
                    assert_eq!(
                        second, expected_first,
                        "{row} seed={seed}: targeted guardian must retaliate"
                    );
                }
            }
            remove(&mut game, mob);
        }
        assert!(
            matched_untargeted > 0,
            "{row}: no seed stayed untargeted in survival during gap"
        );
        rehit_rows += 1;
    }
    assert_eq!(rehit_rows, 2);
    game.world.shutdown();
}

#[test]
fn guardian_boxed_matches_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_GUARDIAN_BOXED_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let (_dir, mut game) = pool();
    let _packets = player(&mut game);
    game.players[0].game_mode = GameMode::Creative;
    game.players[0].position = [8.5, 95., 8.5];
    let source = (game.players[0].entity_id, game.players[0].position);
    let fill = |game: &mut Game, block_state| {
        for x in 0..16 {
            for z in 0..16 {
                for y in 78..=83 {
                    game.world.set_block(BlockPos::new(x, y, z), block_state);
                }
            }
        }
    };

    for wait in [6_usize, 40] {
        let mut our_fast_by_hit = [0_usize; 2];
        for hit in [true, false] {
            let mut seeds = 0_usize;
            let mut vanilla_early = 0_usize;
            let mut vanilla_fast = 0_usize;
            let mut our_early = 0_usize;
            let mut our_fast = 0_usize;
            for row in trace.lines() {
                let fields: Vec<_> = row.split_whitespace().collect();
                if fields.get(..2) != Some(&["boxed", "guardian"])
                    || fields[2].parse::<usize>().ok() != Some(wait)
                    || (fields[3] == "true") != hit
                {
                    continue;
                }
                let seed: u64 = fields[4].parse().unwrap();
                let v_early = fields[6] == "true";
                let v_first: i32 = fields[7].parse().unwrap();

                fill(&mut game, block::STONE);
                game.world.set_block(BlockPos::new(8, 80, 8), block::WATER);
                game.entities.remove_where(|_, _| true);
                let mob = game
                    .summon("minecraft:guardian", [8.5, 80., 8.5], Compound::new())
                    .unwrap();
                game.rng = Rng::seeded(seed);
                let mut early = false;
                for t in 1..=4 + wait {
                    if t == 4 && hit {
                        game.damage_mob(mob, 1., "minecraft:player_attack", Some(source), 0, false);
                    }
                    game.tick_mob(mob, 0);
                    early |= vanilla::guardian::moving(game.entities.mob(mob));
                }
                fill(&mut game, block::WATER);
                let mut first = -1_i32;
                for k in 0..20 {
                    game.tick_mob(mob, 0);
                    if first < 0 && vanilla::guardian::moving(game.entities.mob(mob)) {
                        first = k;
                    }
                }
                vanilla_early += usize::from(v_early);
                vanilla_fast += usize::from((0..=2).contains(&v_first));
                our_early += usize::from(early);
                our_fast += usize::from((0..=2).contains(&first));
                seeds += 1;
            }
            assert_eq!(seeds, 100, "boxed guardian wait={wait} hit={hit}");
            assert_eq!(vanilla_early, 0, "boxed guardian wait={wait} hit={hit}");
            assert_eq!(our_early, 0, "boxed guardian wait={wait} hit={hit}");
            eprintln!(
                "boxed guardian wait={wait} hit={hit}: ours fast={our_fast}/{seeds}, vanilla fast={vanilla_fast}/{seeds}"
            );
            assert!(
                our_fast.abs_diff(vanilla_fast) <= 10,
                "boxed guardian wait={wait} hit={hit}: ours fast={our_fast}/{seeds}, vanilla fast={vanilla_fast}/{seeds}"
            );
            our_fast_by_hit[usize::from(hit)] = our_fast;
        }
        assert!(
            our_fast_by_hit[1].abs_diff(our_fast_by_hit[0]) <= 10,
            "boxed guardian wait={wait}: hit fast={} diverged from no-hit fast={}",
            our_fast_by_hit[1],
            our_fast_by_hit[0]
        );
    }
    game.world.shutdown();
}
