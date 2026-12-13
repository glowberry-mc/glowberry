use super::*;
use crate::rng::Rng;

#[test]
fn matches_vanilla_natural_trace() {
    let Some(path) = std::env::var_os("GLOWBERRY_NATURAL_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let mut lines = trace.lines();
    assert_eq!(lines.next_back(), Some("end"), "incomplete natural trace");
    let rules = Rules::vanilla();
    let mut rng = Rng::seeded(43);
    let mut biome = None;
    for line in lines {
        let f: Vec<_> = line.split_whitespace().collect();
        match f[0] {
            "biome" => {
                biome = glowberry_data::SyncedRegistry::get("minecraft:worldgen/biome")
                    .unwrap()
                    .id_of(f[1])
            }
            "pool" => pool(&rules, &f, biome.unwrap() as u16),
            "chorus" => branches(&rules, &f),
            "trial" => spread::trial(&rules, &f, &mut rng),
            // Placement, light and scheduled ticks run in the game replay.
            "coral" | "pickle" => {}
            _ => panic!("{line}"),
        }
    }
}

fn pool(rules: &Rules, f: &[&str], biome: u16) {
    let seed = f[1].parse().unwrap();
    let mut field = Field::new(state(f[2]));
    field.biome = biome;
    for x in -7..=7 {
        for z in -7..=7 {
            for y in 0..=1 {
                field.set_block(offset(P, x, y, z), block::WATER);
            }
        }
    }
    let centre = state(f[3]);
    field.set_block(P, centre);
    field.set_block(offset(P, 0, 1, 0), state(f[4]));
    let face = match f[5] {
        "up" => Direction::Up,
        "east" => {
            field.set_block(offset(P, -1, 0, 0), field.ground);
            Direction::East
        }
        _ => panic!(),
    };
    let split = f.iter().position(|s| *s == "|").unwrap();
    field.load(&f[7..split]);
    let mut expected = field.clone();
    expected.load(&f[split + 1..]);
    let mut changes = Changes::default();
    let mut level = BlockWorld::new(&mut field, rules, &mut changes);
    let used = if centre.block() == block::WATER.block() {
        let accepted = aquatic::can_scatter(&level, P, face, state(f[2]));
        if accepted {
            aquatic::scatter(&mut level, P, face, seed);
        }
        accepted
    } else {
        aquatic::grow(&mut level, P, centre, seed)
    };
    assert_eq!(used, f[6] == "true", "{:?}", &f[..7]);
    for pos in expected.cells.keys().chain(field.cells.keys()) {
        assert_eq!(
            field.block(*pos),
            expected.block(*pos),
            "biome {biome} {:?} at {pos:?}",
            &f[..7]
        );
    }
}

// A whole plant also tests the connections between previously grown branches.
fn branches(rules: &Rules, f: &[&str]) {
    use glowberry_protocol::packets::block::DIRECTIONS_3D;
    let seed: i64 = f[1].parse().unwrap();
    let mut field = Field::new(block::AIR);
    field.set_block(relative(P, Direction::Down), block::END_STONE);
    let mut expected = field.clone();
    expected.load(&f[2..]);
    field.set_block(P, block::CHORUS_FLOWER);
    let mut changes = Changes::default();
    let mut level = BlockWorld::new(&mut field, rules, &mut changes);
    let mut queue = std::collections::VecDeque::from([P]);
    let mut tick = 0;
    while let Some(at) = queue.pop_front() {
        let state = level.block(at);
        if state.block() != block::CHORUS_FLOWER.block() || !state.data().takes_random_ticks() {
            continue;
        }
        chorus::grow(&mut level, at, state, seed + 16 * tick);
        tick += 1;
        if level.block(at).block() == block::CHORUS_PLANT.block() {
            queue.extend(DIRECTIONS_3D.map(|side| relative(at, side)));
        }
    }
    assert_eq!(field.cells, expected.cells, "chorus seed {seed}");
}
