use std::sync::Arc;

use bytes::BytesMut;
use glowberry_data::packets::play::{clientbound, serverbound};

use super::*;
use crate::{
    Clientbound,
    packets::{
        inventory::{ContainerInput, ContainerSetContent, ContainerSetSlot},
        play::Serverbound,
    },
};

const _: () = assert!(size_of::<ItemStack>() <= 16);

fn hex(value: &str) -> Vec<u8> {
    value
        .as_bytes()
        .chunks(2)
        .map(|digits| u8::from_str_radix(std::str::from_utf8(digits).unwrap(), 16).unwrap())
        .collect()
}

fn read_stack(value: &str, codec: StackCodec) -> ItemStack {
    let bytes = hex(value);
    let mut reader = Reader::new(&bytes);
    let item = ItemStack::decode_optional(&mut reader, codec).unwrap();
    assert_eq!(reader.remaining(), 0);
    item
}

// Captured with Mojang's 26.4 stream codecs and the vanilla registries.
const STACKS: &[(&str, &str, &str)] = &[
    ("empty", "00", "00"),
    ("plain", "01010000", "01010000"),
    ("stacked", "40010000", "40010000"),
    (
        "damage",
        "01b108020003800102d00f",
        "01b1080200030280010202d00f",
    ),
    (
        "name_lore",
        "01010200060800064372c3a86d650b020800084c696e65206f6e650a0800047465787400084c696e652074776f0100066974616c69630000",
        "0101020006090800064372c3a86d650b29020800084c696e65206f6e650a0800047465787400084c696e652074776f0100066974616c69630000",
    ),
    (
        "enchanted",
        "01b10801000d0221051701",
        "01b10801000d050221051701",
    ),
    ("stored", "018c0b01002e012105", "018c0b01002e03012105"),
    (
        "attribute",
        "01bb0801001001030b706174696e613a746573744004000000000000000100",
        "01bb080100101901030b706174696e613a746573744004000000000000000100",
    ),
    (
        "dyed_trim",
        "01c308020030001234563b050d",
        "01c30802003004001234563b02050d",
    ),
    (
        "potion",
        "018f0a0100360118010000ff000100015000010100010673616d706c65",
        "018f0a010036170118010000ff000100015000010100010673616d706c65",
    ),
    (
        "book",
        "01f50a01003a055469746c650105436c65616e06506174696e61020208000548656c6c6f000a080005636f6c6f720003726564080004746578740005576f726c6400010800032e2e2e01",
        "01f50a01003a44055469746c650105436c65616e06506174696e61020208000548656c6c6f000a080005636f6c6f720003726564080004746578740005576f726c6400010800032e2e2e01",
    ),
    (
        "block_entity",
        "01a00301003f010a010007436f756e7465720708000a437573746f6d4e616d65000673616d706c6500",
        "01a00301003f23010a010007436f756e7465720708000a437573746f6d4e616d65000673616d706c6500",
    ),
    (
        "container",
        "01a60501004e0300000101030100060800064e6573746564",
        "01a60501004e120300000101030100060800064e6573746564",
    ),
    ("removed", "010100020b13", "010100020b13"),
    (
        "profile",
        "0101010049010000007b000001c8000003150000000a07666978747572650107666978747572650576616c756501067369676e6564010b706174696e613a736b696e00000101",
        "010101004941010000007b000001c8000003150000000a07666978747572650107666978747572650576616c756501067369676e6564010b706174696e613a736b696e00000101",
    ),
    (
        "placement",
        "010102000f0101025e01010864697374616e63650001013201013500010302000e0101035e600000000100040a00",
        "010102000f1b0101025e01010864697374616e63650001013201013500010302000e0d0101035e600000000100040a00",
    ),
    (
        "fallback",
        "010103004509080000000100166d696e6563726166743a73746f6e655f627574746f6e530a04000473656564000000000000303908000a6c6f6f745f7461626c65001f6d696e6563726166743a6368657374732f73696d706c655f64756e67656f6e003c0a0800116d696e6563726166743a6f616b5f6c6f6700046178697300",
        "01010300451e09080000000100166d696e6563726166743a73746f6e655f627574746f6e533f0a04000473656564000000000000303908000a6c6f6f745f7461626c65001f6d696e6563726166743a6368657374732f73696d706c655f64756e67656f6e003c1c0a0800116d696e6563726166743a6f616b5f6c6f6700046178697300",
    ),
    (
        "custom_nbt",
        "01010100000a0b000361727200000003000000050000000600000007010003796573010900056d697865640a0000000301000001000600004008000000000000000800000001780008000474657874000841eda0bdedb88042030007726567756c61720000000c00",
        "0101010000630a0b000361727200000003000000050000000600000007010003796573010900056d697865640a0000000301000001000600004008000000000000000800000001780008000474657874000841eda0bdedb88042030007726567756c61720000000c00",
    ),
    (
        "consumable_omitted",
        "01010100183fcccccd01000100",
        "0101010018083fcccccd01000100",
    ),
    (
        "consumable_sound",
        "0101010018400000000101f503010104f403",
        "01010100180d400000000101f503010104f403",
    ),
    (
        "equippable_omitted",
        "01010100200400000000010101000000",
        "01010100200b0400000000010101000000",
    ),
    (
        "equippable_sounds",
        "0101010020060133000001031e74010101010001000b706174696e613a736e69700140a00000",
        "010101002021060133000001031e74010101010001000b706174696e613a736e69700140a00000",
    ),
    ("tooltip", "01010100120001020b0d", "0101010012050001020b0d"),
    (
        "dispense_ref",
        "010101002d0800106d696e6563726166743a736865617273",
        "010101002d130800106d696e6563726166743a736865617273",
    ),
    (
        "dispense_direct",
        "010101002d090a000000010800047479706500136d696e6563726166743a64726f705f6974656d00",
        "010101002d23090a000000010800047479706500136d696e6563726166743a64726f705f6974656d00",
    ),
];

