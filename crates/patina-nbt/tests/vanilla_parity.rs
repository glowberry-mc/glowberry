use std::mem::size_of;

use patina_nbt::{
    Accounter, Compound, Error, Limits, Tag, TagKind, mutf8, read_disk, read_disk_compound,
    read_disk_gzip, read_disk_slice, read_disk_with_accounter, read_disk_zlib, read_file,
    read_gzip_file, read_network, read_network_optional, read_network_optional_slice,
    read_network_slice, read_network_with_accounter, read_zlib_file, to_disk_bytes,
    to_network_bytes, write_disk, write_disk_gzip, write_disk_zlib, write_file, write_gzip_file,
    write_network_optional, write_zlib_file,
};

#[cfg(target_pointer_width = "64")]
#[test]
fn tag_layout_is_compact() {
    assert_eq!(size_of::<Tag>(), 24);
    assert_eq!(size_of::<Option<Tag>>(), 24);
}

fn assert_matches_java(tag: &Tag, expected_disk: &[u8], expected_net: &[u8], expected_usage: u64) {
    assert_eq!(to_disk_bytes("", tag).unwrap(), expected_disk);
    assert_eq!(to_network_bytes(tag).unwrap(), expected_net);

    let mut disk_acc = Accounter::new(Limits::unlimited());
    let (name, parsed_disk) = read_disk_with_accounter(expected_disk, &mut disk_acc).unwrap();
    assert_eq!(name, "");
    assert_eq!(&parsed_disk, tag);
    assert_eq!(disk_acc.used(), expected_usage);

    let mut net_acc = Accounter::new(Limits::unlimited());
    let parsed_net = read_network_with_accounter(expected_net, &mut net_acc).unwrap();
    assert_eq!(&parsed_net, tag);
    assert_eq!(net_acc.used(), expected_usage);
}

