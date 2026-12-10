//! Compares the same seeds and items with the offline vanilla probe.

use glowberry_data::{ItemId, SyncedRegistry, enchantments::ValueKind, tags};
use glowberry_protocol::item::{Component, ComponentType, Enchantment, ItemStack};

use super::{enchanting, repair};
use crate::{enchantments, vitals};

fn item(name: &str, count: i32) -> ItemStack {
    ItemStack::new(ItemId::from_name(name).unwrap(), count, None)
}

fn enchant(stack: &ItemStack, name: &str, level: u8) -> ItemStack {
    let id = SyncedRegistry::get("minecraft:enchantment")
        .unwrap()
        .id_of(name)
        .unwrap() as i32;
    enchantments::with_list(stack, repair::book(stack), &[Enchantment { id, level }])
}

fn integer(stack: &ItemStack, name: &str, number: i32) -> ItemStack {
    stack.with_component(
        ComponentType::from_name(name).unwrap(),
        Some(Component::Integer(number)),
    )
}

fn list(stack: &ItemStack) -> String {
    let mut values: Vec<_> = enchantments::list(stack, repair::book(stack))
        .iter()
        .map(|enchant| {
            format!(
                "{}={}",
                glowberry_data::enchantments::definition(enchant.id)
                    .unwrap()
                    .name,
                enchant.level
            )
        })
        .collect();
    values.sort();
    values.join(",")
}

