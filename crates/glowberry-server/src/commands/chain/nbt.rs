use super::*;
use glowberry_nbt::{Compound, Tag};
use std::borrow::Cow;

pub(in crate::game::commands) const UNSUPPORTED: &str = "Unsupported live entity store path";

#[derive(PartialEq)]
pub(in crate::game::commands) enum Address {
    Storage(String),
    Block(Dimension, BlockPos),
    Entity(Dimension, i32),
    Player(ConnId),
}

impl Address {
    pub(in crate::game::commands) fn bind(
        game: &Game,
        sender: Sender,
        ctx: &Context<'_>,
        key: &str,
    ) -> ResultOf<Self> {
        if ctx.has_literal("storage") {
            Ok(Self::Storage(
                arguments::normalise_id(ctx.word(key)).into_owned(),
            ))
        } else if ctx.has_literal("block") {
            let pos = world::resolve_block_pos(game, sender, ctx, key).unwrap();
            world::check_pos_loaded(game, pos)?;
            if game
                .world
                .block(pos)
                .block()
                .data()
                .block_entity_type()
                .is_none()
            {
                return Err(CommandError::new("commands.data.block.invalid"));
            }
            Ok(Self::Block(game.dimension(), pos))
        } else {
            let target = ctx
                .selection(key, game, sender)
                .into_iter()
                .next()
                .ok_or_else(|| CommandError::new("argument.entity.notfound.entity"))?;
            match target {
                Target::Player(conn) => Ok(Self::Player(conn)),
                Target::Entity(dim, _) => {
                    Ok(Self::Entity(dim, Body::target(game, target).unwrap().id))
                }
            }
        }
    }

    fn read(&self, game: &mut Game) -> Option<Compound> {
        match self {
            Self::Storage(id) => Some(game.world.command_storage(id).cloned().unwrap_or_default()),
            Self::Block(dim, pos) => {
                game.enter(*dim);
                let time = game.world.game_time();
                if let Some(entity) = game.world.block_entity(*pos) {
                    return Some(entity.data.save_nbt(*pos, time));
                }
                // An untouched container, say, keeps nothing to read.
                let kind = game.world.block(*pos).block().data().block_entity_type()?;
                let data = Compound::new().with("id", kind.name());
                let data = crate::block_entity::BlockEntityData::from_nbt(Box::new(data));
                Some(data.save_nbt(*pos, time))
            }
            Self::Entity(dim, id) => {
                game.enter(*dim);
                let slot = game.entities.by_id(*id)?;
                game.entities.snapshot_data(slot)
            }
            Self::Player(conn) => game.snapshot_player(*conn),
        }
    }

    /// Everything it holds, or `None` once it has gone.
    pub(in crate::game::commands) fn load(&self, game: &mut Game) -> Option<Compound> {
        let home = game.dimension();
        let data = self.read(game);
        game.enter(home);
        data
    }

    pub(super) fn count(&self, game: &mut Game, path: &Path) -> i32 {
        self.load(game)
            .map_or(0, |data| matches_path(&data, &path.nodes))
    }

    pub(super) fn validate_store(&self, game: &Game, path: &Path) -> ResultOf<()> {
        let path = path.raw.as_ref();
        let Self::Entity(dim, id) = self else {
            return Ok(());
        };
        let slot = game
            .entity_sets()
            .find(|(d, _, _)| d == dim)
            .and_then(|(_, _, pool)| pool.by_id(*id))
            .ok_or_else(|| CommandError::new("argument.entity.notfound.entity"))?;
        let supported = if slot.pool() == crate::entity::PROPS {
            true
        } else if slot.is_mob() {
            matches!(
                path,
                "Health"
                    | "Age"
                    | "NoAI"
                    | "Fire"
                    | "Rotation[0]"
                    | "Rotation[1]"
                    | "Motion[0]"
                    | "Motion[1]"
                    | "Motion[2]"
                    | "Pos[0]"
                    | "Pos[1]"
                    | "Pos[2]"
            )
        } else {
            slot.pool() == crate::entity::TNT && path == "fuse"
        };
        if supported {
            Ok(())
        } else {
            Err(CommandError::new(UNSUPPORTED))
        }
    }