#[test]
fn byte_exact_against_java_26_3_nbt_io() {
    assert_matches_java(
        &Tag::compound(Compound::new().with("b", -42_i8)),
        &[0x0A, 0x00, 0x00, 0x01, 0x00, 0x01, 0x62, 0xD6, 0x00],
        &[0x0A, 0x01, 0x00, 0x01, 0x62, 0xD6, 0x00],
        123,
    );

    assert_matches_java(
        &Tag::compound(Compound::new().with("s", -12345_i16)),
        &[0x0A, 0x00, 0x00, 0x02, 0x00, 0x01, 0x73, 0xCF, 0xC7, 0x00],
        &[0x0A, 0x02, 0x00, 0x01, 0x73, 0xCF, 0xC7, 0x00],
        124,
    );

    assert_matches_java(
        &Tag::compound(Compound::new().with("i", 0x1234_5678_i32)),
        &[
            0x0A, 0x00, 0x00, 0x03, 0x00, 0x01, 0x69, 0x12, 0x34, 0x56, 0x78, 0x00,
        ],
        &[0x0A, 0x03, 0x00, 0x01, 0x69, 0x12, 0x34, 0x56, 0x78, 0x00],
        126,
    );

    assert_matches_java(
        &Tag::compound(Compound::new().with("l", -0x0102_0304_0506_0708_i64)),
        &[
            0x0A, 0x00, 0x00, 0x04, 0x00, 0x01, 0x6C, 0xFE, 0xFD, 0xFC, 0xFB, 0xFA, 0xF9, 0xF8,
            0xF8, 0x00,
        ],
        &[
            0x0A, 0x04, 0x00, 0x01, 0x6C, 0xFE, 0xFD, 0xFC, 0xFB, 0xFA, 0xF9, 0xF8, 0xF8, 0x00,
        ],
        130,
    );

    assert_matches_java(
        &Tag::compound(Compound::new().with("f", 3.25_f32)),
        &[
            0x0A, 0x00, 0x00, 0x05, 0x00, 0x01, 0x66, 0x40, 0x50, 0x00, 0x00, 0x00,
        ],
        &[0x0A, 0x05, 0x00, 0x01, 0x66, 0x40, 0x50, 0x00, 0x00, 0x00],
        126,
    );

    assert_matches_java(
        &Tag::compound(Compound::new().with("d", -123.456789_f64)),
        &[
            0x0A, 0x00, 0x00, 0x06, 0x00, 0x01, 0x64, 0xC0, 0x5E, 0xDD, 0x3C, 0x07, 0xEE, 0x0B,
            0x0B, 0x00,
        ],
        &[
            0x0A, 0x06, 0x00, 0x01, 0x64, 0xC0, 0x5E, 0xDD, 0x3C, 0x07, 0xEE, 0x0B, 0x0B, 0x00,
        ],
        130,
    );

    assert_matches_java(
        &Tag::compound(Compound::new().with("ba", vec![-128_i8, -1, 0, 1, 127])),
        &[
            0x0A, 0x00, 0x00, 0x07, 0x00, 0x02, 0x62, 0x61, 0x00, 0x00, 0x00, 0x05, 0x80, 0xFF,
            0x00, 0x01, 0x7F, 0x00,
        ],
        &[
            0x0A, 0x07, 0x00, 0x02, 0x62, 0x61, 0x00, 0x00, 0x00, 0x05, 0x80, 0xFF, 0x00, 0x01,
            0x7F, 0x00,
        ],
        145,
    );

    assert_matches_java(
        &Tag::compound(Compound::new().with("str", "\0é😀")),
        &[
            0x0A, 0x00, 0x00, 0x08, 0x00, 0x03, 0x73, 0x74, 0x72, 0x00, 0x0A, 0xC0, 0x80, 0xC3,
            0xA9, 0xED, 0xA0, 0xBD, 0xED, 0xB8, 0x80, 0x00,
        ],
        &[
            0x0A, 0x08, 0x00, 0x03, 0x73, 0x74, 0x72, 0x00, 0x0A, 0xC0, 0x80, 0xC3, 0xA9, 0xED,
            0xA0, 0xBD, 0xED, 0xB8, 0x80, 0x00,
        ],
        162,
    );

    assert_matches_java(
        &Tag::compound(Compound::new().with("el", Vec::<Tag>::new())),
        &[
            0x0A, 0x00, 0x00, 0x09, 0x00, 0x02, 0x65, 0x6C, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        ],
        &[
            0x0A, 0x09, 0x00, 0x02, 0x65, 0x6C, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        ],
        152,
    );

    assert_matches_java(
        &Tag::compound(Compound::new().with("il", vec![Tag::Int(10), Tag::Int(-20), Tag::Int(30)])),
        &[
            0x0A, 0x00, 0x00, 0x09, 0x00, 0x02, 0x69, 0x6C, 0x03, 0x00, 0x00, 0x00, 0x03, 0x00,
            0x00, 0x00, 0x0A, 0xFF, 0xFF, 0xFF, 0xEC, 0x00, 0x00, 0x00, 0x1E, 0x00,
        ],
        &[
            0x0A, 0x09, 0x00, 0x02, 0x69, 0x6C, 0x03, 0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00,
            0x0A, 0xFF, 0xFF, 0xFF, 0xEC, 0x00, 0x00, 0x00, 0x1E, 0x00,
        ],
        200,
    );

    // Heterogeneous list including a compound shaped like a wrapper (`{ "": 99 }`).
    assert_matches_java(
        &Tag::compound(Compound::new().with(
            "ml",
            vec![
                Tag::Int(7),
                Tag::string("hi"),
                Tag::compound(Compound::new().with("x", 1_i8)),
                Tag::compound(Compound::new().with("", 99_i32)),
            ],
        )),
        &[
            0x0A, 0x00, 0x00, 0x09, 0x00, 0x02, 0x6D, 0x6C, 0x0A, 0x00, 0x00, 0x00, 0x04, 0x03,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x07, 0x00, 0x08, 0x00, 0x00, 0x00, 0x02, 0x68, 0x69,
            0x00, 0x01, 0x00, 0x01, 0x78, 0x01, 0x00, 0x0A, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x63, 0x00, 0x00, 0x00,
        ],
        &[
            0x0A, 0x09, 0x00, 0x02, 0x6D, 0x6C, 0x0A, 0x00, 0x00, 0x00, 0x04, 0x03, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x07, 0x00, 0x08, 0x00, 0x00, 0x00, 0x02, 0x68, 0x69, 0x00, 0x01,
            0x00, 0x01, 0x78, 0x01, 0x00, 0x0A, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x63, 0x00, 0x00, 0x00,
        ],
        803,
    );

    assert_matches_java(
        &Tag::compound(Compound::new().with("nl", vec![Tag::list(vec![Tag::Short(5)])])),
        &[
            0x0A, 0x00, 0x00, 0x09, 0x00, 0x02, 0x6E, 0x6C, 0x09, 0x00, 0x00, 0x00, 0x01, 0x02,
            0x00, 0x00, 0x00, 0x01, 0x00, 0x05, 0x00,
        ],
        &[
            0x0A, 0x09, 0x00, 0x02, 0x6E, 0x6C, 0x09, 0x00, 0x00, 0x00, 0x01, 0x02, 0x00, 0x00,
            0x00, 0x01, 0x00, 0x05, 0x00,
        ],
        206,
    );

    assert_matches_java(
        &Tag::compound(Compound::new().with("ia", vec![i32::MIN, 0, i32::MAX])),
        &[
            0x0A, 0x00, 0x00, 0x0B, 0x00, 0x02, 0x69, 0x61, 0x00, 0x00, 0x00, 0x03, 0x80, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x7F, 0xFF, 0xFF, 0xFF, 0x00,
        ],
        &[
            0x0A, 0x0B, 0x00, 0x02, 0x69, 0x61, 0x00, 0x00, 0x00, 0x03, 0x80, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x7F, 0xFF, 0xFF, 0xFF, 0x00,
        ],
        152,
    );

    assert_matches_java(
        &Tag::compound(Compound::new().with("la", vec![i64::MIN, 0, i64::MAX])),
        &[
            0x0A, 0x00, 0x00, 0x0C, 0x00, 0x02, 0x6C, 0x61, 0x00, 0x00, 0x00, 0x03, 0x80, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x7F, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00,
        ],
        &[
            0x0A, 0x0C, 0x00, 0x02, 0x6C, 0x61, 0x00, 0x00, 0x00, 0x03, 0x80, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x7F, 0xFF,
            0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00,
        ],
        164,
    );

    assert_matches_java(
        &Tag::string("Hello, Patina!"),
        &[
            0x08, 0x00, 0x00, 0x00, 0x0E, 0x48, 0x65, 0x6C, 0x6C, 0x6F, 0x2C, 0x20, 0x50, 0x61,
            0x74, 0x69, 0x6E, 0x61, 0x21,
        ],
        &[
            0x08, 0x00, 0x0E, 0x48, 0x65, 0x6C, 0x6C, 0x6F, 0x2C, 0x20, 0x50, 0x61, 0x74, 0x69,
            0x6E, 0x61, 0x21,
        ],
        64,
    );
}

