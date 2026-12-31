use super::*;
use crate::world::chunk::Section;
use glowberry_data::block;

fn check(blocks: &Blocks) {
    for i in 0..ENTRIES {
        let state = blocks.get(i);
        let target = crate::block::portal::is_portal(state) || state.data().takes_random_ticks();
        assert_eq!(blocks.random_tick_at(i), target.then_some(state), "at {i}");
    }
}

#[test]
fn tick_groups_follow_writes_and_repacking() {
    for fixed in [false, true] {
        for initial in [block::STONE, block::SUGAR_CANE] {
            let mut blocks = Blocks::Uniform(initial);
            for (column, state) in [(127, block::NETHER_PORTAL), (128, block::SUGAR_CANE)] {
                blocks.replace_column_bits(
                    column,
                    0,
                    0x4005,
                    fixed,
                    |_, _| Some(state),
                    |_, _, _| {},
                );
                check(&blocks);
            }
            for i in 1usize..=257 {
                blocks.set(512 + i, BlockState(i as u16));
                if i.is_power_of_two() || i == 257 {
                    check(&blocks);
                }
            }
            blocks.set(4095, block::NETHER_PORTAL);
            blocks.set(127, block::AIR);
            check(&blocks);
        }
    }
}

#[test]
fn tick_groups_cover_terrain_saves_and_worker_imports() {
    let mut states = [block::STONE.0; ENTRIES];
    states[0] = block::SUGAR_CANE.0;
    states[4095] = block::NETHER_PORTAL.0;
    let terrain = Section::from_terrain(&states, &glowberry_terrain::BlockBiomes::Uniform(0));
    let disk = Blocks::from_disk(terrain.blocks.to_disk()).unwrap();
    let saved = Section::new(disk, Biomes::Uniform(0));
    for section in [&terrain, &saved] {
        check(&section.blocks);
        let Blocks::Packed(packed) = &section.blocks else {
            unreachable!()
        };
        assert_eq!(packed.tick_groups, tick_group(0) | tick_group(4095));
    }
    let mut bytes = Vec::new();
    saved.write_job(&mut bytes, true);
    let worker = Section::read_job(&mut bytes.as_slice(), true, true).unwrap();
    check(&worker.blocks);

    let mut sparse = saved;
    sparse.blocks.compact();
    assert!(matches!(sparse.blocks, Blocks::Sparse(_)));
    check(&sparse.blocks);
    let mut sparse_bytes = Vec::new();
    sparse.write_job(&mut sparse_bytes, true);
    let sparse_worker = Section::read_job(&mut sparse_bytes.as_slice(), true, true).unwrap();
    check(&sparse_worker.blocks);
}
