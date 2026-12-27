//! The destination consumes the result of one roll, even for multiple targets.
use super::*;
use crate::{
    block_entity::transfer::Container,
    game::{
        effects::Living,
        tables::{Cast, Stage, Who},
    },
    loot,
};
use glowberry_data::SyncedRegistry;
use glowberry_protocol::packets::block::BlockPos;
use slots::Holder;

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
        node.then(
            B::literal("fish")
                .then(B::argument("loot_table", A::LootTable("minecraft:fishing")).then(tool())),
        )
        .then(B::literal("kill").then(entity("victim", true, false).executes(run)))
        .then(
            B::literal("loot")
                .then(B::argument("loot_table", A::LootTable("minecraft:chest")).executes(run)),
        )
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
    game.flush_scores();
    let place = source.origin(game);
    let (actor, position) = (place.actor(), place.position());
    let cast = definitions::cast(&game.players, &game.entities, &game.parked, actor);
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
        if loot::own_table(mob).is_none() && !definitions::exists(&id) {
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
            loot::Killer {
                looting: loot::enchantment_level(hand, "minecraft:looting"),
                player: matches!(source, Sender::Player(_)),
                luck,
                ..Default::default()
            },
            hand,
            Stage::when(|| {
                Stage::new(Cast {
                    attacker: cast.this,
                    direct: cast.this,
                    hunter: cast.this.filter(|_| player.is_some()),
                    damage: glowberry_data::DamageKind::named("minecraft:magic"),
                    unsourced: true,
                    ..Cast::around(&game.players, &game.entities)
                        .by(Who::Slot(&game.entities, *slot))
                })
                .at(position)
            }),
            0,
        );
        return Ok((id, stacks.map_err(stopped)?));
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
                loot::mine(
                    &mut game.world,
                    pos,
                    tool,
                    luck,
                    Stage::when(|| Stage::new(cast)),
                )
                .map_err(stopped)?,
            ));
        }
    }
    let Some(Argument::Table(table)) = c.get("loot_table") else {
        unreachable!()
    };
    let centre = |pos: BlockPos| [pos.x, pos.y, pos.z].map(|n| f64::from(n) + 0.5);
    let stage = Stage::new(cast).at(origin.map_or(position, centre));
    let stage = if origin.is_some() {
        stage.with(tool)
    } else {
        stage
    };
    let Some(id) = &table.name else {
        return Ok((
            String::new(),
            loot::inline_roll(&mut game.world, table.get(), stage).map_err(stopped)?,
        ));
    };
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
        loot::command_roll(&mut game.world, id, tool, biome, 0., Some(stage)).map_err(stopped)?,
    ))
}

/// Nothing is given or put anywhere when the table was stopped.
fn stopped<T>(_: T) -> CommandError {
    CommandError::new("command.failed")
}

fn slot_id(name: &str) -> Result<usize, CommandError> {
    slots::number(name)
        .ok_or_else(|| CommandError::with_args("slot.unknown", [name.to_owned().into()], None))
}

fn run(game: &mut Game, source: Sender, c: &Context<'_>) -> Result<(), CommandError> {
    use arguments::Target;

    let dimension = game.dimension();
    let first = match c.get("slot") {
        Some(Argument::String(slot)) => Some(slot_id(slot)?),
        _ => None,
    };
    let dest = if let Some(pos) = world::resolve_block_pos(game, source, c, "dest") {
        world::check_pos_loaded(game, pos)?;
        let container = Container::single(&game.world, &game.rules, pos)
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
        Holder::Block(container).unpack(game)?;
        if let Some(first) = first {
            let mut stacks: Vec<_> = replacements(first, container.rules.slot_count)
                .filter(|(slot, stack)| container.accepts_loot(&game.world, *slot, stack))
                .collect();
            Holder::Block(container).write(game, &mut stacks);
            accepted.extend(stacks.into_iter().map(|(_, stack)| stack));
        } else {
            for stack in &stacks {
                if container.insert_loot(&mut game.world, stack) {
                    accepted.push(stack.clone());
                }
            }
            if !accepted.is_empty() {
                let (pos, _) = container.positions();
                game.edit_blocks(|level| crate::block::display::changed(level, pos));
            }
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
                    if let Some(first) = first {
                        let mut stacks: Vec<_> = replacements(first, 504).collect();
                        Holder::Player(conn).write(game, &mut stacks);
                        accepted.extend(stacks.into_iter().map(|(_, stack)| stack));
                    } else {
                        let player = &mut game.players[index];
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
                    let holder = Holder::Entity(slot);
                    let wanted: Vec<_> = replacements(first, 504).collect();
                    let numbers: Vec<_> = wanted.iter().map(|(slot, _)| *slot).collect();
                    let has = holder.read(game, &numbers);
                    let mut stacks = wanted;
                    stacks.retain(|(slot, _)| has.iter().any(|(own, _)| own == slot));
                    holder.write(game, &mut stacks);
                    accepted.extend(stacks.into_iter().map(|(_, stack)| stack));
                }
            }
        }
    }
    game.enter(dimension);
    c.result.set(Some(accepted.len() as i32));
    let named = c.has_literal("mine") || c.has_literal("kill");
    let response = if let [stack] = accepted.as_slice() {
        let mut args = vec![stack.count().into(), names::item_display_name(stack).into()];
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