#[test]
fn stack_stream_codecs_match_vanilla_26_4() {
    for &(name, trusted, untrusted) in STACKS {
        let stack = read_stack(trusted, StackCodec::Trusted);
        let creative = read_stack(untrusted, StackCodec::Untrusted);
        if let Some(patch) = stack.patch() {
            assert!(Arc::ptr_eq(patch, creative.patch().unwrap()), "{name}");
        }
        for (item, codec, wire) in [
            (&stack, StackCodec::Trusted, trusted),
            (&stack, StackCodec::Untrusted, untrusted),
            (&creative, StackCodec::Trusted, trusted),
        ] {
            let mut out = Vec::new();
            item.encode_optional(&mut out, codec);
            assert_eq!(out, hex(wire), "{name} {codec:?}");
        }
    }

    let mut out = Vec::new();
    assert!(
        ItemStack::EMPTY
            .encode(&mut out, StackCodec::Trusted)
            .is_err()
    );
    assert!(ItemStack::decode(&mut Reader::new(&[0]), StackCodec::Trusted).is_err());
}

#[test]
fn component_hashes_match_vanilla_26_4() {
    let expectations: &[(&str, &str, u32)] = &[
        ("damage", "minecraft:damage", 0xd2b5b49b),
        ("damage", "minecraft:max_damage", 0xe4873e28),
        ("name_lore", "minecraft:custom_name", 0x9991cc4f),
        ("name_lore", "minecraft:lore", 0x3d336806),
        ("enchanted", "minecraft:enchantments", 0x166b8db9),
        ("stored", "minecraft:stored_enchantments", 0x66a963ef),
        ("attribute", "minecraft:attribute_modifiers", 0xfedc866b),
        ("dyed_trim", "minecraft:dyed_color", 0x112a62e7),
        ("dyed_trim", "minecraft:trim", 0xc1893384),
        ("potion", "minecraft:potion_contents", 0x1e547a07),
        ("book", "minecraft:written_book_content", 0xdc648fd4),
        ("block_entity", "minecraft:block_entity_data", 0x06ae459e),
        ("container", "minecraft:container", 0xd2915fe8),
        ("profile", "minecraft:profile", 0x0a7fbfd1),
        ("placement", "minecraft:can_break", 0x69021f64),
        ("placement", "minecraft:can_place_on", 0x67edda0e),
        ("fallback", "minecraft:recipes", 0x4a517b3f),
        ("fallback", "minecraft:container_loot", 0x6f8ff3b9),
        ("fallback", "minecraft:debug_stick_state", 0xee8ff9e9),
        ("custom_nbt", "minecraft:custom_data", 0x87ef8284),
        ("consumable_omitted", "minecraft:consumable", 0xc574b4c8),
        ("consumable_sound", "minecraft:consumable", 0x63d07fcf),
        ("equippable_omitted", "minecraft:equippable", 0x1dabb010),
        ("equippable_sounds", "minecraft:equippable", 0xe32aa225),
        ("tooltip", "minecraft:tooltip_display", 0x063f1a12),
        ("dispense_ref", "minecraft:dispense_behavior", 0xb1477bc5),
        ("dispense_direct", "minecraft:dispense_behavior", 0xadc751a2),
    ];
    for &(name, kind, expected) in expectations {
        let (_, bytes, _) = STACKS.iter().find(|test| test.0 == name).unwrap();
        let stack = read_stack(bytes, StackCodec::Trusted);
        let patch = stack.patch().unwrap();
        let ty = ComponentType::from_name(kind).unwrap();
        let component = patch.get(ty).flatten().unwrap();
        assert_eq!(
            super::hashed::component_hash(ty, component).ok(),
            Some(expected),
            "{name} {kind}"
        );
    }
}

