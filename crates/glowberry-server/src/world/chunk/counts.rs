use super::*;
use std::{hint::black_box, time::Instant};

#[test]
#[ignore = "release timing of Section::new on already decoded block containers"]
fn bench_section_counts() {
    fn measure(label: &str, blocks: &[Blocks]) {
        let mut samples = [0; 9];
        for sample in &mut samples {
            let copies: Vec<_> = (0..8).flat_map(|_| blocks.iter().cloned()).collect();
            let chunks = copies.len() / SECTIONS;
            let start = Instant::now();
            for blocks in copies {
                black_box(Section::new(black_box(blocks), Biomes::Uniform(0)));
            }
            *sample = start.elapsed().as_nanos() / chunks as u128;
        }
        samples.sort_unstable();
        println!("{label} median {} ns/chunk {samples:?}", samples[4]);
    }

    for seed in [42, 1, 98765] {
        let generator = glowberry_terrain::Generator::new(seed);
        let mut scratch = glowberry_terrain::Scratch::default();
        let mut blocks = Vec::new();
        for z in -4..4 {
            for x in -4..4 {
                let chunk = generator.generate_with(&mut scratch, x, z);
                for section in &chunk.sections {
                    let (packed, ..) = Blocks::from_states_counted(&section.blocks);
                    blocks.push(Blocks::from_disk(packed.to_disk()).unwrap());
                }
                scratch.recycle(chunk);
            }
        }
        measure(&format!("seed {seed}"), &blocks);
    }

    // Every index needs counting, in every section.
    for kinds in [6, 16] {
        let water = std::array::from_fn(|i| BlockState(block::WATER.0 + (i % kinds) as u16));
        assert!(water.iter().all(|state| !state.data().fluid.is_empty()));
        measure(
            &format!("{kinds} fluids"),
            &vec![Blocks::from_entries(&water); 64 * SECTIONS],
        );
    }
}

#[test]
fn section_counts_match_individual_blocks() {
    use super::super::palette::DiskContainer;

    fn check(blocks: Blocks) {
        let mut expected = [0u16; 4];
        for i in 0..4096 {
            let state = blocks.get(i);
            let data = state.data();
            expected[0] += u16::from(!data.is_air());
            expected[1] += u16::from(!data.is_air() && !data.fluid.is_empty());
            expected[2] += u16::from(data.takes_random_ticks());
            expected[3] += u16::from(is_portal(state));
        }
        let s = Section::new(blocks, Biomes::Uniform(0));
        assert_eq!([s.non_air, s.fluids, s.random_blocks, s.portals], expected);
    }

    let mut stale = Blocks::Uniform(block::STONE);
    stale.set(0, block::NETHER_PORTAL);
    stale.set(0, block::STONE);
    check(stale);
    check(Blocks::from_entries(&std::array::from_fn(|i| {
        if i % 2 == 0 {
            block::STONE
        } else {
            block::DIRT
        }
    })));

    // Exercise every palette index in every lane, including adjacent values
    // that differ only in the low bit, and duplicate palette entries.
    for state in [
        block::AIR,
        block::CAVE_AIR,
        block::WATER,
        block::LAVA,
        block::OAK_LEAVES,
        block::END_PORTAL,
        block::NETHER_PORTAL,
    ] {
        check(Blocks::Uniform(state));
        for index in 0..16 {
            let mut palette = vec![block::STONE; 16];
            palette[index] = state;
            let words = (0u64..256)
                .map(|i| match i {
                    0..16 => 0xfedc_ba98_7654_3210u64.rotate_left(i as u32 * 4),
                    _ => (i % 9) * 0x1111_1111_1111_1111,
                })
                .collect();
            check(
                Blocks::from_disk(DiskContainer {
                    palette,
                    data: Some(words),
                })
                .unwrap(),
            );
        }
    }

    for kinds in [2, 5, 6, 7, 16, 17, 256, 257] {
        let entries = std::array::from_fn(|i| match i % kinds {
            0 => block::AIR,
            1 => block::END_PORTAL,
            2 => block::NETHER_PORTAL,
            3 => block::OAK_LEAVES,
            j if j < 16 => BlockState(block::WATER.0 + j as u16),
            j => BlockState(1000 + j as u16),
        });
        check(Blocks::from_entries(&entries));
    }
}
