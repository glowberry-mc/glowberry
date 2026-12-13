use super::*;

fn book(pages: impl Into<Box<[Tag]>>) -> ItemStack {
    let mut data = commands::probe_tag(
        r#"{id:"minecraft:written_book",components:{"minecraft:written_book_content":{title:{raw:"Names"},author:"A"}}}"#,
    );
    data.compound_mut("components")
        .unwrap()
        .compound_mut("minecraft:written_book_content")
        .unwrap()
        .insert("pages", Tag::list(pages));
    ItemStack::from_nbt(&data).unwrap()
}

fn pages(stack: &ItemStack) -> Box<[Tag]> {
    let mut item = stack.to_nbt(|_| panic!()).unwrap();
    let content = item
        .compound_mut("components")
        .unwrap()
        .compound_mut("minecraft:written_book_content")
        .unwrap();
    assert_eq!(content.bool("resolved"), Some(true));
    content.remove("pages").unwrap().into_list().unwrap()
}

fn place(game: &mut Game, book: ItemStack) -> Box<[Tag]> {
    game.world.set_block(POS, block::AIR);
    game.world.set_block(POS, block::LECTERN);
    game.players[0].inventory.set_slot(HOTBAR.start, book);
    game.put_book(0, POS, Hand::Main);
    let desk = game.world.block_entity(POS).unwrap().lectern().unwrap();
    pages(&desk.book)
}

#[test]
fn opening_in_hand_requires_level_two_to_expand_selectors() {
    let (dir, mut game, _) = readers();
    let page = commands::probe_tag("{raw:{selector:'@s'},filtered:{selector:'@a',extra:['!']}}");
    let original = book([Tag::compound(page.clone())]);
    for level in [0, 1, 2, 4] {
        if level > 0 {
            reader_level(&dir, &game, level);
        }
        game.players[1]
            .inventory
            .set_slot(HOTBAR.start, original.clone());
        game.open_book(1, HOTBAR.start, Hand::Main);
        let result = pages(game.players[1].inventory.main_hand());
        let result = result[0].as_compound().unwrap();
        if level < 2 {
            assert_eq!(result, &page);
        } else {
            assert_eq!(result.compound("raw").unwrap().str("text"), Some("Reader"));
            let siblings = result.compound("filtered").unwrap().list("extra").unwrap();
            assert_eq!(siblings.len(), 4);
            assert_eq!(
                siblings[0].as_compound().unwrap().str("text"),
                Some("Author")
            );
            assert_eq!(
                siblings[2].as_compound().unwrap().str("text"),
                Some("Reader")
            );
            assert_eq!(siblings[3].as_str(), Some("!"));
        }
    }
}

#[test]
fn interpreted_lists_must_be_components_all_the_way_down() {
    let (_dir, mut game, _) = readers();
    let data = commands::probe_tag(
        r#"{id:"minecraft:stone",components:{"minecraft:custom_data":{
        mixed:["hi",42],bad:[{a:1}],bad_text:[{text:1}],bad_extra:[{text:"hi",extra:[42]}],
        nested:[["a","b"],"c"],later:["a",["b","c"],"d"]
    }}}"#,
    );
    game.players[1]
        .inventory
        .set_slot(HOTBAR.start, ItemStack::from_nbt(&data).unwrap());
    let input = [
        "Pos",
        "mixed",
        "bad",
        "bad_text",
        "bad_extra",
        "nested",
        "later",
    ]
    .map(|key| {
        let path = if key == "Pos" {
            key.to_owned()
        } else {
            format!(r#"SelectedItem.components."minecraft:custom_data".{key}"#)
        };
        Tag::compound(
            Compound::new().with(
                "raw",
                Compound::new()
                    .with("nbt", path)
                    .with("entity", "Reader")
                    .with("interpret", true),
            ),
        )
    });
    let result = place(&mut game, book(input));
    for page in &result[..5] {
        assert_eq!(page.as_compound().unwrap().str("raw"), Some(""));
    }
    assert_eq!(
        result[5],
        Tag::compound(commands::probe_tag("{raw:{text:'a',extra:['b','c']}}"))
    );
    assert_eq!(
        result[6],
        Tag::compound(commands::probe_tag(
            "{raw:{text:'a',extra:[{text:'b',extra:['c']},'d']}}"
        ))
    );
}

