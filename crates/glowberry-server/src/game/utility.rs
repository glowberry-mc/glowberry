//! One-shot held actions. Debug selections live on the stack and survive a save.
use super::*;
use crate::{block::ItemAction, enchantments::component};
use glowberry_data::recipe_book::{book_recipe, recipe_exists};
use glowberry_nbt::Tag;
use glowberry_protocol::item::{Component, ComponentType, ComponentValue};

const SELECTION: &str = "minecraft:debug_stick_state";

fn cycle(
    values: impl Iterator<Item = &'static str>,
    current: Option<&str>,
    backwards: bool,
) -> Option<&'static str> {
    let mut values = values.peekable();
    let first = *values.peek()?;
    let mut previous = None;
    for value in values.by_ref() {
        if current == Some(value) {
            return if backwards {
                previous.or_else(|| values.last()).or(Some(value))
            } else {
                Some(values.next().unwrap_or(first))
            };
        }
        previous = Some(value);
    }
    if backwards { previous } else { Some(first) }
}

impl Game {
    pub(super) fn read_recipes(&mut self, index: usize, hand: Hand) {
        let player = &mut self.players[index];
        let slot = bows::hand_slot(player, hand);
        let held = player.inventory.slot(slot).clone();
        // Even an empty or invalid list spends the book. Grants are all or nothing.
        if player.game_mode != GameMode::Creative {
            player.inventory.consume(hand == Hand::Off, 1);
        }
        let Some(Some(Component::Other(ComponentValue::Nbt(Tag::List(recipes))))) =
            component(&held, "minecraft:recipes")
        else {
            return;
        };
        if recipes.is_empty()
            || !recipes
                .iter()
                .all(|tag| tag.as_str().is_some_and(recipe_exists))
        {
            return;
        }
        for id in recipes
            .iter()
            .filter_map(Tag::as_str)
            .filter_map(book_recipe)
        {
            player.inventory.recipe_book_mut().award(id);
        }
        player.statistics.used(held.item());
        self.flush_book(index);
    }