#[test]
fn multi_key_java_compound_parses_and_accounts_identically() {
    let java_disk: &[u8] = &[
        0x0A, 0x00, 0x00, 0x0C, 0x00, 0x05, 0x6C, 0x6F, 0x6E, 0x67, 0x73, 0x00, 0x00, 0x00, 0x02,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x64, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
        0x38, 0x0B, 0x00, 0x04, 0x69, 0x6E, 0x74, 0x73, 0x00, 0x00, 0x00, 0x02, 0xFF, 0xFF, 0xFF,
        0xFF, 0x00, 0x00, 0x00, 0x2A, 0x01, 0x00, 0x04, 0x62, 0x79, 0x74, 0x65, 0x01, 0x06, 0x00,
        0x06, 0x64, 0x6F, 0x75, 0x62, 0x6C, 0x65, 0x40, 0x19, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x07, 0x00, 0x05, 0x62, 0x79, 0x74, 0x65, 0x73, 0x00, 0x00, 0x00, 0x03, 0x01, 0x02, 0x03,
        0x02, 0x00, 0x05, 0x73, 0x68, 0x6F, 0x72, 0x74, 0x00, 0x02, 0x08, 0x00, 0x04, 0x74, 0x65,
        0x78, 0x74, 0x00, 0x0C, 0x61, 0xC0, 0x80, 0x62, 0xC3, 0xA9, 0xED, 0xA0, 0xBD, 0xED, 0xB8,
        0x80, 0x09, 0x00, 0x0A, 0x65, 0x6D, 0x70, 0x74, 0x79, 0x5F, 0x6C, 0x69, 0x73, 0x74, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x05, 0x00, 0x05, 0x66, 0x6C, 0x6F, 0x61, 0x74, 0x40, 0xB0, 0x00,
        0x00, 0x09, 0x00, 0x05, 0x69, 0x74, 0x65, 0x6D, 0x73, 0x0A, 0x00, 0x00, 0x00, 0x01, 0x08,
        0x00, 0x02, 0x69, 0x64, 0x00, 0x0F, 0x6D, 0x69, 0x6E, 0x65, 0x63, 0x72, 0x61, 0x66, 0x74,
        0x3A, 0x73, 0x74, 0x6F, 0x6E, 0x65, 0x00, 0x03, 0x00, 0x03, 0x69, 0x6E, 0x74, 0x00, 0x00,
        0x00, 0x03, 0x04, 0x00, 0x04, 0x6C, 0x6F, 0x6E, 0x67, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x04, 0x00,
    ];

    let expected = Tag::compound(
        Compound::new()
            .with("byte", 1_i8)
            .with("short", 2_i16)
            .with("int", 3_i32)
            .with("long", 4_i64)
            .with("float", 5.5_f32)
            .with("double", 6.25_f64)
            .with("bytes", vec![1_i8, 2, 3])
            .with("text", "a\0bé😀")
            .with("empty_list", Vec::<Tag>::new())
            .with(
                "items",
                vec![Tag::compound(Compound::new().with("id", "minecraft:stone"))],
            )
            .with("ints", vec![-1_i32, 42])
            .with("longs", vec![100_i64, -200]),
    );

    let mut acc = Accounter::new(Limits::unlimited());
    let (name, parsed) = read_disk_with_accounter(java_disk, &mut acc).unwrap();
    assert_eq!(name, "");
    assert_eq!(parsed, expected);
    assert_eq!(acc.used(), 1416);

    // Exact quota passes; one byte short fails.
    assert!(read_disk(java_disk, Limits::new(1416, 512)).is_ok());
    assert!(matches!(
        read_disk(java_disk, Limits::new(1415, 512)),
        Err(Error::QuotaExceeded { limit: 1415, .. })
    ));

    // Re-encoding round-trips back to the same logical compound.
    let reencoded = to_disk_bytes("root", &expected).unwrap();
    let (re_name, re_parsed) = read_disk(&reencoded[..], Limits::network()).unwrap();
    assert_eq!(re_name, "root");
    assert_eq!(re_parsed, expected);
}

