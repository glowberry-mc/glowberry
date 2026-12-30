//! `/clear` and `/item`. Built to the datapack probe's `clear`, `slots`,
//! `block_slots`, `items` and `modify` recordings.
use super::*;
use crate::inventory;
use arguments::Target;
use slots::Holder;

pub(super) fn register(commands: &mut Dispatcher) {
    use Builder as B;
    use CommandArgument as A;
    let count = |name, min, max| {
        B::argument(
            name,
            A::Integer {
                min: Some(min),
                max,
            },
        )
    };
    let players = A::Entity {
        single: false,
        players_only: true,
    };
    commands.register(
        B::literal("clear").requires(2).executes(clear).then(
            B::argument("targets", players).executes(clear).then(
                B::argument("item", A::ItemPredicate)
                    .executes(clear)
                    .then(count("maxCount", 0, None).executes(clear)),
            ),
        ),
    );

    let mut item = B::literal("item").requires(2);
    for name in ["replace", "fill", "override"] {
        let ways = |slots: Builder| {
            let with = B::argument("item", A::ItemStack)
                .executes(put)
                .then(count("count", 1, Some(99)).executes(put));
            let from = holders(B::literal("from"), "source", "sourceSlots", |slots| {
                let modifier = B::argument("modifier", A::LootModifier).executes(put);
                slots.executes(put).then(modifier)
            });
            slots.then(from).then(B::literal("with").then(with))
        };
        item = item.then(holders(B::literal(name), "target", "slots", ways));
    }
    let modify = holders(B::literal("modify"), "target", "slots", |slots| {
        slots.then(B::argument("modifier", A::LootModifier).executes(modify))
    });
    commands.register(item.then(modify));
}

/// Whatever has slots, a name for them, and what comes `then`.
fn holders(
    node: Builder,
    name: &'static str,
    slots: &'static str,
    then: impl Fn(Builder) -> Builder,
) -> Builder {
    let block = Builder::argument(name, CommandArgument::BlockPos);
    let entity = Builder::argument(name, vanilla::ENTITIES);
    let slots = || then(Builder::argument(slots, CommandArgument::SlotSource));
    node.then(Builder::literal("entity").then(entity.then(slots())))
        .then(Builder::literal("block").then(block.then(slots())))
}

