//! The advancement forest and its event listeners. Criterion numbers are
//! contiguous within each advancement and are local to this content image.

use std::{collections::BTreeMap, ops::Range, sync::OnceLock};

use glowberry_bake::{Error, Pod, Source, Span, Str, View, Writer, Zeroable};
use glowberry_nbt::{Compound, Limits, read_network};

use super::book::ns;
use crate::{ItemId, StaticRegistry, TagKey, generation::current};

const NONE: u16 = u16::MAX;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct Root {
    entries: Span<Entry>,
    branches: Span<Span<u16>>,
    names: Span<u16>,
    strings: Span<Str>,
    triggers: Span<Trigger>,
    items: Span<Span<Listener>>,
    tagged_items: Span<Trigger>,
    blocks: Span<Trigger>,
    biomes: Span<Trigger>,
    victims: Span<Trigger>,
    recipes: Span<Span<Listener>>,
    predicates: Span<Span<u8>>,
    structures: Span<Str>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Entry {
    id: Str,
    // A single group needs no separators. All recipe unlocks fit this
    // record without a display, child list or other reward data.
    requirements: Span<u16>,
    recipe: u16,
    branch: u16,
    first: u16,
    end: u16,
    parent: u16,
    details: u16,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct Details {
    other_recipes: Span<u16>,
    loot: Span<Str>,
    function: Str,
    display: Span<u8>,
    experience: i32,
    x: f32,
    y: f32,
    hidden: u8,
    telemetry: u8,
    _padding: u16,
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
    // One-based indices. At most one can be set, and there are fewer
    // than u16::MAX criteria across the whole image.
    predicate: u16,
    structure: u16,
}

pub enum Conditions {
    Always,
    Structure(&'static str),
    Predicate(Compound),
}

type Index = BTreeMap<String, Vec<Listener>>;

enum SubjectKey<'a> {
    Indexed(&'a str, bool),
    Structure(&'a str),
}

/// Only a mandatory, single id can rule out a listener. Tags, alternatives
/// and inverted predicates stay in the generic list. A lone id needs no NBT.
fn subject_key<'a>(trigger: &str, conditions: &'a serde_json::Value) -> Option<SubjectKey<'a>> {
    let subject = match trigger {
        "minecraft:location" => &conditions["player"],
        "minecraft:player_killed_entity" => &conditions["entity"],
        _ => return None,
    };
    if subject["type"] != "minecraft:entity_properties" || subject["entity"] != "this" {
        return None;
    }
    let properties = &subject["predicate"];
    let mut exact = conditions.as_object()?.len() == 1 && properties.as_object()?.len() == 1;
    let id = if trigger == "minecraft:location" {
        let location = &properties["minecraft:location"];
        exact &= location.as_object()?.len() == 1;
        if exact
            && subject.as_object()?.len() == 3
            && let Some(id) = location["structures"].as_str()
            && !id.starts_with('#')
            && glowberry_nbt::mutf8::encoded_len(id) <= u16::MAX as usize
        {
            return Some(SubjectKey::Structure(id));
        }
        location["biomes"].as_str()?
    } else {
        properties["minecraft:entity_type"].as_str()?
    };
    (!id.starts_with('#')).then_some(SubjectKey::Indexed(id, exact))
}

pub(super) fn bake(
    source: &dyn Source,
    book: &[&str],
    out: &mut Writer,
    extra: &mut Writer,
) -> Result<(Root, Span<Details>), Error> {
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
    let mut strings = Vec::new();
    let mut name_ids = BTreeMap::new();
    let mut details = Vec::new();
    let mut tagged_items = Index::new();
    let mut blocks = Index::new();
    let mut biomes = Index::new();
    let mut victims = Index::new();
    let mut recipes = vec![Vec::new(); book.len()];
    let recipe = |id: &str| book.binary_search(&ns(id).as_str()).ok();
    let mut items = vec![Vec::new(); StaticRegistry::get("minecraft:item").unwrap().entries.len()];
    let mut predicates = Vec::new();
    let mut structures = Vec::new();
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
                structure: 0,
            };
            let id = name_ids.entry(name.clone()).or_insert_with(|| {
                strings.push(out.str(name));
                (strings.len() - 1) as u16
            });
            names.push(*id);
            // Most criteria have one of these simple shapes. The
            // index lookup itself checks the entire predicate.
            if c.as_object().is_some_and(|m| m.len() == 1) {
                if trigger == "minecraft:recipe_unlocked"
                    && let Some(id) = c["recipes"].as_str()
                {
                    if let Some(index) = recipe(id) {
                        recipes[index].push(listener);
                    }
                    continue;
                }
                if trigger == "minecraft:enter_block"
                    && let Some(id) = c["blocks"].as_str()
                    && !id.starts_with('#')
                {
                    blocks.entry(ns(id)).or_default().push(listener);
                    continue;
                }
                if trigger == "minecraft:inventory_changed"
                    && let Some([item]) = c["items"].as_array().map(Vec::as_slice)
                    && item.as_object().is_some_and(|m| m.len() == 1)
                    && let Some(id) = item["items"].as_str()
                {
                    if let Some(tag) = id.strip_prefix('#') {
                        tagged_items.entry(ns(tag)).or_default().push(listener);
                    } else if let Some(id) = ItemId::from_name(&ns(id)) {
                        items[id.0 as usize].push(listener);
                    }
                    continue;
                }
            }
            let listeners = match subject_key(&trigger, c) {
                Some(SubjectKey::Structure(id)) => {
                    structures.push(out.str_shared(id));
                    listener.structure = structures.len() as u16;
                    triggers.entry(trigger).or_default().push(listener);
                    continue;
                }
                Some(SubjectKey::Indexed(id, exact)) => {
                    let index = if trigger == "minecraft:location" {
                        &mut biomes
                    } else {
                        &mut victims
                    };
                    let list = index.entry(ns(id)).or_default();
                    if exact {
                        list.push(listener);
                        continue;
                    }
                    list
                }
                None => triggers.entry(trigger).or_default(),
            };
            if !c.is_null() {
                let mut bytes = Vec::new();
                if !c.is_object() {
                    return Err(invalid());
                }
                super::nbt::write_root(c, &mut bytes).ok_or_else(invalid)?;
                predicates.push(out.slice_shared(&bytes));
                listener.predicate = predicates.len() as u16;
            }
            listeners.push(listener);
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
                if !groups.is_empty() {
                    groups.push(NONE);
                }
                for name in group {
                    let offset = criteria
                        .keys()
                        .position(|k| name == k)
                        .ok_or_else(invalid)?;
                    used[offset] = true;
                    groups.push(first + offset as u16);
                }
            }
            if used.contains(&false) {
                return Err(invalid());
            }
        } else {
            for id in first..end {
                if id != first {
                    groups.push(NONE);
                }
                groups.push(id);
            }
        }
        let rewards = &doc["rewards"];
        let ids = |key: &str| {
            rewards[key]
                .as_array()
                .into_iter()
                .flatten()
                .map(|id| id.as_str().ok_or_else(invalid))
                .collect::<Result<Vec<_>, Error>>()
        };
        let recipes = ids("recipes")?
            .into_iter()
            .filter_map(recipe)
            .map(|index| index as u16)
            .collect::<Vec<_>>();
        let loot = ids("loot")?
            .into_iter()
            .map(|id| extra.str_shared(&ns(id)))
            .collect::<Vec<_>>();
        let display = &doc["display"];
        let mut bytes = Vec::new();
        if !display.is_null() {
            super::nbt::write_root(display, &mut bytes).ok_or_else(invalid)?;
        }
        entries.push(Entry {
            id: out.str(&file.id),
            requirements: out.slice(&groups),
            recipe: recipes.first().copied().unwrap_or(NONE),
            branch: NONE,
            first,
            end,
            parent,
            details: NONE,
        });
        details.push(Details {
            other_recipes: extra.slice(recipes.get(1..).unwrap_or_default()),
            loot: extra.slice(&loot),
            function: extra.str_shared(rewards["function"].as_str().unwrap_or("")),
            experience: rewards["experience"].as_i64().unwrap_or(0) as i32,
            display: extra.slice(&bytes),
            hidden: u8::from(display["hidden"] == true),
            telemetry: u8::from(doc["sends_telemetry_event"] == true),
            x: 0.,
            y: 0.,
            _padding: 0,
        });
    }
    layout(&entries, &children, &mut details)?;
    let empty = extra.str_shared("");
    let mut branches = Vec::new();
    let mut deferred = Vec::new();
    for ((entry, kids), d) in entries.iter_mut().zip(children).zip(details) {
        if !kids.is_empty() {
            entry.branch = checked(branches.len())?;
            branches.push(out.slice(&kids));
        }
        if !d.other_recipes.is_empty()
            || !d.display.is_empty()
            || d.telemetry != 0
            || !d.loot.is_empty()
            || d.function != empty
            || d.experience != 0
        {
            entry.details = checked(deferred.len())?;
            deferred.push(d);
        }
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
    let tagged_items = index(tagged_items);
    let blocks = index(blocks);
    let biomes = index(biomes);
    let victims = index(victims);
    let recipes = recipes
        .iter()
        .map(|list| out.slice(list))
        .collect::<Vec<_>>();
    let items = items.iter().map(|list| out.slice(list)).collect::<Vec<_>>();
    Ok((
        Root {
            entries: out.slice(&entries),
            branches: out.slice(&branches),
            names: out.slice(&names),
            strings: out.slice(&strings),
            triggers,
            tagged_items,
            blocks,
            biomes,
            victims,
            recipes: out.slice(&recipes),
            items: out.slice(&items),
            predicates: out.slice(&predicates),
            structures: out.slice(&structures),
        },
        extra.slice(&deferred),
    ))
}