#[test]
fn mutf8_edge_cases_and_boundaries() {
    // Empty string.
    let mut out = Vec::new();
    assert_eq!(mutf8::encode_into("", &mut out).unwrap(), 0);
    assert!(out.is_empty());
    assert_eq!(mutf8::decode(&out).unwrap(), (String::new(), 0));

    // NUL, 2 byte BMP, 3 byte BMP, supplementary emoji.
    out.clear();
    let sample = "\0é中\u{FFFF}😀";
    let len = mutf8::encode_into(sample, &mut out).unwrap();
    assert_eq!(usize::from(len), out.len());
    assert_eq!(
        out,
        [
            0xC0, 0x80, // \0
            0xC3, 0xA9, // é
            0xE4, 0xB8, 0xAD, // 中
            0xEF, 0xBF, 0xBF, // U+FFFF
            0xED, 0xA0, 0xBD, 0xED, 0xB8, 0x80, // 😀
        ]
    );
    // UTF-16 code unit count: 1 + 1 + 1 + 1 + 2 = 6.
    assert_eq!(mutf8::decode(&out).unwrap(), (sample.to_owned(), 6));

    // Raw 0x00 byte also decodes to NUL, matching Java's DataInputStream.readUTF.
    assert_eq!(mutf8::decode(&[0x00]).unwrap(), ("\0".to_owned(), 1));

    // Exact 65,535 byte ASCII boundary.
    let max_ascii = "a".repeat(65_535);
    let encoded = to_network_bytes(&Tag::string(max_ascii.as_str())).unwrap();
    assert_eq!(
        read_network(&encoded[..], Limits::network()).unwrap(),
        Tag::string(max_ascii.as_str())
    );
    let over_ascii = "a".repeat(65_536);
    assert!(matches!(
        to_network_bytes(&Tag::string(over_ascii.as_str())),
        Err(Error::StringTooLong(65_536))
    ));

    // Exact 65,535 byte multi-byte boundary with NULs (2 bytes each) and emoji (6 bytes each).
    let max_nuls = format!("{}a", "\0".repeat(32_767));
    assert_eq!(mutf8::encoded_len(&max_nuls), 65_535);
    let encoded = to_network_bytes(&Tag::string(max_nuls.as_str())).unwrap();
    assert_eq!(
        read_network(&encoded[..], Limits::network()).unwrap(),
        Tag::string(max_nuls.as_str())
    );
    let over_nuls = "\0".repeat(32_768);
    assert!(matches!(
        to_network_bytes(&Tag::string(over_nuls.as_str())),
        Err(Error::StringTooLong(65_536))
    ));

    let max_emoji = format!("{}abc", "😀".repeat(10_922));
    assert_eq!(mutf8::encoded_len(&max_emoji), 65_535);
    let encoded = to_network_bytes(&Tag::string(max_emoji.as_str())).unwrap();
    assert_eq!(
        read_network(&encoded[..], Limits::network()).unwrap(),
        Tag::string(max_emoji.as_str())
    );
    let over_emoji = format!("{}abcd", "😀".repeat(10_922));
    assert!(matches!(
        to_network_bytes(&Tag::string(over_emoji.as_str())),
        Err(Error::StringTooLong(65_536))
    ));

    // Lone surrogates and standard 4 byte UTF-8 are rejected.
    assert!(matches!(
        mutf8::decode(&[0xED, 0xA0, 0x80]), // lone high surrogate U+D800
        Err(Error::InvalidMutf8)
    ));
    assert!(matches!(
        mutf8::decode(&[0xED, 0xA0, 0x80, b'x']), // high surrogate + ASCII
        Err(Error::InvalidMutf8)
    ));
    assert!(matches!(
        mutf8::decode(&[0xED, 0xB0, 0x80]), // lone low surrogate U+DC00
        Err(Error::InvalidMutf8)
    ));
    assert!(matches!(
        mutf8::decode(&[0xF0, 0x9F, 0x98, 0x80]), // 4 byte UTF-8 emoji
        Err(Error::InvalidMutf8)
    ));
    assert!(matches!(
        mutf8::decode(&[0xC3]), // truncated 2 byte sequence
        Err(Error::InvalidMutf8)
    ));
}

