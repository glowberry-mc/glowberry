use super::*;

#[test]
fn grindstone_only_swaps_other_items_across_once_it_is_full() {
    for (axes, left) in [(1, 12), (2, 0)] {
        let mut inv = Inventory::new();
        inv.set_slot(HOTBAR.start, stack("stone", 12));
        let kind = StationKind::Grindstone;
        let mut station = Workstation::new(BlockPos::new(0, 80, 0), kind);
        station.inputs[..axes].fill(stack("iron_axe", 1));
        let slots = vec![Known::Stack(ItemStack::EMPTY); kind.player_start() + 36];
        let mut screen = OpenContainer {
            sync: MenuSync::new(1, slots),
            carried: ItemStack::EMPTY,
            kind: ContainerKind::Workstation(Box::new(station)),
        };
        let click = make_click(1, 1, ContainerInput::QuickMove, 30, 0);
        screen.click(&mut inv, &mut TestStore::default(), &click, &mut |_| {});
        assert_eq!(inv.slot(HOTBAR.start).count(), left);
    }
}

#[test]
fn menu_clicks_match_vanilla() {
    use glowberry_protocol::{Reader, item::StackCodec};
    let Some(path) = std::env::var_os("GLOWBERRY_MENU_CLICKS") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let decode = |hex: &str| {
        let bytes = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect::<Vec<_>>();
        ItemStack::decode_optional(&mut Reader::new(&bytes), StackCodec::Trusted).unwrap()
    };
    let pos = BlockPos::new(0, 80, 0);
    let dir = tempfile::tempdir().unwrap();
    let mut world = World::open(&crate::config::Config {
        world: dir.path().to_owned(),
        inline_io: true,
        ..Default::default()
    })
    .unwrap();
    for line in trace.lines() {
        let mut inv = Inventory::new();
        let fields: Vec<_> = line.split_whitespace().collect();
        let number = |i: usize| fields[i].parse::<i32>().unwrap();
        match fields[0] {
            "grid" => {
                let before = fields[2].split(',').map(decode).collect::<Vec<_>>();
                let after = fields[4].split(',').map(decode).collect::<Vec<_>>();
                let check = |actual: &ItemStack, expected: &ItemStack| {
                    assert!(crate::inventory::same_stack(actual, expected), "{line}")
                };
                let output = decode(fields[3]);
                let click = make_click(0, 1, ContainerInput::Throw, 0, 1);
                if number(1) == 2 {
                    for (i, stack) in before.iter().enumerate() {
                        inv.set_slot(i + 1, stack.clone());
                    }
                    inv.refresh_result();
                    check(inv.slot(0), &output);
                    inv.click(&click, &mut |_| {});
                    for (i, stack) in after.iter().enumerate() {
                        check(inv.slot(i + 1), stack);
                    }
                    check(inv.slot(0), &decode(fields[5]));
                } else {
                    let mut store = TestStore::default();
                    let mut table =
                        OpenContainer::open_crafting_table(1, pos, &inv, &store, &mut |_| {});
                    let ContainerKind::CraftingTable { grid, result, .. } = &mut table.kind else {
                        unreachable!()
                    };
                    grid.clone_from_slice(&before);
                    *result = Some(crafting::evaluate_grid(3, 3, grid, inv.recipe_book()));
                    check(result.as_ref().unwrap(), &output);
                    table.click(
                        &mut inv,
                        &mut store,
                        &ContainerClick {
                            container_id: 1,
                            ..click
                        },
                        &mut |_| {},
                    );
                    let ContainerKind::CraftingTable { grid, result, .. } = &table.kind else {
                        unreachable!()
                    };
                    for (actual, expected) in grid.iter().zip(&after) {
                        check(actual, expected);
                    }
                    check(result.as_ref().unwrap(), &decode(fields[5]));
                }
                let thrown = inv.take_thrown();
                assert_eq!(
                    thrown.len(),
                    (before[0].count() - after[0].count()).max(1) as usize,
                    "{line}"
                );
                for drop in thrown {
                    check(&drop, &output);
                }
            }
            "grind" | "cut" => {
                let grind = fields[0] == "grind";
                let kind = if grind {
                    StationKind::Grindstone
                } else {
                    StationKind::Stonecutter
                };
                let mut station = Workstation::new(pos, kind);
                if grind {
                    station.inputs[..number(1) as usize].fill(stack("iron_axe", 1));
                    inv.set_slot(HOTBAR.start, stack("stone", 12));
                } else {
                    station.inputs[0] = stack("stone", 3);
                }
                let mut screen = OpenContainer {
                    sync: MenuSync::new(
                        1,
                        vec![Known::Stack(ItemStack::EMPTY); kind.player_start() + 36],
                    ),
                    carried: ItemStack::EMPTY,
                    kind: ContainerKind::Workstation(Box::new(station)),
                };
                let click = if grind {
                    make_click(1, 1, ContainerInput::QuickMove, 30, 0)
                } else {
                    assert!(screen.select_result(0));
                    make_click(1, 1, ContainerInput::Throw, 1, 1)
                };
                screen.click(&mut inv, &mut TestStore::default(), &click, &mut |_| {});
                if grind {
                    assert_eq!(inv.slot(HOTBAR.start).count(), number(2));
                } else if let ContainerKind::Workstation(station) = screen.kind {
                    assert_eq!(station.inputs[0].count(), number(1));
                    assert_eq!(inv.take_thrown().len(), 3);
                }
            }
            "furnace" => {
                for kind in [
                    FurnaceKind::Furnace,
                    FurnaceKind::BlastFurnace,
                    FurnaceKind::Smoker,
                ] {
                    let mut furnace = Furnace::new(kind);
                    furnace.set_slot(furnace::OUTPUT, stack("iron_ingot", 5));
                    let mut view = FurnaceView {
                        furnace: &mut furnace,
                        inventory: &mut inv,
                    };
                    let mut sync =
                        MenuSync::new(1, vec![Known::Stack(ItemStack::EMPTY); view.len()]);
                    let mut cursor = stack("iron_ingot", number(1));
                    sync.click(
                        &mut view,
                        &mut cursor,
                        &make_click(1, 1, ContainerInput::PickupAll, 3, 0),
                        &mut |_| {},
                    );
                    assert_eq!(cursor.count(), number(2));
                    assert_eq!(view.get(2).count(), number(3));
                }
            }
            "loom" | "smith" | "map" | "extend" | "repair" | "anvil" | "trade" => {
                let result = (fields.len() - 1) / 2 - 1;
                let mut inputs = fields[1..=result]
                    .iter()
                    .map(|s| decode(s))
                    .collect::<Vec<_>>();
                let output = decode(fields[result + 1]);
                let mut menu = if fields[0] == "trade" {
                    let offer = crate::entity::mob::villager::Offer {
                        buy: inputs[0].with_count(1),
                        buy_b: ItemStack::EMPTY,
                        sell: output.clone(),
                        uses: 0,
                        max_uses: 2,
                        reward_exp: true,
                        special_price: 0,
                        demand: 0,
                        price_multiplier: 0.05,
                        xp: 1,
                    };
                    OpenContainer::open_merchant(
                        1,
                        1,
                        &Text::translate("merchant.trades", []),
                        vec![offer],
                        Progress {
                            level: 1,
                            xp: 0,
                            show: true,
                        },
                        &inv,
                        &mut |_| {},
                    )
                } else {
                    let kind = match fields[0] {
                        "loom" => StationKind::Loom,
                        "smith" => StationKind::Smithing,
                        "repair" => StationKind::Grindstone,
                        "anvil" => StationKind::Anvil,
                        _ => {
                            let id = world.maps().survey("minecraft:overworld", pos).unwrap();
                            inputs[0] = ItemStack::from_nbt(
                                &glowberry_nbt::Compound::new()
                                    .with("id", "minecraft:filled_map")
                                    .with(
                                        "components",
                                        glowberry_nbt::Compound::new().with("minecraft:map_id", id),
                                    ),
                            )
                            .unwrap()
                            .with_count(3);
                            StationKind::Cartography
                        }
                    };
                    OpenContainer::open_workstation(1, (pos, kind), &inv, &world, 0, &mut |_| {})
                };
                for (i, input) in inputs.into_iter().enumerate() {
                    if input.is_empty() {
                        continue;
                    }
                    menu.carried = input;
                    menu.click(
                        &mut inv,
                        &mut world,
                        &make_click(1, 1, ContainerInput::Pickup, i as i16, 0),
                        &mut |_| {},
                    );
                    assert!(menu.carried.is_empty(), "{line}");
                }
                if fields[0] == "loom" {
                    assert!(menu.select_result(0));
                }
                if fields[0] == "anvil" {
                    inv.set_creative_mode(true);
                    assert!(menu.rename("Named", true));
                }
                menu.click(
                    &mut inv,
                    &mut world,
                    &make_click(1, 1, ContainerInput::Throw, result as i16, 1),
                    &mut |_| {},
                );
                let drops = inv.take_thrown();
                let batches = match fields[0] {
                    "loom" | "trade" | "map" | "extend" => 2,
                    _ => 1,
                };
                assert_eq!(drops.len(), batches, "{line}");
                for drop in &drops {
                    assert_eq!(
                        (drop.item(), drop.count()),
                        (output.item(), output.count()),
                        "{line}"
                    );
                }
                if fields[0] == "extend" {
                    let ids = drops
                        .iter()
                        .map(crafting::maps::id)
                        .collect::<Option<Vec<_>>>()
                        .unwrap();
                    assert_ne!(ids[0], ids[1]);
                }
                for i in 0..=result {
                    let count = match &menu.kind {
                        ContainerKind::Workstation(station) => station.view(&inv).get(i).count(),
                        ContainerKind::Merchant(m) if i < 2 => m.payments[i].count(),
                        ContainerKind::Merchant(m) => {
                            assert_eq!(m.traded, [0, 0]);
                            assert_eq!(m.offers[0].uses, 2);
                            0
                        }
                        _ => unreachable!(),
                    };
                    assert_eq!(count, number(result + 2 + i), "{line}");
                }
            }
            _ => panic!("{line}"),
        }
    }
}
