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
