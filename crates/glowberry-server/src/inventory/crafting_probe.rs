//! Replays actual clicks recorded by tools/workstation-probe.
use std::path::Path;

use glowberry_data::recipe_book::{BookDisplay, book_recipe, book_recipe_at};
use glowberry_nbt::{Limits, read_gzip_file, write_gzip_file};
use glowberry_protocol::{
    Reader,
    item::{ComponentPatch, StackCodec},
    packets::block::BlockPos,
};

use super::*;
use crate::container::{BlockEntityStore, ContainerKind, OpenContainer};

fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

fn decode(hex: &str) -> ItemStack {
    let data = bytes(hex);
    let mut reader = Reader::new(&data);
    let stack = ItemStack::decode_optional(&mut reader, StackCodec::Trusted).unwrap();
    assert_eq!(reader.remaining(), 0);
    stack
}

// The component map has no defined iteration order. Compare the exact
// payloads, including the transient map flag, in component id order.
fn canonical(stack: &ItemStack) -> Vec<u8> {
    let mut stack = stack.clone();
    if let Some(patch) = stack.patch() {
        let mut changes = patch
            .added()
            .iter()
            .map(|(k, v)| (*k, Some(v.clone())))
            .chain(patch.removed().iter().map(|k| (*k, None)))
            .collect::<Vec<_>>();
        changes.sort_by_key(|p| p.0);
        stack = ItemStack::new(
            stack.item(),
            stack.count(),
            ComponentPatch::from_changes(changes).unwrap(),
        );
    }
    let mut out = Vec::new();
    stack.encode_optional(&mut out, StackCodec::Trusted);
    out
}

fn check(stack: &ItemStack, expected: &str, line: usize) {
    assert_eq!(
        canonical(stack),
        canonical(&decode(expected)),
        "line {line}, {stack:?}"
    );
    if let Some(nbt) = stack.to_nbt(|ty| panic!("lost {} on line {line}", ty.name())) {
        let loaded = ItemStack::from_nbt(&nbt).unwrap();
        assert!(
            loaded.patch().is_none_or(|p| p.kept().is_empty()),
            "line {line}, {nbt:?}"
        );
        assert_eq!(loaded.to_nbt(|_| unreachable!()), Some(nbt));
    }
}

struct Store(tempfile::TempDir);

impl BlockEntityStore for Store {
    fn map_world(&self) -> Option<&Path> {
        Some(self.0.path())
    }
    fn storage_slot(&self, _: BlockPos, _: usize) -> &ItemStack {
        unreachable!()
    }
    fn set_storage_slot(&mut self, _: BlockPos, _: usize, _: ItemStack) {
        unreachable!()
    }
}

fn map(path: &Path) -> glowberry_nbt::Tag {
    read_gzip_file(path, Limits::network()).unwrap().1
}

