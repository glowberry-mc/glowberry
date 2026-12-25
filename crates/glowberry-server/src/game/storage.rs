//! Container access and transient lid state. No viewer or animation state is saved.

use glowberry_data::{
    BlockState, SoundEventId,
    property::{Direction, FACING, OPEN},
    tags,
};
use glowberry_nbt::Compound;
use glowberry_protocol::{
    Text,
    item::ItemStack,
    packets::{
        block::{BlockPos, Sound},
        play::{GameMode, SystemChat},
    },
};

use super::{
    Game, Player,
    fixtures::{Blow, Force},
};
use crate::game::tables::Cast;
use crate::{
    block::{DirectionExt, Effect, flags, relative},
    block_entity::{
        BlockEntityData, StorageBlockEntity, StorageKind,
        furnace::{Furnace, FurnaceKind},
    },
    container::{OpenContainer, container_sound_pos, is_chest_blocked_by, resolve_chest_pair},
    entity::{intersects, physics},
    player_data,
};

pub(super) mod lock;

impl Game {
    pub(super) fn place_container(&mut self, pos: BlockPos, stack: Option<&ItemStack>) {
        let block = self.world.block(pos).block();
        if self.world.command_block(pos).is_some() {
            self.furnish_command_block(pos, stack);
            return;
        }
        if let Some(kind) = StorageKind::for_block(block) {
            let mut storage = StorageBlockEntity::new(kind);
            if let crate::block_entity::StorageItems::Crafter { triggered, .. } =
                &mut *storage.items
            {
                *triggered = self
                    .world
                    .block(pos)
                    .get(glowberry_data::property::TRIGGERED)
                    == Some(true);
            }
            if let Some(stack) = stack {
                storage.unpack_item(stack);
            }
            self.world
                .set_block_entity(pos, BlockEntityData::Storage(storage));
            return;
        }
        let Some(stack) = stack else { return };
        if block == glowberry_data::block::DECORATED_POT.block() {
            let Some(BlockEntityData::Display(d)) =
                self.world.block_entity_mut(pos).map(|be| &mut be.data)
            else {
                return;
            };
            if let Some(Some(glowberry_protocol::item::Component::Container(slots))) =
                crate::enchantments::component(stack, "minecraft:container")
                && let Some(Some(item)) = slots.first()
            {
                d.contents = crate::block_entity::display::Contents::Pot(item.clone());
            }
            if let Some(sherds) = stack.to_nbt(|_| {}).and_then(|mut nbt| {
                nbt.compound_mut("components")?
                    .remove("minecraft:pot_decorations")
            }) {
                d.extra.insert("sherds", sherds);
                self.send_block_entity(pos);
            } else if crate::enchantments::component(stack, "minecraft:pot_decorations").is_none()
                && let Some(default) = stack.item().default_component("minecraft:pot_decorations")
            {
                d.extra.insert("sherds", super::json_to_nbt(&default));
                self.send_block_entity(pos);
            }
            return;
        }
        if tags::block::COPPER_GOLEM_STATUES.contains(block.0)
            && let Some(Some(glowberry_protocol::item::Component::Text(name))) =
                crate::enchantments::component(stack, "minecraft:custom_name")
        {
            self.name_statue(pos, name.clone());
            return;
        }
        if tags::block::BEEHIVES.contains(block.0) {
            if let Some(bees) = stack
                .to_nbt(|_| {})
                .and_then(|mut nbt| nbt.compound_mut("components")?.remove("minecraft:bees"))
            {
                let data = super::mobs::bees::hive_data(pos).with("bees", bees);
                self.world
                    .set_block_entity(pos, BlockEntityData::from_nbt(Box::new(data)));
            }
            return;
        }
        let mut metadata = crate::block_entity::container_metadata(stack);
        if metadata.is_empty() {
            return;
        }
        let entity = if let Some(kind) = FurnaceKind::from_id(block.name()) {
            let mut furnace = Furnace::new(kind);
            furnace.extra = metadata;
            BlockEntityData::Furnace(Box::new(furnace))
        } else if matches!(
            block.name(),
            "minecraft:beacon" | "minecraft:enchanting_table"
        ) {
            if block.name() == "minecraft:enchanting_table" {
                metadata.remove("lock");
            }
            metadata.insert("id", block.name());
            metadata.insert("x", pos.x);
            metadata.insert("y", pos.y);
            metadata.insert("z", pos.z);
            BlockEntityData::from_nbt(Box::new(metadata))
        } else {
            return;
        };
        self.world.set_block_entity(pos, entity);
    }

