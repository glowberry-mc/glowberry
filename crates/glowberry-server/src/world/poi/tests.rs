use super::*;

#[test]
fn kinds_match_vanilla() {
    let Some(dir) = std::env::var_os("GLOWBERRY_LOCATE_TRACE") else {
        return;
    };
    let trace = std::path::Path::new(&dir).join("tree/vanilla.tsv");
    let trace = std::fs::read_to_string(trace).unwrap();
    let expected: std::collections::BTreeMap<u32, &str> = trace
        .lines()
        .filter_map(|row| row.strip_prefix("poi\t"))
        .map(|row| {
            let (state, kind) = row.split_once('\t').unwrap();
            (state.parse().unwrap(), kind)
        })
        .collect();
    assert!(!expected.is_empty());
    let registry = StaticRegistry::get(REGISTRY).unwrap();
    let actual = (0..glowberry_data::BLOCK_STATE_COUNT)
        .map(|id| BlockState(id as u16))
        .filter_map(|state| {
            Some((
                u32::from(state.0),
                registry.entries[usize::from(kind(state)?)],
            ))
        })
        .collect();
    assert_eq!(expected, actual);
}

#[test]
fn saved_chunks_keep_ties_and_skip_only_more_distant_chunks() {
    let from = BlockPos::new(16, 64, 8);
    let bell = glowberry_data::block::BELL;
    let kinds = Kinds::new([kind(bell).unwrap()]);
    for (bells, expected, reads) in [
        (&[17, 15][..], Some(15), 2),
        (&[15][..], Some(15), 2),
        (&[][..], None, SAVED),
    ] {
        let (reply, result) = std::sync::mpsc::channel();
        let chunks = Search::new(from, kinds)
            .chunks
            .into_iter()
            .take(SAVED)
            .map(|(_, pos)| pos)
            .collect();
        let batch = Batch {
            chunks,
            from,
            kinds,
            reply,
        };
        let mut count = 0;
        batch.run(|pos| {
            count += 1;
            let &x = bells.iter().find(|&&x| pos.z == 0 && pos.x == x / 16)?;
            let mut chunk = Chunk::empty();
            chunk.set_block((x % 16) as usize, from.y, 8, bell);
            Some(Box::new(chunk))
        });
        assert_eq!(result.recv().unwrap().map(|point| point.at[0]), expected);
        assert_eq!(count, reads, "bells at {bells:?}");
    }
}
