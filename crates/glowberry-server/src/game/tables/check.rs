//! Reads all that enabled packs define before any of it is put to use. What
//! gets past this can't fail later, name something that isn't there or go
//! round in circles.

use std::collections::HashMap;

use glowberry_data::{
    definitions::{self, Found, Kind},
    loot::{
        ConditionRecord, FunctionRecord, LootCondition, LootEntry, LootFunctionKind, LootList,
        LootTable,
    },
};

use super::{
    CACHE, Definition, Table,
    conditions::Test,
    decode::{Decoded, Decoder, Needs, file},
    functions::Changes,
    numbers::Number,
};

/// How far definitions can nest in all, through the ones they name. Each
/// level takes some of the stack.
const DEPTH: u32 = 256;

type Id = (Kind, Box<str>);

/// What one definition says of others.
#[derive(Default)]
struct Node {
    refs: Vec<(Kind, Box<str>, u16)>,
    needs: Needs,
    deepest: u16,
    /// What a table is for, if it says so and it is something vanilla knows.
    given: Option<Needs>,
}

impl From<Decoder> for Node {
    fn from(decoder: Decoder) -> Self {
        Self {
            refs: decoder.refs,
            needs: decoder.needs,
            deepest: decoder.deepest,
            given: None,
        }
    }
}

/// What it comes to with all that it names.
#[derive(Clone, Copy, Default)]
struct Whole {
    needs: Needs,
    depth: u32,
}

#[derive(Default)]
struct Graph {
    /// `None` while its own references are being followed.
    known: HashMap<Id, Option<Whole>>,
    open: Vec<Id>,
}

/// Checks everything the packs define, and that the packs left all that
/// vanilla's own tables name.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn check() -> Result<(), glowberry_bake::Error> {
    glowberry_data::reload::check_trades(|_, text| super::trades::read(text).map(drop))
        .and_then(|()| whole())
        .map_err(glowberry_bake::Error::new)
}

#[cfg(not(target_arch = "wasm32"))]
fn whole() -> Decoded<()> {
    let mut own = Vec::new();
    definitions::each(|kind, name, text| own.push((kind, Box::<str>::from(name), text.is_some())));
    if own.is_empty() {
        return Ok(());
    }
    let mut graph = Graph::default();
    let own = own.into_iter().filter(|(.., there)| *there);
    for (kind, name, _) in own {
        graph.visit(&(kind, name))?;
    }
    for kind in Kind::ALL {
        for name in definitions::stock_names(kind) {
            let id = (kind, name.into_boxed_str());
            if definitions::find(kind, &id.1, |found| found.is_some()) {
                graph.visit(&id)?;
            }
        }
    }
    Ok(())
}

/// What a definition in use asks of whatever uses it.
pub(super) fn needs(kind: Kind, name: &str) -> Needs {
    let id = (kind, Box::<str>::from(name));
    if let Some(known) = CACHE.with_borrow_mut(|cache| {
        cache.renew();
        cache.needs.get(&id).copied()
    }) {
        return known;
    }
    let needs = Graph::default().visit(&id).unwrap_or_default().needs;
    CACHE.with_borrow_mut(|cache| {
        cache.needs.insert(id, needs);
    });
    needs
}

/// Whether a definition asks for no more than a command of this context has.
pub(in crate::game) fn fits(kind: Kind, name: &str, context: &str) -> bool {
    let given = given(context).unwrap_or_default();
    needs(kind, name).beyond(given) == Needs::default()
}

/// Reads a definition a command writes out, and says whether it asks for no
/// more than the command has.
pub(in crate::game) fn inline<T: Definition>(
    tag: &glowberry_nbt::Tag,
    context: &str,
) -> Decoded<(T, bool)> {
    let mut decoder = Decoder::default();
    let read = T::written(&mut decoder, tag)?;
    let beyond = decoder.needs.beyond(given(context).unwrap_or_default());
    let fits = beyond == Needs::default()
        && decoder
            .refs
            .iter()
            .all(|(kind, name, _)| fits(*kind, name, context));
    Ok((read, fits))
}

