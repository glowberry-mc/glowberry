//! The functions of the enabled packs, checked once and kept as text.
//!
//! Every name and distinct line is stored once in a single string. A line
//! costs eight bytes on top of its text, where keeping its parsed arguments
//! would cost hundreds, and running one parses it again.

use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap, HashSet},
};

use super::{super::*, macros};
use crate::packs::{FunctionFile, FunctionFiles};

/// The longest command a line can hold, continuations included.
const MAX_COMMAND: usize = 2_000_000;

#[derive(Clone, Copy)]
struct Span {
    start: u32,
    len: u32,
}

/// A name and the run of `lines` or `members` that belongs to it.
struct Entry {
    name: Span,
    first: u32,
    count: u32,
}

pub(in crate::game::commands) struct Library {
    text: Box<str>,
    /// Lines of every function in turn. A macro line keeps its `$`.
    lines: Box<[Span]>,
    /// Sorted by name, as are the tags.
    functions: Box<[Entry]>,
    /// The functions of every tag in turn.
    members: Box<[u32]>,
    tags: Box<[Entry]>,
}

impl Library {
    /// Compiles the packs' files. What doesn't load is logged and left out,
    /// as in vanilla. `None` when nothing is left.
    pub(super) fn load(files: &FunctionFiles, dispatcher: &Dispatcher, level: u8) -> Option<Self> {
        let mut writer = Writer::default();
        let mut functions = Vec::new();
        for file in &files.functions {
            let first = writer.lines.len();
            let source = String::from_utf8_lossy(&file.bytes);
            let compiled = compile(
                &source,
                |line| {
                    let span = writer.intern(line);
                    writer.lines.push(span);
                },
                dispatcher,
                level,
            );
            if let Err(error) = compiled {
                writer.lines.truncate(first);
                tracing::error!("Failed to load function {}: {error}", file.id);
                continue;
            }
            functions.push(Entry {
                name: writer.intern(&file.id),
                first: first as u32,
                count: (writer.lines.len() - first) as u32,
            });
        }
        // The files come sorted by id.
        let index = |id: &str| {
            functions
                .binary_search_by(|entry: &Entry| writer.get(entry.name).cmp(id))
                .ok()
                .map(|index| index as u32)
        };
        let resolved = tags(&files.tags, index);
        let mut members = Vec::new();
        let tags: Box<[_]> = resolved
            .into_iter()
            .map(|(id, functions)| {
                let first = members.len() as u32;
                members.extend_from_slice(&functions);
                Entry {
                    name: writer.intern(&id),
                    first,
                    count: functions.len() as u32,
                }
            })
            .collect();
        if functions.is_empty() && tags.is_empty() {
            return None;
        }
        Some(Self {
            text: writer.text.into(),
            lines: writer.lines.into(),
            functions: functions.into(),
            members: members.into(),
            tags,
        })
    }

    fn text(&self, span: Span) -> &str {
        &self.text[span.start as usize..][..span.len as usize]
    }

    fn find<'a>(&self, entries: &'a [Entry], id: &str) -> Option<(usize, &'a Entry)> {
        let index = entries
            .binary_search_by(|entry| self.text(entry.name).cmp(id))
            .ok()?;
        Some((index, &entries[index]))
    }

    pub(super) fn function(&self, id: &str) -> Option<u32> {
        self.find(&self.functions, id)
            .map(|(index, _)| index as u32)
    }

    pub(super) fn tag(&self, id: &str) -> Option<&[u32]> {
        let (_, tag) = self.find(&self.tags, id)?;
        Some(&self.members[tag.first as usize..][..tag.count as usize])
    }

    pub(in crate::game::commands) fn name(&self, function: u32) -> &str {
        self.text(self.functions[function as usize].name)
    }

    pub(in crate::game::commands) fn len(&self, function: u32) -> u32 {
        self.functions[function as usize].count
    }

    pub(in crate::game::commands) fn line(&self, function: u32, line: u32) -> &str {
        let entry = &self.functions[function as usize];
        self.text(self.lines[(entry.first + line) as usize])
    }

    pub(super) fn is_macro(&self, function: u32) -> bool {
        (0..self.len(function)).any(|line| self.line(function, line).starts_with('$'))
    }

    /// Names of the functions, then of the tags.
    pub(super) fn names(&self) -> (impl Iterator<Item = &str>, impl Iterator<Item = &str>) {
        let name = |entry: &Entry| self.text(entry.name);
        (self.functions.iter().map(name), self.tags.iter().map(name))
    }

    #[cfg(test)]
    pub(super) fn heap(&self) -> usize {
        self.text.len()
            + size_of_val(&*self.lines)
            + size_of_val(&*self.functions)
            + size_of_val(&*self.members)
            + size_of_val(&*self.tags)
    }
}