    pub(super) fn write(&self, game: &mut Game, path: &Path, ty: &str, n: f64) {
        let tag = match ty {
            "int" => Tag::from(n as i32),
            "long" => Tag::from(n as i64),
            "float" => Tag::from(n as f32),
            "double" => Tag::from(n),
            "short" => Tag::from(n as i32 as i16),
            "byte" => Tag::from(n as i32 as i8),
            _ => unreachable!(),
        };
        if let Self::Entity(dim, id) = self {
            let n = tag.as_double().unwrap();
            game.enter(*dim);
            let Some(slot) = game.entities.by_id(*id) else {
                return;
            };
            if slot.pool() == crate::entity::PROPS {
                if let Some(mut data) = game.entities.snapshot_data(slot)
                    && set(&mut data, &path.nodes, tag)
                {
                    game.edit_prop(slot, data);
                }
                return;
            }
            if path.raw.as_ref() == "fuse" {
                game.entities.tnt_mut(slot).fuse = n as i16;
                return;
            }
            let mob = game.entities.mob_mut(slot);
            match path.raw.as_ref() {
                "Health" => mob.health = (n as f32).clamp(0., mob.max_health()),
                "Age" => crate::entity::saved::read_age(mob, n as i32),
                "NoAI" => mob.no_ai = n as i32 != 0,
                "Fire" => mob.fire = n as i16,
                "Rotation[0]" => mob.yaw = n as f32,
                "Rotation[1]" => mob.pitch = (n as f32).clamp(-90., 90.),
                _ => {
                    let Node::List(key, Index::One(index)) = &path.nodes[0] else {
                        unreachable!()
                    };
                    let i = *index as usize;
                    if key.as_ref() == "Motion" {
                        mob.vel[i] = if n.abs() > 10. { 0. } else { n };
                    } else {
                        let before = mob.pos;
                        let bound = if i == 1 { 20_000_000. } else { 30_000_512. };
                        mob.pos[i] = n.clamp(-bound, bound);
                        game.entities.refile(slot, before);
                    }
                }
            }
            return;
        }
        if matches!(self, Self::Block(..)) && matches!(path.raw.as_ref(), "id" | "x" | "y" | "z") {
            return;
        }
        if matches!(self, Self::Player(_)) {
            return;
        }
        let Some(mut data) = self.read(game) else {
            return;
        };
        if !set(&mut data, &path.nodes, tag) {
            return;
        }
        match self {
            Self::Storage(id) => game.world.store_command_data(id, data),
            Self::Block(_, pos) => {
                let was_auto = game.is_always_active(*pos);
                game.world.set_block_entity(
                    *pos,
                    crate::block_entity::BlockEntityData::from_nbt(Box::new(data)),
                );
                game.command_block_rewritten(*pos, was_auto);
            }
            _ => unreachable!(),
        }
    }
}

/// Parse filters once, before a selector can fork the command.
#[derive(PartialEq)]
pub(in crate::game::commands) struct Path {
    pub(in crate::game::commands) raw: Box<str>,
    nodes: Vec<Node>,
}

#[derive(PartialEq)]
enum Node {
    Root(Compound),
    Key(Box<str>, Option<Compound>),
    List(Box<str>, Index),
}

#[derive(PartialEq)]
enum Index {
    All,
    One(i32),
    Filter(Compound),
}

impl Path {
    pub(in crate::game::commands) fn parse(reader: &mut Cursor<'_>) -> ResultOf<Rc<Self>> {
        const INVALID: &str = "arguments.nbtpath.node.invalid";
        let start = reader.pos;
        let mut nodes = Vec::new();
        loop {
            if nodes.len() == 64 {
                return Err(reader.error(INVALID));
            }
            let node = if nodes.is_empty() && reader.peek() == Some('{') {
                Node::Root(arguments::parse_compound(reader)?)
            } else {
                let key = reader
                    .rest()
                    .split([' ', '.', '[', ']', '{', '}'])
                    .next()
                    .unwrap();
                if key.is_empty() {
                    return Err(reader.error(INVALID));
                }
                reader.pos += key.len();
                if reader.eat('[') {
                    let index = match reader.peek() {
                        Some(']') => Index::All,
                        Some('{') => Index::Filter(arguments::parse_compound(reader)?),
                        _ => {
                            let (n, _) = reader
                                .rest()
                                .split_once(']')
                                .ok_or_else(|| reader.error(INVALID))?;
                            reader.pos += n.len();
                            Index::One(n.parse().map_err(|_| reader.error(INVALID))?)
                        }
                    };
                    if !reader.eat(']') {
                        return Err(reader.error(INVALID));
                    }
                    Node::List(key.into(), index)
                } else {
                    let filter = (reader.peek() == Some('{'))
                        .then(|| arguments::parse_compound(reader))
                        .transpose()?;
                    Node::Key(key.into(), filter)
                }
            };
            nodes.push(node);
            if !reader.eat('.') {
                if !matches!(reader.peek(), None | Some(' ')) {
                    return Err(reader.error(INVALID));
                }
                break;
            }
        }
        Ok(Rc::new(Self {
            raw: reader.input[start..reader.pos].into(),
            nodes,
        }))
    }