    /// Locks check the main hand even when the off hand clicked. Check both
    /// halves before rolling loot or sending any part of a double chest.
    pub(super) fn unlocked(&mut self, index: usize, pos: BlockPos, title: &'static str) -> bool {
        let Some(entity) = self.world.block_entity(pos) else {
            return true;
        };
        let Some(key) = entity.metadata().and_then(|data| data.get("lock")) else {
            return true;
        };
        let player = &mut self.players[index];
        if player.game_mode == GameMode::Spectator
            || lock::matches(key, player.inventory.main_hand())
        {
            return true;
        }
        // A refused menu still spends its window id.
        player.next_container_id = player.next_container_id % 100 + 1;
        let name = entity
            .custom_name()
            .unwrap_or_else(|| Text::translate(title, []));
        player.send(&SystemChat {
            text: &Text::from_nbt(
                Compound::new()
                    .with("with", vec![name.to_nbt()])
                    .with("translate", "container.isLocked")
                    .into(),
            ),
            overlay: true,
        });
        player.send(&Sound {
            sound: SoundEventId::from_name("minecraft:block.chest.locked").unwrap(),
            source: Sound::BLOCKS,
            position: [pos.x, pos.y, pos.z].map(|v| f64::from(v) + 0.5),
            volume: 1.0,
            pitch: 1.0,
            seed: self.rng.next_u64() as i64,
        });
        false
    }

    pub(super) fn open_storage(&mut self, index: usize, pos: BlockPos, state: BlockState) {
        if let Some(kind) = FurnaceKind::from_id(state.block().name()) {
            if self.unlocked(index, pos, kind.title()) {
                self.players[index].statistics.menu(state.block().name());
                self.open_furnace(index, pos, kind);
            }
            return;
        }
        let Some(kind) = StorageKind::menu_for(state.block()) else {
            return;
        };
        let (primary, secondary) = if kind.is_chest() {
            resolve_chest_pair(pos, |at| self.world.block(at))
        } else {
            (pos, None)
        };
        let halves = || std::iter::once(primary).chain(secondary);
        let spectator = self.players[index].game_mode == GameMode::Spectator;
        if (kind.is_chest() || kind == StorageKind::EnderChest)
            && halves().any(|at| is_chest_blocked_by(self.world.block(relative(at, Direction::Up))))
        {
            return;
        }
        if spectator
            && halves().any(|at| {
                self.world
                    .block_entity(at)
                    .and_then(|be| be.metadata())
                    .is_some_and(|data| data.contains("LootTable"))
            })
        {
            let player = &mut self.players[index];
            player.next_container_id = player.next_container_id % 100 + 1;
            player.send(&SystemChat {
                text: &Text::from_nbt(
                    Compound::new()
                        .with("color", "red")
                        .with("translate", "container.spectatorCantOpen")
                        .into(),
                ),
                overlay: true,
            });
            return;
        }
        if kind == StorageKind::ShulkerBox
            && !spectator
            && !self.world.shulker_lids.iter().any(|(at, _)| *at == pos)
        {
            let space = physics::lid_space(pos, state, 0, 10);
            if physics::block_collisions(&self.world, &space)
                .next()
                .is_some()
            {
                return;
            }
        }
        if kind == StorageKind::EnderChest {
            let player = &mut self.players[index];
            player_data::open_ender(&mut player.inventory, player.data.as_ref());
        } else {
            if !halves().all(|at| self.unlocked(index, at, kind.title())) {
                return;
            }
            for at in halves() {
                if self.world.block_entity(at).is_some() {
                    if let Some(table) = self
                        .world
                        .block_entity(at)
                        .and_then(|entity| entity.as_storage())
                        .and_then(|s| s.extra.as_deref())
                        .and_then(|nbt| nbt.str("LootTable"))
                        .map(str::to_owned)
                    {
                        self.trigger(
                            index,
                            "minecraft:player_generates_container_loot",
                            super::advancements::Event {
                                loot: Some(&table),
                                ..Default::default()
                            },
                        );
                    }
                    let opener = &self.players[index];
                    let ready = self.world.roll_container_loot(
                        at,
                        opener.luck(),
                        Some(opener.entity_id),
                        Cast::around(&self.players, &self.entities),
                    );
                    if !ready {
                        return;
                    }
                    if self.world.waiting_for_map(at) {
                        self.players[index].waiting_chest = Some(pos);
                        return;
                    }
                } else {
                    self.world.set_block_entity(
                        at,
                        BlockEntityData::Storage(StorageBlockEntity::new(kind)),
                    );
                }
            }
        }
        self.close_open_container(index, false);
        let first = self.world.open_inventories.open(primary);
        let second = secondary.map(|pos| self.world.open_inventories.open(pos));
        let player = &mut self.players[index];
        player.next_container_id = player.next_container_id % 100 + 1;
        player.statistics.opened(kind);
        player.open_container = Some(OpenContainer::open_storage(
            player.next_container_id,
            kind,
            first,
            second,
            &player.inventory,
            &self.world,
            &mut Player::sink(&player.out),
        ));
        if spectator {
            return;
        }
        self.change_viewers(kind, primary, secondary, true);
        if super::mobs::nether::piglin_guarded(state.block()) {
            self.anger_piglins_near_player(index, true);
        }
    }

