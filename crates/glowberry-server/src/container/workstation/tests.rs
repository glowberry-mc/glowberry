use glowberry_data::{ItemId, StaticRegistry};
use glowberry_protocol::{Reader, item::StackCodec};

use super::*;

fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

fn decode(data: &[u8]) -> ItemStack {
    let mut reader = Reader::new(data);
    let stack = ItemStack::decode_optional(&mut reader, StackCodec::Trusted).unwrap();
    assert_eq!(reader.remaining(), 0);
    stack
}

fn check_result(stack: &ItemStack, expected: &str) {
    let mut actual = Vec::new();
    stack.encode_optional(&mut actual, StackCodec::Trusted);
    // Patches can have a different component order on the wire.
    let expected = decode(&bytes(expected));
    let saved = |item: &ItemStack| item.to_nbt(|ty| panic!("lost {}", ty.name()));
    assert_eq!(saved(&decode(&actual)), saved(&expected));
    if let Some(nbt) = saved(stack) {
        let loaded = ItemStack::from_nbt(&nbt).unwrap();
        assert!(loaded.patch().is_none_or(|patch| patch.kept().is_empty()));
        assert_eq!(saved(&loaded), Some(nbt));
    }
}

#[test]
fn workstation_outcomes_match_vanilla() {
    let Some(file) = std::env::var_os("GLOWBERRY_WORKSTATION_PROBE") else {
        return;
    };
    let trace = std::fs::read_to_string(file).unwrap();
    let raw = recipes::workstation_update();
    let mut update = Reader::new(&raw);
    assert_eq!(update.varint().unwrap(), 3);
    let mut cuts = Vec::new();
    let mut display = None;
    let mut smiths = 0;
    let mut banners = 0;
    for line in trace.lines() {
        let fields: Vec<_> = line.split('\t').collect();
        match fields.as_slice() {
            ["display", data] => display = Some(bytes(data)),
            ["set", name, ids @ ..] => {
                assert_eq!(update.string(128).unwrap(), *name);
                assert_eq!(update.varint().unwrap() as usize, ids.len());
                for id in ids {
                    assert_eq!(update.varint().unwrap(), id.parse::<i32>().unwrap());
                }
            }
            ["cut", input, outputs @ ..] => {
                let item = decode(&bytes(input)).item();
                cuts.push(item);
                let mut options = recipes::stonecutting(item);
                for output in outputs {
                    let (id, count) = options.next().unwrap();
                    check_result(&ItemStack::new(id, count, None), output);
                }
                assert_eq!(options.next(), None, "extra cut for {}", item.name());
            }
            [kind, row, a, b, c, result] => {
                let kind = match *kind {
                    "smith" => {
                        smiths += 1;
                        StationKind::Smithing
                    }
                    "loom" => {
                        banners += 1;
                        StationKind::Loom
                    }
                    _ => panic!("unexpected row {line}"),
                };
                let mut station = Workstation::new(BlockPos { x: 0, y: 0, z: 0 }, kind);
                station.inputs = [a, b, c].map(|hex| decode(&bytes(hex)));
                station.selection = row.parse().unwrap();
                station.recompute(false);
                check_result(&station.result.stack, result);
            }
            _ => panic!("unexpected row {line}"),
        }
    }
    let items = StaticRegistry::get("minecraft:item").unwrap().entries;
    let inputs = (0..items.len())
        .map(|id| ItemId(id as u16))
        .filter(|&id| recipes::stonecutting(id).next().is_some());
    assert!(inputs.eq(cuts));
    assert_eq!((smiths, banners), (11, 50));
    assert_eq!(update.bytes(update.remaining()).unwrap(), display.unwrap());
}

#[test]
fn beacon_payments_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_BEACON_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let payments: std::collections::HashSet<_> = trace
        .lines()
        .filter_map(|line| line.strip_prefix("pay "))
        .collect();
    assert!(!payments.is_empty());
    let menu = View {
        maps: None,
        station: &mut Workstation::new(BlockPos::new(0, 140, 0), StationKind::Beacon),
        inventory: &mut Inventory::new(),
    };
    for i in 0..ItemId::COUNT {
        let item = ItemId(i as u16);
        assert_eq!(
            menu.accepts(0, &ItemStack::new(item, 1, None)),
            payments.contains(item.name()),
            "{}",
            item.name()
        );
    }
}