    pub(super) fn debug_stick(
        &mut self,
        index: usize,
        pos: BlockPos,
        hand: Hand,
        select: bool,
    ) -> bool {
        let player = &self.players[index];
        let slot = bows::hand_slot(player, hand);
        let stack = player.inventory.slot(slot);
        if self.rules.item_action(stack.item()) != Some(ItemAction::DebugStick) {
            return false;
        }
        if !self.is_builder(index)
            || player.vitals.is_dead()
            || player.awaiting_teleport.is_some()
            || player.cooldowns.blocks(stack)
        {
            return true;
        }
        let mut saved = match component(stack, SELECTION) {
            Some(Some(Component::Other(ComponentValue::Nbt(Tag::Compound(map))))) => {
                (**map).clone()
            }
            None => Default::default(),
            _ => return true,
        };
        let state = self.world.block(pos);
        let block = state.block();
        let key = block.name();
        let selected = saved.str(key);
        let message = if state.properties().next().is_none() {
            Text::translate("item.minecraft.debug_stick.empty", [key.to_owned().into()])
        } else if select {
            let name = cycle(
                state.properties().map(|(k, _)| k),
                selected,
                player.sneaking,
            )
            .unwrap();
            let value = state.get_str(name).unwrap();
            saved.insert(key, name);
            let patch = Component::Other(ComponentValue::Nbt(Tag::compound(saved)));
            let updated =
                stack.with_component(ComponentType::from_name(SELECTION).unwrap(), Some(patch));
            self.players[index].inventory.set_slot(slot, updated);
            Text::translate(
                "item.minecraft.debug_stick.select",
                [name.to_owned().into(), value.to_owned().into()],
            )
        } else {
            let name = selected
                .filter(|name| state.get_str(name).is_some())
                .unwrap_or_else(|| state.properties().next().unwrap().0);
            let (_, values) = block.property_values().find(|(k, _)| *k == name).unwrap();
            let value = cycle(values, state.get_str(name), player.sneaking).unwrap();
            let next = state.with_str(name, value).unwrap();
            self.edit_blocks(|level| level.set_block(pos, next, flags::SEND | flags::NO_RESHAPE));
            Text::translate(
                "item.minecraft.debug_stick.update",
                [name.to_owned().into(), value.to_owned().into()],
            )
        };
        self.players[index].send(&play::SystemChat {
            text: &message,
            overlay: true,
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::{commands::probe_item, tests::joined_game};
    use glowberry_protocol::packets::block::UseItem;

    fn use_held(game: &mut Game, hand: Hand, item: &str) {
        let player = &mut game.players[0];
        player.awaiting_teleport = None;
        let slot = bows::hand_slot(player, hand);
        player.inventory.set_slot(slot, probe_item(item));
        game.handle_packet(
            0,
            play::Serverbound::UseItem(UseItem {
                hand,
                sequence: 1,
                yaw: 0.,
                pitch: 0.,
            }),
        );
    }

    #[test]
    fn books_spend_the_stack_but_grant_only_complete_lists() {
        let (_dir, mut game, _out) = joined_game();
        let recipe = book_recipe("minecraft:diamond_block").unwrap();
        game.set_game_mode(0, GameMode::Survival);
        use_held(
            &mut game,
            Hand::Off,
            r#"knowledge_book[recipes=["minecraft:diamond_block","test:bad"]]"#,
        );
        assert!(game.players[0].inventory.off_hand().is_empty());
        assert!(!game.players[0].inventory.recipe_book().knows(recipe));
        game.set_game_mode(0, GameMode::Creative);
        use_held(
            &mut game,
            Hand::Main,
            r#"knowledge_book[recipes=["minecraft:diamond_block"]]"#,
        );
        assert!(game.players[0].inventory.recipe_book().knows(recipe));
        assert!(!game.players[0].inventory.main_hand().is_empty());
    }

    #[test]
    fn horn_cooldown_survives_release_and_spyglass_stops_on_swap() {
        use crate::game::tests::join_reader;
        use glowberry_protocol::{Clientbound, Reader, packets::block::EntitySound};
        let (_dir, mut game, mut alice) = joined_game();
        let mut bob = join_reader(&mut game, 2, "bob");
        let mut far = join_reader(&mut game, 3, "far");
        game.set_game_mode(0, GameMode::Survival);
        for (player, x) in game.players.iter_mut().zip([0., 200., 256.]) {
            player.position = [x, 140., 0.];
        }
        game.world.trace = Some(Vec::new());
        use_held(&mut game, Hand::Off, "goat_horn");
        for (out, expected) in [(&mut alice, 0), (&mut bob, 1), (&mut far, 0)] {
            let sounds = std::iter::from_fn(|| out.try_recv().ok())
                .filter(|body| {
                    let mut r = Reader::new(body);
                    if r.varint().unwrap() != EntitySound::ID {
                        return false;
                    }
                    r.varint().unwrap();
                    assert_eq!(r.varint().unwrap(), play::SoundSource::Records as i32);
                    assert_eq!(r.varint().unwrap(), game.players[0].entity_id);
                    true
                })
                .count();
            assert_eq!(sounds, expected);
        }
        assert!(game.world.trace.take().unwrap().iter().any(|event| matches!(event, crate::world::Traced::Heard(glowberry_data::game_event::INSTRUMENT_PLAY, pos) if *pos == game.players[0].position)));
        assert_eq!(
            game.players[0].cooldowns.remaining("minecraft:goat_horn"),
            140
        );
        game.release_bow(0);
        use_held(&mut game, Hand::Main, "goat_horn");
        assert!(game.players[0].draw.is_none());
        use_held(&mut game, Hand::Off, "spyglass");
        assert!(matches!(
            game.players[0].draw.as_ref().unwrap().action,
            bows::UseAction::Spyglass
        ));
        game.players[0].inventory.swap_hands();
        game.tick_player_use(0);
        assert!(game.players[0].draw.is_none());
    }

    #[test]
    fn selection_survives_another_block_and_a_stack_round_trip() {
        let (_dir, mut game, _out) = joined_game();
        let pos = BlockPos::new(4, 140, 4);
        entity_chunks::tests::load(&mut game, ChunkPos::of_block(pos));
        let stairs = glowberry_data::block::OAK_STAIRS;
        game.world.set_block(pos, stairs);
        game.players[0].awaiting_teleport = None;
        game.players[0]
            .inventory
            .set_slot(36, probe_item("debug_stick"));
        game.players[0].position = [4.5, 140., 6.5];
        let click = |game: &mut Game, select| {
            let action = if select {
                play::Serverbound::PlayerAction(PlayerAction {
                    action: PlayerActionKind::StartDestroyBlock,
                    pos,
                    direction: Direction::Up,
                    sequence: 1,
                })
            } else {
                play::Serverbound::UseItemOn(UseItemOn {
                    hand: Hand::Main,
                    sequence: 2,
                    hit: glowberry_protocol::packets::block::BlockHit {
                        pos,
                        face: Direction::Up,
                        cursor: [0.5; 3],
                        inside: false,
                        world_border: false,
                    },
                })
            };
            game.handle_packet(0, action);
        };
        game.set_game_mode(0, GameMode::Creative);
        click(&mut game, false);
        assert_eq!(game.world.block(pos), stairs);
        let uuid = game.players[0].uuid;
        game.shared
            .admin
            .write()
            .unwrap()
            .grant(uuid, "alice".into(), 2);
        game.set_game_mode(0, GameMode::Survival);
        click(&mut game, false);
        assert_eq!(game.world.block(pos), stairs);
        game.set_game_mode(0, GameMode::Creative);
        game.world
            .set_block(pos, glowberry_data::block::CRAFTING_TABLE);
        click(&mut game, false);
        assert!(game.players[0].open_container.is_some());
        game.close_open_container(0, false);
        game.world.set_block(pos, stairs);
        click(&mut game, true);
        click(&mut game, true);
        game.world.set_block(pos, glowberry_data::block::OAK_LOG);
        click(&mut game, true);
        let tag = game.players[0]
            .inventory
            .main_hand()
            .to_nbt(|_| panic!())
            .unwrap();
        game.players[0]
            .inventory
            .set_slot(36, ItemStack::from_nbt(&tag).unwrap());
        game.world.set_block(pos, stairs);
        click(&mut game, false);
        assert_eq!(game.world.block(pos).get_str("half"), Some("top"));
        game.players[0].sneaking = true;
        click(&mut game, false);
        assert_eq!(game.world.block(pos), stairs);
    }
}