#[test]
fn enchantment_outcomes_match_vanilla() {
    let Some(path) = std::env::var_os("GLOWBERRY_ENCHANTMENT_PROBE") else {
        eprintln!("skipping vanilla comparison without GLOWBERRY_ENCHANTMENT_PROBE");
        return;
    };
    let dump = std::fs::read_to_string(path).unwrap();
    let mut failures = Vec::new();
    let mut counts = [0; 5];
    for line in dump.lines() {
        let row: Vec<_> = line.split('\t').collect();
        let passed = match row.as_slice() {
            [
                "offer",
                seed,
                shelves,
                name,
                row,
                cost,
                clue,
                level,
                expected,
            ] => {
                counts[0] += 1;
                let seed = seed.parse().unwrap();
                let index: usize = row.parse().unwrap();
                let stack = item(name, 1);
                let offer = enchanting::offers(seed, shelves.parse().unwrap(), &stack)[index];
                let name = offer.clue.map_or("-", |clue| {
                    glowberry_data::enchantments::definition(clue.id)
                        .unwrap()
                        .name
                });
                let rank = offer.clue.map_or(-1, |clue| i32::from(clue.level));
                let result = enchanting::apply(seed, index, offer.cost, &stack)
                    .filter(|_| offer.cost != 0)
                    .map_or(String::new(), |stack| list(&stack));
                let got = format!("{}\t{name}\t{rank}\t{result}", offer.cost);
                (got == format!("{cost}\t{clue}\t{level}\t{expected}"), got)
            }
            ["anvil", case, cost, name, damage, prior, expected, custom] => {
                counts[1] += 1;
                let iron = item("minecraft:iron_pickaxe", 1);
                let worn = integer(&iron, "minecraft:damage", 200);
                let materials = item("minecraft:iron_ingot", 3);
                let book = item("minecraft:enchanted_book", 1);
                let efficiency = enchant(&book, "minecraft:efficiency", 2);
                let (first, second, rename) = match *case {
                    "material" => (worn, materials, None),
                    "material_rename" => (worn, materials, Some("Probe Pick")),
                    "combine" => (worn, integer(&iron, "minecraft:damage", 220), None),
                    "books" => (efficiency.clone(), efficiency, None),
                    "apply_book" => (worn, efficiency, None),
                    "incompatible" => (
                        enchant(&iron, "minecraft:silk_touch", 1),
                        enchant(&book, "minecraft:fortune", 3),
                        None,
                    ),
                    "only_rename" => (
                        integer(&worn, "minecraft:repair_cost", 39),
                        ItemStack::EMPTY,
                        Some("Probe Pick"),
                    ),
                    "too_expensive" => {
                        (integer(&worn, "minecraft:repair_cost", 39), materials, None)
                    }
                    case => panic!("unknown anvil case {case}"),
                };
                let result = repair::anvil(&first, &second, rename, false);
                let typ = if result.stack.is_empty() {
                    "-"
                } else {
                    result.stack.item().name()
                };
                let wear = result
                    .stack
                    .integer_component("minecraft:damage", Some(0))
                    .unwrap_or(0);
                let penalty = result
                    .stack
                    .integer_component("minecraft:repair_cost", Some(0))
                    .unwrap_or(0);
                let named = enchantments::component(&result.stack, "minecraft:custom_name")
                    .flatten()
                    .is_some();
                let got = format!(
                    "{}\t{typ}\t{wear}\t{penalty}\t{}\t{named}",
                    result.price,
                    list(&result.stack)
                );
                (
                    got == format!("{cost}\t{name}\t{damage}\t{prior}\t{expected}\t{custom}"),
                    got,
                )
            }
            ["grindstone", case, name, damage, prior, expected, xp] => {
                counts[4] += 1;
                let base = item("minecraft:iron_pickaxe", 1);
                let inputs = match *case {
                    "curse" => {
                        let enchanted = enchant(&base, "minecraft:efficiency", 4);
                        let cursed = enchant(&base, "minecraft:vanishing_curse", 1);
                        let levels = [
                            enchantments::list(&enchanted, false)[0],
                            enchantments::list(&cursed, false)[0],
                        ];
                        let stack = enchantments::with_list(&base, false, &levels);
                        [integer(&stack, "minecraft:damage", 100), ItemStack::EMPTY]
                    }
                    "book" => [
                        enchant(
                            &item("minecraft:enchanted_book", 1),
                            "minecraft:efficiency",
                            4,
                        ),
                        ItemStack::EMPTY,
                    ],
                    "combine" => [
                        integer(&base, "minecraft:damage", 200),
                        integer(&base, "minecraft:damage", 220),
                    ],
                    case => panic!("unknown grindstone case {case}"),
                };
                let result = repair::grind(&inputs[0], &inputs[1]);
                let output = if result.is_empty() {
                    "-"
                } else {
                    result.item().name()
                };
                let wear = result
                    .integer_component("minecraft:damage", Some(0))
                    .unwrap_or(0);
                let penalty = result
                    .integer_component("minecraft:repair_cost", Some(0))
                    .unwrap_or(0);
                let got = format!(
                    "{output}\t{wear}\t{penalty}\t{}\t{}",
                    list(&result),
                    repair::grind_xp(&inputs)
                );
                (
                    got == format!("{name}\t{damage}\t{prior}\t{expected}\t{xp}"),
                    got,
                )
            }
            ["attack", enchantment, target, expected] => {
                counts[2] += 1;
                let stack = enchant(&item("minecraft:iron_sword", 1), enchantment, 3);
                let damage = enchantments::modify(
                    &stack,
                    enchantments::MAIN,
                    ValueKind::Damage,
                    6.0,
                    enchantments::Context::melee(target_static(target)),
                    None,
                );
                (close(damage, expected), damage.to_string())
            }
            ["armour", enchantment, source, points, expected] => {
                counts[3] += 1;
                let stack = enchant(&item("minecraft:diamond_boots", 1), enchantment, 4);
                let source = SyncedRegistry::get("minecraft:damage_type")
                    .unwrap()
                    .entries
                    .iter()
                    .copied()
                    .find(|s| s == source)
                    .unwrap();
                let protection = enchantments::modify(
                    &stack,
                    enchantments::FEET,
                    ValueKind::Protection,
                    0.0,
                    enchantments::Context {
                        damage: Some(source),
                        ..enchantments::Context::default()
                    },
                    None,
                );
                let absorbed =
                    if enchantments::damage_tag(source, tags::damage_type::BYPASSES_ARMOR) {
                        10.0
                    } else {
                        vitals::after_armour(10.0, 5.0, 2.0)
                    };
                let damage = absorbed * (1.0 - protection.clamp(0.0, 20.0) / 25.0);
                (
                    close(protection, points) && close(damage, expected),
                    format!("{protection}\t{damage}"),
                )
            }
            _ => panic!("unknown probe line {line}"),
        };
        if !passed.0 {
            failures.push(format!("{line}\n  Rust: {}", passed.1));
        }
    }
    assert_eq!(counts, [240, 8, 6, 25, 3]);
    assert!(
        failures.is_empty(),
        "{} mismatches\n{}",
        failures.len(),
        failures
            .iter()
            .take(20)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

fn target_static(name: &str) -> &'static str {
    glowberry_data::StaticRegistry::get("minecraft:entity_type")
        .unwrap()
        .entries
        .iter()
        .copied()
        .find(|&entry| entry == name)
        .unwrap()
}

fn close(got: f32, expected: &str) -> bool {
    (got - expected.parse::<f32>().unwrap()).abs() <= 0.00001
}
