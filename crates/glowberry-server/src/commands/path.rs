//! Paths into NBT: what one finds, makes, sets and takes away. Built to the
//! datapack probe's `paths` and `edits` recordings.

use super::{CommandError, arguments::Cursor, snbt};
use crate::game::storage::lock::subset;
use glowberry_nbt::{Compound, Tag};
use std::{borrow::Cow, rc::Rc};

type Found<T> = Result<T, CommandError>;

/// Read once, before a selector can fork the command.
#[derive(PartialEq)]
pub(in crate::game) struct Path {
    pub raw: Box<str>,
    /// Each step, with where it ends in `raw` for naming what wasn't there.
    steps: Vec<(Step, usize)>,
}

#[derive(PartialEq)]
enum Step {
    /// The whole thing, if it matches.
    Root(Compound),
    Key(Box<str>),
    Matching(Box<str>, Compound),
    One(i32),
    All,
    Filter(Compound),
}

impl Path {
    pub(super) fn parse(reader: &mut Cursor<'_>) -> Found<Rc<Self>> {
        let start = reader.pos;
        let mut steps = Vec::new();
        while !matches!(reader.peek(), None | Some(' ')) {
            let step = Step::parse(reader, steps.is_empty())?;
            steps.push((step, reader.pos - start));
            if let Some(next) = reader.peek()
                && !matches!(next, ' ' | '[' | '{')
                && !reader.eat('.')
            {
                return Err(CommandError::with_args(
                    "parsing.expected",
                    [".".to_owned().into()],
                    Some(reader.pos),
                ));
            }
        }
        if steps.is_empty() {
            return Err(reader.error("arguments.nbtpath.node.invalid"));
        }
        Ok(Rc::new(Self {
            raw: reader.input[start..reader.pos].into(),
            steps,
        }))
    }

    /// The error for a path that stops finding anything after `steps`.
    fn missing(&self, steps: usize) -> CommandError {
        let end = self.steps[steps.min(self.steps.len() - 1)].1;
        CommandError::with_args(
            "arguments.nbtpath.nothing_found",
            [self.raw[..end].to_owned().into()],
            None,
        )
    }

    /// Everything the path finds inside `root`, or how far it got.
    fn search<'a>(&self, root: &'a Tag) -> Result<Vec<Cow<'a, Tag>>, usize> {
        let mut found = vec![Cow::Borrowed(root)];
        for (i, (step, _)) in self.steps.iter().enumerate() {
            let mut next = Vec::new();
            for tag in found {
                // A number out of a typed array holds nothing.
                if let Cow::Borrowed(tag) = tag {
                    step.find(tag, &mut next);
                }
            }
            if next.is_empty() {
                return Err(i);
            }
            found = next;
        }
        Ok(found)
    }

    pub(super) fn find<'a>(&self, root: &'a Tag) -> Found<Vec<Cow<'a, Tag>>> {
        self.search(root).map_err(|steps| self.missing(steps))
    }

    pub(super) fn count(&self, root: &Tag) -> usize {
        self.search(root).map_or(0, |found| found.len())
    }

    /// The one thing the path finds inside `root`.
    pub(super) fn only<'a>(&self, root: &'a Tag) -> Found<Cow<'a, Tag>> {
        let mut found = self.find(root)?;
        if found.len() > 1 {
            return Err(CommandError::new("commands.data.get.multiple"));
        }
        Ok(found.remove(0))
    }

    /// Refuses a write that would nest deeper than a file can hold.
    pub(super) fn check_depth(&self, values: &[Tag]) -> Found<()> {
        let deepest = values.iter().map(depth).max().unwrap_or(0);
        if self.steps.len() + deepest >= snbt::DEPTH {
            return Err(CommandError::new("arguments.nbtpath.too_deep"));
        }
        Ok(())
    }

    /// Refuses a write that would take more than its share of memory.
    pub(super) fn check_growth(&self, root: &Tag, values: &[Tag]) -> Found<()> {
        const MOST: usize = 128 << 20;
        let size: usize = values.iter().map(size).sum();
        // Places are only worth counting for something that isn't small.
        if size > 4096 && size.saturating_mul(self.count(root).max(1)) > MOST {
            return Err(CommandError::new("arguments.nbtpath.too_large"));
        }
        Ok(())
    }

    /// Goes through `steps`, making what is missing, and hands `end` each
    /// tag they lead to. Returns how many steps found something.
    fn walk(
        steps: &[(Step, usize)],
        tag: &mut Tag,
        last: Option<&Tag>,
        end: &mut dyn FnMut(&mut Tag) -> Found<()>,
    ) -> Found<usize> {
        let Some(((step, _), rest)) = steps.split_first() else {
            end(tag)?;
            return Ok(0);
        };
        let missing = match (rest.first(), last) {
            (_, None) => None,
            (None, Some(last)) => Some(last.clone()),
            (Some((next, _)), _) => Some(next.holder()),
        };
        let mut reached = 0;
        step.visit(tag, missing, &mut |tag| {
            reached = reached.max(1 + Self::walk(rest, tag, last, end)?);
            Ok(())
        })?;
        Ok(reached)
    }

    /// Sets everything the path leads to and counts what changed.
    pub(super) fn set(&self, root: &mut Tag, value: &Tag) -> Found<usize> {
        let ((last, _), parents) = self.steps.split_last().expect("a path has a step");
        let mut changed = 0;
        let reached = Self::walk(parents, root, Some(&last.holder()), &mut |tag| {
            changed += last.set(tag, value);
            Ok(())
        })?;
        if reached < parents.len() {
            return Err(self.missing(reached));
        }
        Ok(changed)
    }

    /// Hands `edit` everything the path leads to and counts what it changed.
    /// What is missing is made from `missing` first, in every place, so it
    /// stays even if an edit then fails.
    pub(super) fn edit(
        &self,
        root: &mut Tag,
        missing: &Tag,
        mut edit: impl FnMut(&mut Tag) -> Found<bool>,
    ) -> Found<usize> {
        let reached = Self::walk(&self.steps, root, Some(missing), &mut |_| Ok(()))?;
        if reached + 1 < self.steps.len() {
            return Err(self.missing(reached));
        }
        let mut changed = 0;
        Self::walk(&self.steps, root, None, &mut |tag| {
            changed += usize::from(edit(tag)?);
            Ok(())
        })?;
        Ok(changed)
    }

    /// Takes out everything the path finds, and counts it.
    pub(super) fn remove(&self, root: &mut Tag) -> usize {
        let ((last, _), parents) = self.steps.split_last().expect("a path has a step");
        let mut removed = 0;
        let walked = Self::walk(parents, root, None, &mut |tag| {
            removed += last.remove(tag);
            Ok(())
        });
        debug_assert!(walked.is_ok());
        removed
    }
}

