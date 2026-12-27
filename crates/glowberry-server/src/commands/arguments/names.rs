//! JDK character names for SNBT. Only inflate the page containing the name.
//! The index and compressed pages stay in the executable's read-only data.

use std::io::Read;

include!(concat!(env!("OUT_DIR"), "/names.rs"));
const NAMES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/names.z"));

pub(super) fn lookup(name: &str) -> Option<char> {
    let name = name.trim().to_ascii_uppercase();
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
    let (_, start, end) = PAGES[page.checked_sub(1)?];
    let mut text = String::new();
    flate2::read::ZlibDecoder::new(&NAMES[start..end])
        .read_to_string(&mut text)
        .ok()?;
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
    assert_eq!(lookup("CJK UNIFIED IDEOGRAPHS 41"), None);
    assert_eq!(lookup("not a name"), None);
}
