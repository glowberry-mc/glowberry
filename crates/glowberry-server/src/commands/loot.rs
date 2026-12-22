//! The destination consumes the result of one roll, even for multiple targets.
use super::*;
use crate::{block_entity::transfer::Container, game::effects::Living, inventory, loot};
use glowberry_data::{SyncedRegistry, property::Direction};

pub(super) fn register(commands: &mut Dispatcher) {
    use Builder as B;
    use CommandArgument as A;
    let entity = |name, single, players_only| {
        B::argument(
            name,
            A::Entity {
                single,
                players_only,
            },
        )
        .suggests(suggest_entities)
    };
    let tool = || {
        B::argument("origin", A::BlockPos)
            .executes(run)
            .then(B::literal("mainhand").executes(run))
            .then(B::literal("offhand").executes(run))
            .then(B::argument("tool", A::ItemStack).executes(run))
    };
    let sources = |node: Builder| {
        node.then(B::literal("fish").then(B::argument("table", A::ResourceId).then(tool())))
            .then(B::literal("kill").then(entity("victim", true, false).executes(run)))
            .then(B::literal("loot").then(B::argument("table", A::ResourceId).executes(run)))
            .then(B::literal("mine").then(tool()))
    };
    let slots = || {
        sources(B::argument("slot", A::Word)).then(sources(B::argument(
            "count",
            A::Integer {
                min: Some(0),
                max: None,
            },
        )))
    };
    commands.register(
        B::literal("loot")
            .requires(2)
            .then(B::literal("give").then(sources(entity("targets", false, true))))
            .then(
                B::literal("spawn")
                    .then(sources(B::argument("spawn", A::Vec3 { auto_center: true }))),
            )
            .then(B::literal("insert").then(sources(B::argument("dest", A::BlockPos))))
            .then(
                B::literal("replace")
                    .then(B::literal("block").then(B::argument("dest", A::BlockPos).then(slots())))
                    .then(B::literal("entity").then(entity("targets", false, false).then(slots()))),
            ),
    );
}

fn roll(
    game: &mut Game,
    source: Sender,
    c: &Context<'_>,
) -> Result<(String, Vec<ItemStack>), CommandError> {
    let player = source.player().ok().map(|i| &game.players[i]);
    let luck = player.as_ref().map_or(0., |p| p.effects.luck());
    let tool = match c.get("tool") {
        Some(Argument::ItemStack(stack)) => stack,
        _ if c.has_literal("mainhand") => player
            .ok_or_else(|| CommandError::new("permissions.requires.player"))?
            .inventory
            .main_hand(),
        _ if c.has_literal("offhand") => player
            .ok_or_else(|| CommandError::new("permissions.requires.player"))?
            .inventory
            .off_hand(),
        _ => &ItemStack::EMPTY,
    };
    if let Some(Argument::Entity(selector, _)) = c.get("victim") {
        let targets = selector.select_living(game, source);
        if matches!(targets.as_slice(), [Living::Stand(_)]) {
            // What a broken stand leaves isn't loot.
            return Ok(("minecraft:entities/armor_stand".to_owned(), Vec::new()));
        }
        let [Living::Mob(slot)] = targets.as_slice() else {
            return Err(CommandError::new("argument.entity.notfound.entity"));
        };
        let mob = game.entities.mob(*slot);
        let id = loot::mob_table(mob);
        if glowberry_data::loot::named_table(&id).is_none() {
            return Err(CommandError::with_args(
                "commands.drop.no_loot_table",
                [mob.type_id.name().to_string().into()],
                None,
            ));
        }
        let hand = player.map_or(&ItemStack::EMPTY, |p| p.inventory.main_hand());
        let vehicle = game
            .entities
            .by_id(mob.vehicle)
            .filter(|s| s.is_mob())
            .map(|s| game.entities.mob(s).type_id.name());
        let stacks = loot::kill(
            &mut game.world,
            mob,
            vehicle,
            loot::enchantment_level(hand, "minecraft:looting"),
            loot::Killer {
                player: matches!(source, Sender::Player(_)),
                luck,
                ..Default::default()
            },
            hand,
        );
        return Ok((id, stacks));
    }
    let origin = world::resolve_block_pos(game, source, c, "origin");
    if let Some(pos) = origin {
        world::check_pos_loaded(game, pos)?;
        if c.has_literal("mine") {
            let block = game.world.block(pos).block();
            let id = block.loot_owner().ok_or_else(|| {
                CommandError::with_args(
                    "commands.drop.no_loot_table.block",
                    [
                        Text::translate(format!("block.{}", block.name().replace(':', ".")), [])
                            .into(),
                    ],
                    None,
                )
            })?;
            let (namespace, path) = id.name().split_once(':').unwrap();
            return Ok((
                format!("{namespace}:blocks/{path}"),
                loot::mine(&mut game.world, pos, tool, luck),
            ));
        }
    }
    let Some(Argument::String(name)) = c.get("table") else {
        unreachable!()
    };
    let id = arguments::normalise_id(name).into_owned();
    if id == "minecraft:empty" || glowberry_data::loot::named_table(&id).is_none() {
        return Err(CommandError::with_args(
            "argument.resource_or_id.no_such_element",
            [id.into(), "minecraft:loot_table".to_string().into()],
            None,
        ));
    }
    let pos =
        origin.unwrap_or_else(|| crate::entity::mob::block_at(source.origin(game).position()));
    let biome = SyncedRegistry::get("minecraft:worldgen/biome")
        .and_then(|r| {
            r.entries
                .get(usize::from(game.world.biome([pos.x, pos.y, pos.z])))
        })
        .copied();
    Ok((
        id.clone(),
        loot::command_roll(&mut game.world, &id, tool, biome, 0.),
    ))
}

