//! `/enchant`. Built to the datapack probe's `enchant` recordings.
use super::{
    slots::{self, Holder},
    vanilla::ENTITIES,
    *,
};
use crate::enchantments::{component, list, with_list};
use crate::entity::STANDS;
use glowberry_data::enchantments::{compatible, definition};
use glowberry_protocol::item::{Enchantment, ItemStack};

const ENCHANTMENTS: &str = "minecraft:enchantment";

pub(super) fn register(commands: &mut Dispatcher) {
    let argument = Builder::argument;
    let level = CommandArgument::Integer {
        min: Some(0),
        max: None,
    };
    let kind = argument("enchantment", CommandArgument::Resource(ENCHANTMENTS))
        .lists_registry(|_, _, prefix| suggest_ids(registry().entries.iter().copied(), prefix))
        .executes(enchant)
        .then(argument("level", level).executes(enchant));
    commands.register(
        Builder::literal("enchant")
            .requires(2)
            .then(argument("targets", ENTITIES).then(kind)),
    );
}

fn registry() -> &'static glowberry_data::SyncedRegistry {
    glowberry_data::SyncedRegistry::get(ENCHANTMENTS).expect("vanilla enchantments")
}

/// The stack with the enchantment added, if the item takes it and nothing on
/// it stands in the way.
fn enchanted(stack: &ItemStack, id: i32, level: u8) -> Option<ItemStack> {
    let now = list(stack, false);
    if !definition(id)?.supported.contains_item(stack.item())
        || !now.iter().all(|other| compatible(id, other.id))
    {
        return None;
    }
    // Level 0 is allowed and changes nothing. Nor does any level on an item
    // that has had its enchantments component taken away.
    if level == 0 || matches!(component(stack, "minecraft:enchantments"), Some(None)) {
        return Some(stack.clone());
    }
    let mut now = now.to_vec();
    now.push(Enchantment { id, level });
    Some(with_list(stack, false, &now))
}

fn enchant(game: &mut Game, sender: Sender, context: &Context<'_>) -> Result<(), CommandError> {
    let Some(Argument::String(name)) = context.get("enchantment") else {
        unreachable!()
    };
    let id = registry().id_of(name).expect("a checked enchantment") as i32;
    let level = match context.get("level") {
        Some(&Argument::Int(level)) => level,
        _ => 1,
    };
    let targets = context.selection("targets", game, sender);
    if targets.is_empty() {
        return Err(CommandError::new("argument.entity.notfound.entity"));
    }
    let max = definition(id).map_or(1, |definition| definition.max_level);
    if level > max.into() {
        return Err(CommandError::with_args(
            "commands.enchant.failed.level",
            [level.into(), i32::from(max).into()],
            None,
        ));
    }
    let level = level as u8;
    let hand = slots::number("weapon.mainhand").expect("a hand");
    let home = game.dimension();
    let mut done = 0;
    let mut last = None;
    let mut problem = "commands.enchant.failed";
    let mut subject = None;
    for &target in &targets {
        let Some(who) = target_name(game, target) else {
            continue;
        };
        let living = match target {
            arguments::Target::Player(_) => true,
            arguments::Target::Entity(_, slot) => slot.is_mob() || slot.pool() == STANDS,
        };
        let (dimension, holder) = Holder::of(target);
        game.enter(dimension.unwrap_or(home));
        let held = living
            .then(|| holder.read(game, &[hand]).pop())
            .flatten()
            .map(|(_, stack)| stack)
            .unwrap_or_default();
        if let Some(stack) = enchanted(&held, id, level).filter(|_| !held.is_empty()) {
            holder.write(game, &mut vec![(hand, stack)]);
            done += 1;
            last = Some(who);
        } else {
            let plain = |text: &Text| Text::plain(names::plain(text));
            (problem, subject) = if !living {
                ("commands.enchant.failed.entity", Some(plain(&who)))
            } else if held.is_empty() {
                ("commands.enchant.failed.itemless", Some(plain(&who)))
            } else {
                let item = names::item_plain_name(&held);
                ("commands.enchant.failed.incompatible", Some(item))
            };
        }
        game.enter(home);
    }
    if done == 0 {
        // Only a single target gets told what is wrong with it.
        return Err(match subject.filter(|_| targets.len() == 1) {
            Some(subject) => CommandError::with_args(problem, [subject.into()], None),
            None => CommandError::new("commands.enchant.failed"),
        });
    }
    context.result.set(Some(done));
    let mut entry = registry().entry_nbt(id as usize);
    let description =
        glowberry_nbt::read_network_slice(&mut entry, glowberry_nbt::Limits::network())
            .ok()
            .and_then(|tag| tag.as_compound()?.get("description").cloned())
            .map(Text::from_nbt)
            .unwrap_or_else(|| Text::plain(name.to_string()));
    let curse = glowberry_data::tags::enchantment::CURSE.contains(id as u32);
    let mut shown = description.color(if curse { "red" } else { "gray" });
    if level != 1 || max != 1 {
        shown = shown
            .append(Text::plain(" "))
            .append(Text::translate(format!("enchantment.level.{level}"), []));
    }
    let text = if done == 1 {
        let who = last.expect("somebody took it");
        Text::translate(
            "commands.enchant.success.single",
            [shown.into(), who.into()],
        )
    } else {
        Text::translate(
            "commands.enchant.success.multiple",
            [shown.into(), done.into()],
        )
    };
    feedback(game, sender, text);
    Ok(())
}