/// Pack sibling subtrees a row apart wherever their columns overlap.
/// Each outline is stored deepest column first so a chain just pushes
/// one column per node. Coordinates are relative until the final walk.
fn layout(entries: &[Entry], children: &[Vec<u16>], details: &mut [Details]) -> Result<(), Error> {
    let mut order = Vec::new();
    for (i, entry) in entries.iter().enumerate() {
        if entry.parent == NONE {
            order.push(i);
        }
    }
    let mut at = 0;
    while let Some(&i) = order.get(at) {
        order.extend(children[i].iter().map(|&child| child as usize));
        at += 1;
    }
    if order.len() != entries.len() {
        return Err(Error::new("cycle in advancement parents"));
    }

    let mut outlines = vec![Vec::<(f32, f32)>::new(); entries.len()];
    for &i in order.iter().rev() {
        let mut outline = Vec::new();
        let mut shift = 0.;
        for &child in &children[i] {
            let child = child as usize;
            let next = std::mem::take(&mut outlines[child]);
            if next.is_empty() {
                continue;
            }
            if outline.is_empty() {
                outline = next;
                continue;
            }
            shift = outline
                .iter()
                .rev()
                .zip(next.iter().rev())
                .map(|((_, bottom), (top, _))| bottom + 1. - top)
                .fold(0., f32::max);
            details[child].y = shift;
            for ((_, bottom), (_, end)) in outline.iter_mut().rev().zip(next.iter().rev()) {
                *bottom = end + shift;
            }
            if next.len() > outline.len() {
                let tail = &next[..next.len() - outline.len()];
                outline.splice(..0, tail.iter().map(|(lo, hi)| (lo + shift, hi + shift)));
            }
        }
        if !details[i].display.is_empty() {
            let centre = shift * 0.5;
            if centre != 0. {
                for &child in &children[i] {
                    details[child as usize].y -= centre;
                }
                for (lo, hi) in &mut outline {
                    *lo -= centre;
                    *hi -= centre;
                }
            }
            outline.push((0., 0.));
        }
        outlines[i] = outline;
    }
    for i in order {
        let parent = entries[i].parent;
        if parent == NONE {
            details[i].y = -outlines[i].iter().map(|&(lo, _)| lo).fold(0., f32::min);
        } else {
            let parent = details[parent as usize];
            details[i].x = parent.x + f32::from(!parent.display.is_empty());
            details[i].y += parent.y;
        }
    }
    Ok(())
}