impl Graph {
    fn visit(&mut self, id: &Id) -> Decoded<Whole> {
        match self.known.get(id) {
            Some(Some(known)) => return Ok(*known),
            Some(None) => {
                let start = self.open.iter().position(|open| open == id);
                let around = self.open[start.unwrap_or(0)..].iter().chain([id]);
                let names: Vec<_> = around.map(|(_, name)| &**name).collect();
                return Err(format!(
                    "{} goes round in circles: {}",
                    said(id),
                    names.join(" -> ")
                ));
            }
            None => {}
        }
        let why = |why| format!("{}: {why}", said(id));
        let node = node(id).map_err(why)?;
        self.known.insert(id.clone(), None);
        self.open.push(id.clone());
        let mut whole = Whole {
            needs: node.needs,
            depth: node.deepest.into(),
        };
        for (kind, name, at) in node.refs {
            // Before following it any further, for the sake of this stack.
            if self.open.len() as u32 >= DEPTH {
                return Err(why(format!("Nested more than {DEPTH} deep")));
            }
            let inner = self.visit(&(kind, name))?;
            whole.needs = whole.needs.and(inner.needs);
            whole.depth = whole.depth.max(u32::from(at) + inner.depth);
        }
        if whole.depth > DEPTH {
            return Err(why(format!("Nested more than {DEPTH} deep")));
        }
        if let Some(given) = node.given {
            let beyond = whole.needs.beyond(given);
            if beyond != Needs::default() {
                return Err(why(format!(
                    "Parameters [{}] are not provided in this context",
                    beyond.names()
                )));
            }
        }
        self.open.pop();
        self.known.insert(id.clone(), Some(whole));
        Ok(whole)
    }
}

fn said((kind, name): &Id) -> String {
    format!("{} {name}", kind.dir())
}

fn node((kind, name): &Id) -> Decoded<Node> {
    fn read<T: Definition>(text: &str) -> Decoded<Node> {
        let (read, decoder) = file::<T>(text);
        read.map(|_| decoder.into())
    }
    definitions::find(*kind, name, |found| match found {
        None => Err("There is no such thing".into()),
        Some(Found::Baked) => {
            let mut node = Node::default();
            if let Some(table) = glowberry_data::loot::named_table(name) {
                node.table(&table, 1);
            }
            node.given = given(stock_type(name));
            Ok(node)
        }
        Some(Found::Text(text)) => match kind {
            Kind::LootTable => {
                let (table, decoder) = file::<Table>(text);
                let mut node = Node::from(decoder);
                node.given = table?.kind.as_deref().and_then(given);
                Ok(node)
            }
            Kind::Predicate => read::<Test>(text),
            Kind::ItemModifier => read::<Changes>(text),
            Kind::IntProvider => read::<Number<i32>>(text),
            Kind::FloatProvider => read::<Number<f32>>(text),
        },
    })
}

/// What rolls of each type of table have.
fn given(kind: &str) -> Option<Needs> {
    let of = |needs: &[Needs]| {
        needs
            .iter()
            .fold(Needs::default(), |all, one| all.and(*one))
    };
    let common = Needs::COMMAND;
    Some(match kind.strip_prefix("minecraft:")? {
        "empty" => Needs::default(),
        "barter" => Needs::THIS,
        "advancement_entity"
        | "advancement_reward"
        | "chest"
        | "command_compute_default"
        | "command_modifier"
        | "command_predicate"
        | "command_slot_source"
        | "equipment"
        | "gift"
        | "selector"
        | "villager_trade" => common,
        "archaeology" | "fishing" | "shearing" | "vault" => common.and(Needs::TOOL),
        "advancement_location" | "block" => {
            of(&[common, Needs::BLOCK_ENTITY, Needs::STATE, Needs::TOOL])
        }
        "block_interact" => of(&[
            Needs::BLOCK_ENTITY,
            Needs::STATE,
            Needs::USER,
            Needs::ORIGIN,
            Needs::TOOL,
        ]),
        "block_use" => common.and(Needs::STATE),
        "command_compute_entity" => common.and(Needs::TARGET),
        "command_compute_position" => of(&[common, Needs::BLOCK_ENTITY, Needs::STATE]),
        "container_process" => of(&[Needs::BLOCK_ENTITY, Needs::STATE, Needs::ORIGIN]),
        "enchanted_damage" => of(&[common, Needs::ATTACKER, Needs::DIRECT, Needs::LEVEL]),
        "enchanted_entity" | "enchanted_location" => common.and(Needs::LEVEL),
        "enchanted_item" => Needs::LEVEL.and(Needs::TOOL),
        "entity" => of(&[common, Needs::ATTACKER, Needs::DIRECT, Needs::HUNTER]),
        "entity_interact" => of(&[Needs::USER, Needs::TARGET, Needs::TOOL]),
        "hit_block" => of(&[common, Needs::STATE, Needs::LEVEL]),
        _ => return None,
    })
}

