use super::*;
use crate::{
    block::redstone,
    entity::{
        CARTS, Entities, Slot,
        cart::{Cart, Kind},
    },
    game::spawners,
};
use glowberry_nbt::{Compound, Tag};
use path::Draft;

impl Entities {
    fn spawner_cart(&self, slot: Slot) -> Option<&Cart> {
        (slot.pool() == CARTS)
            .then(|| self.cart(slot))
            .filter(|cart| cart.kind == Kind::Spawner)
    }

    /// The same view for selectors, text components and command edits.
    pub(in crate::game::commands) fn command_data(&self, slot: Slot) -> Option<Compound> {
        let mut data = self.snapshot_data(slot)?;
        if self.spawner_cart(slot).is_some() {
            spawners::cart_data(&mut data, None);
        }
        Some(data)
    }
}

/// Something commands read NBT from and write it to.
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
        match ctx.get(key) {
            Some(Argument::String(id)) => {
                Ok(Self::Storage(arguments::normalise_id(id).into_owned()))
            }
            Some(Argument::Position(_)) => {
                let pos = world::resolve_block_pos(game, sender, ctx, key).unwrap();
                world::check_pos_loaded(game, pos)?;
                let kind = game.world.block(pos).block().data().block_entity_type();
                if kind.is_none() {
                    return Err(CommandError::new("commands.data.block.invalid"));
                }
                Ok(Self::Block(game.dimension(), pos))
            }
            _ => {
                let target = ctx
                    .selection(key, game, sender)
                    .into_iter()
                    .next()
                    .ok_or_else(gone)?;
                match target {
                    Target::Player(conn) => Ok(Self::Player(conn)),
                    Target::Entity(dim, _) => {
                        Ok(Self::Entity(dim, Body::target(game, target).unwrap().id))
                    }
                }
            }
        }
    }

    /// Everything a block or an entity would save, or `None` once it has gone.
    fn read(&self, game: &mut Game) -> Option<Tag> {
        let data = match self {
            Self::Storage(id) => game.world.command_storage(id).cloned().unwrap_or_default(),
            Self::Block(dim, pos) => {
                game.enter(*dim);
                game.world.block_data(*pos)?
            }
            Self::Entity(dim, id) => {
                game.enter(*dim);
                let slot = game.entities.by_id(*id)?;
                game.entities.command_data(slot)?
            }
            Self::Player(conn) => game.snapshot_player(*conn)?,
        };
        Some(Tag::compound(data))
    }

    /// Shows `look` everything it holds, unless it has gone.
    pub(in crate::game::commands) fn view<R>(
        &self,
        game: &mut Game,
        look: impl FnOnce(&Tag) -> R,
    ) -> ResultOf<R> {
        if let Self::Storage(id) = self {
            let empty = Tag::compound(Compound::new());
            return Ok(look(game.world.command_storage_tag(id).unwrap_or(&empty)));
        }
        let home = game.dimension();
        let data = self.read(game);
        game.enter(home);
        data.map(|data| look(&data)).ok_or_else(gone)
    }

    /// Lets `change` at everything it holds and has it take on the result.
    /// `change` counts what it changed. When that is nothing, or it fails,
    /// only an existing storage keeps what was made on the way.
    pub(in crate::game::commands) fn edit(
        &self,
        game: &mut Game,
        change: impl FnOnce(&mut Draft<'_>) -> ResultOf<usize>,
    ) -> ResultOf<usize> {
        if let Self::Storage(id) = self {
            let change = |tag: &mut Tag, changed: &mut bool| change(&mut Draft { tag, changed });
            return game.world.edit_command_storage(id, change);
        }
        let home = game.dimension();
        let result = self.rewrite(game, change);
        game.enter(home);
        result
    }

    fn rewrite(
        &self,
        game: &mut Game,
        change: impl FnOnce(&mut Draft<'_>) -> ResultOf<usize>,
    ) -> ResultOf<usize> {
        let mut data = self.read(game).ok_or_else(gone)?;
        let before = match self {
            Self::Block(..) => data.as_compound().cloned().unwrap_or_default(),
            _ => Compound::new(),
        };
        let changed = change(&mut Draft {
            tag: &mut data,
            changed: &mut false,
        })?;
        let Tag::Compound(mut data) = data else {
            unreachable!("nothing replaces the whole of it")
        };
        if changed == 0 {
            return Ok(0);
        }
        // Only the finished edit says which compounds are stacks. Storage
        // keeps the literal tags and never comes through here.
        arguments::item_names(&mut data);
        match self {
            Self::Block(_, pos) => {
                world::store_data(game, *pos, data, &before);
                // Only the block itself, even when it is half of a chest.
                game.edit_blocks(|level| {
                    redstone::notify_comparators(level, *pos);
                    // With the state, which can follow the data.
                    level.sync_block_entity(*pos);
                });
            }
            Self::Entity(_, id) => {
                let slot = game.entities.by_id(*id).ok_or_else(gone)?;
                if let Some(cart) = game.entities.spawner_cart(slot) {
                    spawners::cart_data(&mut data, cart.data());
                }
                if !game.edit_entity(slot, *data) {
                    return Err(CommandError::new("command.failed"));
                }
            }
            Self::Player(_) => return Err(CommandError::new("commands.data.entity.invalid")),
            Self::Storage(_) => unreachable!("edited in place"),
        }
        Ok(changed)
    }

    pub(super) fn count(&self, game: &mut Game, path: &path::Path) -> i32 {
        self.view(game, |data| path.count(data)).unwrap_or(0) as i32
    }

    /// Stores a number for `execute store`, which says nothing if it can't.
    pub(super) fn store(&self, game: &mut Game, path: &path::Path, ty: &str, n: f64) {
        let tag = match ty {
            "int" => Tag::from(n as i32),
            "long" => Tag::from(n as i64),
            "float" => Tag::from(n as f32),
            "double" => Tag::from(n),
            "short" => Tag::from(n as i32 as i16),
            "byte" => Tag::from(n as i32 as i8),
            _ => unreachable!(),
        };
        let _ = self.edit(game, |draft| {
            path.check_depth(std::slice::from_ref(&tag))?;
            path.set(draft, &tag)
        });
    }

    /// The end of its translation keys and what they call it.
    pub(in crate::game::commands) fn describe(
        &self,
        game: &Game,
    ) -> (&'static str, Vec<TranslationArg>) {
        match self {
            Self::Storage(id) => ("storage", vec![id.clone().into()]),
            Self::Block(_, pos) => ("block", vec![pos.x.into(), pos.y.into(), pos.z.into()]),
            Self::Entity(dim, id) => {
                let name = game
                    .entity_sets()
                    .find(|(d, _, _)| d == dim)
                    .and_then(|(_, _, pool)| Some((pool, pool.by_id(*id)?)))
                    .map(|(pool, slot)| entity_display_name(game.world.board(), pool, slot));
                ("entity", vec![name.unwrap_or_default().into()])
            }
            Self::Player(conn) => {
                let name = game
                    .all_players()
                    .find(|p| p.conn == *conn)
                    .map(|p| display_name(game.world.board(), p));
                ("entity", vec![name.unwrap_or_default().into()])
            }
        }
    }
}

fn gone() -> CommandError {
    CommandError::new("argument.entity.notfound.entity")
}