/// Collects text, storing a repeated string once.
#[derive(Default)]
struct Writer {
    text: String,
    seen: HashMap<Box<str>, Span>,
    lines: Vec<Span>,
}

impl Writer {
    fn intern(&mut self, text: &str) -> Span {
        if let Some(&span) = self.seen.get(text) {
            return span;
        }
        let span = Span {
            start: u32::try_from(self.text.len()).expect("under 4 GiB of functions"),
            len: text.len() as u32,
        };
        self.text.push_str(text);
        self.seen.insert(text.into(), span);
        span
    }

    fn get(&self, span: Span) -> &str {
        &self.text[span.start as usize..][..span.len as usize]
    }
}

/// Java's idea of blank ends of a line: anything up to a space.
fn trim(line: &str) -> &str {
    line.trim_matches(|ch| ch <= ' ')
}

/// Hands every command in a file to `keep`, or says why the file is refused.
fn compile(
    source: &str,
    mut keep: impl FnMut(&str),
    dispatcher: &Dispatcher,
    level: u8,
) -> Result<(), String> {
    let mut rest = Some(source);
    let mut number = 0;
    let mut next = || {
        let text = rest?;
        number += 1;
        let line = match text.find(['\n', '\r']) {
            Some(end) => {
                let after = &text[end..];
                rest = Some(after.strip_prefix("\r\n").unwrap_or(&after[1..]));
                &text[..end]
            }
            None => {
                rest = None;
                text
            }
        };
        Some((trim(line), number))
    };
    while let Some((line, number)) = next() {
        let mut line = Cow::Borrowed(line);
        while let Some(start) = line.strip_suffix('\\') {
            let (more, _) = next().ok_or("Line continuation at end of file")?;
            line = Cow::Owned(format!("{start}{more}"));
        }
        let length = line.encode_utf16().count();
        if length > MAX_COMMAND {
            return Err(format!("Command too long: {length} characters"));
        }
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(command) = line.strip_prefix('/') {
            let hint = if command.starts_with('/') {
                "if you intended to make a comment, use '#' not '//'".to_owned()
            } else {
                let name = command.split(' ').next().unwrap_or_default();
                format!("did you mean '{name}'? Do not use a preceding forwards slash.")
            };
            return Err(format!(
                "Unknown or invalid command '{line}' on line {number} ({hint})"
            ));
        }
        if let Some(command) = line.strip_prefix('$') {
            if !macros::valid(command) {
                return Err(format!("Can't parse function line {number}: '{command}'"));
            }
        } else if let Err(error) = dispatcher.check(&line, level) {
            return Err(format!("Whilst parsing command on line {number}: {error}"));
        }
        keep(&line);
    }
    Ok(())
}

/// One line of a tag file.
struct Member<'a> {
    /// A function, or another tag after a `#`.
    name: String,
    required: bool,
    pack: &'a str,
}

