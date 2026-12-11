use std::mem::size_of;

use glowberry_nbt::{
    Accounter, Compound, Error, Limits, Tag, TagKind, mutf8, read_disk, read_disk_compound,
    read_disk_compound_slice, read_disk_gzip, read_disk_optional, read_disk_optional_slice,
    read_disk_slice, read_disk_with_accounter, read_disk_zlib, read_file, read_gzip_file,
    read_network, read_network_optional, read_network_optional_slice, read_network_slice,
    read_network_with_accounter, read_zlib_file, to_disk_bytes, to_network_bytes, write_disk,
    write_disk_gzip, write_disk_zlib, write_file, write_gzip_file, write_network_optional,
    write_zlib_file,
};

#[cfg(target_pointer_width = "64")]
#[test]
fn tag_layout_is_compact() {
    assert_eq!(size_of::<Tag>(), 24);
    assert_eq!(size_of::<Option<Tag>>(), 24);
}

/// Checks our encoder, decoder and byte accounter against exact bytes and
/// byte usage recorded from Minecraft 26.3.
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
    // Disk and network vectors with byte usage measured in vanilla 26.3.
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
    // Vanilla writes compound keys in hash map order.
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

    // Lone surrogates decode lossily to U+FFFD while preserving Java's UTF-16
    // code unit count used for the byte quota.
    assert_eq!(
        mutf8::decode(&[0xED, 0xA0, 0x80]).unwrap(), // lone high surrogate U+D800
        ("\u{FFFD}".to_owned(), 1)
    );
    assert_eq!(
        mutf8::decode(&[0xED, 0xA0, 0x80, b'x']).unwrap(), // high surrogate + ASCII
        ("\u{FFFD}x".to_owned(), 2)
    );
    assert_eq!(
        mutf8::decode(&[0xED, 0xA0, 0x80, 0xED, 0xA0, 0xBD, 0xED, 0xB8, 0x80]).unwrap(),
        ("\u{FFFD}😀".to_owned(), 3)
    );
    assert_eq!(
        mutf8::decode(&[0xED, 0xB0, 0x80]).unwrap(), // lone low surrogate U+DC00
        ("\u{FFFD}".to_owned(), 1)
    );

    // Overlong 2 and 3 byte sequences match Java's DataInputStream.readUTF.
    assert_eq!(mutf8::decode(&[0xC0, 0x80]).unwrap(), ("\0".to_owned(), 1));
    assert_eq!(
        mutf8::decode(&[0xC0, 0x81]).unwrap(),
        ("\u{0001}".to_owned(), 1)
    );
    assert_eq!(
        mutf8::decode(&[0xE0, 0x80, 0x80]).unwrap(),
        ("\0".to_owned(), 1)
    );

    // Standard 4 byte UTF-8, bare/bad continuation bytes and truncated sequences fail.
    for bad in [
        &[0xF0, 0x9F, 0x98, 0x80][..], // 4 byte UTF-8 emoji
        &[0x80][..],                   // bare continuation byte
        &[0xC3, 0x20][..],             // bad 2 byte continuation
        &[0xE4, 0x20, 0x80][..],       // bad 3 byte continuation (first)
        &[0xE4, 0x80, 0x20][..],       // bad 3 byte continuation (second)
        &[0xC3][..],                   // truncated 2 byte sequence
        &[0xE4, 0x80][..],             // truncated 3 byte sequence
    ] {
        assert!(matches!(mutf8::decode(bad), Err(Error::InvalidMutf8)));
    }

    // Lone surrogates also load cleanly through disk and network NBT readers
    // with the exact byte usage seen in vanilla (36 + 2 * utf16_len).
    let lone_surrogate_net: &[u8] = &[0x08, 0x00, 0x04, 0xED, 0xA0, 0x80, b'x'];
    let mut acc = Accounter::new(Limits::network());
    let decoded = read_network_with_accounter(lone_surrogate_net, &mut acc).unwrap();
    assert_eq!(decoded, Tag::string("\u{FFFD}x"));
    assert_eq!(acc.used(), 40);

    let lone_surrogate_disk: &[u8] = &[0x08, 0x00, 0x00, 0x00, 0x03, 0xED, 0xB0, 0x80];
    let mut acc = Accounter::new(Limits::unlimited());
    let (name, decoded) = read_disk_with_accounter(lone_surrogate_disk, &mut acc).unwrap();
    assert_eq!(name, "");
    assert_eq!(decoded, Tag::string("\u{FFFD}"));
    assert_eq!(acc.used(), 38);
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
    let (name, parsed) = read_disk_slice(&mut slice, Limits::unlimited()).unwrap();
    assert_eq!(name, "Level");
    assert_eq!(parsed, tag);
    assert!(slice.is_empty());

    let compound = read_disk_compound(&disk_buf[..], Limits::unlimited()).unwrap();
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
        read_disk_gzip(&gz[..], Limits::level_data()).unwrap(),
        ("Data".to_owned(), tag.clone())
    );

    // Zlib stream round-trip.
    let mut zl = Vec::new();
    write_disk_zlib(&mut zl, "", &tag).unwrap();
    assert_eq!(
        read_disk_zlib(&zl[..], Limits::unlimited()).unwrap(),
        (String::new(), tag.clone())
    );

    // File helpers (plain, gzip, zlib).
    let dir = std::env::temp_dir().join(format!("glowberry-nbt-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let raw_path = dir.join("raw.nbt");
    let gz_path = dir.join("level.dat");
    let zl_path = dir.join("chunk.zlib");

    write_file(&raw_path, "raw", &tag).unwrap();
    write_gzip_file(&gz_path, "", &tag).unwrap();
    write_zlib_file(&zl_path, "chunk", &tag).unwrap();

    assert_eq!(
        read_file(&raw_path, Limits::unlimited()).unwrap(),
        ("raw".to_owned(), tag.clone())
    );
    assert_eq!(
        read_gzip_file(&gz_path, Limits::level_data()).unwrap(),
        (String::new(), tag.clone())
    );
    assert_eq!(
        read_zlib_file(&zl_path, Limits::unlimited()).unwrap(),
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

#[test]
fn infallible_network_write_never_panics_on_oversized_strings() {
    // 32,767 three-byte BMP chars pass a UTF-16 length check (like ChatCommand)
    // yet encode to 98,301 MUTF-8 bytes, exceeding the 65,535 byte NBT limit.
    let huge_cjk = "中".repeat(32_767);
    assert_eq!(mutf8::encoded_len(&huge_cjk), 98_301);

    let tag = Tag::compound(
        Compound::new()
            .with("text", huge_cjk.as_str())
            .with(huge_cjk.as_str(), 7_i32),
    );

    // Strict fallible APIs still report StringTooLong.
    assert!(matches!(
        to_network_bytes(&tag),
        Err(Error::StringTooLong(98_301))
    ));
    let mut strict_buf = Vec::new();
    assert!(matches!(
        tag.try_write_network(&mut strict_buf),
        Err(Error::StringTooLong(98_301))
    ));

    // Infallible Tag::write_network never panics and produces valid NBT using
    // empty-string fallback for oversized strings.
    let mut wire = Vec::new();
    tag.write_network(&mut wire);
    let parsed = read_network(&wire[..], Limits::network()).unwrap();
    let expected = Tag::compound(Compound::new().with("text", "").with("", 7_i32));
    assert_eq!(parsed, expected);
}

#[test]
fn disk_string_fallback_and_atomic_file_writers() {
    // Exact disk bytes captured from vanilla 26.3
    // for a compound with an oversized key ("a" * 65536 -> 7i) and value ("v" -> "a" * 65536).
    let over = "a".repeat(65_536);
    let big = Tag::compound(
        Compound::new()
            .with(over.as_str(), 7_i32)
            .with("v", over.as_str()),
    );
    let expected_java: &[u8] = &[
        0x0A, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x07, 0x08, 0x00, 0x01, 0x76, 0x00,
        0x00, 0x00,
    ];
    assert_eq!(to_disk_bytes("", &big).unwrap(), expected_java);

    // File writers overwrite atomically, leave no temp files behind, and
    // succeed with oversized strings via the same disk fallback.
    let dir = std::env::temp_dir().join(format!("glowberry-nbt-atomic-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let raw_path = dir.join("raw.nbt");
    let gz_path = dir.join("level.dat");
    let zl_path = dir.join("chunk.zlib");

    for path in [&raw_path, &gz_path, &zl_path] {
        std::fs::write(path, b"previous-contents").unwrap();
    }

    write_file(&raw_path, "", &big).unwrap();
    write_gzip_file(&gz_path, "", &big).unwrap();
    write_zlib_file(&zl_path, "", &big).unwrap();

    assert_eq!(std::fs::read(&raw_path).unwrap(), expected_java);
    let expected_loaded = Tag::compound(Compound::new().with("", 7_i32).with("v", ""));
    assert_eq!(
        read_gzip_file(&gz_path, Limits::level_data()).unwrap(),
        (String::new(), expected_loaded.clone())
    );
    assert_eq!(
        read_zlib_file(&zl_path, Limits::unlimited()).unwrap(),
        (String::new(), expected_loaded)
    );
    // Only the three target files exist (no stray temporary files).
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 3);

    // Writing to a directory fails cleanly without leaving temporary files.
    let subdir = dir.join("dir_target");
    std::fs::create_dir(&subdir).unwrap();
    assert!(matches!(write_file(&subdir, "", &big), Err(Error::Io(_))));
    assert!(matches!(
        write_gzip_file(&subdir, "", &big),
        Err(Error::Io(_))
    ));
    assert!(matches!(
        write_zlib_file(&subdir, "", &big),
        Err(Error::Io(_))
    ));
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 4);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn truncated_nested_lists_fail_without_over_reserving() {
    // 256 nested lists each claiming 4,096 list elements, immediately truncated.
    let mut truncated = vec![9_u8];
    for _ in 0..256 {
        truncated.push(9);
        truncated.extend_from_slice(&4096_i32.to_be_bytes());
    }
    let mut slice = truncated.as_slice();
    assert!(matches!(
        read_network_slice(&mut slice, Limits::unlimited()),
        Err(Error::UnexpectedEof)
    ));
    assert!(matches!(
        read_network(&truncated[..], Limits::network()),
        Err(Error::QuotaExceeded { .. })
    ));
}

#[test]
fn large_compound_equality_is_order_independent_and_handles_deep_trees() {
    let mut a = Compound::new();
    let mut b = Compound::new();
    for i in 0..2_000_i32 {
        a.insert(format!("k{i:04}"), i);
    }
    for i in (0..2_000_i32).rev() {
        b.insert(format!("k{i:04}"), i);
    }
    assert_eq!(a, b);

    // Shared prefix followed by reordered tail.
    let mut c = Compound::new();
    for i in 0..500_i32 {
        c.insert(format!("k{i:04}"), i);
    }
    for i in (500..2_000_i32).rev() {
        c.insert(format!("k{i:04}"), i);
    }
    assert_eq!(a, c);

    // Single differing value in a large reordered compound.
    b.insert("k1234", -1_i32);
    assert_ne!(a, b);

    // Deeply nested compound equality (512 deep).
    let mut deep_a = Tag::Int(42);
    let mut deep_b = Tag::Int(42);
    for _ in 0..512 {
        deep_a = Tag::compound(Compound::new().with("n", deep_a));
        deep_b = Tag::compound(Compound::new().with("n", deep_b));
    }
    assert_eq!(deep_a, deep_b);
}

#[test]
fn disk_root_name_skipping_and_standalone_end_root() {
    // Malformed MUTF-8 bytes [FF, FE, F0] in the ignored root name:
    // Vanilla 26.3 skips them and parses `{x: 5b}`.
    let bad_root: &[u8] = &[
        10, 0, 3, 0xFF, 0xFE, 0xF0, // TAG_Compound + 3 invalid root name bytes
        1, 0, 1, b'x', 5, // TAG_Byte "x" = 5
        0, // TAG_End
    ];
    let expected = Compound::new().with("x", 5_i8);
    assert_eq!(
        read_disk_compound(bad_root, Limits::unlimited()).unwrap(),
        expected
    );
    let mut slice = bad_root;
    assert_eq!(
        read_disk_compound_slice(&mut slice, Limits::unlimited()).unwrap(),
        expected
    );
    assert!(slice.is_empty());

    // A standalone TAG_End is absent for an optional read. Required reads reject it.
    assert_eq!(
        read_disk_optional(&[0_u8][..], Limits::unlimited()).unwrap(),
        None
    );
    let mut end_slice: &[u8] = &[0_u8, 0xBB];
    assert_eq!(
        read_disk_optional_slice(&mut end_slice, Limits::unlimited()).unwrap(),
        None
    );
    assert_eq!(end_slice, &[0xBB]);
    assert!(matches!(
        read_disk(&[0_u8][..], Limits::unlimited()),
        Err(Error::UnexpectedEndTag)
    ));
    assert!(matches!(
        read_disk_compound(&[0_u8][..], Limits::unlimited()),
        Err(Error::UnexpectedEndTag)
    ));
}

#[test]
fn numeric_accessors_match_vanilla_26_3_coercions() {
    // Expected numeric conversions captured directly from vanilla 26.3.
    type Case = (Tag, i8, i16, i32, i64, f32, f64, bool);
    let cases: Vec<Case> = vec![
        (Tag::Byte(-1), -1, -1, -1, -1, -1.0, -1.0, true),
        (Tag::Short(300), 44, 300, 300, 300, 300.0, 300.0, true),
        (Tag::Int(1), 1, 1, 1, 1, 1.0, 1.0, true),
        (Tag::Int(256), 0, 256, 256, 256, 256.0, 256.0, false),
        (
            Tag::Int(70_000),
            112,
            4464,
            70_000,
            70_000,
            70_000.0,
            70_000.0,
            true,
        ),
        (
            Tag::Long(0x1_0001_0100),
            0,
            256,
            65_792,
            0x1_0001_0100,
            4_295_033_088_i64 as f32,
            4_295_033_088.0,
            false,
        ),
        // Floats truncate toward zero (-1.5 -> -1, -0.5 -> 0),
        // while int/short/byte floor (-1.5 -> -2, -0.5 -> -1).
        (Tag::Float(-1.5), -2, -2, -2, -1, -1.5, -1.5, true),
        (Tag::Float(0.5), 0, 0, 0, 0, 0.5, 0.5, false),
        (Tag::Float(-0.5), -1, -1, -1, 0, -0.5, -0.5, true),
        (
            Tag::Float(1e20_f32),
            -1,
            -1,
            i32::MAX,
            i64::MAX,
            1e20_f32,
            f64::from(1e20_f32),
            true,
        ),
        // Doubles round down (-1.5 -> -2).
        (Tag::Double(-1.5), -2, -2, -2, -2, -1.5, -1.5, true),
        (
            Tag::Double(1e30),
            -1,
            -1,
            i32::MAX,
            i64::MAX,
            1e30_f64 as f32,
            1e30,
            true,
        ),
        (
            Tag::Double(-1e30),
            0,
            0,
            i32::MIN,
            i64::MIN,
            (-1e30_f64) as f32,
            -1e30,
            false,
        ),
    ];

    for (tag, b, s, i, l, f, d, flag) in cases {
        assert_eq!(tag.as_byte(), Some(b), "as_byte for {tag:?}");
        assert_eq!(tag.as_short(), Some(s), "as_short for {tag:?}");
        assert_eq!(tag.as_int(), Some(i), "as_int for {tag:?}");
        assert_eq!(tag.as_long(), Some(l), "as_long for {tag:?}");
        assert_eq!(tag.as_float(), Some(f), "as_float for {tag:?}");
        assert_eq!(tag.as_double(), Some(d), "as_double for {tag:?}");
        assert_eq!(tag.as_bool(), Some(flag), "as_bool for {tag:?}");

        let comp = Compound::new().with("n", tag);
        assert_eq!(comp.byte("n"), Some(b));
        assert_eq!(comp.short("n"), Some(s));
        assert_eq!(comp.int("n"), Some(i));
        assert_eq!(comp.long("n"), Some(l));
        assert_eq!(comp.float("n"), Some(f));
        assert_eq!(comp.double("n"), Some(d));
        assert_eq!(comp.bool("n"), Some(flag));
    }

    // NaN numeric coercions.
    for nan_tag in [Tag::Float(f32::NAN), Tag::Double(f64::NAN)] {
        assert_eq!(nan_tag.as_byte(), Some(0));
        assert_eq!(nan_tag.as_short(), Some(0));
        assert_eq!(nan_tag.as_int(), Some(0));
        assert_eq!(nan_tag.as_long(), Some(0));
        assert_eq!(nan_tag.as_bool(), Some(false));
        assert!(nan_tag.as_float().unwrap().is_nan());
        assert!(nan_tag.as_double().unwrap().is_nan());
    }

    // Non-numeric tags still return None for every numeric accessor.
    for non_num in [
        Tag::string("1"),
        Tag::byte_array(vec![1]),
        Tag::int_array(vec![1]),
        Tag::long_array(vec![1]),
        Tag::list(vec![Tag::Int(1)]),
        Tag::compound(Compound::new()),
    ] {
        assert_eq!(non_num.as_byte(), None);
        assert_eq!(non_num.as_bool(), None);
        assert_eq!(non_num.as_short(), None);
        assert_eq!(non_num.as_int(), None);
        assert_eq!(non_num.as_long(), None);
        assert_eq!(non_num.as_float(), None);
        assert_eq!(non_num.as_double(), None);
    }
}

#[test]
fn float_and_double_parity_with_vanilla_26_3() {
    // Loading -0.0 normalises to +0.0.
    let neg_zero_f: &[u8] = &[0x05, 0x80, 0x00, 0x00, 0x00];
    let loaded_f = read_network(neg_zero_f, Limits::network()).unwrap();
    assert_eq!(loaded_f.as_float().unwrap().to_bits(), 0x0000_0000);
    assert_eq!(loaded_f, Tag::Float(0.0));

    let neg_zero_d: &[u8] = &[0x06, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00];
    let loaded_d = read_network(neg_zero_d, Limits::network()).unwrap();
    assert_eq!(
        loaded_d.as_double().unwrap().to_bits(),
        0x0000_0000_0000_0000
    );
    assert_eq!(loaded_d, Tag::Double(0.0));

    // Writing any NaN emits Java's canonical quiet NaN bits.
    let weird_nan_f = f32::from_bits(0xFFC0_1234);
    assert_eq!(
        to_network_bytes(&Tag::Float(weird_nan_f)).unwrap(),
        &[0x05, 0x7F, 0xC0, 0x00, 0x00]
    );
    let weird_nan_d = f64::from_bits(0xFFF8_0000_1234_5678);
    assert_eq!(
        to_network_bytes(&Tag::Double(weird_nan_d)).unwrap(),
        &[0x06, 0x7F, 0xF8, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]
    );

    // Record equality: any two NaNs are equal, while -0.0 and +0.0 are distinct.
    assert_eq!(Tag::Float(weird_nan_f), Tag::Float(f32::NAN));
    assert_eq!(Tag::Double(weird_nan_d), Tag::Double(f64::NAN));
    assert_ne!(Tag::Float(-0.0), Tag::Float(0.0));
    assert_ne!(Tag::Double(-0.0), Tag::Double(0.0));
    assert_eq!(
        Compound::new()
            .with("f", weird_nan_f)
            .with("d", weird_nan_d),
        Compound::new().with("f", f32::NAN).with("d", f64::NAN)
    );
}

#[test]
fn empty_list_with_unknown_element_type_matches_vanilla() {
    // Java 26.3 accepts [9, 99, 0, 0, 0, 0], charges 36 bytes, and re-encodes
    // with TAG_End (0) as the element type.
    let wire: &[u8] = &[0x09, 99, 0x00, 0x00, 0x00, 0x00];
    let mut acc = Accounter::new(Limits::network());
    let parsed = read_network_with_accounter(wire, &mut acc).unwrap();
    assert_eq!(parsed, Tag::list(Vec::new()));
    assert_eq!(acc.used(), 36);
    assert_eq!(
        to_network_bytes(&parsed).unwrap(),
        &[0x09, 0x00, 0x00, 0x00, 0x00, 0x00]
    );

    // Non-empty list with unknown element type still fails.
    let bad: &[u8] = &[0x09, 99, 0x00, 0x00, 0x00, 0x01];
    assert!(matches!(
        read_network(bad, Limits::network()),
        Err(Error::UnknownTagType(99))
    ));
}

#[test]
fn quota_presets_match_vanilla_26_3() {
    assert_eq!(Limits::network(), Limits::new(2 * 1024 * 1024, 512));
    assert_eq!(Limits::level_data(), Limits::new(100 * 1024 * 1024, 512));
    assert_eq!(Limits::unlimited(), Limits::new(u64::MAX, 512));
}