    pub(super) fn set_crafter_slot(&mut self, index: usize, id: i32, slot: i32, enabled: bool) {
        use crate::{
            block_entity::StorageItems,
            container::{ContainerKind, StorageSource},
        };
        let player = &self.players[index];
        let Some(menu) = &player.open_container else {
            return;
        };
        let ContainerKind::Storage {
            kind: StorageKind::Crafter,
            primary: StorageSource::Block(block),
            ..
        } = menu.kind
        else {
            return;
        };
        if menu.id() != id
            || player.vitals.is_dead()
            || player.game_mode == GameMode::Spectator
            || !(0..9).contains(&slot)
            || !menu.still_valid(player.position, &self.world)
        {
            return;
        }
        let pos = block.pos;
        let Some(storage) = self.world.block_entity(pos).and_then(|e| e.as_storage()) else {
            return;
        };
        let StorageItems::Crafter {
            slots, disabled, ..
        } = &*storage.items
        else {
            return;
        };
        let mask = 1 << slot;
        if !slots[slot as usize].is_empty() || (*disabled & mask == 0) == enabled {
            return;
        }
        let storage = self
            .world
            .block_entity_mut(pos)
            .unwrap()
            .as_storage_mut()
            .unwrap();
        if let StorageItems::Crafter { disabled, .. } = &mut *storage.items {
            *disabled ^= mask;
            self.world.container_changes.push(pos);
            self.notify_container_changes();
        }
    }

