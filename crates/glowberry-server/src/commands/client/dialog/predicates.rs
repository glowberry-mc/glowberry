//! Partial component predicates travel as NBT. Check the same registry
//! selections as loot does, then write only fields the client understands.
use super::*;
use crate::game::tables;

type Codec = fn(&Tag) -> Checked<Tag>;

pub(super) fn encode(input: &Tag) -> Checked<Tag> {
    let mut out = Compound::new();
    for (name, value) in input.as_compound().ok_or("Invalid predicates")?.iter() {
        let id = tables::identifier(name)?;
        if out.contains(&id) {
            return Err("Duplicate predicate".into());
        }
        let test = partial(&id, value).map_err(|reason| missed_input(reason, input))?;
        out.insert(id.as_ref(), test);
    }
    Ok(out.into())
}

fn partial(id: &str, value: &Tag) -> Checked<Tag> {
    let name = id.strip_prefix("minecraft:").ok_or("Unknown predicate")?;
    tables::check_item_predicate(name, value)?;
    match name {
        "custom_data" => Ok(if value.as_str().is_some() {
            value.clone()
        } else {
            snbt::write(value, 32000)
                .ok_or("Custom data too large")?
                .into()
        }),
        "damage" => record(value, &[("damage", whole), ("durability", whole)]),
        "enchantments" | "stored_enchantments" => sequence(value, |entry| {
            record(entry, &[("enchantments", names), ("levels", whole)])
        }),
        "villager/variant" => names(value),
        "potion_contents" => record(value, &[("potions", names)]),
        "jukebox_playable" => record(value, &[("song", names)]),
        "trim" => record(value, &[("material", names), ("pattern", names)]),
        "container" | "bundle_contents" => record(
            value,
            &[("items", |v| {
                collection(v, |item| {
                    record(
                        item,
                        &[
                            ("items", names),
                            ("count", whole),
                            ("components", |v| Ok(components(v)?.into())),
                            ("predicates", encode),
                        ],
                    )
                })
            })],
        ),
        "firework_explosion" => explosion(value),
        "fireworks" => record(
            value,
            &[
                ("explosions", |v| collection(v, explosion)),
                ("flight_duration", whole),
            ],
        ),
        "attribute_modifiers" => record(value, &[("modifiers", |v| collection(v, modifier))]),
        "writable_book_content" => record(value, &[("pages", |v| collection(v, string))]),
        "written_book_content" => record(
            value,
            &[
                ("pages", |v| {
                    collection(v, |page| {
                        let mut page = page.clone();
                        validate_text(&mut page)?;
                        Ok(page)
                    })
                }),
                ("title", string),
                ("author", string),
                ("generation", whole),
                ("resolved", boolean),
            ],
        ),
        _ if ComponentType::from_name(id).is_some() => Ok(Compound::new().into()),
        _ => Err("Unknown predicate".into()),
    }
}

fn record(value: &Tag, fields: &[(&str, Codec)]) -> Checked<Tag> {
    let input = value.as_compound().ok_or("Expected compound")?;
    let mut out = Compound::new();
    for &(key, codec) in fields {
        if let Some(tag) = input.get(key) {
            out.insert(key, codec(tag)?);
        }
    }
    let mut entries: Vec<_> = out.iter().collect();
    writing::hash_order(&mut entries);
    let mut sorted = Compound::new();
    for (name, tag) in entries {
        sorted.insert(name, tag.clone());
    }
    Ok(sorted.into())
}

fn sequence(value: &Tag, codec: impl Fn(&Tag) -> Checked<Tag>) -> Checked<Tag> {
    let list = value.as_list().ok_or_else(|| {
        format!(
            "Not a list: {}",
            snbt::write(value, 32000).unwrap_or_default()
        )
    })?;
    Ok(Tag::list(
        list.iter().map(codec).collect::<Checked<Vec<_>>>()?,
    ))
}

fn names(value: &Tag) -> Checked<Tag> {
    let one = |v: &Tag| -> Checked<Tag> {
        let raw = v.as_str().ok_or("Invalid name")?;
        Ok(if let Some(tag) = raw.strip_prefix('#') {
            format!("#{}", tables::identifier(tag)?).into()
        } else {
            Tag::string(tables::identifier(raw)?)
        })
    };
    match value.as_list() {
        Some([only]) => one(only),
        Some(_) => sequence(value, one),
        None => one(value),
    }
}

