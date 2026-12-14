//! The advancement forest and its event listeners. Criterion numbers are
//! contiguous within each advancement and are local to this content image.

use std::{collections::BTreeMap, ops::Range, sync::OnceLock};

use glowberry_bake::{Error, Pod, Source, Span, Str, View, Writer, Zeroable};
use glowberry_nbt::{Compound, Limits, read_network};

use super::book::ns;
use crate::{ItemId, StaticRegistry, TagKey};

const NONE: u16 = u16::MAX;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct Root {
    entries: Span<Entry>,
    names: Span<Str>,
    triggers: Span<Trigger>,
    items: Span<Span<Listener>>,
    recipes: Span<Trigger>,
    predicates: Span<Span<u8>>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Entry {
    id: Str,
    children: Span<u16>,
    requirements: Span<Span<u16>>,
    rewards: Span<Str>,
    loot: Span<Str>,
    function: Str,
    display: Span<u8>,
    experience: i32,
    x: f32,
    y: f32,
    first: u16,
    end: u16,
    parent: u16,
    hidden: u8,
    telemetry: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Trigger {
    id: Str,
    listeners: Span<Listener>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Listener {
    pub advancement: u16,
    pub criterion: u16,
    predicate: u32,
}

type Index = BTreeMap<String, Vec<Listener>>;

pub(super) fn bake(source: &dyn Source, out: &mut Writer) -> Result<Root, Error> {
    let files = source.resources("advancement")?;
    let checked = |n| {
        u16::try_from(n)
            .ok()
            .filter(|v| *v != NONE)
            .ok_or_else(|| Error::new("too many advancements or criteria"))
    };
    checked(files.len())?;
    let mut children = vec![Vec::new(); files.len()];
    let mut entries = Vec::new();
    let mut names = Vec::new();
    let mut triggers = Index::new();
    let mut recipes = Index::new();
    let mut items = vec![Vec::new(); StaticRegistry::get("minecraft:item").unwrap().entries.len()];
    let mut predicates = Vec::new();
    for (i, file) in files.iter().enumerate() {
        let doc = source.json(&file.path)?;
        let invalid = || Error::new(format!("invalid advancement {}", file.id));
        let parent = if let Some(id) = doc["parent"].as_str() {
            let p = files
                .binary_search_by_key(&ns(id).as_str(), |f| f.id.as_str())
                .map_err(|_| Error::new(format!("{}: missing advancement parent {id}", file.id)))?;
            children[p].push(i as u16);
            p as u16
        } else {
            NONE
        };
        let first = checked(names.len())?;
        let criteria = doc["criteria"]
            .as_object()
            .filter(|m| !m.is_empty())
            .ok_or_else(invalid)?;
        for (name, criterion) in criteria {
            let trigger = ns(criterion["trigger"].as_str().ok_or_else(invalid)?);
            let c = &criterion["conditions"];
            let mut listener = Listener {
                advancement: i as u16,
                criterion: checked(names.len())?,
                predicate: 0,
            };
            names.push(out.str_shared(name));
            // Most criteria have exactly one of these two shapes. The
            // index lookup itself checks the entire predicate.
            if c.as_object().is_some_and(|m| m.len() == 1) {
                if trigger == "minecraft:recipe_unlocked"
                    && let Some(id) = c["recipes"].as_str()
                {
                    recipes.entry(ns(id)).or_default().push(listener);
                    continue;
                }
                if trigger == "minecraft:inventory_changed"
                    && let Some([item]) = c["items"].as_array().map(Vec::as_slice)
                    && item.as_object().is_some_and(|m| m.len() == 1)
                    && let Some(id) = item["items"].as_str()
                {
                    if let Some(tag) = id.strip_prefix('#') {
                        if let Some(tag) = TagKey::lookup("minecraft:item", &ns(tag)) {
                            for &item in tag.ids() {
                                items[item as usize].push(listener);
                            }
                        }
                    } else if let Some(id) = ItemId::from_name(&ns(id)) {
                        items[id.0 as usize].push(listener);
                    }
                    continue;
                }
            }
            if !c.is_null() {
                let mut bytes = Vec::new();
                if !c.is_object() {
                    return Err(invalid());
                }
                super::nbt::write_root(c, &mut bytes).ok_or_else(invalid)?;
                predicates.push(out.slice(&bytes));
                listener.predicate = predicates.len() as u32;
            }
            triggers.entry(trigger).or_default().push(listener);
        }
        let end = checked(names.len())?;
        let mut groups = Vec::new();
        if let Some(requirements) = doc["requirements"].as_array() {
            let mut used = vec![false; criteria.len()];
            for group in requirements {
                let group = group
                    .as_array()
                    .filter(|a| !a.is_empty())
                    .ok_or_else(invalid)?;
                let mut ids = Vec::new();
                for name in group {
                    let offset = criteria
                        .keys()
                        .position(|k| name == k)
                        .ok_or_else(invalid)?;
                    used[offset] = true;
                    ids.push(first + offset as u16);
                }
                groups.push(out.slice(&ids));
            }
            if used.contains(&false) {
                return Err(invalid());
            }
        } else {
            for id in first..end {
                groups.push(out.slice(&[id]));
            }
        }
        let rewards = &doc["rewards"];
        let mut strings = |key: &str| -> Result<_, Error> {
            let ids = rewards[key]
                .as_array()
                .into_iter()
                .flatten()
                .map(|id| Ok(out.str_shared(&ns(id.as_str().ok_or_else(invalid)?))))
                .collect::<Result<Vec<_>, Error>>()?;
            Ok(out.slice(&ids))
        };
        let recipes = strings("recipes")?;
        let loot = strings("loot")?;
        let display = &doc["display"];
        let mut bytes = Vec::new();
        if !display.is_null() {
            super::nbt::write_root(display, &mut bytes).ok_or_else(invalid)?;
        }
        entries.push(Entry {
            id: out.str_shared(&file.id),
            children: out.slice(&[]),
            requirements: out.slice(&groups),
            rewards: recipes,
            loot,
            function: out.str_shared(rewards["function"].as_str().unwrap_or("")),
            experience: rewards["experience"].as_i64().unwrap_or(0) as i32,
            display: out.slice(&bytes),
            hidden: u8::from(display["hidden"] == true),
            telemetry: u8::from(doc["sends_telemetry_event"] == true),
            x: 0.,
            y: 0.,
            first,
            end,
            parent,
        });
    }
    // Position each parent midway between the outer branches. Walking
    // siblings in resource order keeps the layout stable across restarts.
    let mut visited = 0;
    for root in 0..entries.len() {
        if entries[root].parent != NONE {
            continue;
        }
        let mut stack = vec![(root, 0, false)];
        let mut row = 0.;
        while let Some((i, depth, finish)) = stack.pop() {
            let kids = &children[i];
            if !finish {
                visited += 1;
                entries[i].children = out.slice(kids);
                if !kids.is_empty() {
                    stack.push((i, depth, true));
                    stack.extend(
                        kids.iter()
                            .rev()
                            .map(|&child| (child as usize, depth + 1, false)),
                    );
                    continue;
                }
            }
            if !entries[i].display.is_empty() {
                entries[i].x = depth as f32;
                entries[i].y = match (kids.first(), kids.last()) {
                    (Some(&a), Some(&b)) => (entries[a as usize].y + entries[b as usize].y) * 0.5,
                    _ => {
                        row += 1.;
                        row - 1.
                    }
                };
            }
        }
    }
    if visited != entries.len() {
        return Err(Error::new("cycle in advancement parents"));
    }
    let mut index = |map: Index| {
        let records = map
            .into_iter()
            .map(|(id, listeners)| Trigger {
                id: out.str_shared(&id),
                listeners: out.slice(&listeners),
            })
            .collect::<Vec<_>>();
        out.slice(&records)
    };
    let triggers = index(triggers);
    let recipes = index(recipes);
    let items = items.iter().map(|list| out.slice(list)).collect::<Vec<_>>();
    Ok(Root {
        entries: out.slice(&entries),
        names: out.slice(&names),
        triggers,
        recipes,
        items: out.slice(&items),
        predicates: out.slice(&predicates),
    })
}

fn root() -> View<Root> {
    static ROOT: OnceLock<View<Root>> = OnceLock::new();
    *ROOT.get_or_init(|| super::section(|r| r.advancements))
}

pub fn count() -> usize {
    root().entries.len()
}
pub fn criterion_count() -> usize {
    root().names.len()
}
pub fn criterion_name(i: u16) -> &'static str {
    let r = root();
    r.str(r.slice(r.names)[i as usize])
}
pub fn find(id: &str) -> Option<u16> {
    let r = root();
    r.slice(r.entries)
        .binary_search_by_key(&id, |e| r.str(e.id))
        .ok()
        .map(|i| i as u16)
}

#[derive(Clone, Copy)]
pub struct Advancement(View<Entry>);

pub fn get(i: u16) -> Advancement {
    let r = root();
    Advancement(r.image().view(&r.slice(r.entries)[i as usize]))
}

impl Advancement {
    pub fn id(self) -> &'static str {
        self.0.str(self.0.id)
    }
    pub fn parent(self) -> Option<u16> {
        (self.0.parent != NONE).then_some(self.0.parent)
    }
    pub fn children(self) -> &'static [u16] {
        self.0.slice(self.0.children)
    }
    pub fn criteria(self) -> Range<u16> {
        self.0.first..self.0.end
    }
    pub fn requirements(self) -> impl ExactSizeIterator<Item = &'static [u16]> {
        self.0
            .slice(self.0.requirements)
            .iter()
            .map(move |&s| self.0.slice(s))
    }
    pub fn display(self) -> &'static [u8] {
        self.0.slice(self.0.display)
    }
    pub fn hidden(self) -> bool {
        self.0.hidden != 0
    }
    pub fn telemetry(self) -> bool {
        self.0.telemetry != 0
    }
    pub fn position(self) -> [f32; 2] {
        [self.0.x, self.0.y]
    }
    pub fn experience(self) -> i32 {
        self.0.experience
    }
    pub fn recipes(self) -> impl Iterator<Item = &'static str> {
        self.0
            .slice(self.0.rewards)
            .iter()
            .map(move |&s| self.0.str(s))
    }
    pub fn loot(self) -> impl Iterator<Item = &'static str> {
        self.0
            .slice(self.0.loot)
            .iter()
            .map(move |&s| self.0.str(s))
    }
    pub fn function(self) -> Option<&'static str> {
        let id = self.0.str(self.0.function);
        (!id.is_empty()).then_some(id)
    }
}