#[test]
fn dispenser_behaviours_validate_before_reaching_clients() {
    let ty = ComponentType::from_name("minecraft:dispense_behavior").unwrap();
    let entry = |data: Compound| Tag::list([Tag::compound(data)]);
    let projectile = Compound::new()
        .with("type", "shoot_projectile")
        .with("offset", vec![0, 1, 2])
        .with("scale", 1)
        .with("uncertainty", 6)
        .with("power", 1.5f32);
    for tag in [
        Tag::from("minecraft:missing"),
        entry(Compound::new().with("type", "unknown")),
        entry(Compound::new().with("type", "shoot_projectile")),
        entry(projectile.clone().with("power", 129)),
        entry(
            projectile
                .clone()
                .with("sound", "minecraft:entity.generic.eat"),
        ),
        entry(
            Compound::new()
                .with("type", "transform_block")
                .with("transformer", "minecraft:missing"),
        ),
    ] {
        let mut payload = Vec::new();
        tag.write_network(&mut payload);
        let mut creative = hex("01010100");
        ty.write(&mut creative);
        creative.put_varint(payload.len() as i32);
        creative.extend(payload);
        assert!(
            ItemStack::decode_optional(&mut Reader::new(&creative), StackCodec::Untrusted).is_err()
        );

        let saved = Compound::new()
            .with("id", "minecraft:stone")
            .with("count", 1)
            .with("components", Compound::new().with(ty.name(), tag));
        let stack = ItemStack::from_nbt(&saved).unwrap();
        assert_eq!(stack.to_nbt(|_| panic!()), Some(saved));
        let mut wire = Vec::new();
        stack.encode_optional(&mut wire, StackCodec::Trusted);
        assert_eq!(wire, hex("01010000"));
    }

    // Vanilla's codec expands identifiers, converts numbers to their declared
    // types, and writes constant float providers as scalars.
    let direct = Tag::list([
        Tag::compound(
            projectile.with(
                "sound",
                Compound::new()
                    .with("sound", "entity.blaze.shoot")
                    .with(
                        "volume",
                        Compound::new().with("type", "constant").with("value", 2),
                    )
                    .with(
                        "pitch",
                        Compound::new()
                            .with("type", "trapezoid")
                            .with("min", 0.8)
                            .with("max", 1.2)
                            .with("plateau", 0),
                    ),
            ),
        ),
        Tag::compound(
            Compound::new()
                .with("type", "transform_block")
                .with("transformer", "honeycomb"),
        ),
    ]);
    let patch =
        ComponentPatch::from_changes([(ty, Some(Component::Other(ComponentValue::Nbt(direct))))])
            .unwrap()
            .unwrap();
    let component = patch.get(ty).flatten().unwrap();
    assert_eq!(super::hashed::component_hash(ty, component), Ok(0x5f4aa1c6));
}

