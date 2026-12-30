//! NBT re-export from [`glowberry_nbt`].

pub use glowberry_nbt::*;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Text;

    #[test]
    fn writes_nameless_compound() {
        let tag = Tag::compound(Compound::new().with("text", "hi"));
        let mut buf = Vec::new();
        tag.write_network(&mut buf);
        assert_eq!(
            buf,
            [10, 8, 0, 4, b't', b'e', b'x', b't', 0, 2, b'h', b'i', 0]
        );
    }

    #[test]
    fn text_component_network_bytes_unchanged() {
        let mut buf = Vec::new();
        Text::plain("hi").to_nbt().write_network(&mut buf);
        assert_eq!(buf, [8, 0, 2, b'h', b'i']);

        buf.clear();
        Text::plain("hi")
            .color("yellow")
            .append(Text::plain("!"))
            .to_nbt()
            .write_network(&mut buf);
        let decoded = read_network(&buf[..], Limits::network()).unwrap();
        let root = decoded.as_compound().unwrap();
        assert_eq!(root.str("text"), Some("hi"));
        assert_eq!(root.str("color"), Some("yellow"));
        let extra: Vec<&str> = root
            .compound_list("extra")
            .unwrap()
            .map(|c| c.str("text").unwrap())
            .collect();
        assert_eq!(extra, vec!["!"]);
    }

    #[test]
    fn synced_registry_nbt_round_trips_byte_for_byte() {
        for registry in glowberry_data::SyncedRegistry::all() {
            let nbt = registry.nbt_section();
            for i in 0..registry.entries.len() {
                let raw = nbt.entry(i);
                let mut slice = raw;
                let parsed = read_network_slice(&mut slice, Limits::network())
                    .unwrap_or_else(|e| panic!("{}/{}: {e}", registry.name, registry.entries[i]));
                assert!(
                    slice.is_empty(),
                    "{}/{}",
                    registry.name,
                    registry.entries[i]
                );
                let reencoded = to_network_bytes(&parsed).unwrap();
                assert_eq!(
                    reencoded, raw,
                    "round-trip mismatch for {}/{}",
                    registry.name, registry.entries[i]
                );
            }
        }
    }
}