fn lookup(groups: Span<Trigger>, id: &str) -> &'static [Listener] {
    let r = root();
    let groups = r.slice(groups);
    groups
        .binary_search_by_key(&id, |g| r.str(g.id))
        .map_or(&[], |i| r.slice(groups[i].listeners))
}
pub fn listeners(trigger: &str) -> &'static [Listener] {
    lookup(root().triggers, trigger)
}
pub fn for_recipe(id: &str) -> &'static [Listener] {
    lookup(root().recipes, id)
}
pub fn for_item(item: ItemId) -> &'static [Listener] {
    let r = root();
    r.slice(r.items)
        .get(item.0 as usize)
        .map_or(&[], |&s| r.slice(s))
}

impl Listener {
    pub fn conditions(self) -> Option<&'static Compound> {
        static CONDITIONS: OnceLock<Box<[Compound]>> = OnceLock::new();
        let idx = self.predicate.checked_sub(1)?;
        Some(
            &CONDITIONS.get_or_init(|| {
                let r = root();
                r.slice(r.predicates)
                    .iter()
                    .map(|&s| {
                        read_network(r.slice(s), Limits::network())
                            .expect("baked predicate")
                            .into_compound()
                            .expect("predicate object")
                    })
                    .collect()
            })[idx as usize],
        )
    }
}
