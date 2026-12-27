//! Trade registries load once. A reload rebinds their tags to the same
//! entries, even if a different pack now supplies the files.

use std::{borrow::Cow, collections::BTreeMap, sync::Arc};

use glowberry_bake::Error;
use serde_json::Value;

use super::{Entry, Kept, Layer, read_tag, resolve_ids, resource_id, room, split};
use crate::{
    generation,
    villagers::{Book, Changed, File, Index, WANDERING_SETS},
};

type Files = BTreeMap<String, Vec<u8>>;
type Stacked<'a> = BTreeMap<&'a str, (&'a [u8], Option<&'a str>)>;
const REGISTRY: &str = "minecraft:villager_trade";
const TAGS: &str = "tags/villager_trade/";
const MAX_FILES: usize = 4096;
const MAX_MEMBERS: usize = 256;

fn name(path: &str, dir: &str) -> Option<String> {
    let (ns, rest) = split(path)?;
    Some(format!(
        "{ns}:{}",
        rest.strip_prefix(dir)?.strip_suffix(".json")?
    ))
}

fn registry(path: &str) -> bool {
    matches!(path.split('/').nth(2), Some("trade_set" | "villager_trade"))
}

pub(super) fn prepare(
    stock: &Files,
    files: &Stacked<'_>,
    below: &[Layer],
    above: &[Layer],
    running: bool,
    kept: &Kept,
    bytes: &mut usize,
) -> Result<(Option<Cow<'static, Book>>, bool), Error> {
    let old = running.then(|| generation::current().trades).flatten();
    let mut changes = Vec::new();
    let mut size = 0;
    for (&path, &(data, pack)) in files {
        if pack.is_none() || !registry(path) {
            continue;
        }
        size += path.len() + data.len();
        if changes.len() >= MAX_FILES || data.len() > 65536 || size > 8 << 20 || path.len() > 512 {
            return Err(Error::new(format!(
                "{path}: trade files exceed the size or count limit"
            )));
        }
        let text = std::str::from_utf8(data).map_err(|e| Error::new(format!("{path}: {e}")))?;
        changes.push(File {
            path: path.into(),
            text: Some(text.into()),
        });
    }
    for path in stock
        .keys()
        .filter(|p| registry(p) && !files.contains_key(p.as_str()))
    {
        size += path.len();
        if changes.len() >= MAX_FILES || size > 8 << 20 {
            return Err(Error::new(format!("{path}: too many filtered trades")));
        }
        changes.push(File {
            path: path.as_str().into(),
            text: None,
        });
    }
    let previous = old.map_or(&[][..], |book| &*book.files);
    let restart = running && previous != changes;
    let entries: Arc<[File]> = if running {
        old.map_or_else(Arc::default, |book| book.files.clone())
    } else {
        changes.into()
    };
    if entries.is_empty()
        && !below.iter().chain(above).any(|layer| {
            layer.hides.is_some()
                || layer
                    .files
                    .keys()
                    .any(|p| split(p).is_some_and(|(_, rest)| rest.starts_with(TAGS)))
        })
    {
        return Ok((None, restart));
    }

    let mut trades = BTreeMap::new();
    let mut sets = BTreeMap::new();
    for (path, data) in stock {
        if let Some(id) = name(path, "villager_trade/") {
            let index = u32::from_le_bytes(data.as_slice().try_into().expect("baked trade index"));
            trades.insert(
                id,
                Index::Stock(
                    u16::try_from(index).map_err(|_| Error::new("too many stock trades"))?,
                ),
            );
        } else if name(path, "trade_set/").is_some() {
            sets.insert(path.as_str(), data.as_slice());
        }
    }
    let original = trades.clone();
    for (at, file) in entries.iter().enumerate() {
        let path = &*file.path;
        if let Some(id) = name(path, "villager_trade/") {
            if file.text.is_some() {
                trades.insert(id, Index::Pack(at as u16));
            } else {
                trades.remove(&id);
            }
        } else {
            let Some(set) = sets.get_mut(path) else {
                return Err(Error::new(format!(
                    "{path}: no merchant uses this trade set"
                )));
            };
            *set = file
                .text
                .as_deref()
                .unwrap_or(r#"{"amount":1,"trades":[]}"#)
                .as_bytes();
        }
    }
    let base = tags(stock, &[], &[], &original)?;
    let active = tags(stock, below, above, &trades)?;
    let mut changed = Vec::new();
    for (path, data) in sets {
        let id = name(path, "trade_set/").expect("baked set name");
        let (profession, suffix) = id
            .rsplit_once('/')
            .ok_or_else(|| Error::new(format!("{path}: unknown level")))?;
        let level = WANDERING_SETS
            .iter()
            .position(|&s| s == suffix)
            .or_else(|| {
                suffix
                    .strip_prefix("level_")?
                    .parse::<usize>()
                    .ok()?
                    .checked_sub(1)
            })
            .ok_or_else(|| Error::new(format!("{path}: unknown level")))?;
        let fail = |why: &str| Error::new(format!("{path}: {why}"));
        let doc: Value = serde_json::from_slice(data).map_err(|e| fail(&e.to_string()))?;
        for key in doc
            .as_object()
            .ok_or_else(|| fail("expected an object"))?
            .keys()
        {
            if !matches!(key.as_str(), "trades" | "amount" | "random_sequence") {
                return Err(fail(&format!("unsupported field {key}")));
            }
        }
        let amount = doc["amount"]
            .as_u64()
            .filter(|n| (1..=32).contains(n))
            .ok_or_else(|| fail("expected amount from 1 to 32"))? as u8;
        let sequence = doc
            .get("random_sequence")
            .map(|value| {
                value
                    .as_str()
                    .and_then(resource_id)
                    .filter(|s| s.len() <= 256)
                    .map(String::into_boxed_str)
                    .ok_or_else(|| fail("invalid random_sequence"))
            })
            .transpose()?;
        let members = &doc["trades"];
        let selected = if let Some(tag) = members.as_str().and_then(|s| s.strip_prefix('#')) {
            let tag = resource_id(tag).ok_or_else(|| fail("invalid tag"))?;
            if stock[path] == data
                && active.get(&tag) == base.get(&tag)
                && active.contains_key(&tag)
            {
                continue;
            }
            // Vanilla leaves a named set bound to its last list when the
            // tag disappears entirely. An explicit empty list clears it.
            match active.get(&tag) {
                Some(list) => list.clone(),
                None if running => {
                    if let Some(set) = old.and_then(|book| {
                        book.sets
                            .iter()
                            .find(|s| &*s.profession == profession && s.level == level)
                    }) {
                        changed.push(set.clone());
                    }
                    continue;
                }
                None => return Err(fail(&format!("missing trade tag #{tag}"))),
            }
        } else {
            let list = members
                .as_array()
                .map_or(std::slice::from_ref(members), Vec::as_slice);
            if list.len() > MAX_MEMBERS {
                return Err(fail("too many trades"));
            }
            list.iter()
                .map(|item| {
                    let id = item
                        .as_str()
                        .and_then(resource_id)
                        .ok_or_else(|| fail("invalid trade id"))?;
                    trades
                        .get(&id)
                        .copied()
                        .ok_or_else(|| fail(&format!("missing trade {id}")))
                })
                .collect::<Result<Vec<_>, _>>()?
        };
        if selected.len() > MAX_MEMBERS {
            return Err(fail("too many trades"));
        }
        // Wandering traders build all three sets synchronously. They
        // have no pending level on which to resume a map search.
        if WANDERING_SETS.contains(&suffix)
            && selected.iter().any(|index| {
                matches!(index, Index::Stock(id) if matches!(
                    crate::bake::gameplay::villagers::trade_data().1[usize::from(*id)].modifier,
                    crate::villagers::Modifier::ExplorationMap(_)
                ))
            })
        {
            return Err(fail("wandering traders cannot search for maps"));
        }
        changed.push(Changed {
            profession: profession.into(),
            level,
            amount,
            sequence,
            trades: selected.into(),
        });
    }
    if entries.is_empty() && changed.is_empty() {
        return Ok((None, restart));
    }
    let book = Book {
        files: entries,
        sets: changed.into(),
    };
    if let Some(known) = kept
        .generations
        .iter()
        .filter_map(|g| g.trades)
        .find(|known| **known == book)
    {
        return Ok((Some(Cow::Borrowed(known)), restart));
    }
    let mut cost = size_of::<Book>() + size_of_val(&*book.sets);
    if !running {
        cost += size_of_val(&*book.files) + size;
    }
    for set in &book.sets {
        cost += set.profession.len()
            + set.sequence.as_ref().map_or(0, |s| s.len())
            + size_of_val(&*set.trades);
    }
    room(bytes, cost)?;
    Ok((Some(Cow::Owned(book)), restart))
}

fn tags(
    stock: &Files,
    below: &[Layer],
    above: &[Layer],
    trades: &BTreeMap<String, Index>,
) -> Result<BTreeMap<String, Vec<Index>>, Error> {
    let mut stack: BTreeMap<String, Vec<Entry<'_>>> = BTreeMap::new();
    let mut total = 0;
    let mut count = 0;
    for layer in below
        .iter()
        .map(Some)
        .chain([None])
        .chain(above.iter().map(Some))
    {
        if let Some(hides) = layer.and_then(|l| l.hides.as_ref()) {
            stack.retain(|id, _| {
                let (ns, path) = id.split_once(':').expect("full id");
                !hides(ns, &format!("{TAGS}{path}.json"))
            });
        }
        let (files, pack) = layer.map_or((stock, "vanilla"), |l| (&l.files, &*l.pack));
        for (path, data) in files {
            let Some(id) = name(path, TAGS) else { continue };
            total += data.len() + path.len();
            count += 1;
            if count > MAX_FILES || data.len() > 65536 || total > 4 << 20 || path.len() > 512 {
                return Err(Error::new(format!(
                    "{path}: trade tags exceed the size or count limit"
                )));
            }
            let doc = serde_json::from_slice(data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data));
            let (replace, values) = doc
                .ok()
                .and_then(|doc| read_tag(&doc, pack))
                .ok_or_else(|| Error::new(format!("{path}: invalid trade tag")))?;
            let list = stack.entry(id).or_default();
            if replace {
                list.clear();
            }
            list.extend(values);
        }
    }
    let ids: BTreeMap<_, _> = trades.keys().map(String::as_str).zip(0u16..).collect();
    let entries: Vec<_> = trades.values().copied().collect();
    let resolved = resolve_ids(REGISTRY, &stack, |id| ids.get(id).copied(), true, 65536)?;
    Ok(resolved
        .into_iter()
        .map(|(name, list)| {
            (
                name,
                list.unwrap_or_default()
                    .into_iter()
                    .map(|id| entries[usize::from(id)])
                    .collect(),
            )
        })
        .collect())
}