    /// Collect all tags matching this path inside `root`, borrowing where possible.
    pub(in crate::game::commands) fn get<'a>(&self, root: &'a Tag) -> Vec<Cow<'a, Tag>> {
        let mut out = Vec::new();
        if let Some(data) = root.as_compound() {
            collect_path(root, data, &self.nodes, &mut out);
        }
        out
    }

    /// The one tag matching this path inside `root`.
    pub(in crate::game::commands) fn only<'a>(&self, root: &'a Tag) -> ResultOf<Cow<'a, Tag>> {
        let mut matches = self.get(root);
        match matches.len() {
            0 => Err(CommandError::with_args(
                "arguments.nbtpath.nothing_found",
                [self.raw.to_string().into()],
                None,
            )),
            1 => Ok(matches.remove(0)),
            _ => Err(CommandError::new("commands.data.get.multiple")),
        }
    }
}

fn collect_path<'a>(
    root: &'a Tag,
    data: &'a Compound,
    nodes: &[Node],
    out: &mut Vec<Cow<'a, Tag>>,
) {
    let Some((node, rest)) = nodes.split_first() else {
        out.push(Cow::Borrowed(root));
        return;
    };
    let push = |value: &'a Tag, out: &mut Vec<Cow<'a, Tag>>| {
        if rest.is_empty() {
            out.push(Cow::Borrowed(value));
        } else if let Some(child) = value.as_compound() {
            collect_path(value, child, rest, out);
        }
    };
    match node {
        Node::Root(filter) => {
            if matches(filter, data) {
                collect_path(root, data, rest, out);
            }
        }
        Node::Key(key, filter) => {
            if let Some(v) = data.get(key)
                && filter
                    .as_ref()
                    .is_none_or(|f| v.as_compound().is_some_and(|n| matches(f, n)))
            {
                push(v, out);
            }
        }
        Node::List(key, index) => match data.get(key) {
            Some(Tag::List(list)) => {
                for v in &list[index.range(list.len())] {
                    if index.accepts(v) {
                        push(v, out);
                    }
                }
            }
            Some(Tag::ByteArray(a)) if !matches!(index, Index::Filter(_)) && rest.is_empty() => {
                out.extend(
                    a[index.range(a.len())]
                        .iter()
                        .map(|&n| Cow::Owned(Tag::Byte(n))),
                );
            }
            Some(Tag::IntArray(a)) if !matches!(index, Index::Filter(_)) && rest.is_empty() => {
                out.extend(
                    a[index.range(a.len())]
                        .iter()
                        .map(|&n| Cow::Owned(Tag::Int(n))),
                );
            }
            Some(Tag::LongArray(a)) if !matches!(index, Index::Filter(_)) && rest.is_empty() => {
                out.extend(
                    a[index.range(a.len())]
                        .iter()
                        .map(|&n| Cow::Owned(Tag::Long(n))),
                );
            }
            _ => {}
        },
    }
}

fn matches(filter: &Compound, data: &Compound) -> bool {
    filter.iter().all(|(k, v)| {
        data.get(k)
            .is_some_and(|actual| crate::game::storage::lock::subset(v, actual))
    })
}

impl Index {
    fn range(&self, len: usize) -> std::ops::Range<usize> {
        let Self::One(i) = *self else { return 0..len };
        let i = if i < 0 {
            len.wrapping_add_signed(i as isize)
        } else {
            i as usize
        };
        if i < len { i..i + 1 } else { 0..0 }
    }

    fn accepts(&self, value: &Tag) -> bool {
        match self {
            Self::Filter(filter) => value.as_compound().is_some_and(|n| matches(filter, n)),
            _ => true,
        }
    }
}

