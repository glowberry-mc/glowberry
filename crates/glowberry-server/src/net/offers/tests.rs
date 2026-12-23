use glowberry_protocol::Reader;

use super::*;

fn settings(url: &str) -> PackSettings {
    PackSettings {
        url: url.into(),
        ..Config::default().resource_pack
    }
}

/// The id, address, hash, `required` and what follows of a pack offer.
fn read(pack: &Pack) -> (Uuid, String, String, bool, Vec<u8>) {
    let mut r = Reader::new(&pack.packet);
    r.varint().unwrap();
    (
        r.uuid().unwrap(),
        r.string(32_767).unwrap().to_owned(),
        r.string(40).unwrap().to_owned(),
        r.bool().unwrap(),
        r.bytes(r.remaining()).unwrap().to_vec(),
    )
}

#[test]
fn nothing_set_offers_nothing() {
    // The folder isn't even looked at.
    let offers = Offers::load(&Config::default(), Path::new("/nonexistent")).unwrap();
    assert!(offers.is_none());
}

#[test]
fn pack_settings_the_packet_cannot_hold_never_reach_it() {
    let hash = "0123456789abcdef0123456789ABCDEF01234567";
    let sent = pack(&PackSettings {
        id: "1-2-3-4-5".into(),
        sha1: hash.into(),
        prompt: "\"hello\"".into(),
        required: true,
        ..settings("not a url")
    });
    // Vanilla's bytes for a plain prompt: a flag, then a bare string.
    assert_eq!(
        read(&sent.unwrap()),
        (
            Uuid::from_u128(0x00000001_0002_0003_0004_000000000005),
            "not a url".into(),
            hash.into(),
            true,
            b"\x01\x08\x00\x05hello".to_vec()
        )
    );

    let (id, _, sent, _, prompt) = read(
        &pack(&PackSettings {
            sha1: "0".repeat(41),
            prompt: "{oops".into(),
            ..settings("http://a/b")
        })
        .unwrap(),
    );
    // Java's `UUID.nameUUIDFromBytes` of the address.
    assert_eq!(id.get_version_num(), 3);
    assert_eq!((sent.as_str(), &prompt[..]), ("", &[0][..]));

    assert!(pack(&settings("")).is_none());
    assert!(pack(&settings(&"a".repeat(MAX_STRING + 1))).is_none());
    let unusable = PackSettings {
        id: "nope".into(),
        ..settings("http://a/b")
    };
    assert!(pack(&unusable).is_none());
}

#[test]
fn only_web_links_are_sent() {
    for link in ["https://example.com/bugs?a=%20#b", "HTTP://example.com:80"] {
        assert!(is_web_link(link), "{link}");
    }
    for link in [
        "example.com",
        "ftp://example.com",
        "https:///bugs",
        "https://example.com/a b",
        "https://example.com/%zz",
        "https://example.com/%é",
        "https://example.com/\n",
    ] {
        assert!(!is_web_link(link), "{link}");
    }
}

#[test]
fn codes_of_conduct_follow_the_clients_language() {
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &[u8]| fs::write(dir.path().join(name), text).unwrap();
    write("EN_us.txt", b"Be \xc2\xa7lkind\r\nplease\n");
    write("cy_gb.txt", "Byddwch yn garedig".as_bytes());
    write("notes.md", b"\xff");
    let config = Config {
        code_of_conduct: true,
        ..Config::default()
    };
    let offers = Offers::load(&config, dir.path()).unwrap().unwrap();
    // The folder's order is up to the file system. Put the Welsh first, so
    // only the fallback can find the English.
    let mut offers = Arc::into_inner(offers).unwrap();
    offers.conduct.sort_by_key(|c| &*c.language == "en_us");
    let text = |language| {
        let mut r = Reader::new(offers.conduct(language).unwrap());
        r.varint().unwrap();
        r.string(32_767).unwrap()
    };
    assert_eq!(text("cy_GB"), "Byddwch yn garedig");
    assert_eq!(text("fr_fr"), "Be kind\nplease");

    write("de_de.txt", b"\xff");
    assert!(Offers::load(&config, dir.path()).is_err());
    write("de_de.txt", &[b'a'; MAX_STRING + 1]);
    assert!(Offers::load(&config, dir.path()).is_err());
}