/// How many lists and compounds sit around the deepest thing in `tag`. An
/// empty one has nothing in it to count.
fn depth(tag: &Tag) -> usize {
    match tag {
        Tag::List(list) => list.iter().map(|tag| 1 + depth(tag)).max(),
        Tag::Compound(fields) => fields.iter().map(|(_, tag)| 1 + depth(tag)).max(),
        _ => None,
    }
    .unwrap_or(0)
}

/// About how much memory `tag` takes.
fn size(tag: &Tag) -> usize {
    size_of::<Tag>()
        + match tag {
            Tag::String(text) => text.len(),
            Tag::List(list) => list.iter().map(size).sum(),
            Tag::Compound(fields) => fields
                .iter()
                .map(|(key, tag)| 32 + key.len() + size(tag))
                .sum(),
            Tag::ByteArray(list) => list.len(),
            Tag::IntArray(list) => list.len() * 4,
            Tag::LongArray(list) => list.len() * 8,
            _ => 0,
        }
}

/// Whether a list of any kind has a place for `value`.
pub(super) fn holds(list: &Tag, value: &Tag) -> bool {
    matches!(list, Tag::List(_)) || value.as_double().is_some()
}

fn matches(filter: &Compound, tag: &Tag) -> bool {
    tag.as_compound().is_some_and(|data| {
        filter
            .iter()
            .all(|(key, want)| data.get(key).is_some_and(|tag| subset(want, tag)))
    })
}

/// Where an index from either end lands in a list of `len`.
fn position(index: i32, len: usize) -> Option<usize> {
    let at = if index < 0 {
        len.checked_add_signed(index as isize)?
    } else {
        index as usize
    };
    (at < len).then_some(at)
}

/// A list of any kind, one item at a time.
pub(super) fn items(tag: &Tag) -> Option<usize> {
    match tag {
        Tag::List(list) => Some(list.len()),
        Tag::ByteArray(list) => Some(list.len()),
        Tag::IntArray(list) => Some(list.len()),
        Tag::LongArray(list) => Some(list.len()),
        _ => None,
    }
}

fn item(tag: &Tag, at: usize) -> Cow<'_, Tag> {
    match tag {
        Tag::List(list) => Cow::Borrowed(&list[at]),
        Tag::ByteArray(list) => Cow::Owned(Tag::Byte(list[at])),
        Tag::IntArray(list) => Cow::Owned(Tag::Int(list[at])),
        Tag::LongArray(list) => Cow::Owned(Tag::Long(list[at])),
        _ => unreachable!("only lists have items"),
    }
}

