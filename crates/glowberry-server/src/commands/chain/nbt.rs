use super::*;
use glowberry_nbt::{Compound, Tag};

pub(super) enum Address {
    Storage(String),
    Block(Dimension, BlockPos),
    Entity(Dimension, i32),
    Player(ConnId),
}

impl Address {
    pub(super) fn bind(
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
            if game.world.block_entity(pos).is_none() {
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
                Some(
                    game.world
                        .block_entity(*pos)?
                        .data
                        .save_nbt(*pos, game.world.game_time()),
                )
            }
            Self::Entity(dim, id) => {
                game.enter(*dim);
                let slot = game.entities.by_id(*id)?;
                game.entities.snapshot_single(slot)?.into_nbt().ok()
            }
            Self::Player(conn) => {
                let p = game.all_players().find(|p| p.conn == *conn)?;
                let mut data = p.data.as_ref()?.data.clone();
                if let Some(item) = p.inventory.main_hand().to_nbt(|_| {}) {
                    data.insert("SelectedItem", item);
                }
                Some(data)
            }
        }
    }

    pub(super) fn count(&self, game: &mut Game, path: &str) -> i32 {
        let home = game.dimension();
        let data = self.read(game);
        game.enter(home);
        data.map_or(0, |data| matches_path(&data, path))
    }

    pub(super) fn write(&self, game: &mut Game, path: &str, ty: &str, n: f64) {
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
            // Identity and spatial bookkeeping belong to the live pool.
            if matches!(
                path.split(['.', '[']).next(),
                Some("UUID" | "id" | "Pos" | "Passengers")
            ) {
                return;
            }
            let n = tag.as_double().unwrap();
            game.enter(*dim);
            let Some(slot) = game.entities.by_id(*id) else {
                return;
            };
            if slot.is_mob() {
                let mob = game.entities.mob_mut(slot);
                match path {
                    "Health" => {
                        mob.health = (n as f32).clamp(0., mob.max_health());
                        return;
                    }
                    "Age" => {
                        mob.set_age(n as i32);
                        return;
                    }
                    "NoAI" => {
                        mob.no_ai = n as i32 != 0;
                        return;
                    }
                    "Fire" => {
                        mob.fire = n as i16;
                        return;
                    }
                    _ => {}
                }
            }
            if let Some(extra) = game.entities.extra_mut(slot) {
                set(
                    std::sync::Arc::make_mut(extra.get_or_insert_with(Default::default)),
                    path,
                    tag,
                );
            }
            return;
        }
        if matches!(self, Self::Block(..)) && matches!(path, "id" | "x" | "y" | "z") {
            return;
        }
        if matches!(self, Self::Player(_)) {
            return;
        }
        let Some(mut data) = self.read(game) else {
            return;
        };
        if !set(&mut data, path, tag) {
            return;
        }
        match self {
            Self::Storage(id) => game.world.store_command_data(id, data),
            Self::Block(_, pos) => game.world.set_block_entity(
                *pos,
                crate::block_entity::BlockEntityData::from_nbt(Box::new(data)),
            ),
            _ => unreachable!(),
        }
    }
}

/// One compound key, optionally followed by a list subscript.
fn part(path: &str) -> (&str, Option<&str>, Option<&str>) {
    let (first, rest) = path
        .split_once('.')
        .map_or((path, None), |(key, tail)| (key, Some(tail)));
    let (key, index) = first
        .split_once('[')
        .map_or((first, None), |(key, index)| (key, index.strip_suffix(']')));
    (key, index, rest)
}

fn indices(index: &str, len: usize) -> std::ops::Range<usize> {
    if index.is_empty() {
        return 0..len;
    }
    let Some(i) = index
        .parse::<isize>()
        .ok()
        .and_then(|i| {
            if i < 0 {
                len.checked_add_signed(i)
            } else {
                Some(i as usize)
            }
        })
        .filter(|i| *i < len)
    else {
        return 0..0;
    };
    i..i + 1
}

fn matches_path(data: &Compound, path: &str) -> i32 {
    let (key, index, rest) = part(path);
    let Some(value) = data.get(key) else { return 0 };
    let count = |value: &Tag| {
        rest.map_or(1, |rest| {
            value.as_compound().map_or(0, |n| matches_path(n, rest))
        })
    };
    match index {
        None => count(value),
        Some(i) => value.as_list().map_or(0, |list| {
            indices(i, list.len()).map(|j| count(&list[j])).sum()
        }),
    }
}

fn set(data: &mut Compound, path: &str, value: Tag) -> bool {
    let (key, index, rest) = part(path);
    if let Some(i) = index {
        let Some(Tag::List(list)) = data.get_mut(key) else {
            return false;
        };
        let mut wrote = false;
        for j in indices(i, list.len()) {
            if let Some(rest) = rest {
                if let Some(child) = list[j].as_compound_mut() {
                    wrote |= set(child, rest, value.clone());
                }
            } else {
                list[j] = value.clone();
                wrote = true;
            }
        }
        return wrote;
    }
    if let Some(rest) = rest {
        if !data.contains(key) {
            data.insert(key, Compound::new());
        }
        return data
            .compound_mut(key)
            .is_some_and(|child| set(child, rest, value));
    }
    data.insert(key, value);
    true
}