#[test]
fn special_crafting_matches_vanilla() {
    let Some(file) = std::env::var_os("GLOWBERRY_CRAFTING_PROBE") else {
        return;
    };
    let file = Path::new(&file);
    let mut store = Store(tempfile::tempdir().unwrap());
    let source = file
        .parent()
        .unwrap()
        .join("worlds/workstations/data/minecraft/maps");
    let maps = store.0.path().join("data/minecraft/maps");
    std::fs::create_dir_all(&maps).unwrap();
    // Start with just the three source maps. The counter skips existing files.
    for name in ["0.dat", "2.dat", "5.dat"] {
        std::fs::copy(source.join(name), maps.join(name)).unwrap();
    }
    let mut last = map(&source.join("last_id.dat"));
    last.as_compound_mut()
        .unwrap()
        .compound_mut("data")
        .unwrap()
        .insert("map", 0);
    write_gzip_file(maps.join("last_id.dat"), "", &last).unwrap();

    let mut counts = [0; 4];
    for (i, row) in std::fs::read_to_string(file).unwrap().lines().enumerate() {
        let line = i + 1;
        let fields: Vec<_> = row.split('\t').collect();
        if let ["saved", wire, nbt] = fields.as_slice() {
            let stack = decode(wire);
            let expected = glowberry_nbt::read_network(bytes(nbt).as_slice(), Limits::network())
                .unwrap()
                .into_compound()
                .unwrap();
            assert_eq!(
                stack.to_nbt(|_| unreachable!()).unwrap(),
                expected,
                "line {line}"
            );
            counts[3] += 1;
            continue;
        }
        let mut inv = Inventory::new();
        let mut table = OpenContainer::open_crafting_table(
            1,
            BlockPos::new(0, 0, 0),
            &inv,
            &store,
            &mut |_| {},
        );
        let cells = |expected: &str, grid: &[ItemStack]| {
            assert_eq!(expected.split(',').count(), grid.len());
            for (hex, stack) in expected.split(',').zip(grid) {
                check(stack, hex, line);
            }
        };
        match fields.as_slice() {
            ["book", id, entries @ ..] => {
                counts[0] += 1;
                let ids = book_recipe(id)
                    .map(book_recipe_at)
                    .map(|r| r.display_ids())
                    .unwrap_or_default();
                assert_eq!(ids.len(), entries.len(), "{id}");
                for (display, expected) in ids.zip(entries) {
                    assert_eq!(
                        BookDisplay::get(display.into()).unwrap().entry(),
                        bytes(expected),
                        "{id}"
                    );
                }
            }
            ["place", id, size, shift, stock @ .., status, after, output] => {
                counts[1] += 1;
                let recipe = book_recipe_at(book_recipe(id).unwrap());
                for (slot, item) in HOTBAR.zip(stock) {
                    inv.set_slot(slot, decode(item));
                }
                let placed = if *size == "2" {
                    let placed = inv.place_recipe(&recipe, None, *shift == "true");
                    inv.refresh_result();
                    cells(after, &inv.inner.slots[CRAFTING]);
                    check(inv.slot(0), output, line);
                    placed
                } else {
                    let placed =
                        table.place_recipe(&recipe, *shift == "true", &mut inv, &mut store);
                    let ContainerKind::CraftingTable { grid, result, .. } = &table.kind else {
                        unreachable!()
                    };
                    cells(after, grid);
                    check(result, output, line);
                    placed
                };
                assert_eq!(
                    placed == Placed::Ghost,
                    *status == "PLACE_GHOST_RECIPE",
                    "{row}"
                );
            }
            [
                "craft",
                size,
                shift,
                before,
                output,
                after,
                cursor,
                inventory @ ..,
            ] => {
                counts[2] += 1;
                let mut click = ContainerClick {
                    container_id: 0,
                    state_id: 0,
                    slot: 0,
                    button: 0,
                    input: if *shift == "true" {
                        ContainerInput::QuickMove
                    } else {
                        ContainerInput::Pickup
                    },
                    changed_slots: Default::default(),
                    carried_item: HashedStack::Empty,
                };
                let inputs = before.split(',').map(decode);
                if *size == "2" {
                    for (slot, item) in CRAFTING.zip(inputs) {
                        inv.set_slot(slot, item);
                    }
                    inv.refresh_result();
                    check(inv.slot(0), output, line);
                    assert!(inv.click(&click, &mut |_| {}));
                    cells(after, &inv.inner.slots[CRAFTING]);
                    check(&inv.carried, cursor, line);
                } else {
                    let ContainerKind::CraftingTable { grid, result, .. } = &mut table.kind else {
                        unreachable!()
                    };
                    for (slot, item) in grid.iter_mut().zip(inputs) {
                        *slot = item;
                    }
                    *result =
                        crate::crafting::maps::preview(store.map_world(), grid, inv.recipe_book());
                    check(result, output, line);
                    click.container_id = 1;
                    assert!(table.click(&mut inv, &mut store, &click, &mut |_| {}).0);
                    let ContainerKind::CraftingTable { grid, .. } = &table.kind else {
                        unreachable!()
                    };
                    cells(after, grid);
                    check(&table.carried, cursor, line);
                }
                let mut expected = ["00"; 36];
                for entry in inventory {
                    let (slot, item) = entry.split_once('=').unwrap();
                    expected[slot.parse::<usize>().unwrap()] = item;
                }
                for (slot, item) in HOTBAR.chain(MAIN).zip(expected) {
                    check(inv.slot(slot), item, line);
                }
                assert!(inv.take_thrown().is_empty(), "{row}");
            }
            _ => panic!("bad trace row {row}"),
        }
    }
    assert_eq!(counts, [64, 21, 396, 298]);
    for name in ["1.dat", "3.dat", "4.dat", "6.dat", "last_id.dat"] {
        assert_eq!(map(&maps.join(name)), map(&source.join(name)), "{name}");
    }
}