#[test]
fn depth_limit_512_passes_and_513_fails() {
    fn nested_compounds(depth: usize, with_leaf: bool) -> Vec<u8> {
        // Build raw network NBT directly so we don't recurse deeply on drop either.
        let mut buf = Vec::new();
        buf.push(10); // root compound (depth 1)
        for _ in 1..depth {
            buf.push(10); // child compound
            buf.extend_from_slice(&1_u16.to_be_bytes());
            buf.push(b'a');
        }
        if with_leaf {
            buf.push(3); // TAG_Int "leaf" = 1
            buf.extend_from_slice(&4_u16.to_be_bytes());
            buf.extend_from_slice(b"leaf");
            buf.extend_from_slice(&1_i32.to_be_bytes());
        }
        buf.resize(buf.len() + depth, 0); // TAG_End
        buf
    }

    // 512 nested compounds with a leaf Int at depth 512 matches Java (PASS, usage = 58386).
    let bytes_512 = nested_compounds(512, true);
    let mut acc = Accounter::new(Limits::unlimited());
    let parsed = read_network_with_accounter(&bytes_512[..], &mut acc).unwrap();
    assert_eq!(acc.used(), 58_386);
    assert_eq!(acc.depth(), 0);
    assert_eq!(to_network_bytes(&parsed).unwrap(), bytes_512);
    drop(parsed);

    // 513 nested compounds fails with MaxDepthExceeded(512).
    let bytes_513 = nested_compounds(513, false);
    assert!(matches!(
        read_network(&bytes_513[..], Limits::unlimited()),
        Err(Error::MaxDepthExceeded(512))
    ));

    // Lists also enforce the exact same 512 / 513 depth boundary.
    fn nested_lists(depth: usize) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.push(9); // root list (depth 1)
        for _ in 1..depth {
            buf.push(9); // element type = List
            buf.extend_from_slice(&1_i32.to_be_bytes());
        }
        buf.push(0); // innermost empty list
        buf.extend_from_slice(&0_i32.to_be_bytes());
        buf
    }

    assert!(read_network(&nested_lists(512)[..], Limits::unlimited()).is_ok());
    assert!(matches!(
        read_network(&nested_lists(513)[..], Limits::unlimited()),
        Err(Error::MaxDepthExceeded(512))
    ));
}

