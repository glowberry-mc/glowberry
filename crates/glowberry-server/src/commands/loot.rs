//! The destination consumes the result of one roll, even for multiple targets.
use super::*;
use crate::{
    block_entity::transfer::Container,
    game::{
        effects::Living,
        tables::{Cast, Stage, Who},
    },
    loot,
    world::{MapSearch, MenuBlock, View, sequences::Turn},
};
use glowberry_data::SyncedRegistry;
use glowberry_protocol::packets::block::BlockPos;
use slots::Holder;
use std::task::Poll;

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
        sources(B::argument("slot", A::ItemSlot)).then(sources(B::argument(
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

enum Input {
    Empty,
    Kill(i32, loot::Killer, bool),
    Mine(glowberry_data::BlockState, f32),
    Table(Option<Rc<tables::Table>>, bool),
}

enum Recipient {
    Player(ConnId),
    Entity(Dimension, i32),
}

/// Keep resolved positions, connection ids and entity ids across ticks.
/// A pool slot can be reused, and a selector can pick different recipients.
pub(super) struct Search {
    id: String,
    input: Input,
    tool: ItemStack,
    origin: BlockPos,
    dest: Option<BlockPos>,
    inventory: Option<MenuBlock>,
    targets: Vec<Recipient>,
    spawn: Option<[f64; 3]>,
    first: Option<usize>,
    count: Option<usize>,
    generation: u32,
    maps: loot::ChestMaps,
    pending: Option<MapSearch>,
    start: Option<loot::Draw>,
    turn: Option<Turn>,
}

impl Search {
    pub fn hold(&mut self, game: &mut Game) {
        self.inventory = self.dest.map(|pos| game.world.open_inventories.open(pos));
    }

    pub fn release(&mut self, game: &mut Game) {
        self.turn = None;
        if let Some(block) = self.inventory.take() {
            game.world.open_inventories.close(block);
        }
    }

    pub fn load_view(&self) -> Option<View> {
        self.pending.as_ref()?.load_view()
    }

    fn roll(
        &self,
        game: &Game,
        source: Sender,
        rng: &mut loot::Draw,
    ) -> Result<Vec<ItemStack>, CommandError> {
        let place = source.origin(game);
        let cast = definitions::cast(&game.players, &game.entities, &game.parked, place.actor());
        let world = &game.world;
        match &self.input {
            Input::Empty => Ok(Vec::new()),
            Input::Mine(state, luck) => {
                world::check_pos_loaded(game, self.origin)?;
                if world.block(self.origin) != *state {
                    return Err(stopped(()));
                }
                loot::mine(
                    world,
                    self.origin,
                    &self.tool,
                    *luck,
                    Stage::when(|| Stage::new(cast)),
                    rng,
                    &self.maps,
                )
                .map_err(stopped)
            }
            Input::Kill(id, killer, hunter) => {
                let slot = game
                    .entities
                    .by_id(*id)
                    .filter(|s| s.is_mob())
                    .ok_or_else(|| CommandError::new("argument.entity.notfound.entity"))?;
                let mob = game.entities.mob(slot);
                if loot::mob_table(mob) != self.id {
                    return Err(stopped(()));
                }
                let vehicle = game
                    .entities
                    .by_id(mob.vehicle)
                    .filter(|s| s.is_mob())
                    .map(|s| game.entities.mob(s).type_id.name());
                let stage = Stage::when(|| {
                    Stage::new(Cast {
                        attacker: cast.this,
                        direct: cast.this,
                        hunter: cast.this.filter(|_| *hunter),
                        damage: glowberry_data::DamageKind::named("minecraft:magic"),
                        unsourced: true,
                        ..Cast::around(&game.players, &game.entities)
                            .by(Who::Slot(&game.entities, slot))
                    })
                    .at(place.position())
                });
                rng.command(
                    &self.id,
                    None,
                    loot::mob_context(mob, vehicle, *killer, &self.tool),
                    stage.map(|stage| (world, stage)),
                    &self.maps,
                )
                .map_err(stopped)
            }
            Input::Table(inline, fish) => {
                let pos = self.origin;
                let stage = if *fish {
                    Stage::new(cast)
                        .at([pos.x, pos.y, pos.z].map(|n| f64::from(n) + 0.5))
                        .with(&self.tool)
                } else {
                    Stage::new(cast).at(place.position())
                };
                let biome = SyncedRegistry::get("minecraft:worldgen/biome")
                    .and_then(|r| {
                        r.entries
                            .get(usize::from(world.biome([pos.x, pos.y, pos.z])))
                    })
                    .copied();
                rng.command(
                    &self.id,
                    inline.as_deref(),
                    loot::Context::reward(&self.tool, biome),
                    Some((world, stage)),
                    &self.maps,
                )
                .map_err(stopped)
            }
        }
    }

    pub fn poll(&mut self, game: &mut Game, source: Sender) -> Poll<later::Outcome> {
        if self.generation != glowberry_data::swaps() {
            return Poll::Ready(Err(CommandError::new("Loot tables changed. Try again.")));
        }
        if let Some(block) = self.inventory {
            world::check_pos_loaded(game, block.pos)?;
            if !game.world.open_inventories.contains(block) {
                return Poll::Ready(Err(stopped(())));
            }
        }
        if let Some(search) = &mut self.pending {
            let answer = std::task::ready!(game.world.poll_map(search));
            self.maps
                .answers
                .push((self.maps.waiting.take().unwrap(), answer));
            self.pending = None;
        }
        game.flush_scores();
        self.maps.used.borrow_mut().clear();
        if self.start.is_none()
            && let Some(turn) = &self.turn
        {
            if !turn.ready(&game.world) {
                return Poll::Pending;
            }
            turn.begin(&mut game.world);
        }
        let start = self.start.get_or_insert_with(|| match &self.input {
            Input::Table(Some(table), _) => loot::Draw::inline(&game.world, table),
            _ => loot::Draw::new(&game.world, &self.id),
        });
        if self.turn.is_none()
            && let Some(name) = start.name(&self.id)
            && game.world.sequence_busy(name)
        {
            later::room(game)?;
            self.turn = Some(game.world.queue_sequence(name));
            self.start = None;
            return Poll::Pending;
        }
        let mut rng = start.clone();
        let stacks = self.roll(game, source, &mut rng)?;
        if self.maps.over_limit.get() {
            return Poll::Ready(Err(CommandError::new(
                "Too many exploration maps in one loot command.",
            )));
        }
        if let Some(target) = self.maps.waiting.get() {
            if self.maps.answers.is_empty() && self.turn.is_none() {
                later::room(game)?;
                if let Some(name) = rng.name(&self.id) {
                    let turn = game.world.queue_sequence(name);
                    turn.begin(&mut game.world);
                    self.turn = Some(turn);
                }
            }
            self.pending = Some(game.world.search_map(self.origin, target));
            return Poll::Pending;
        }
        // Opening the destination can draw from this very sequence.
        if self.maps.answers.is_empty() {
            rng.commit(&mut game.world, &self.id);
        } else if self
            .turn
            .as_ref()
            .is_none_or(|turn| turn.current(&game.world))
        {
            rng.finish_later(&mut game.world, &self.id);
        }
        Poll::Ready(self.deliver(game, source, stacks))
    }
}

/// Nothing is given or put anywhere when the table was stopped.
fn stopped<T>(_: T) -> CommandError {
    CommandError::new("command.failed")
}

fn run(game: &mut Game, source: Sender, c: &Context<'_>) -> Result<i32, CommandError> {
    use arguments::Target;

    let first = match c.get("slot") {
        Some(Argument::ItemSlot(slot)) => Some(*slot),
        _ => None,
    };
    let dest = if let Some(pos) = world::resolve_block_pos(game, source, c, "dest") {
        container(game, pos, first)?;
        Some(pos)
    } else {
        None
    };
    let targets = if let Some(Argument::Entity(selector, _)) = c.get("targets") {
        let targets = selector.select_entities(game, source.origin(game));
        if targets.is_empty() {
            return Err(CommandError::new(if c.has_literal("give") {
                "argument.entity.notfound.player"
            } else {
                "argument.entity.notfound.entity"
            }));
        }
        targets
            .into_iter()
            .map(|target| match target {
                Target::Player(conn) => Recipient::Player(conn),
                Target::Entity(dim, slot) => {
                    let entities = if game.dimension() == dim {
                        &game.entities
                    } else {
                        &game
                            .parked
                            .iter()
                            .find(|p| p.world.dimension() == dim)
                            .unwrap()
                            .entities
                    };
                    Recipient::Entity(dim, entities.identity(slot).0)
                }
            })
            .collect()
    } else {
        Vec::new()
    };
    let spawn = if let Some(Argument::Position(coords)) = c.get("spawn") {
        let (pos, yaw, pitch) = source.location(game);
        let pos = coords.position(pos, yaw, pitch);
        if !valid_teleport_position(pos) {
            return Err(CommandError::new("argument.pos.outofworld"));
        }
        Some(pos)
    } else {
        None
    };
    let count = match c.get("count") {
        Some(Argument::Int(n)) => Some(*n as usize),
        _ => None,
    };
    let player = source.player().ok().map(|i| &game.players[i]);
    let luck = player.map_or(0., |p| p.effects.luck());
    let mut tool = match c.get("tool") {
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
    let pos = world::resolve_block_pos(game, source, c, "origin");
    if let Some(pos) = pos {
        world::check_pos_loaded(game, pos)?;
    }
    let origin =
        pos.unwrap_or_else(|| crate::entity::mob::block_at(source.origin(game).position()));
    let (id, input) = if let Some(Argument::Entity(selector, _)) = c.get("victim") {
        match selector.select_living(game, source).as_slice() {
            [Living::Stand(_)] => ("minecraft:entities/armor_stand".to_owned(), Input::Empty),
            [Living::Mob(slot)] => {
                let mob = game.entities.mob(*slot);
                let id = loot::mob_table(mob);
                if loot::own_table(mob).is_none() && !definitions::exists(&id) {
                    return Err(CommandError::with_args(
                        "commands.drop.no_loot_table",
                        [mob.type_id.name().to_string().into()],
                        None,
                    ));
                }
                tool = player.map_or(&ItemStack::EMPTY, |p| p.inventory.main_hand());
                (
                    id,
                    Input::Kill(
                        mob.id,
                        loot::Killer {
                            looting: loot::enchantment_level(tool, "minecraft:looting"),
                            player: matches!(source, Sender::Player(_)),
                            luck,
                            ..Default::default()
                        },
                        player.is_some(),
                    ),
                )
            }
            _ => return Err(CommandError::new("argument.entity.notfound.entity")),
        }
    } else if c.has_literal("mine") {
        let state = game.world.block(origin);
        let block = state.block();
        let id = block.loot_owner().ok_or_else(|| {
            CommandError::with_args(
                "commands.drop.no_loot_table.block",
                [Text::translate(format!("block.{}", block.name().replace(':', ".")), []).into()],
                None,
            )
        })?;
        let (namespace, path) = id.name().split_once(':').unwrap();
        (
            format!("{namespace}:blocks/{path}"),
            Input::Mine(state, luck),
        )
    } else {
        let Some(Argument::Table(table)) = c.get("loot_table") else {
            unreachable!()
        };
        (
            table.name.clone().unwrap_or_default(),
            Input::Table(
                if table.name.is_none() {
                    table.found.clone()
                } else {
                    None
                },
                pos.is_some(),
            ),
        )
    };
    let mut search = Search {
        id,
        input,
        tool: tool.clone(),
        origin,
        dest,
        inventory: None,
        targets,
        spawn,
        first,
        count,
        generation: glowberry_data::swaps(),
        maps: loot::ChestMaps {
            search: game.world.searches_maps(),
            mining: c.has_literal("mine"),
            ..Default::default()
        },
        pending: None,
        start: None,
        turn: None,
    };
    match search.poll(game, source) {
        Poll::Ready(result) => return result,
        Poll::Pending => {
            search.hold(game);
            c.later.set(Some(later::Job::Loot(Box::new(search))));
        }
    }
    Ok(0)
}

fn container(game: &Game, pos: BlockPos, first: Option<usize>) -> Result<Container, CommandError> {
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
    Ok(container)
}

impl Search {
    fn deliver(
        &mut self,
        game: &mut Game,
        source: Sender,
        stacks: Vec<ItemStack>,
    ) -> later::Outcome {
        let dimension = game.dimension();
        let first = self.first;
        let count = self.count.unwrap_or(stacks.len());
        // A discarded map counts for spawn and takes a replacement
        // slot. Neither a player nor a container accepts it as an insert.
        let mut accepted = Vec::new();
        let replacements = |first: usize, end: usize| {
            (first..end)
                .take(count)
                .enumerate()
                .map(|(i, slot)| (slot, stacks.get(i).cloned().unwrap_or_default()))
        };
        if let Some(pos) = self.dest {
            let container = container(game, pos, first)?;
            Holder::Block(container).unpack(game)?;
            if let Some(first) = first {
                let mut stacks: Vec<_> = replacements(first, container.rules.slot_count)
                    .filter(|(slot, stack)| container.accepts_loot(&game.world, *slot, stack))
                    .collect();
                Holder::Block(container).write(game, &mut stacks);
                accepted.extend(stacks.into_iter().map(|(_, stack)| stack));
            } else {
                for stack in &stacks {
                    if !stack.is_empty() && container.insert_loot(&mut game.world, stack) {
                        accepted.push(stack.clone());
                    }
                }
                if !accepted.is_empty() {
                    let (pos, _) = container.positions();
                    game.edit_blocks(|level| crate::block::display::changed(level, pos));
                }
            }
        } else if let Some(pos) = self.spawn {
            for stack in &stacks {
                game.spawn_item(pos, [0., 0.2, 0.], stack.clone(), 10, None);
                accepted.push(stack.clone());
            }
        } else {
            for target in self.targets.drain(..) {
                match target {
                    Recipient::Player(conn) => {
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
                                if !stack.is_empty()
                                    && player.inventory.add(stack.clone()).is_empty()
                                {
                                    accepted.push(stack.clone());
                                }
                            }
                        }
                    }
                    Recipient::Entity(dim, id) => {
                        let Some(first) = first else { continue };
                        if !game.is_open(dim) {
                            continue;
                        }
                        game.enter(dim);
                        let Some(slot) = game.entities.by_id(id) else {
                            continue;
                        };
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
        if !needs_feedback(game, source) {
            return Ok(accepted.len() as i32);
        }
        let named = !matches!(self.input, Input::Table(..));
        let id = std::mem::take(&mut self.id);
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
        Ok(accepted.len() as i32)
    }
}