fn bounds(value: &Tag, number: Codec) -> Checked<Tag> {
    if value.as_compound().is_none() {
        return number(value);
    }
    let range = record(value, &[("min", number), ("max", number)])?;
    let data = range.as_compound().unwrap();
    if let (Some(min), Some(max)) = (data.get("min"), data.get("max")) {
        if min == max {
            return Ok(min.clone());
        }
        if min.as_double() > max.as_double() {
            let display = |v: &Tag| match v {
                Tag::Int(n) => n.to_string(),
                Tag::Double(n) => format!("{n:?}"),
                _ => unreachable!("range codec returned a non-number"),
            };
            return Err(format!(
                "Swapped bounds in range: Optional[{}] is higher than Optional[{}]",
                display(min),
                display(max)
            ));
        }
    }
    Ok(range)
}

fn whole(value: &Tag) -> Checked<Tag> {
    bounds(value, |v| {
        Ok(Tag::Int(v.as_double().ok_or("Invalid number")? as i32))
    })
}

fn boolean(value: &Tag) -> Checked<Tag> {
    Ok(value.as_bool().ok_or("Invalid boolean")?.into())
}

fn string(value: &Tag) -> Checked<Tag> {
    Ok(value.as_str().ok_or("Invalid string")?.into())
}

fn choice(value: &Tag, allowed: &[&str]) -> Checked<Tag> {
    value
        .as_str()
        .filter(|v| allowed.contains(v))
        .map(Tag::string)
        .ok_or_else(|| "Invalid choice".into())
}

fn explosion(value: &Tag) -> Checked<Tag> {
    record(
        value,
        &[
            ("shape", |v| {
                choice(v, &["small_ball", "large_ball", "star", "creeper", "burst"])
            }),
            ("has_trail", boolean),
            ("has_twinkle", boolean),
        ],
    )
}

fn modifier(value: &Tag) -> Checked<Tag> {
    record(
        value,
        &[
            ("attribute", |v| {
                tables::check_attributes(v)?;
                names(v)
            }),
            ("id", |v| {
                Ok(Tag::string(tables::identifier(
                    v.as_str().ok_or("Invalid id")?,
                )?))
            }),
            ("amount", |v| {
                bounds(v, |n| {
                    Ok(Tag::Double(n.as_double().ok_or("Invalid amount")?))
                })
            }),
            ("slot", |v| {
                choice(
                    v,
                    &[
                        "any", "mainhand", "offhand", "hand", "feet", "legs", "chest", "head",
                        "armor", "body", "saddle",
                    ],
                )
            }),
            ("operation", |v| {
                choice(
                    v,
                    &["add_value", "add_multiplied_base", "add_multiplied_total"],
                )
            }),
        ],
    )
}

fn collection(value: &Tag, codec: Codec) -> Checked<Tag> {
    let input = value.as_compound().ok_or("Invalid collection")?;
    let mut out = Compound::new();
    if let Some(entries) = input.get("contains") {
        out.insert("contains", sequence(entries, codec)?);
    }
    if let Some(counts) = input.get("count") {
        out.insert(
            "count",
            sequence(counts, |entry| {
                let clause = entry.as_compound().ok_or("Invalid count")?;
                if !clause.contains("test") || !clause.contains("count") {
                    return Err("Incomplete count".into());
                }
                record(entry, &[("test", codec), ("count", whole)])
            })?,
        );
    }
    if let Some(size) = input.get("size") {
        out.insert("size", whole(size)?);
    }
    Ok(out.into())
}

#[test]
fn nested_errors_keep_the_cause_when_the_outer_input_wont_fit() {
    let input = r#"{container:{items:{contains:[{predicates:{damage:{damage:{min:3,max:2}},custom_data:{data:"DATA"}}}]}}}"#
        .replace("DATA", &"界".repeat(6000));
    let Ok(fields) = snbt::parse_compound(&mut Cursor::new(&input, 0)) else {
        panic!("invalid fixture")
    };
    let error = encode(&fields.into()).unwrap_err();
    assert!(error.starts_with("Swapped bounds in range"));
    assert_eq!(error.matches(" missed input: ").count(), 1);
    assert!(error.len() <= 32_000);
}