#[test]
fn hostile_creative_components_are_rejected() {
    for wire in [
        "ffffffff07010000",       // stack count outside the persistent range
        "0101ffffffff0700",       // component count too large
        "01010100ffffffff0700",   // unknown component id
        "01010100060208ff",       // truncated NBT
        "0101010006050800016100", // invalid length-delimited payload
        "01bb08010059017f",       // villager type outside the registry
        "01bb0801001c130100046c6f6773017fc0000000410400000101", // NaN rule speed
    ] {
        assert!(
            ItemStack::decode_optional(&mut Reader::new(&hex(wire)), StackCodec::Untrusted)
                .is_err(),
            "{wire}"
        );
    }

    let mut nbt = vec![10];
    for _ in 0..513 {
        nbt.extend_from_slice(&[10, 0, 1, b'x']);
    }
    nbt.extend(std::iter::repeat_n(0, 514));
    let mut body = vec![1, 1, 1, 0, 0]; // stone, one added component, custom_data
    body.put_varint(nbt.len() as i32);
    body.extend_from_slice(&nbt);
    assert!(ItemStack::decode_optional(&mut Reader::new(&body), StackCodec::Untrusted).is_err());
}

#[test]
fn short_tool_tags_match_the_namespaced_stack() {
    let short = read_stack(
        "01bb0801001c130100046c6f67730140e8000000410400000101",
        StackCodec::Untrusted,
    );
    let full = read_stack(
        "01bb0801001c1d01000e6d696e6563726166743a6c6f67730140e8000000410400000101",
        StackCodec::Untrusted,
    );
    assert_eq!(short, full);
    let rule = Compound::new()
        .with("blocks", "#logs")
        .with("speed", 7.25_f32);
    let tool = Compound::new()
        .with("rules", vec![Tag::from(rule)])
        .with("default_mining_speed", 8.25_f32);
    let saved = Compound::new()
        .with("id", "minecraft:stick")
        .with("components", Compound::new().with("minecraft:tool", tool));
    assert_eq!(ItemStack::from_nbt(&saved).unwrap(), full);
}

#[test]
fn inventory_packets_match_vanilla_26_4() {
    let mut creative = Vec::new();
    creative.put_varint(serverbound::SET_CREATIVE_MODE_SLOT);
    creative.extend(hex("ffff0101020006090800064372c3a86d650b29020800084c696e65206f6e650a0800047465787400084c696e652074776f0100066974616c69630000"));
    let Serverbound::SetCreativeModeSlot(packet) = Serverbound::decode(&creative).unwrap() else {
        panic!("wrong packet");
    };
    assert_eq!(packet.slot, -1);

    let mut body = BytesMut::new();
    let slot = ContainerSetSlot {
        container_id: 130,
        state_id: 300,
        slot: -1,
        item: &packet.item,
    };
    assert_eq!(ContainerSetSlot::ID, clientbound::CONTAINER_SET_SLOT);
    slot.write(&mut body);
    assert_eq!(
        body[..],
        hex(
            "8201ac02ffff01010200060800064372c3a86d650b020800084c696e65206f6e650a0800047465787400084c696e652074776f0100066974616c69630000"
        )
    );

    let stone = read_stack("01010000", StackCodec::Trusted);
    let items = [ItemStack::EMPTY, packet.item];
    body.clear();
    let content = ContainerSetContent {
        container_id: 130,
        state_id: 300,
        items: &items,
        carried_item: &stone,
    };
    assert_eq!(ContainerSetContent::ID, clientbound::CONTAINER_SET_CONTENT);
    content.write(&mut body);
    assert_eq!(
        body[..],
        hex(
            "8201ac02020001010200060800064372c3a86d650b020800084c696e65206f6e650a0800047465787400084c696e652074776f0100066974616c6963000001010000"
        )
    );

    let mut click = Vec::new();
    click.put_varint(serverbound::CONTAINER_CLICK);
    click.extend(hex(
        "8201ac020004010201000401b108010203d2b5b49b02e4873e280000",
    ));
    let Serverbound::ContainerClick(packet) = Serverbound::decode(&click).unwrap() else {
        panic!("wrong packet");
    };
    assert_eq!(
        (
            packet.container_id,
            packet.state_id,
            packet.slot,
            packet.button
        ),
        (130, 300, 4, 1)
    );
    assert_eq!(packet.input, ContainerInput::Swap);
    assert!(packet.carried_item.matches(&ItemStack::EMPTY).unwrap());
    let damaged = read_stack("01b108020003800102d00f", StackCodec::Trusted);
    assert!(packet.changed_slots[&4].matches(&damaged).unwrap());
}