fn clear(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<i32, CommandError> {
    let targets = match context.get("targets") {
        Some(_) => context.selection("targets", game, source),
        None => {
            vec![Target::Player(source.conn(game).ok_or_else(|| {
                CommandError::new("permissions.requires.player")
            })?)]
        }
    };
    let test = match context.get("item") {
        Some(Argument::ItemPredicate(test)) => Some(test),
        _ => None,
    };
    let limit = match context.get("maxCount") {
        Some(&Argument::Int(limit)) => Some(limit),
        _ => None,
    };
    let mut selected = 0;
    let mut affected = 0;
    let mut single = None;
    let mut total = 0i32;
    for target in targets {
        let Target::Player(conn) = target else {
            continue;
        };
        let Some(player) = game.all_players_mut().find(|p| p.conn == conn) else {
            continue;
        };
        let matches = |stack: &ItemStack| test.is_none_or(|test| test.matches(stack));
        let taken = take(player, matches, limit);
        selected += 1;
        if taken > 0 {
            total = total.saturating_add(taken);
            affected += 1;
        }
        if selected == 1 || taken > 0 {
            single = Some(conn);
        }
    }
    let count: i32 = if affected == 0 { selected } else { affected };
    let (ending, who, failed) = match single {
        None => return Err(CommandError::new("argument.entity.notfound.player")),
        Some(conn) if count == 1 => (
            "single",
            Holder::Player(conn).name(game).into(),
            "clear.failed.single",
        ),
        Some(_) => ("multiple", count.into(), "clear.failed.multiple"),
    };
    if total == 0 {
        return Err(CommandError::with_args(failed, [who], None));
    }
    let done = if limit == Some(0) { "test" } else { "success" };
    let text = Text::translate(
        format!("commands.clear.{done}.{ending}"),
        [total.into(), who],
    );
    feedback(game, source, text);
    Ok(total)
}

/// Takes up to `limit` matching items and returns how many. A limit of zero
/// counts what there is and leaves it.
fn take(player: &mut Player, matches: impl Fn(&ItemStack) -> bool, limit: Option<i32>) -> i32 {
    let mut found = 0i32;
    let mut from = |stack: &ItemStack| {
        if stack.is_empty() || !matches(stack) {
            return None;
        }
        let count = match limit {
            Some(0) => stack.count(),
            Some(limit) => stack.count().min(limit - found),
            None => stack.count(),
        };
        found += count;
        (limit != Some(0) && count > 0).then(|| stack.with_count(stack.count() - count))
    };
    let slots = inventory::HOTBAR
        .chain(9..inventory::HOTBAR.start)
        .chain(inventory::ARMOUR.rev())
        .chain([inventory::OFF_HAND])
        .chain(inventory::CRAFTING);
    let inventory = &mut player.inventory;
    let mut crafting = false;
    for slot in slots {
        if let Some(left) = from(inventory.slot(slot)) {
            crafting |= inventory::CRAFTING.contains(&slot);
            inventory.set_slot(slot, left);
        }
    }
    if crafting {
        inventory.refresh_result();
    }
    if let Some(left) = from(player.cursor()) {
        *player.cursor() = left;
    }
    if found > 0 && limit != Some(0) && player.effects.has_removed_gear() {
        for (slot, stack) in player.equipment() {
            if stack.is_empty() {
                player.remove_gear_overrides(usize::from(slot));
            }
        }
    }
    found
}

/// Applies the item modifier of a command to stacks, one after the other.
fn modified(
    game: &mut Game,
    source: Sender,
    context: &Context<'_>,
    stacks: &mut dyn Iterator<Item = &mut ItemStack>,
) -> Result<(), CommandError> {
    let Some(Argument::Modifier(changes)) = context.get("modifier") else {
        return Ok(());
    };
    let origin = source.origin(game);
    let (this, origin) = (origin.actor(), origin.position());
    definitions::ask(
        game,
        this,
        origin,
        None,
        |_| {},
        |roll| {
            for stack in stacks {
                let mut changed = tables::Stack::new(stack);
                changes.apply(&mut changed, roll)?;
                *stack = changed.whole();
            }
            Ok(())
        },
    )
}

/// `/item modify`.
fn modify(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<i32, CommandError> {
    let home = game.dimension();
    let not_a_container = "commands.item.target.not_a_container";
    let targets = holders_of(game, source, context, "target", not_a_container)?;
    let (name, numbers) = context.slots("slots");
    let (mut total, mut changed) = (0, Vec::new());
    for (dimension, holder) in targets {
        let to = dimension.unwrap_or(home);
        game.enter(to);
        if let Err(error) = holder.unpack(game) {
            game.enter(home);
            return Err(error);
        }
        let mut stacks = holder.read(game, numbers);
        if stacks.is_empty() {
            continue;
        }
        // Whoever runs it is found from where they are.
        game.enter(home);
        let done = modified(
            game,
            source,
            context,
            &mut stacks.iter_mut().map(|(_, s)| s),
        );
        game.enter(to);
        if let Err(error) = done {
            game.enter(home);
            return Err(error);
        }
        holder.write(game, &mut stacks);
        if !stacks.is_empty() {
            total += stacks.len() as i32;
            changed.push((to, holder));
        }
    }
    let text = match changed.as_slice() {
        [] => Err(CommandError::with_args(
            "commands.item.target.no_such_slot",
            [name.to_owned().into()],
            None,
        )),
        &[(_, Holder::Block(container))] => {
            let (pos, _) = container.positions();
            Ok(Text::translate(
                "commands.item.block.modify.success",
                [total.into(), pos.x.into(), pos.y.into(), pos.z.into()],
            ))
        }
        &[(dimension, holder)] => {
            game.enter(dimension);
            let name = holder.name(game);
            Ok(Text::translate(
                "commands.item.entity.modify.success.single",
                [total.into(), name.into()],
            ))
        }
        many => Ok(Text::translate(
            "commands.item.entity.modify.success.multiple",
            [(many.len() as i32).into()],
        )),
    };
    game.enter(home);
    feedback(game, source, text?);
    Ok(total)
}

/// What `/item` puts in the slots, and how it spreads it.
fn put(game: &mut Game, source: Sender, context: &Context<'_>) -> Result<i32, CommandError> {
    let home = game.dimension();
    let result = spread(game, source, context);
    game.enter(home);
    let (text, total) = result?;
    if let Some(text) = text {
        feedback(game, source, text);
    }
    Ok(total)
}

fn spread(
    game: &mut Game,
    source: Sender,
    context: &Context<'_>,
) -> Result<(Option<Text>, i32), CommandError> {
    let home = game.dimension();
    let heard = needs_feedback(game, source);
    let known = known_item(context)?;
    let not_a_container = "commands.item.target.not_a_container";
    let targets = holders_of(game, source, context, "target", not_a_container)?;
    let sources = match &known {
        Some(stack) => vec![stack.clone()],
        None => sources(game, source, context)?,
    };

    let (name, numbers) = context.slots("slots");
    let (mut total, mut changed, mut missing) = (0, Vec::new(), true);
    for (dimension, holder) in targets {
        game.enter(dimension.unwrap_or(home));
        if let Err(error) = holder.unpack(game) {
            game.enter(home);
            return Err(error);
        }
        let slots = holder.read(game, numbers);
        missing &= slots.is_empty();
        let mut stacks: Vec<_> = if context.has_literal("fill") {
            let every = sources.iter().cycle().cloned();
            slots.iter().map(|(slot, _)| *slot).zip(every).collect()
        } else {
            let rest = if context.has_literal("override") {
                slots.len()
            } else {
                0
            };
            let once = sources
                .iter()
                .cloned()
                .chain(std::iter::repeat_n(ItemStack::EMPTY, rest));
            slots.iter().map(|(slot, _)| *slot).zip(once).collect()
        };
        holder.write(game, &mut stacks);
        if !stacks.is_empty() {
            total += stacks.len() as i32;
            changed.push(holder);
        }
    }
    if missing {
        return Err(CommandError::with_args(
            "commands.item.target.no_such_slot",
            [name.to_owned().into()],
            None,
        ));
    }
    if changed.is_empty() {
        return Err(match known {
            Some(stack) => CommandError::with_args(
                "commands.item.target.failed.known_item",
                [format!("{} {}", stack.count(), stack.item().name()).into()],
                None,
            ),
            None => CommandError::new("commands.item.target.failed"),
        });
    }

    if !heard {
        return Ok((None, total));
    }
    let (kind, mut args) = match changed.as_slice() {
        [Holder::Block(container)] => {
            let (pos, _) = container.positions();
            let args = vec![total.into(), pos.x.into(), pos.y.into(), pos.z.into()];
            ("block.replace.success", args)
        }
        [holder] => {
            let name = holder.name(game);
            (
                "entity.replace.success.single",
                vec![total.into(), name.into()],
            )
        }
        many => (
            "entity.replace.success.multiple",
            vec![(many.len() as i32).into()],
        ),
    };
    let mut key = format!("commands.item.{kind}");
    if let Some(stack) = known {
        key.push_str(".known_item");
        args.push(names::item_display_name(&stack).into());
    }
    Ok((Some(Text::translate(key, args)), total))
}

/// The stack after `with`, or nothing for `from`.
fn known_item(context: &Context<'_>) -> Result<Option<ItemStack>, CommandError> {
    let Some(Argument::ItemStack(item)) = context.get("item") else {
        return Ok(None);
    };
    let count = match context.get("count") {
        Some(&Argument::Int(count)) => count,
        _ => 1,
    };
    let most = if item.is_empty() {
        1
    } else {
        inventory::max_size(item)
    };
    if count > most {
        return Err(CommandError::with_args(
            "arguments.item.overstacked",
            [item.item().name().into(), most.into()],
            None,
        ));
    }
    Ok(Some(if item.is_empty() {
        ItemStack::EMPTY
    } else {
        item.with_count(count)
    }))
}

/// What is in the slots after `from`, empty ones and all.
fn sources(
    game: &mut Game,
    source: Sender,
    context: &Context<'_>,
) -> Result<Vec<ItemStack>, CommandError> {
    let home = game.dimension();
    let holders = holders_of(game, source, context, "source", slots::NO_SOURCE)?;
    let (name, numbers) = context.slots("sourceSlots");
    let mut stacks = Vec::new();
    for (dimension, holder) in holders {
        game.enter(dimension.unwrap_or(home));
        if let Err(error) = holder.unpack(game) {
            game.enter(home);
            return Err(error);
        }
        stacks.extend(
            holder
                .read(game, numbers)
                .into_iter()
                .map(|(_, stack)| stack),
        );
    }
    game.enter(home);
    if stacks.is_empty() {
        return Err(CommandError::with_args(
            "commands.item.source.no_such_slot",
            [name.to_owned().into()],
            None,
        ));
    }
    modified(game, source, context, &mut stacks.iter_mut())?;
    Ok(stacks)
}

fn holders_of(
    game: &Game,
    source: Sender,
    context: &Context<'_>,
    key: &str,
    not_a_container: &'static str,
) -> Result<Vec<(Option<Dimension>, Holder)>, CommandError> {
    if let Some(Argument::Position(_)) = context.get(key) {
        return Ok(vec![(
            None,
            Holder::block(game, source, context, key, not_a_container)?,
        )]);
    }
    let targets = context.selection(key, game, source);
    if targets.is_empty() {
        return Err(CommandError::new("argument.entity.notfound.entity"));
    }
    Ok(targets.into_iter().map(Holder::of).collect())
}
