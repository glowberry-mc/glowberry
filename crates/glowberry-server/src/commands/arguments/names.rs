//! JDK character names for SNBT. Only inflate the page containing the name.
//! The index and compressed pages stay in the executable's read-only data.

use std::{
    collections::{BTreeMap, btree_map::Entry},
    io::Read,
};

include!(concat!(env!("OUT_DIR"), "/names.rs"));
const NAMES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/names.z"));

// Each page is inflated at most once per cursor, even for alternating names.
pub(super) type Pages = BTreeMap<usize, String>;

pub(super) fn lookup(cache: &mut Option<Box<Pages>>, name: &str) -> Option<char> {
    let name = name.trim_matches(|ch| ch <= ' ');
    // The longest JDK 25 name is 88 characters. Uppercasing can expand a name.
    if name.chars().nth(88).is_some() {
        return None;
    }
    let name = name.to_uppercase();
    if let Some((prefix, hex)) = name.rsplit_once(' ')
        && !hex.starts_with(['0', '+'])
        && let Ok(code) = u32::from_str_radix(hex, 16)
        && RANGES
            .iter()
            .any(|&(lo, hi, stem)| stem == prefix && (lo..=hi).contains(&code))
    {
        return char::from_u32(code);
    }
    let page = PAGES.partition_point(|&(first, ..)| first <= name.as_str());
    let page = page.checked_sub(1)?;
    let text = match cache.get_or_insert_default().entry(page) {
        Entry::Occupied(entry) => entry.into_mut(),
        Entry::Vacant(entry) => {
            let (_, start, end) = PAGES[page];
            let mut text = String::new();
            flate2::read::ZlibDecoder::new(&NAMES[start..end])
                .read_to_string(&mut text)
                .ok()?;
            entry.insert(text)
        }
    };
    text.lines().find_map(|line| {
        let (key, code) = line.split_once('\t')?;
        if key != name {
            return None;
        }
        char::from_u32(u32::from_str_radix(code, 16).ok()?)
    })
}

#[test]
fn named_characters_in_snbt() {
    let mut reader = super::Cursor::new(
        r#""\N{Snowman}\N{GRINNING FACE}\N{CJK UNIFIED IDEOGRAPHS 4E00}""#,
        0,
    );
    assert_eq!(reader.snbt_string().as_deref().ok(), Some("☃😀一"));
    let mut cache = None;
    assert_eq!(lookup(&mut cache, &"a".repeat(32_768)), None);
    assert!(cache.is_none());
    for _ in 0..3 {
        assert_eq!(lookup(&mut cache, "\x01snowman\t"), Some('☃'));
        assert_eq!(lookup(&mut cache, "latın small letter a"), Some('a'));
    }
    assert_eq!(cache.as_ref().unwrap().len(), 2);
    assert_eq!(lookup(&mut cache, "\u{a0}snowman"), None);
    assert_eq!(lookup(&mut cache, "CJK UNIFIED IDEOGRAPHS 41"), None);
    assert_eq!(lookup(&mut cache, "not a name"), None);
}