#[test]
fn replacing_a_component_checks_the_change_and_keeps_the_rest() {
    let damage = ComponentType::from_name("minecraft:damage").unwrap();
    let components = Compound::new()
        .with("!minecraft:max_damage", Compound::new())
        .with("minecraft:custom_name", "Miner")
        .with("minecraft:damage", 1)
        .with("glowberry:unknown", "kept");
    let mut saved = Compound::new()
        .with("id", "minecraft:diamond_pickaxe")
        .with("count", 1)
        .with("components", components);
    let original = ItemStack::from_nbt(&saved).unwrap();
    let bad = original.with_component(damage, Some(Component::Integer(-1)));
    assert_eq!(bad.to_nbt(|_| panic!()).unwrap(), saved);
    let changed = original.with_component(damage, Some(Component::Integer(2)));
    saved
        .compound_mut("components")
        .unwrap()
        .insert("minecraft:damage", 2);
    assert_eq!(changed.to_nbt(|_| panic!()).unwrap(), saved);
    let reset = changed.with_component(damage, None);
    saved
        .compound_mut("components")
        .unwrap()
        .remove("minecraft:damage");
    assert_eq!(reset.to_nbt(|_| panic!()).unwrap(), saved);
}

#[test]
fn constructed_patch_shares_storage_with_vanilla_stack() {
    let damage = ComponentType::from_name("minecraft:damage").unwrap();
    let max_damage = ComponentType::from_name("minecraft:max_damage").unwrap();
    let patch = ComponentPatch::from_changes([
        (damage, Some(Component::Integer(128))),
        (max_damage, Some(Component::Integer(2000))),
    ])
    .unwrap()
    .unwrap();
    let captured = read_stack("01b108020003800102d00f", StackCodec::Trusted);
    assert!(Arc::ptr_eq(&patch, captured.patch().unwrap()));
    assert_eq!(captured.max_stack_size(), 1);
}

/// As in vanilla, how a stack was written down doesn't make it another.
#[test]
fn stacks_compare_by_what_they_say_and_not_by_its_order() {
    let of = |entries: &[(&str, Tag)], count: i32| {
        let saved = Compound::new()
            .with("id", "minecraft:iron_helmet")
            .with("count", count)
            .with("components", compound(entries));
        ItemStack::from_nbt(&saved).unwrap()
    };
    let enchanted = |names: [(&str, i32); 2]| {
        let levels = compound(&names.map(|(name, level)| (name, level.into())));
        of(&[("minecraft:enchantments", levels.into())], 1)
    };
    let (cost, damage) = ("minecraft:repair_cost", "minecraft:damage");
    let worn = of(&[(cost, 3.into()), (damage, 2.into())], 1);
    let turned = of(&[(damage, 2.into()), (cost, 3.into())], 1);
    assert!(!Arc::ptr_eq(worn.patch().unwrap(), turned.patch().unwrap()));
    assert_eq!(worn, turned);
    let a = enchanted([("minecraft:sharpness", 1), ("minecraft:unbreaking", 2)]);
    let b = enchanted([("minecraft:unbreaking", 2), ("minecraft:sharpness", 1)]);
    let c = enchanted([("minecraft:unbreaking", 1), ("minecraft:sharpness", 2)]);
    assert_eq!(a, b);
    assert_ne!(a, c);
    let more = of(&[(cost, 3.into()), (damage, 2.into())], 2);
    assert!(worn.same_kind(&more));
    assert_ne!(worn, more);
    for other in [
        of(&[(cost, 3.into()), (damage, 4.into())], 1),
        of(&[(cost, 3.into())], 1),
        of(&[], 1),
        ItemStack::EMPTY,
    ] {
        assert!(!worn.same_kind(&other) && !other.same_kind(&worn));
    }
}