/// What vanilla's own tables are for goes by their folders.
fn stock_type(name: &str) -> &'static str {
    let path = name.strip_prefix("minecraft:").unwrap_or(name);
    match path.split('/').next().unwrap_or_default() {
        "archaeology" => "minecraft:archaeology",
        "blocks" => "minecraft:block",
        "brush" => "minecraft:entity_interact",
        "carve" | "harvest" | "till" => "minecraft:block_interact",
        "charged_creeper" | "entities" => "minecraft:entity",
        "equipment" => "minecraft:equipment",
        "shearing" => "minecraft:shearing",
        "gameplay" if path.contains("fishing") => "minecraft:fishing",
        "gameplay" if path.contains("barter") => "minecraft:barter",
        "gameplay" => "minecraft:gift",
        "barrels" | "chests" | "dispensers" | "pots" | "spawners" => "minecraft:chest",
        _ => "minecraft:generic",
    }
}

/// Reads the references of a baked table.
impl Node {
    fn table(&mut self, table: &LootTable, depth: u16) {
        self.deepest = self.deepest.max(depth);
        self.changes(table.modifiers, depth);
        for pool in table.pools.iter() {
            self.tests(pool.conditions, depth);
            self.changes(pool.modifiers, depth);
            for entry in pool.entries.iter() {
                self.entry(entry, depth + 1);
            }
        }
    }

    fn entry(&mut self, entry: LootEntry, depth: u16) {
        self.deepest = self.deepest.max(depth);
        match entry {
            LootEntry::Tag {
                conditions,
                modifiers,
                ..
            }
            | LootEntry::Item {
                conditions,
                modifiers,
                ..
            } => {
                self.tests(conditions, depth);
                self.changes(modifiers, depth);
            }
            LootEntry::Table {
                table,
                inline,
                conditions,
                modifiers,
                ..
            } => {
                self.tests(conditions, depth);
                self.changes(modifiers, depth);
                if let Some(table) = inline {
                    self.table(&table, depth + 1);
                } else if let Some(name) = table {
                    self.refs.push((Kind::LootTable, name.into(), depth));
                }
            }
            LootEntry::Alternatives {
                children,
                conditions,
            } => {
                self.tests(conditions, depth);
                children
                    .iter()
                    .for_each(|child| self.entry(child, depth + 1));
            }
            LootEntry::Dynamic { conditions } => self.tests(conditions, depth),
        }
    }

    fn tests(&mut self, tests: LootList<ConditionRecord>, depth: u16) {
        tests.iter().for_each(|test| self.test(test, depth + 1));
    }

    fn test(&mut self, test: LootCondition, depth: u16) {
        self.deepest = self.deepest.max(depth);
        match test {
            LootCondition::Named(named) => {
                self.refs
                    .push((Kind::Predicate, named.name().into(), depth));
            }
            LootCondition::AnyOf(terms) | LootCondition::AllOf(terms) => self.tests(terms, depth),
            LootCondition::Inverted(term) => self.test(term.term(), depth + 1),
            _ => {}
        }
    }

    fn changes(&mut self, changes: LootList<FunctionRecord>, depth: u16) {
        for change in changes.iter() {
            self.tests(change.conditions, depth);
            self.needs = self.needs.and(match change.kind {
                LootFunctionKind::ApplyBonus { .. } => Needs::TOOL,
                LootFunctionKind::LootingIncrease(..) => Needs::ATTACKER,
                LootFunctionKind::CopyState { .. } => Needs::STATE,
                LootFunctionKind::CopyBlockEntityComponents(_) => Needs::BLOCK_ENTITY,
                LootFunctionKind::ExplorationMap(_) => Needs::ORIGIN,
                _ => Needs::default(),
            });
        }
    }
}