fn matches_path(data: &Compound, nodes: &[Node]) -> i32 {
    let Some((node, rest)) = nodes.split_first() else {
        return 1;
    };
    let count = |value: &Tag| {
        if rest.is_empty() {
            1
        } else {
            value.as_compound().map_or(0, |n| matches_path(n, rest))
        }
    };
    match node {
        Node::Root(filter) => {
            if matches(filter, data) {
                matches_path(data, rest)
            } else {
                0
            }
        }
        Node::Key(key, filter) => data
            .get(key)
            .filter(|v| {
                filter
                    .as_ref()
                    .is_none_or(|f| v.as_compound().is_some_and(|n| matches(f, n)))
            })
            .map_or(0, count),
        Node::List(key, index) => match data.get(key) {
            Some(Tag::List(list)) => list[index.range(list.len())]
                .iter()
                .filter(|v| index.accepts(v))
                .map(count)
                .sum(),
            Some(Tag::ByteArray(a)) if !matches!(index, Index::Filter(_)) && rest.is_empty() => {
                index.range(a.len()).len() as i32
            }
            Some(Tag::IntArray(a)) if !matches!(index, Index::Filter(_)) && rest.is_empty() => {
                index.range(a.len()).len() as i32
            }
            Some(Tag::LongArray(a)) if !matches!(index, Index::Filter(_)) && rest.is_empty() => {
                index.range(a.len()).len() as i32
            }
            _ => 0,
        },
    }
}

impl Path {
    /// Takes out everything the path matches, and counts it.
    pub(in crate::game::commands) fn remove(&self, data: &mut Compound) -> i32 {
        remove(data, &self.nodes)
    }
}

fn remove(data: &mut Compound, nodes: &[Node]) -> i32 {
    let Some((node, rest)) = nodes.split_first() else {
        return 0;
    };
    match node {
        Node::Root(filter) => {
            if matches(filter, data) {
                remove(data, rest)
            } else {
                0
            }
        }
        Node::Key(key, filter) => {
            if let Some(f) = filter
                && !data.compound(key).is_some_and(|n| matches(f, n))
            {
                return 0;
            }
            if rest.is_empty() {
                return data.remove(key).is_some().into();
            }
            data.compound_mut(key).map_or(0, |n| remove(n, rest))
        }
        Node::List(key, index) => {
            let Some(Tag::List(list)) = data.get_mut(key) else {
                return 0;
            };
            let range = index.range(list.len());
            if !rest.is_empty() {
                let mut count = 0;
                for tag in &mut list[range] {
                    if index.accepts(tag)
                        && let Some(child) = tag.as_compound_mut()
                    {
                        count += remove(child, rest);
                    }
                }
                return count;
            }
            let before = list.len();
            let tags = std::mem::take(list).into_vec().into_iter().enumerate();
            let kept: Vec<Tag> = tags
                .filter(|(i, tag)| !range.contains(i) || !index.accepts(tag))
                .map(|(_, tag)| tag)
                .collect();
            let count = before - kept.len();
            *list = kept.into();
            count as i32
        }
    }
}

fn set(data: &mut Compound, nodes: &[Node], value: Tag) -> bool {
    let Some((node, rest)) = nodes.split_first() else {
        return false;
    };
    match node {
        Node::Root(filter) => matches(filter, data) && set(data, rest, value),
        Node::Key(key, filter) => {
            if let Some(f) = filter {
                if !data.contains(key) && !rest.is_empty() {
                    data.insert(key.as_ref(), f.clone());
                }
                if !data.compound(key).is_some_and(|n| matches(f, n)) {
                    return false;
                }
            }
            if rest.is_empty() {
                data.insert(key.as_ref(), value);
                return true;
            }
            if !data.contains(key) {
                data.insert(key.as_ref(), Compound::new());
            }
            data.compound_mut(key).is_some_and(|n| set(n, rest, value))
        }
        Node::List(key, index) => {
            let Some(Tag::List(list)) = data.get_mut(key) else {
                return false;
            };
            let mut wrote = false;
            for i in index.range(list.len()) {
                if !index.accepts(&list[i]) {
                    continue;
                }
                if rest.is_empty() {
                    list[i] = value.clone();
                    wrote = true;
                } else if let Some(child) = list[i].as_compound_mut() {
                    wrote |= set(child, rest, value.clone());
                }
            }
            wrote
        }
    }
}