/// Every captured vanilla stack survives a trip through its saved form, and
/// the components Glowberry models come back as the same protocol values.
#[test]
fn saved_stacks_round_trip() {
    for &(name, trusted, _) in STACKS {
        let stack = read_stack(trusted, StackCodec::Trusted);
        let mut skipped = Vec::new();
        let Some(nbt) = stack.to_nbt(|ty| skipped.push(ty)) else {
            assert!(stack.is_empty(), "{name}");
            continue;
        };
        assert!(skipped.is_empty(), "{name} can't save {skipped:?}");
        let read = ItemStack::from_nbt(&nbt).unwrap();
        assert_eq!(read.to_nbt(|_| panic!("{name}")), Some(nbt), "{name}");
        assert!(
            read.patch().is_none_or(|patch| patch.kept().is_empty()),
            "{name} lost its wire value"
        );
        let mut bytes = BytesMut::new();
        read.encode_optional(&mut bytes, StackCodec::Trusted);
        assert_eq!(bytes.as_ref(), hex(trusted).as_slice(), "{name}");
        assert_eq!(
            HashedStack::from_stack(&read).unwrap(),
            HashedStack::from_stack(&stack).unwrap(),
            "{name}"
        );
    }
}

fn compound(entries: &[(&str, Tag)]) -> Compound {
    entries.iter().fold(Compound::new(), |c, (key, value)| {
        c.with(*key, value.clone())
    })
}