/// Puts `values` in a list of any kind in place of what is in `range`. One
/// that doesn't fit a typed array is left out. Returns how many went in.
pub(super) fn splice(tag: &mut Tag, range: std::ops::Range<usize>, values: &[Tag]) -> usize {
    fn put<T: Copy>(
        list: &mut Box<[T]>,
        range: std::ops::Range<usize>,
        values: impl Iterator<Item = T>,
    ) -> usize {
        let mut all = std::mem::take(list).into_vec();
        let before = all.len() - range.len();
        all.splice(range, values);
        let added = all.len() - before;
        *list = all.into();
        added
    }
    let numbers = values.iter();
    match tag {
        Tag::List(list) => {
            let mut all = std::mem::take(list).into_vec();
            all.splice(range, values.iter().cloned());
            *list = all.into();
            values.len()
        }
        Tag::ByteArray(list) => put(list, range, numbers.filter_map(Tag::as_byte)),
        Tag::IntArray(list) => put(list, range, numbers.filter_map(Tag::as_int)),
        Tag::LongArray(list) => put(list, range, numbers.filter_map(Tag::as_long)),
        _ => 0,
    }
}

impl Step {
    fn parse(reader: &mut Cursor<'_>, first: bool) -> Found<Self> {
        const INVALID: &str = "arguments.nbtpath.node.invalid";
        match reader.peek() {
            Some('{') if first => Ok(Self::Root(snbt::parse_compound(reader)?)),
            Some('[') => {
                reader.read();
                let step = match reader.peek() {
                    Some(']') => Self::All,
                    Some('{') => Self::Filter(snbt::parse_compound(reader)?),
                    _ => Self::One(reader.whole()?),
                };
                if !reader.eat(']') {
                    return Err(CommandError::with_args(
                        "parsing.expected",
                        ["]".to_owned().into()],
                        Some(reader.pos),
                    ));
                }
                Ok(step)
            }
            quote => {
                let key: Box<str> = if matches!(quote, Some('"' | '\'')) {
                    reader.string()?.into()
                } else {
                    let rest = reader.rest();
                    let end = rest
                        .find([' ', '"', '\'', '[', ']', '.', '{', '}'])
                        .unwrap_or(rest.len());
                    reader.pos += end;
                    rest[..end].into()
                };
                if key.is_empty() {
                    return Err(reader.error(INVALID));
                }
                Ok(if reader.peek() == Some('{') {
                    Self::Matching(key, snbt::parse_compound(reader)?)
                } else {
                    Self::Key(key)
                })
            }
        }
    }

    /// An empty tag of the kind this step looks into.
    fn holder(&self) -> Tag {
        match self {
            Self::Root(_) | Self::Key(_) | Self::Matching(..) => Compound::new().into(),
            Self::One(_) | Self::All | Self::Filter(_) => Vec::<Tag>::new().into(),
        }
    }