    pub(super) fn change_viewers(
        &mut self,
        kind: StorageKind,
        primary: BlockPos,
        secondary: Option<BlockPos>,
        opening: bool,
    ) {
        let mut sounded = false;
        for pos in std::iter::once(primary).chain(secondary) {
            let state = self.world.block(pos);
            let (open, close) = match kind {
                StorageKind::Barrel => ("block.barrel.open", "block.barrel.close"),
                StorageKind::ShulkerBox => ("block.shulker_box.open", "block.shulker_box.close"),
                StorageKind::EnderChest => ("block.ender_chest.open", "block.ender_chest.close"),
                StorageKind::Chest if tags::block::COPPER_CHESTS.contains(state.block().0) => {
                    ("block.copper_chest.open", "block.copper_chest.close")
                }
                StorageKind::Chest | StorageKind::TrappedChest => {
                    ("block.chest.open", "block.chest.close")
                }
                _ => return,
            };
            let Some(count) = self.world.open_inventories.change_viewers(pos, opening) else {
                continue;
            };
            let transition = count == u32::from(opening);
            if kind == StorageKind::ShulkerBox {
                // A box sends its event before the sound, a chest after it.
                let mut level = blocks!(self);
                level.queue_block_event(pos, 1, count.min(255) as u8);
                if opening
                    && transition
                    && !self.world.shulker_lids.iter().any(|(at, _)| *at == pos)
                {
                    self.world.shulker_lids.push((pos, 0));
                }
            }
            if transition && !sounded {
                let sound = SoundEventId::from_name(if opening { open } else { close }).unwrap();
                let pitch = 0.9 + self.rng.next_f32() * 0.1;
                let mut level = blocks!(self);
                level.emit_game_event(
                    pos,
                    if opening {
                        glowberry_data::game_event::CONTAINER_OPEN
                    } else {
                        glowberry_data::game_event::CONTAINER_CLOSE
                    },
                    state,
                );
                level.emit(Effect::Sound {
                    except: None,
                    sound: Sound {
                        sound,
                        source: Sound::BLOCKS,
                        position: container_sound_pos(kind, primary, secondary, state),
                        volume: 0.5,
                        pitch,
                        seed: 0,
                    },
                });
                let effects = level.effects;
                self.apply_effects(effects);
                sounded = true;
            }
            if kind == StorageKind::ShulkerBox {
                continue;
            }
            let mut level = blocks!(self);
            if kind == StorageKind::Barrel {
                if transition && let Some(updated) = state.with(OPEN, opening) {
                    level.set_block(pos, updated, flags::DEFAULT);
                }
            } else {
                level.queue_block_event(pos, 1, count.min(255) as u8);
                if opening && transition {
                    level.schedule_tick(pos, 5);
                }
                if kind == StorageKind::TrappedChest {
                    level.notify_neighbours(pos, state.block());
                    level.notify_neighbours(relative(pos, Direction::Down), state.block());
                }
            }
            let effects = level.effects;
            self.apply_effects(effects);
        }
    }

    pub(super) fn tick_shulker_lids(&mut self) {
        if self.world.shulker_lids.is_empty() {
            return;
        }
        for i in 0..self.world.shulker_lids.len() {
            let (pos, step) = self.world.shulker_lids[i];
            if self.world.open_inventories.viewers(pos) == 0 {
                self.world.shulker_lids[i].1 = step.saturating_sub(1);
            } else if step < 10 {
                let state = self.world.block(pos);
                // The collision shape extends half a block. The push sweeps
                // a full block in ten steps, with 0.01 extra clearance.
                let area = physics::lid_space(pos, state, step * 2, (step + 1) * 2);
                let direction = state.get(FACING).unwrap_or(Direction::Up);
                let delta = direction.step().map(|d| f64::from(d) * 0.11);
                for frame in self.entities.push_from_lid(&self.world, &area, delta) {
                    self.knock(frame, Blow::of(Force::Shove));
                }
                for player in &mut self.players {
                    if player.game_mode == GameMode::Spectator
                        || !intersects(&area, &player.hitbox())
                    {
                        continue;
                    }
                    let moved = physics::collide(&self.world, &player.hitbox(), delta).delta;
                    if moved == [0.0; 3] {
                        continue;
                    }
                    // Vanilla moves the body until respawn. A dead player
                    // needs no position acknowledgement.
                    if !player.vitals.is_dead() {
                        player.send_teleport(moved, [0.0; 2], 0x1ff);
                    }
                    for (axis, distance) in moved.into_iter().enumerate() {
                        player.position[axis] += distance;
                    }
                    player.moved = true;
                }
                self.world.shulker_lids[i].1 += 1;
            }
        }
        self.world.shulker_lids.retain(|&(_, step)| step > 0);
    }
}