/// Items as vanilla 26.3 saved them in a player file.
#[test]
fn reads_items_vanilla_saved() {
    let sword = compound(&[
        ("id", "minecraft:diamond_sword".into()),
        ("count", 1.into()),
        (
            "components",
            compound(&[
                (
                    "minecraft:enchantments",
                    compound(&[("minecraft:sharpness", 3.into())]).into(),
                ),
                ("minecraft:damage", 5.into()),
                ("minecraft:custom_name", "Blade".into()),
            ])
            .into(),
        ),
    ]);
    let stack = ItemStack::from_nbt(&sword).unwrap();
    let patch = stack.patch().unwrap();
    assert!(patch.kept().is_empty());
    let enchantments = ComponentType::from_name("minecraft:enchantments").unwrap();
    let Some(Some(Component::Enchantments(list))) = patch.get(enchantments) else {
        panic!("no enchantments");
    };
    assert_eq!(list[0].level, 3);
    assert_eq!(stack.to_nbt(|_| panic!()), Some(sword));

    // Lore is a mixed list on disk, a plain string then a styled compound.
    let paper = compound(&[
        ("id", "minecraft:paper".into()),
        ("count", 1.into()),
        (
            "components",
            compound(&[
                (
                    "minecraft:lore",
                    Tag::list(vec![
                        "line one".into(),
                        compound(&[("color", "red".into()), ("text", "two".into())]).into(),
                    ]),
                ),
                (
                    "minecraft:custom_data",
                    compound(&[("bar", vec![1, 2].into()), ("foo", 1i8.into())]).into(),
                ),
            ])
            .into(),
        ),
    ]);
    let stack = ItemStack::from_nbt(&paper).unwrap();
    assert!(stack.patch().unwrap().kept().is_empty());
    assert_eq!(stack.to_nbt(|_| panic!()), Some(paper));

    let shulker = compound(&[
        ("id", "minecraft:shulker_box".into()),
        ("count", 1.into()),
        (
            "components",
            compound(&[(
                "minecraft:container",
                Tag::list(vec![
                    compound(&[
                        (
                            "item",
                            compound(&[("count", 3.into()), ("id", "minecraft:apple".into())])
                                .into(),
                        ),
                        ("slot", 0.into()),
                    ])
                    .into(),
                ]),
            )])
            .into(),
        ),
    ]);
    let stack = ItemStack::from_nbt(&shulker).unwrap();
    assert!(stack.patch().unwrap().kept().is_empty());
    assert_eq!(stack.to_nbt(|_| panic!()), Some(shulker));

    let potion = compound(&[
        ("id", "minecraft:potion".into()),
        ("count", 1.into()),
        (
            "components",
            compound(&[(
                "minecraft:potion_contents",
                compound(&[("potion", "minecraft:swiftness".into())]).into(),
            )])
            .into(),
        ),
    ]);
    let stack = ItemStack::from_nbt(&potion).unwrap();
    let contents = ComponentType::from_name("minecraft:potion_contents").unwrap();
    assert!(
        stack
            .patch()
            .unwrap()
            .get(contents)
            .is_some_and(|value| value.is_some())
    );
    assert_eq!(stack.to_nbt(|_| panic!()), Some(potion.clone()));

    // A potion outside the registry still round-trips without a wire value.
    let mut unknown = potion;
    unknown
        .compound_mut("components")
        .unwrap()
        .compound_mut("minecraft:potion_contents")
        .unwrap()
        .insert("potion", "glowberry:unknown");
    let stack = ItemStack::from_nbt(&unknown).unwrap();
    assert_eq!(stack.patch().unwrap().kept().len(), 1);
    let mut wire = BytesMut::new();
    stack.encode_optional(&mut wire, StackCodec::Trusted);
    assert_eq!(&wire[wire.len() - 2..], [0, 0], "no components on the wire");
    assert_eq!(stack.to_nbt(|_| panic!()), Some(unknown));

    for broken in [
        compound(&[("id", "minecraft:air".into())]),
        compound(&[("id", "glowberry:unknown".into())]),
    ] {
        assert!(ItemStack::from_nbt(&broken).is_err(), "{broken:?}");
    }
    // Vanilla takes a count it can't use for one.
    for count in [Tag::Int(0), Tag::Int(100), Tag::string("x")] {
        let stone = compound(&[("id", "minecraft:stone".into()), ("count", count)]);
        assert_eq!(ItemStack::from_nbt(&stone).unwrap().count(), 1);
    }
}

#[test]
fn identical_container_previews_retain_distinct_saved_data() {
    let saved = |text: &str| {
        let book = Compound::new().with("id", "minecraft:written_book").with(
            "components",
            Compound::new().with(
                "minecraft:written_book_content",
                Compound::new()
                    .with("title", "Notes")
                    .with("author", "Bob")
                    .with("pages", Tag::list([Tag::string(text)])),
            ),
        );
        let slot = Compound::new().with("slot", 0).with("item", book);
        Compound::new()
            .with("id", "minecraft:shulker_box")
            .with("count", 1)
            .with(
                "components",
                Compound::new().with("minecraft:container", Tag::list([Tag::compound(slot)])),
            )
    };
    let first = ItemStack::from_nbt(&saved("first")).unwrap();
    let second = ItemStack::from_nbt(&saved("second")).unwrap();
    assert_eq!(first.to_nbt(|_| panic!()), Some(saved("first")));
    assert_eq!(second.to_nbt(|_| panic!()), Some(saved("second")));
}

#[test]
fn identical_bundle_previews_retain_distinct_saved_data() {
    let saved = |label: &str| {
        let inner = Compound::new()
            .with("id", "minecraft:stone")
            .with("components", Compound::new().with("example:label", label));
        Compound::new()
            .with("id", "minecraft:bundle")
            .with("count", 1)
            .with(
                "components",
                Compound::new().with(
                    "minecraft:bundle_contents",
                    Tag::list([Tag::compound(inner)]),
                ),
            )
    };
    let first = ItemStack::from_nbt(&saved("first")).unwrap();
    let second = ItemStack::from_nbt(&saved("second")).unwrap();
    assert_eq!(first.to_nbt(|_| panic!()), Some(saved("first")));
    assert_eq!(second.to_nbt(|_| panic!()), Some(saved("second")));
}