/// Works out which functions each tag holds. A tag missing something it
/// requires is dropped, and with it whatever requires that tag.
fn tags(
    files: &[FunctionFile],
    function: impl Fn(&str) -> Option<u32>,
) -> BTreeMap<String, Vec<u32>> {
    let mut waiting: BTreeMap<&str, Vec<Member<'_>>> = BTreeMap::new();
    for file in files {
        let fail = |reason: &str| {
            tracing::error!(
                "Couldn't read tag list {} in data pack {}: {reason}",
                file.id,
                file.pack
            );
        };
        let document: serde_json::Value = match serde_json::from_slice(&file.bytes) {
            Ok(document) => document,
            Err(error) => {
                fail(&error.to_string());
                continue;
            }
        };
        let members = waiting.entry(&file.id).or_default();
        let parsed = document["values"].as_array().and_then(|values| {
            values
                .iter()
                .map(|value| member(value, &file.pack))
                .collect::<Option<Vec<_>>>()
        });
        let Some(parsed) = parsed else {
            fail("it isn't a list of functions");
            continue;
        };
        if document["replace"] == true {
            members.clear();
        }
        members.extend(parsed);
    }

    let mut done: BTreeMap<String, Vec<u32>> = BTreeMap::new();
    // Each pass settles the tags whose own references are all settled. What
    // is left after the last goes round in a circle.
    let mut dropped = HashSet::new();
    loop {
        let settled = |name: &str| {
            done.contains_key(name) || dropped.contains(name) || !waiting.contains_key(name)
        };
        let ready: Vec<&str> = waiting
            .iter()
            .filter(|(_, members)| {
                members
                    .iter()
                    .filter_map(|member| member.name.strip_prefix('#'))
                    .all(settled)
            })
            .map(|(&id, _)| id)
            .collect();
        if ready.is_empty() {
            break;
        }
        for id in ready {
            let members = waiting.remove(id).expect("listed above");
            let mut found = Vec::new();
            let mut missing = Vec::new();
            for member in &members {
                match member.name.strip_prefix('#') {
                    Some(tag) => match done.get(tag) {
                        Some(functions) => found.extend_from_slice(functions),
                        None if member.required => missing.push(member),
                        None => {}
                    },
                    None => match function(&member.name) {
                        Some(function) => found.push(function),
                        None if member.required => missing.push(member),
                        None => {}
                    },
                }
            }
            if missing.is_empty() {
                let mut seen = HashSet::new();
                found.retain(|function| seen.insert(*function));
                done.insert(id.to_owned(), found);
            } else {
                refuse(id, &missing);
                dropped.insert(id.to_owned());
            }
        }
    }
    for (id, members) in &waiting {
        let circle: Vec<_> = members
            .iter()
            .filter(|member| {
                member
                    .name
                    .strip_prefix('#')
                    .is_some_and(|tag| waiting.contains_key(tag))
            })
            .collect();
        refuse(id, &circle);
    }
    done
}

fn refuse(id: &str, missing: &[&Member<'_>]) {
    let list: Vec<_> = missing
        .iter()
        .map(|member| format!("{} (from {})", member.name, member.pack))
        .collect();
    tracing::error!(
        "Couldn't load tag {id} as it is missing following references: {}",
        list.join(", ")
    );
}

/// A tag's entry: an id, or an object that can make it optional.
fn member<'a>(value: &serde_json::Value, pack: &'a str) -> Option<Member<'a>> {
    let (id, required) = match value {
        serde_json::Value::String(id) => (id.as_str(), true),
        value => (
            value["id"].as_str()?,
            match &value["required"] {
                serde_json::Value::Null => true,
                required => required.as_bool()?,
            },
        ),
    };
    let (mark, id) = id.strip_prefix('#').map_or(("", id), |id| ("#", id));
    let mut reader = Cursor::new(id, 0);
    let id = arguments::parse_resource_location(&mut reader).ok()?;
    if !reader.rest().is_empty() {
        return None;
    }
    Some(Member {
        name: format!("{mark}{}", arguments::normalise_id(id)),
        required,
        pack,
    })
}