fn root() -> View<Root> {
    if let Some(views) = current().advancements {
        return views.index;
    }
    static ROOT: OnceLock<View<Root>> = OnceLock::new();
    *ROOT.get_or_init(|| super::section(|r| r.advancements.index))
}

/// The forest that a player's progress is numbered by. Progress keeps it, so
/// it can still be read and saved after a reload has renumbered everything.
#[derive(Clone, Copy)]
pub struct Tree(View<Root>);

impl PartialEq for Tree {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(&*self.0, &*other.0)
    }
}

impl Tree {
    pub fn current() -> Self {
        Self(root())
    }
    pub fn count(self) -> usize {
        self.0.entries.len()
    }
    pub fn criterion_count(self) -> usize {
        self.0.names.len()
    }
    pub fn criterion_name(self, i: u16) -> &'static str {
        let r = self.0;
        r.str(r.slice(r.strings)[r.slice(r.names)[i as usize] as usize])
    }
    pub fn find(self, id: &str) -> Option<u16> {
        let r = self.0;
        r.slice(r.entries)
            .binary_search_by_key(&id, |e| r.str(e.id))
            .ok()
            .map(|i| i as u16)
    }
    /// The rewards and display of an advancement are only there while its
    /// forest is the current one.
    pub fn get(self, i: u16) -> Advancement {
        Advancement(
            self.0
                .image()
                .view(&self.0.slice(self.0.entries)[i as usize]),
        )
    }
}

pub fn count() -> usize {
    Tree::current().count()
}
pub fn criterion_name(i: u16) -> &'static str {
    Tree::current().criterion_name(i)
}
pub fn find(id: &str) -> Option<u16> {
    Tree::current().find(id)
}

#[derive(Clone, Copy)]
pub struct Advancement(View<Entry>);

pub fn get(i: u16) -> Advancement {
    Tree::current().get(i)
}