#[test]
fn nested_separators_cannot_multiply_without_bound() {
    let (_dir, mut game, _) = readers();
    let _third = join_reader(&mut game, 3, "Third");
    for source in ["{selector:'@a'}", "{nbt:'Pos[0]',entity:'@a'}"] {
        let source = commands::probe_tag(source);
        let nested = (0..30).fold(Tag::string("|"), |separator, _| {
            Tag::compound(source.clone().with("separator", separator))
        });
        let result = place(
            &mut game,
            book([
                Tag::compound(Compound::new().with("raw", source)),
                Tag::compound(Compound::new().with("raw", nested).with("filtered", "tail")),
            ]),
        );
        assert!(result[0].as_compound().unwrap().compound("raw").is_some());
        assert_eq!(
            result[1],
            Tag::compound(commands::probe_tag("{raw:'',filtered:''}"))
        );
    }
}

#[test]
fn plain_nbt_reads_share_the_allowance_across_targets_pages_and_filters() {
    let (_dir, mut game, _) = readers();
    let value = commands::probe_tag("{nbt:'Pos[0]',entity:'@a'}");
    let page = Tag::compound(
        Compound::new()
            .with("raw", value.clone())
            .with("filtered", value),
    );
    let result = place(&mut game, book(vec![page; 100]));
    assert!(
        result[0]
            .as_compound()
            .unwrap()
            .compound("filtered")
            .is_some()
    );
    // A search and two player reads for each of the two variants per page.
    let full_pages = 128 / (3 * 2);
    let empty = Tag::compound(commands::probe_tag("{raw:'',filtered:''}"));
    assert!(result[..full_pages].iter().all(|page| page == &result[0]));
    assert!(result[full_pages..].iter().all(|page| page == &empty));
}

#[test]
fn a_book_can_refer_to_itself_but_cannot_expand_forever() {
    let (_dir, mut game, _) = readers();
    let page = commands::probe_tag(
        r#"{raw:{nbt:'SelectedItem.components."minecraft:written_book_content".pages[0].raw',entity:'@p',interpret:true},filtered:'tail'}"#,
    );
    let result = place(&mut game, book([Tag::compound(page)]));
    assert_eq!(
        result[0],
        Tag::compound(commands::probe_tag("{raw:'',filtered:''}"))
    );
}

#[test]
fn styled_nbt_counts_bytes_in_strings_and_keys() {
    let (_dir, mut game, _) = readers();
    let large = "x".repeat(30_000);
    let mut fields = Compound::new();
    for n in 0..20 {
        fields.insert(format!("{large}{n}"), "small");
    }
    for value in [
        Tag::list(vec![Tag::string(large); 20]),
        Tag::compound(fields),
    ] {
        let mut held = commands::probe_tag(
            r#"{id:"minecraft:stone",components:{"minecraft:custom_data":{}}}"#,
        );
        held.compound_mut("components")
            .unwrap()
            .compound_mut("minecraft:custom_data")
            .unwrap()
            .insert("large", value);
        game.players[1]
            .inventory
            .set_slot(HOTBAR.start, ItemStack::from_nbt(&held).unwrap());
        let page = commands::probe_tag(
            r#"{raw:{nbt:'SelectedItem.components."minecraft:custom_data".large',entity:'Reader'}}"#,
        );
        let result = place(&mut game, book([Tag::compound(page)]));
        assert_eq!(result[0].as_compound().unwrap().str("raw"), Some(""));
    }
}