#[test]
fn duplicate_keys_match_vanilla_accounting_and_large_compounds_stay_ordered() {
    // Hand-crafted compound with duplicate key "k": Java measured usage = 162.
    let dup_wire: &[u8] = &[
        10, // root compound (48)
        1, 0, 1, b'k', 1, // key (28+2) + byte (9) + entry (36) = 75
        1, 0, 1, b'k', 2, // key (28+2) + byte (9) + duplicate (0) = 39
        0,
    ];
    let mut acc = Accounter::new(Limits::network());
    let tag = read_network_with_accounter(dup_wire, &mut acc).unwrap();
    assert_eq!(acc.used(), 162);
    assert_eq!(tag.as_compound().unwrap().byte("k"), Some(2));
    assert_eq!(tag.as_compound().unwrap().len(), 1);

    // Exercise the >32 entry HashMap promotion path with duplicates.
    let mut wire = vec![10];
    for i in 0..40_u32 {
        let key = format!("k{i:02}");
        wire.push(3);
        wire.extend_from_slice(&(key.len() as u16).to_be_bytes());
        wire.extend_from_slice(key.as_bytes());
        wire.extend_from_slice(&(i as i32).to_be_bytes());
    }
    // Overwrite an early key after the HashMap promotion threshold.
    wire.push(3);
    wire.extend_from_slice(&3_u16.to_be_bytes());
    wire.extend_from_slice(b"k05");
    wire.extend_from_slice(&999_i32.to_be_bytes());
    wire.push(0);

    let mut acc = Accounter::new(Limits::network());
    let parsed = read_network_with_accounter(&wire[..], &mut acc).unwrap();
    let comp = parsed.as_compound().unwrap();
    assert_eq!(comp.len(), 40);
    assert_eq!(comp.int("k05"), Some(999));
    // Insertion order preserved.
    let keys: Vec<&str> = comp.iter().map(|(k, _)| k).collect();
    assert_eq!(keys[0], "k00");
    assert_eq!(keys[5], "k05");
    assert_eq!(keys[39], "k39");
    // Expected usage: 48 + 40*(28+6+12+36) + (28+6+12) = 48 + 3280 + 46 = 3374.
    assert_eq!(acc.used(), 3374);
}