    fn find<'a>(&self, tag: &'a Tag, out: &mut Vec<Cow<'a, Tag>>) {
        match self {
            Self::Root(filter) => out.extend(matches(filter, tag).then_some(Cow::Borrowed(tag))),
            Self::Key(key) => {
                let child = tag.as_compound().and_then(|data| data.get(key));
                out.extend(child.map(Cow::Borrowed));
            }
            Self::Matching(key, filter) => {
                let child = tag.as_compound().and_then(|data| data.get(key));
                out.extend(child.filter(|tag| matches(filter, tag)).map(Cow::Borrowed));
            }
            Self::One(index) => {
                let at = items(tag).and_then(|len| position(*index, len));
                out.extend(at.map(|at| item(tag, at)));
            }
            Self::All => out.extend((0..items(tag).unwrap_or(0)).map(|at| item(tag, at))),
            Self::Filter(filter) => {
                let list = tag.as_list().unwrap_or_default();
                out.extend(
                    list.iter()
                        .filter(|tag| matches(filter, tag))
                        .map(Cow::Borrowed),
                );
            }
        }
    }

    /// Hands `next` each child this step leads to. With something to put
    /// there it makes one where none is, if a write could have.
    fn visit(
        &self,
        tag: &mut Tag,
        missing: Option<Tag>,
        next: &mut dyn FnMut(&mut Tag) -> Found<()>,
    ) -> Found<()> {
        match self {
            Self::Root(filter) => {
                if matches(filter, tag) {
                    next(tag)?;
                }
            }
            Self::Key(key) => {
                let Some(data) = tag.as_compound_mut() else {
                    return Ok(());
                };
                if let Some(missing) = missing
                    && !data.contains(key)
                {
                    data.insert(key.as_ref(), missing);
                }
                if let Some(child) = data.get_mut(key) {
                    next(child)?;
                }
            }
            Self::Matching(key, filter) => {
                let Some(data) = tag.as_compound_mut() else {
                    return Ok(());
                };
                if missing.is_some() && !data.contains(key) {
                    data.insert(key.as_ref(), filter.clone());
                }
                if let Some(child) = data.get_mut(key).filter(|tag| matches(filter, tag)) {
                    next(child)?;
                }
            }
            Self::One(_) | Self::All => {
                let Some(mut len) = items(tag) else {
                    return Ok(());
                };
                let range = if let Self::One(index) = self {
                    position(*index, len).map_or(0..0, |at| at..at + 1)
                } else {
                    if len == 0
                        && let Some(missing) = missing
                    {
                        len = splice(tag, 0..0, &[missing]);
                    }
                    0..len
                };
                for at in range {
                    if let Tag::List(list) = tag {
                        next(&mut list[at])?;
                    } else {
                        // A number has nothing in it to change.
                        next(&mut item(tag, at).into_owned())?;
                    }
                }
            }
            Self::Filter(filter) => {
                let Tag::List(list) = tag else {
                    return Ok(());
                };
                if missing.is_some() && !list.iter().any(|tag| matches(filter, tag)) {
                    let mut all = std::mem::take(list).into_vec();
                    all.push(filter.clone().into());
                    *list = all.into();
                }
                for child in list.iter_mut().filter(|tag| matches(filter, tag)) {
                    next(child)?;
                }
            }
        }
        Ok(())
    }

    /// Sets what this step leads to inside `tag` and counts what changed.
    fn set(&self, tag: &mut Tag, value: &Tag) -> usize {
        match self {
            Self::Root(_) => 0,
            Self::Key(key) => {
                let Some(data) = tag.as_compound_mut() else {
                    return 0;
                };
                if data.get(key) == Some(value) {
                    return 0;
                }
                data.insert(key.as_ref(), value.clone());
                1
            }
            Self::Matching(key, filter) => {
                let old = tag.as_compound_mut().and_then(|data| data.get_mut(key));
                replace(old.filter(|old| matches(filter, old)), value)
            }
            Self::One(index) => {
                let Some(at) = items(tag).and_then(|len| position(*index, len)) else {
                    return 0;
                };
                if *item(tag, at) == *value {
                    return 0;
                }
                if let Tag::List(list) = tag {
                    list[at] = value.clone();
                    return 1;
                }
                if value.as_double().is_none() {
                    return 0;
                }
                splice(tag, at..at + 1, std::slice::from_ref(value))
            }
            Self::All => {
                let Some(len) = items(tag) else {
                    return 0;
                };
                if len == 0 {
                    return splice(tag, 0..0, std::slice::from_ref(value));
                }
                let changed = (0..len).filter(|&at| *item(tag, at) != *value).count();
                // A typed array loses everything to a value it can't hold.
                if changed > 0 && splice(tag, 0..len, &vec![value.clone(); len]) == 0 {
                    return 0;
                }
                changed
            }
            Self::Filter(filter) => {
                let Tag::List(list) = tag else {
                    return 0;
                };
                if list.is_empty() {
                    *list = vec![value.clone()].into();
                    return 1;
                }
                list.iter_mut()
                    .filter(|tag| matches(filter, tag))
                    .map(|old| replace(Some(old), value))
                    .sum()
            }
        }
    }

    fn remove(&self, tag: &mut Tag) -> usize {
        match self {
            Self::Root(_) => 0,
            Self::Key(key) => tag
                .as_compound_mut()
                .and_then(|data| data.remove(key))
                .map_or(0, |_| 1),
            Self::Matching(key, filter) => {
                let Some(data) = tag.as_compound_mut() else {
                    return 0;
                };
                if !data.get(key).is_some_and(|tag| matches(filter, tag)) {
                    return 0;
                }
                data.remove(key);
                1
            }
            Self::One(index) => {
                let Some(at) = items(tag).and_then(|len| position(*index, len)) else {
                    return 0;
                };
                splice(tag, at..at + 1, &[]);
                1
            }
            Self::All => {
                let len = items(tag).unwrap_or(0);
                splice(tag, 0..len, &[]);
                len
            }
            Self::Filter(filter) => {
                let Tag::List(list) = tag else {
                    return 0;
                };
                let before = list.len();
                let mut all = std::mem::take(list).into_vec();
                all.retain(|tag| !matches(filter, tag));
                *list = all.into();
                before - list.len()
            }
        }
    }
}

fn replace(old: Option<&mut Tag>, value: &Tag) -> usize {
    match old {
        Some(old) if *old != *value => {
            *old = value.clone();
            1
        }
        _ => 0,
    }
}