impl Advancement {
    fn details(self) -> Option<View<Details>> {
        if self.0.details == NONE {
            return None;
        }
        static DETAILS: OnceLock<View<Span<Details>>> = OnceLock::new();
        let views = current().advancements;
        let d = views
            .map(|views| views.details)
            .unwrap_or_else(|| *DETAILS.get_or_init(|| super::section(|r| r.advancements.details)));
        Some(d.image().view(&d.slice(*d)[self.0.details as usize]))
    }
    pub fn id(self) -> &'static str {
        self.0.str(self.0.id)
    }
    pub fn parent(self) -> Option<u16> {
        (self.0.parent != NONE).then_some(self.0.parent)
    }
    pub fn children(self) -> &'static [u16] {
        let r = root();
        r.slice(r.branches)
            .get(self.0.branch as usize)
            .map_or(&[], |&kids| r.slice(kids))
    }
    pub fn criteria(self) -> Range<u16> {
        self.0.first..self.0.end
    }
    pub fn requirements(self) -> impl Iterator<Item = &'static [u16]> {
        self.0.slice(self.0.requirements).split(|&c| c == NONE)
    }
    pub fn display(self) -> &'static [u8] {
        self.details().map_or(&[], |d| d.slice(d.display))
    }
    pub fn hidden(self) -> bool {
        self.details().is_some_and(|d| d.hidden != 0)
    }
    pub fn telemetry(self) -> bool {
        self.details().is_some_and(|d| d.telemetry != 0)
    }
    pub fn position(self) -> [f32; 2] {
        self.details().map_or([0., 0.], |d| [d.x, d.y])
    }
    pub fn experience(self) -> i32 {
        self.details().map_or(0, |d| d.experience)
    }
    pub fn recipes(self) -> impl Iterator<Item = u16> {
        let first = (self.0.recipe != NONE).then_some(self.0.recipe);
        first.into_iter().chain(
            self.details()
                .into_iter()
                .flat_map(|d| d.slice(d.other_recipes).iter().copied()),
        )
    }
    pub fn loot(self) -> impl Iterator<Item = &'static str> {
        self.details()
            .into_iter()
            .flat_map(|d| d.slice(d.loot).iter().map(move |&id| d.str(id)))
    }
    pub fn function(self) -> Option<&'static str> {
        let d = self.details()?;
        let id = d.str(d.function);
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
pub fn for_recipe(index: u16) -> &'static [Listener] {
    let r = root();
    r.slice(r.slice(r.recipes)[index as usize])
}
pub fn for_block(id: &str) -> &'static [Listener] {
    lookup(root().blocks, id)
}
/// Both lists are in criterion order. Preserve that order for rewards and announcements.
fn candidates(
    groups: Span<Trigger>,
    id: &str,
    trigger: &str,
) -> impl Iterator<Item = &'static Listener> {
    let mut keyed = lookup(groups, id).iter().peekable();
    let mut generic = listeners(trigger).iter().peekable();
    std::iter::from_fn(move || match (keyed.peek(), generic.peek()) {
        (Some(a), Some(b)) if a.criterion < b.criterion => keyed.next(),
        (_, Some(_)) => generic.next(),
        _ => keyed.next(),
    })
}
pub fn for_biome(id: &str) -> impl Iterator<Item = &'static Listener> {
    candidates(root().biomes, id, "minecraft:location")
}
pub fn for_kill(id: &str) -> impl Iterator<Item = &'static Listener> {
    candidates(root().victims, id, "minecraft:player_killed_entity")
}
pub fn for_item(item: ItemId) -> impl Iterator<Item = &'static Listener> {
    let r = root();
    let direct = r
        .slice(r.items)
        .get(item.0 as usize)
        .map_or(&[][..], |&s| r.slice(s));
    let tagged = r
        .slice(r.tagged_items)
        .iter()
        .filter(move |group| {
            TagKey::lookup("minecraft:item", r.str(group.id))
                .is_some_and(|tag| tag.contains(item.0))
        })
        .flat_map(move |group| r.slice(group.listeners));
    direct.iter().chain(tagged)
}

impl Listener {
    /// Only decode a predicate after the player passes the progress check.
    pub fn conditions(self) -> Conditions {
        let Some(idx) = self.predicate.checked_sub(1) else {
            let Some(i) = self.structure.checked_sub(1) else {
                return Conditions::Always;
            };
            let r = root();
            return Conditions::Structure(r.str(r.slice(r.structures)[i as usize]));
        };
        let r = root();
        Conditions::Predicate(
            read_network(
                r.slice(r.slice(r.predicates)[idx as usize]),
                Limits::network(),
            )
            .expect("baked predicate")
            .into_compound()
            .expect("predicate object"),
        )
    }
}