#[test]
fn huge_claimed_lengths_fail_without_allocating() {
    let huge = i32::MAX.to_be_bytes();

    // List claiming 2^31 - 1 Byte elements.
    let list_header = [9, 1, huge[0], huge[1], huge[2], huge[3]];
    assert!(matches!(
        read_network(&list_header[..], Limits::network()),
        Err(Error::QuotaExceeded { .. })
    ));
    assert!(matches!(
        read_network(&list_header[..], Limits::unlimited()),
        Err(Error::UnexpectedEof)
    ));

    // ByteArray, IntArray and LongArray claiming 2^31 - 1 elements.
    for tag_id in [7_u8, 11, 12] {
        let header = [tag_id, huge[0], huge[1], huge[2], huge[3]];
        assert!(matches!(
            read_network(&header[..], Limits::network()),
            Err(Error::QuotaExceeded { .. })
        ));
        assert!(matches!(
            read_network(&header[..], Limits::unlimited()),
            Err(Error::UnexpectedEof)
        ));
    }

    // Negative lengths are rejected immediately.
    let neg = (-1_i32).to_be_bytes();
    for header in [
        vec![9, 1, neg[0], neg[1], neg[2], neg[3]],
        vec![7, neg[0], neg[1], neg[2], neg[3]],
        vec![11, neg[0], neg[1], neg[2], neg[3]],
        vec![12, neg[0], neg[1], neg[2], neg[3]],
    ] {
        assert!(matches!(
            read_network(&header[..], Limits::network()),
            Err(Error::NegativeLength(-1))
        ));
    }

    // List with TAG_End element type and non-zero count is rejected.
    let bad_list = [9, 0, 0, 0, 0, 1];
    assert!(matches!(
        read_network(&bad_list[..], Limits::network()),
        Err(Error::MissingListElementType(1))
    ));
}