#[test]
fn editing_an_unresolved_component_replaces_only_its_saved_value() {
    use persistent::Persistent::{Map, String as Key};
    let name = "minecraft:enchantments";
    let kind = ComponentType::from_name(name).unwrap();
    let missing = Compound::new().with("pack:missing", 1);
    let kept = Compound::new().with("minecraft:stored_enchantments", missing.clone());
    let saved = |components| {
        Compound::new()
            .with("id", "minecraft:book")
            .with("count", 1)
            .with("components", components)
    };
    let original = ItemStack::from_nbt(&saved(
        kept.clone()
            .with(name, missing.clone())
            .with("!minecraft:enchantments", 1)
            .with("enchantments", missing)
            .with("!enchantments", 1),
    ))
    .unwrap();
    let replacement = Component::Enchantments(Box::new([Enchantment { id: 0, level: 2 }]));
    let edited = original.with_component(kind, Some(replacement));
    let first = registry_entries("minecraft:enchantment").unwrap()[0];
    let expected = saved(kept.clone().with(name, Compound::new().with(first, 2)));
    assert_eq!(edited.to_nbt(|_| panic!()).unwrap(), expected);
    let Map(fields) = persistent::stack_template(&edited).unwrap() else {
        panic!()
    };
    let (_, Map(entries)) = fields
        .iter()
        .find(|(key, _)| *key == Key("components".into()))
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(
        entries
            .iter()
            .filter(|(key, _)| *key == Key(name.into()))
            .count(),
        1
    );
    let cleared = original.with_component(kind, None);
    assert_eq!(cleared.to_nbt(|_| panic!()).unwrap(), saved(kept));
}

#[test]
fn others_never_see_commands_wherever_an_item_keeps_them() {
    let click = || {
        let event = Compound::new()
            .with("action", "run_command")
            .with("command", "/say secret");
        Tag::compound(
            Compound::new()
                .with("text", "Run")
                .with("click_event", Tag::compound(event)),
        )
    };
    let item = |key: &str, value: Tag| {
        let saved = Compound::new()
            .with("id", "minecraft:written_book")
            .with("count", 1)
            .with(
                "components",
                Tag::compound(Compound::new().with(key, value)),
            );
        ItemStack::from_nbt(&saved).unwrap()
    };
    let data = Compound::new().with("Command", "say secret");
    // The last one has no protocol value and is only kept for saving.
    for (key, value) in [
        ("minecraft:custom_name", click()),
        ("minecraft:lore", Tag::List(vec![click()].into())),
        ("minecraft:custom_data", Tag::compound(data)),
        ("minecraft:not_a_component", click()),
    ] {
        let stack = item(key, value);
        let saved = |stack: &ItemStack| format!("{:?}", stack.to_nbt(|_| {}));
        assert!(saved(&stack).contains("secret"), "{key}");
        assert!(!saved(&stack.public()).contains("secret"), "{key}");
    }
}

#[test]
fn saved_blocking_rules_reach_the_client() {
    let rule = Compound::new()
        .with("type", "#minecraft:is_projectile")
        .with("base", 0.0f32)
        .with("factor", 0.5f32);
    for rules in [
        Compound::new(),
        Compound::new().with("damage_reductions", Tag::list(vec![])),
        Compound::new()
            .with("damage_reductions", Tag::list(vec![rule.into()]))
            .with("block_sound", "minecraft:item.shield.block")
            .with("block_delay_seconds", 0.25f32),
    ] {
        let saved = Compound::new()
            .with("id", "minecraft:stick")
            .with("count", 1)
            .with(
                "components",
                Compound::new().with("minecraft:blocks_attacks", rules),
            );
        let stack = ItemStack::from_nbt(&saved).unwrap();
        assert!(stack.patch().unwrap().kept().is_empty());
        assert_eq!(stack.to_nbt(|_| panic!()), Some(saved));
    }
}