pub(super) fn slot_id(name: &str) -> Result<usize, CommandError> {
    for (prefix, start, len) in [
        ("container.", 0, 54),
        ("hotbar.", 0, 9),
        ("inventory.", 9, 27),
        ("enderchest.", 200, 27),
        ("player.crafting.", 500, 4),
        ("horse.", 500, 15),
        ("mob.inventory.", 300, 8),
    ] {
        if let Some(index) = name
            .strip_prefix(prefix)
            .and_then(|n| n.parse::<usize>().ok())
            .filter(|&i| i < len)
        {
            return Ok(start + index);
        }
    }
    Ok(match name {
        "contents" => 0,
        "player.cursor" | "horse.chest" => 499,
        "weapon" | "weapon.mainhand" => 98,
        "weapon.offhand" => 99,
        "armor.feet" => 100,
        "armor.legs" => 101,
        "armor.chest" => 102,
        "armor.head" => 103,
        "armor.body" => 105,
        "saddle" => 106,
        _ => {
            return Err(CommandError::with_args(
                "slot.unknown",
                [name.to_owned().into()],
                None,
            ));
        }
    })
}

fn run(game: &mut Game, source: Sender, c: &Context<'_>) -> Result<(), CommandError> {
    use crate::entity::{BOATS, CARTS};
    use arguments::Target;

    let dimension = game.dimension();
    let first = match c.get("slot") {
        Some(Argument::String(slot)) => Some(slot_id(slot)?),
        _ => None,
    };
    let dest = if let Some(pos) = world::resolve_block_pos(game, source, c, "dest") {
        world::check_pos_loaded(game, pos)?;
        let container = Container::at(&game.world, &game.rules, pos)
            .filter(|b| b.rules.slot_count > 0)
            .ok_or_else(|| {
                CommandError::with_args(
                    "commands.item.target.not_a_container",
                    [pos.x.into(), pos.y.into(), pos.z.into()],
                    None,
                )
            })?;
        if let Some(i) = first.filter(|&i| i >= container.rules.slot_count) {
            return Err(CommandError::with_args(
                "commands.item.target.no_such_slot",
                [(i as i32).into()],
                None,
            ));
        }
        Some(container)
    } else {
        None
    };
    let targets = if let Some(Argument::Entity(selector, _)) = c.get("targets") {
        let targets = selector.select_entities(game, source.origin(game));
        if targets.is_empty() {
            return Err(CommandError::new("argument.entity.notfound.entity"));
        }
        targets
    } else {
        Vec::new()
    };
    let (id, stacks) = roll(game, source, c)?;
    let count = match c.get("count") {
        Some(Argument::Int(n)) => *n as usize,
        _ => stacks.len(),
    };
    let mut accepted = Vec::new();
    let replacements = |first: usize, end: usize| {
        (first..end)
            .take(count)
            .enumerate()
            .map(|(i, slot)| (slot, stacks.get(i).cloned().unwrap_or_default()))
    };
    if let Some(container) = dest {
        container.unpack(&mut game.world);
        if let Some(first) = first {
            for (slot, stack) in replacements(first, container.rules.slot_count) {
                if container.set(&mut game.world, slot, stack.clone()) {
                    accepted.push(stack);
                }
            }
        } else {
            for stack in &stacks {
                if container.insert(&mut game.world, Direction::Up, stack, None) > 0 {
                    accepted.push(stack.clone());
                }
            }
        }
        if !accepted.is_empty() {
            container.changed(&mut game.world);
        }
    } else if let Some(Argument::Position(coords)) = c.get("spawn") {
        let (pos, yaw, pitch) = source.location(game);
        let pos = coords.position(pos, yaw, pitch);
        if !valid_teleport_position(pos) {
            return Err(CommandError::new("argument.pos.outofworld"));
        }
        for stack in &stacks {
            game.spawn_item(pos, [0., 0.2, 0.], stack.clone(), 10, None);
            accepted.push(stack.clone());
        }
    } else {
        for target in targets {
            match target {
                Target::Player(conn) => {
                    let Some(index) = game.locate(conn) else {
                        continue;
                    };
                    let player = &mut game.players[index];
                    if let Some(first) = first {
                        for (slot, stack) in replacements(first, 504) {
                            if (200..227).contains(&slot) {
                                crate::player_data::open_ender(
                                    &mut player.inventory,
                                    player.data.as_ref(),
                                );
                                player.inventory.ender.as_mut().unwrap()[slot - 200] =
                                    stack.clone();
                                accepted.push(stack);
                                continue;
                            }
                            let index = match slot {
                                499 => {
                                    player.inventory.carried = stack.clone();
                                    accepted.push(stack);
                                    continue;
                                }
                                500..=503 => inventory::CRAFTING.start + slot - 500,
                                0..=8 => inventory::HOTBAR.start + slot,
                                9..=35 => slot,
                                98 => inventory::HOTBAR.start + player.inventory.selected(),
                                99 => inventory::OFF_HAND,
                                100..=103 => 108 - slot,
                                _ => continue,
                            };
                            player.inventory.set_slot(index, stack.clone());
                            if inventory::CRAFTING.contains(&index) {
                                player.inventory.refresh_result();
                            }
                            accepted.push(stack);
                        }
                    } else {
                        for stack in &stacks {
                            if player.inventory.add(stack.clone()).is_empty() {
                                accepted.push(stack.clone());
                            }
                        }
                    }
                }
                Target::Entity(dim, slot) => {
                    let Some(first) = first else { continue };
                    game.enter(dim);
                    if matches!(slot.pool(), BOATS | CARTS) {
                        if let Some(kind) = game.entities.cargo(slot).kind
                            && first < kind.slots()
                            && count > 0
                        {
                            game.unpack_vehicle(slot, 0.);
                            let slots = game.entities.cargo_mut(slot).slots_mut();
                            for (i, stack) in replacements(first, slots.len()) {
                                slots[i] = stack.clone();
                                accepted.push(stack);
                            }
                        }
                        continue;
                    }
                    if !slot.is_mob() {
                        continue;
                    }
                    let mob = game.entities.mob_mut(slot);
                    for (i, stack) in replacements(first, 107) {
                        let key = match i {
                            98 => "mainhand",
                            99 => "offhand",
                            100 => "feet",
                            101 => "legs",
                            102 => "chest",
                            103 => "head",
                            105 => "body",
                            106 => "saddle",
                            _ => continue,
                        };
                        let extra = std::sync::Arc::make_mut(
                            mob.extra.get_or_insert_with(Default::default),
                        );
                        if let Some(item) = stack.to_nbt(|_| {}) {
                            if extra.compound("equipment").is_none() {
                                extra.insert("equipment", glowberry_nbt::Compound::new());
                            }
                            extra.compound_mut("equipment").unwrap().insert(key, item);
                        } else if let Some(gear) = extra.compound_mut("equipment") {
                            gear.remove(key);
                        }
                        mob.sync.dirty = true;
                        accepted.push(stack);
                    }
                }
            }
        }
    }
    game.enter(dimension);
    let named = c.has_literal("mine") || c.has_literal("kill");
    let response = if let [stack] = accepted.as_slice() {
        let mut args = vec![
            stack.count().into(),
            vanilla::item_display_name(stack).into(),
        ];
        if named {
            args.push(id.into());
        }
        Text::translate(
            if named {
                "commands.drop.success.single_with_table"
            } else {
                "commands.drop.success.single"
            },
            args,
        )
    } else {
        let mut args = vec![TranslationArg::Number(accepted.len() as i32)];
        if named {
            args.push(id.into());
        }
        Text::translate(
            if named {
                "commands.drop.success.multiple_with_table"
            } else {
                "commands.drop.success.multiple"
            },
            args,
        )
    };
    feedback(game, source, response);
    Ok(())
}