#[test]
fn round_trips_disk_network_gzip_zlib_and_files() {
    let tag = Tag::compound(
        Compound::new()
            .with("DataVersion", 4784_i32)
            .with("LevelName", "Patina \0😀")
            .with("hardcore", true)
            .with("SkyLight", vec![-1_i8; 2048])
            .with("Heightmap", vec![0x0123_4567_89AB_CDEF_i64; 37])
            .with(
                "Sections",
                vec![
                    Tag::compound(Compound::new().with("Y", -4_i8)),
                    Tag::compound(Compound::new().with("Y", 0_i8)),
                ],
            ),
    );

    // Disk stream & slice.
    let mut disk_buf = Vec::new();
    write_disk(&mut disk_buf, "Level", &tag).unwrap();
    let mut slice = disk_buf.as_slice();
    let (name, parsed) = read_disk_slice(&mut slice, Limits::uncompressed()).unwrap();
    assert_eq!(name, "Level");
    assert_eq!(parsed, tag);
    assert!(slice.is_empty());

    let (name, compound) = read_disk_compound(&disk_buf[..], Limits::uncompressed()).unwrap();
    assert_eq!(name, "Level");
    assert_eq!(Tag::compound(compound), tag);

    // Non-compound root rejected by read_disk_compound.
    let bare_int = to_disk_bytes("", &Tag::Int(1)).unwrap();
    assert!(matches!(
        read_disk_compound(&bare_int[..], Limits::network()),
        Err(Error::RootNotCompound(TagKind::Int))
    ));

    // Network optional (None and Some) back-to-back in a single slice.
    let mut net_buf = Vec::new();
    write_network_optional(&mut net_buf, None).unwrap();
    write_network_optional(&mut net_buf, Some(&tag)).unwrap();
    net_buf.push(0xAA); // trailing sentinel byte
    let mut slice = net_buf.as_slice();
    assert_eq!(
        read_network_optional_slice(&mut slice, Limits::network()).unwrap(),
        None
    );
    assert_eq!(
        read_network_slice(&mut slice, Limits::network()).unwrap(),
        tag
    );
    assert_eq!(slice, &[0xAA]);
    assert!(matches!(
        read_network(&[0_u8][..], Limits::network()),
        Err(Error::UnexpectedEndTag)
    ));
    assert_eq!(
        read_network_optional(&[0_u8][..], Limits::network()).unwrap(),
        None
    );

    // Gzip stream round-trip.
    let mut gz = Vec::new();
    write_disk_gzip(&mut gz, "Data", &tag).unwrap();
    assert_eq!(&gz[..2], &[0x1F, 0x8B]); // gzip magic
    assert_eq!(
        read_disk_gzip(&gz[..], Limits::uncompressed()).unwrap(),
        ("Data".to_owned(), tag.clone())
    );

    // Zlib stream round-trip.
    let mut zl = Vec::new();
    write_disk_zlib(&mut zl, "", &tag).unwrap();
    assert_eq!(
        read_disk_zlib(&zl[..], Limits::uncompressed()).unwrap(),
        (String::new(), tag.clone())
    );

    // File helpers (plain, gzip, zlib).
    let dir = std::env::temp_dir().join(format!("patina-nbt-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let raw_path = dir.join("raw.nbt");
    let gz_path = dir.join("level.dat");
    let zl_path = dir.join("chunk.zlib");

    write_file(&raw_path, "raw", &tag).unwrap();
    write_gzip_file(&gz_path, "", &tag).unwrap();
    write_zlib_file(&zl_path, "chunk", &tag).unwrap();

    assert_eq!(
        read_file(&raw_path, Limits::uncompressed()).unwrap(),
        ("raw".to_owned(), tag.clone())
    );
    assert_eq!(
        read_gzip_file(&gz_path, Limits::uncompressed()).unwrap(),
        (String::new(), tag.clone())
    );
    assert_eq!(
        read_zlib_file(&zl_path, Limits::uncompressed()).unwrap(),
        ("chunk".to_owned(), tag)
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn typed_compound_accessors() {
    let compound = Compound::new()
        .with("flag", true)
        .with("byte", -7_i8)
        .with("short", 300_i16)
        .with("int", 42_i32)
        .with("long", 99_i64)
        .with("float", 1.5_f32)
        .with("double", 2.25_f64)
        .with("str", "stone")
        .with("ba", vec![1_i8, 2])
        .with("ia", vec![3_i32, 4])
        .with("la", vec![5_i64, 6])
        .with("sub", Compound::new().with("k", 1_i32))
        .with(
            "compounds",
            vec![
                Tag::compound(Compound::new().with("n", "a")),
                Tag::compound(Compound::new().with("n", "b")),
            ],
        )
        .with("strings", vec![Tag::string("x"), Tag::string("y")])
        .with("ints", vec![Tag::Int(1), Tag::Int(2)])
        .with("floats", vec![Tag::Float(1.0), Tag::Float(2.0)])
        .with("doubles", vec![Tag::Double(3.0), Tag::Double(4.0)])
        .with("mixed", vec![Tag::Int(1), Tag::string("two")]);

    assert_eq!(compound.bool("flag"), Some(true));
    assert_eq!(compound.byte("byte"), Some(-7));
    assert_eq!(compound.short("short"), Some(300));
    assert_eq!(compound.int("int"), Some(42));
    assert_eq!(compound.long("long"), Some(99));
    assert_eq!(compound.float("float"), Some(1.5));
    assert_eq!(compound.double("double"), Some(2.25));
    assert_eq!(compound.str("str"), Some("stone"));
    assert_eq!(compound.byte_array("ba"), Some(&[1_i8, 2][..]));
    assert_eq!(compound.int_array("ia"), Some(&[3_i32, 4][..]));
    assert_eq!(compound.long_array("la"), Some(&[5_i64, 6][..]));
    assert_eq!(compound.compound("sub").and_then(|c| c.int("k")), Some(1));

    let names: Vec<&str> = compound
        .compound_list("compounds")
        .unwrap()
        .map(|c| c.str("n").unwrap())
        .collect();
    assert_eq!(names, vec!["a", "b"]);
    assert_eq!(
        compound.string_list("strings").unwrap().collect::<Vec<_>>(),
        vec!["x", "y"]
    );
    assert_eq!(
        compound.int_list("ints").unwrap().collect::<Vec<_>>(),
        vec![1, 2]
    );
    assert_eq!(
        compound.float_list("floats").unwrap().collect::<Vec<_>>(),
        vec![1.0, 2.0]
    );
    assert_eq!(
        compound.double_list("doubles").unwrap().collect::<Vec<_>>(),
        vec![3.0, 4.0]
    );

    // Wrong types and mixed lists return None without panicking.
    assert_eq!(compound.int("str"), None);
    assert_eq!(compound.str("missing"), None);
    assert!(compound.compound_list("mixed").is_none());
    assert!(compound.int_list("mixed").is_none());
}
