use crate::net::{OutboundReceiver, play_channel};
use glowberry_block_updates::scheduled::TickStorage;
use glowberry_data::{
    BlockState, ItemId, SoundEventId, block,
    property::{Direction, LEVEL, THICKNESS, Thickness, VERTICAL_DIRECTION, VerticalDirection},
};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{
    Clientbound, Reader,
    packets::block::{BlockHit, Hand, Sound},
};
use uuid::Uuid;

use super::*;
use crate::{
    block::{self as blocks, Effect, HeldItemChange, Precipitation, UseResult},
    entity::arrow::Arrow,
    game::entity_chunks::tests::{TestWorld, load, open_game},
    inventory::{HOTBAR, MAIN, same_stack},
    rng::Rng,
};

const ORIGIN: ChunkPos = ChunkPos { x: 0, z: 0 };

fn test_world() -> (TestWorld, Game) {
    let dir =
        TestWorld(std::env::temp_dir().join(format!("glowberry-cauldron-{}", Uuid::new_v4())));
    let mut game = open_game(&dir.0);
    load(&mut game, ORIGIN);
    game.rng = Rng::seeded(42);
    (dir, game)
}

#[test]
fn rain_fills_the_exposed_cauldron() {
    let (_dir, mut game) = test_world();
    let exposed = BlockPos::new(3, -60, 2);
    let sheltered = BlockPos::new(5, -60, 2);
    for pos in [exposed, sheltered] {
        game.world.set_block(pos, block::CAULDRON).unwrap();
    }
    game.world
        .set_block(BlockPos::new(5, -58, 2), block::GLASS)
        .unwrap();
    game.world.set_weather(0, 1200, true, false);
    for _ in 0..20 {
        game.world.step_time_and_weather();
    }
    game.random_tick_chunk(ORIGIN, 1_000_000);
    assert_eq!(
        game.world.block(exposed),
        block::WATER_CAULDRON.with(LEVEL, 3).unwrap()
    );
    assert_eq!(game.world.block(sheltered), block::CAULDRON);
}

#[test]
fn stalactite_drips_land_after_the_fall_delay_and_check_the_source_again() {
    let (_dir, mut game) = test_world();
    // Scheduled block ticks wait for the chunk's neighbours to load.
    for x in -1..=1 {
        for z in -1..=1 {
            load(&mut game, ChunkPos { x, z });
        }
    }
    let dripstone = block::POINTED_DRIPSTONE
        .with(VERTICAL_DIRECTION, VerticalDirection::Down)
        .unwrap();
    let set = |game: &mut Game, x, y, state| {
        game.world.set_block(BlockPos::new(x, y, 4), state).unwrap();
    };
    for (x, fluid) in [
        (2, block::WATER),
        (5, block::LAVA),
        (8, block::WATER),
        (11, block::WATER),
    ] {
        let tip = BlockPos::new(x, -55, 4);
        set(&mut game, x, -60, block::CAULDRON);
        set(&mut game, x, -55, dripstone);
        set(&mut game, x, -54, block::STONE);
        for (dx, dz) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
            game.world
                .set_block(BlockPos::new(x + dx, -53, 4 + dz), block::STONE)
                .unwrap();
        }
        set(&mut game, x, -53, fluid);
        let mut level = BlockWorld::new(&mut game.world, &game.rules, &mut game.changes);
        let tick = game.rules.behaviour(dripstone).random_tick;
        for _ in 0..1000 {
            tick(&mut level, tip, dripstone, &mut game.rng);
            if !level.effects.is_empty() {
                break;
            }
        }
        assert!(
            matches!(level.effects.as_slice(), [Effect::Event { event, .. }]
            if event.event == 1504 && event.pos == tip)
        );
    }
    set(
        &mut game,
        5,
        -55,
        block::SULFUR_SPIKE
            .with(VERTICAL_DIRECTION, VerticalDirection::Down)
            .unwrap(),
    );
    set(&mut game, 8, -53, block::AIR);
    set(&mut game, 11, -53, block::MUD);
    let states = |game: &Game| [2, 5, 8, 11].map(|x| game.world.block(BlockPos::new(x, -60, 4)));
    for _ in 0..54 {
        game.world.tick();
        game.run_scheduled_ticks();
    }
    assert_eq!(states(&game), [block::CAULDRON; 4]);
    game.world.tick();
    game.run_scheduled_ticks();
    assert_eq!(
        states(&game),
        [
            block::WATER_CAULDRON,
            block::LAVA_CAULDRON,
            block::CAULDRON,
            block::WATER_CAULDRON
        ]
    );
    assert_eq!(game.world.block(BlockPos::new(11, -53, 4)), block::MUD);
}

#[test]
fn a_pig_burns_in_lava_and_spends_one_water_level_to_put_the_fire_out() {
    let (_dir, mut game) = test_world();
    let pos = BlockPos::new(3, -60, 4);
    let set = |game: &mut Game, state: BlockState| {
        game.world.set_block(pos, state).unwrap();
    };
    set(&mut game, block::LAVA_CAULDRON);
    game.summon("minecraft:pig", [3.5, -59.75, 4.5], Compound::new())
        .unwrap();
    let slot = game.entities.mob_slots().next().unwrap();
    game.tick_mob_contact(slot, game.entities.mob(slot).pos);
    let pig = game.entities.mob(slot);
    assert_eq!(pig.health, pig.ty.max_health - 4.0);
    assert_eq!(pig.fire, 300);

    set(&mut game, block::WATER_CAULDRON.with(LEVEL, 2).unwrap());
    game.tick_mob_contact(slot, game.entities.mob(slot).pos);
    assert_eq!(game.entities.mob(slot).fire, 0);
    assert_eq!(game.world.block(pos), block::WATER_CAULDRON);
    game.tick_mob_contact(slot, game.entities.mob(slot).pos);
    assert_eq!(game.world.block(pos), block::WATER_CAULDRON);
}

#[test]
fn speleothem_tip_emits_a_drip_when_mud_dries_to_clay() {
    let (_dir, mut game) = test_world();
    let top = BlockPos::new(3, -55, 4);
    let tip = BlockPos::new(3, -56, 4);
    let mud = BlockPos::new(3, -53, 4);
    let cauldron = BlockPos::new(3, -60, 4);
    let down = |state: BlockState| {
        state
            .with(VERTICAL_DIRECTION, VerticalDirection::Down)
            .unwrap()
    };
    let stalactite = down(block::POINTED_DRIPSTONE)
        .with(THICKNESS, Thickness::Frustum)
        .unwrap();
    for (pos, state) in [
        (top, stalactite),
        (tip, down(block::SULFUR_SPIKE)),
        (BlockPos::new(3, -54, 4), block::STONE),
        (mud, block::MUD),
        (cauldron, block::CAULDRON),
    ] {
        game.world.set_block(pos, state).unwrap();
    }

    let mut level = BlockWorld::new(&mut game.world, &game.rules, &mut game.changes);
    let sample = game.rules.behaviour(stalactite).random_tick;
    for _ in 0..1000 {
        sample(&mut level, top, stalactite, &mut game.rng);
        if !level.effects.is_empty() {
            break;
        }
    }
    assert_eq!(level.block(mud), block::CLAY);
    assert_eq!(level.block(cauldron), block::CAULDRON);
    assert!(
        matches!(level.effects.as_slice(), [Effect::Event { event, .. }]
        if event.event == 1504 && event.pos == tip)
    );
    assert!(!game.world.has_block_tick(cauldron, block::CAULDRON.block()));
}

#[test]
fn powder_snow_collects_snow_and_leaves_water_after_extinguishing() {
    let (_dir, mut game) = test_world();
    let pos = BlockPos::new(3, -60, 4);
    let snow = block::POWDER_SNOW_CAULDRON.with(LEVEL, 2).unwrap();
    game.world.set_block(pos, snow).unwrap();
    let precipitate = game.rules.behaviour(snow).precipitation.unwrap();
    let mut level = BlockWorld::new(&mut game.world, &game.rules, &mut game.changes);
    for _ in 0..1000 {
        precipitate(&mut level, pos, snow, Precipitation::Rain, &mut game.rng);
    }
    assert_eq!(level.block(pos), snow);
    for _ in 0..1000 {
        precipitate(&mut level, pos, snow, Precipitation::Snow, &mut game.rng);
        if level.block(pos) != snow {
            break;
        }
    }
    assert_eq!(level.block(pos), snow.with(LEVEL, 3).unwrap());

    game.summon("minecraft:pig", [3.5, -59.75, 4.5], Compound::new())
        .unwrap();
    let slot = game.entities.mob_slots().next().unwrap();
    game.entities.mob_mut(slot).fire = 100;
    game.tick_mob_contact(slot, game.entities.mob(slot).pos);
    assert_eq!(game.entities.mob(slot).fire, 0);
    assert_eq!(
        game.world.block(pos),
        block::WATER_CAULDRON.with(LEVEL, 2).unwrap()
    );
}

fn join(game: &mut Game) -> OutboundReceiver {
    let (out, mut packets) = play_channel();
    game.join(
        super::super::Joining {
            conn: 1,
            ip: std::net::Ipv4Addr::LOCALHOST.into(),
            uuid: Uuid::new_v4(),
            name: "CauldronProbe".into(),
            properties: Vec::new(),
            client: Default::default(),
            out,
        },
        Ok(None),
    );
    while packets.try_recv().is_ok() {}
    packets
}

fn stack(id: &str, count: i32) -> ItemStack {
    ItemStack::new(ItemId::from_name(id).unwrap(), count, None)
}

fn patched(id: &str, count: i32, components: Compound) -> ItemStack {
    ItemStack::from_nbt(
        &Compound::new()
            .with("id", id)
            .with("count", count)
            .with("components", components),
    )
    .unwrap()
}

#[test]
fn explosion_resistance_follows_the_stack() {
    let star = "minecraft:nether_star";
    let blast = "minecraft:explosion";
    assert!(item_resists(&stack(star, 1), blast));
    let patch = |tag: &str| {
        Compound::new().with(
            "minecraft:damage_resistant",
            Compound::new().with("types", tag),
        )
    };
    assert!(!item_resists(
        &patched(star, 1, patch("#minecraft:is_fire")),
        blast
    ));
    assert!(item_resists(
        &patched("minecraft:stone", 1, patch("#minecraft:is_explosion")),
        blast
    ));
}

const CLICK: BlockPos = BlockPos::new(3, -60, 4);

fn click(game: &mut Game, next: BlockState, result: Option<(&ItemStack, bool)>) {
    let actor = game.players[0].actor();
    let mut level = BlockWorld::new(&mut game.world, &game.rules, &mut game.changes);
    assert_eq!(
        blocks::use_item_on(
            &mut level,
            &actor,
            actor.main_hand,
            Hand::Main,
            BlockHit {
                pos: CLICK,
                face: Direction::Up,
                cursor: [0.5, 0.5, 0.5],
                inside: false,
                world_border: false,
            },
            &[],
        ),
        UseResult::Done,
    );
    assert_eq!(level.block(CLICK), next);
    let mut exchanges = level.effects.into_iter().filter_map(|effect| match effect {
        Effect::ChangeHeldItem {
            entity_id,
            hand,
            change,
        } => Some((entity_id, hand, change)),
        _ => None,
    });
    if let Some((expected, deduplicate)) = result {
        let (entity, hand, change) = exchanges.next().expect("exchange");
        assert_eq!((entity, hand), (actor.entity_id, Hand::Main));
        assert!(
            matches!(&change, HeldItemChange::Exchange { result, duplicate_in_creative }
            if same_stack(result, expected) && *duplicate_in_creative == deduplicate)
        );
        game.change_held_item(0, hand, change);
    }
    assert!(exchanges.next().is_none());
}

fn count(game: &Game, expected: &ItemStack) -> i32 {
    MAIN.chain(HOTBAR)
        .filter_map(|slot| {
            let stack = game.players[0].inventory.slot(slot);
            crate::inventory::same_kind(stack, expected).then(|| stack.count())
        })
        .sum()
}

#[test]
fn washing_uses_one_banner_and_keeps_the_shulker_components() {
    let (_dir, mut game) = test_world();
    let _packets = join(&mut game);
    let first = Tag::compound(
        Compound::new()
            .with("pattern", "minecraft:cross")
            .with("color", "blue"),
    );
    let second = Tag::compound(
        Compound::new()
            .with("pattern", "minecraft:circle")
            .with("color", "red"),
    );
    let banner = |count, patterns: Vec<Tag>| {
        patched(
            "minecraft:white_banner",
            count,
            Compound::new().with("minecraft:banner_patterns", patterns),
        )
    };
    let two_layers = banner(3, vec![first.clone(), second]);
    let one_layer = banner(1, vec![first]);
    let plain = stack("white_banner", 1);
    let shulker_contents = Compound::new().with(
        "minecraft:container",
        vec![Tag::compound(
            Compound::new().with("slot", 0).with(
                "item",
                Compound::new()
                    .with("id", "minecraft:diamond")
                    .with("count", 4),
            ),
        )],
    );
    let coloured_box = patched("minecraft:red_shulker_box", 1, shulker_contents.clone());
    let plain_box = patched("minecraft:shulker_box", 1, shulker_contents);
    let water = |n| block::WATER_CAULDRON.with(LEVEL, n).unwrap();

    for (start, held, next, result, remaining) in [
        (
            water(3),
            &two_layers,
            water(2),
            &one_layer,
            two_layers.with_count(2),
        ),
        (water(2), &one_layer, water(1), &plain, plain.clone()),
        (
            water(1),
            &coloured_box,
            block::CAULDRON,
            &plain_box,
            plain_box.clone(),
        ),
    ] {
        game.world.set_block(CLICK, start).unwrap();
        game.players[0]
            .inventory
            .set_slot(HOTBAR.start, held.clone());
        click(&mut game, next, Some((result, false)));
        assert!(same_stack(
            game.players[0].inventory.slot(HOTBAR.start),
            &remaining
        ));
        assert_eq!(count(&game, result), 1);
    }
    assert!(
        plain_box.patch().is_some(),
        "fixture carries shulker contents"
    );

    game.players[0].inventory.set_creative_mode(true);
    game.players[0]
        .inventory
        .set_slot(HOTBAR.start, two_layers.clone());
    game.world.set_block(CLICK, water(3)).unwrap();
    // There is already a washed copy. Creative washing still gives another.
    click(&mut game, water(2), Some((&one_layer, false)));
    assert!(same_stack(
        game.players[0].inventory.slot(HOTBAR.start),
        &two_layers
    ));
    assert_eq!(count(&game, &one_layer), 2);
}

#[test]
fn bucket_exchanges_respect_creative_inventory_and_water_above() {
    let (_dir, mut game) = test_world();
    let _packets = join(&mut game);
    let water_bucket = stack("water_bucket", 1);
    let bucket = stack("bucket", 1);
    let water = block::WATER_CAULDRON.with(LEVEL, 3).unwrap();
    game.players[0].inventory.set_creative_mode(true);
    game.players[0]
        .inventory
        .set_slot(HOTBAR.start, water_bucket.clone());
    for _ in 0..2 {
        game.world.set_block(CLICK, block::CAULDRON).unwrap();
        click(&mut game, water, Some((&bucket, true)));
        assert!(same_stack(
            game.players[0].inventory.slot(HOTBAR.start),
            &water_bucket
        ));
        assert_eq!(count(&game, &bucket), 1);
    }

    game.players[0].inventory.set_creative_mode(false);
    game.world
        .set_block(BlockPos::new(CLICK.x, CLICK.y + 1, CLICK.z), block::WATER)
        .unwrap();
    for id in ["lava_bucket", "powder_snow_bucket"] {
        let held = stack(id, 1);
        game.players[0]
            .inventory
            .set_slot(HOTBAR.start, held.clone());
        click(&mut game, water, None);
        assert!(same_stack(
            game.players[0].inventory.slot(HOTBAR.start),
            &held
        ));
    }
}

#[test]
fn a_water_potion_with_custom_effects_fills_a_cauldron() {
    let (_dir, mut game) = test_world();
    let _packets = join(&mut game);
    let bottle = stack("glass_bottle", 1);
    let effect = Compound::new()
        .with("id", "minecraft:speed")
        .with("duration", 20);
    for effect in [effect.clone().with("show_icon", true), effect] {
        let potion = patched(
            "minecraft:potion",
            1,
            Compound::new().with(
                "minecraft:potion_contents",
                Compound::new()
                    .with("potion", "minecraft:water")
                    .with("custom_color", 123456)
                    .with("custom_effects", vec![Tag::compound(effect)]),
            ),
        );
        game.players[0].inventory.set_slot(HOTBAR.start, potion);
        game.world.set_block(CLICK, block::CAULDRON).unwrap();
        click(&mut game, block::WATER_CAULDRON, Some((&bottle, true)));
        assert!(same_stack(
            game.players[0].inventory.slot(HOTBAR.start),
            &bottle
        ));
    }
}

#[test]
fn a_registered_cauldron_and_item_exchange_use_the_normal_dispatch() {
    let (_dir, mut game) = test_world();
    let _packets = join(&mut game);
    // Use existing ids to stand in for a mod's block and item.
    let custom = block::DECORATED_POT;
    let shell = stack("nautilus_shell", 1);
    let bucket = stack("bucket", 1);
    let mut rules = blocks::Rules::vanilla();
    rules.register(custom.block(), &blocks::CAULDRON);
    rules.register_cauldron_exchange(
        custom,
        shell.item(),
        crate::block::CauldronExchange {
            next: block::WATER_CAULDRON,
            result: bucket.clone(),
            sound: "minecraft:item.bottle.empty",
            accepts: |_| true,
            blocked_underwater: false,
            fills_cauldron: true,
        },
    );
    game.rules = std::sync::Arc::new(rules);
    game.world.set_block(CLICK, custom).unwrap();
    game.players[0].inventory.set_slot(HOTBAR.start, shell);
    click(&mut game, block::WATER_CAULDRON, Some((&bucket, true)));
    assert!(same_stack(
        game.players[0].inventory.slot(HOTBAR.start),
        &bucket
    ));
}

#[test]
fn a_straddling_burning_mob_spends_a_level_in_both_cauldrons() {
    let (_dir, mut game) = test_world();
    let full = block::WATER_CAULDRON.with(LEVEL, 3).unwrap();
    let positions = [BlockPos::new(3, -60, 4), BlockPos::new(4, -60, 4)];
    for pos in positions {
        game.world.set_block(pos, full).unwrap();
    }
    game.summon("minecraft:pig", [4.0, -59.75, 4.5], Compound::new())
        .unwrap();
    let pig = game.entities.mob_slots().next().unwrap();
    game.entities.mob_mut(pig).fire = 100;
    game.tick_mob_contact(pig, game.entities.mob(pig).pos);
    assert_eq!(game.entities.mob(pig).fire, 0);
    for pos in positions {
        assert_eq!(game.world.block(pos), full.with(LEVEL, 2).unwrap());
    }
}

#[test]
fn a_fast_burning_arrow_touches_water_on_its_path_out_of_a_cauldron() {
    let (_dir, mut game) = test_world();
    let pos = BlockPos::new(3, -60, 4);
    game.world
        .set_block(pos, block::WATER_CAULDRON.with(LEVEL, 2).unwrap())
        .unwrap();
    let mut arrow = Arrow::new(1, [3.5, -59.6, 4.5], [0.0, 3.0, 0.0]);
    arrow.fire = 100;
    let slot = game.entities.add_arrow(arrow);
    game.tick_entities();
    let arrow = game.entities.arrow(slot);
    assert!(arrow.pos[1] > -59.0, "arrow left the cauldron");
    assert_eq!(arrow.fire, 0);
    assert_eq!(game.world.block(pos), block::WATER_CAULDRON);
}

#[test]
fn cauldron_fire_resistance_is_only_checked_when_touched_by_lava() {
    let (_dir, mut game) = test_world();
    let pos = [3.5, -59.75, 4.5];
    let bounds = Aabb {
        min: pos.map(|v| v - 0.1),
        max: pos.map(|v| v + 0.1),
    };
    assert_eq!(
        game.small_entity_cauldron(game.world.block_contact(bounds, false), pos, 0, |_| panic!(
            "no lava"
        )),
        (0, None)
    );
    game.world.set_block(CLICK, block::LAVA_CAULDRON).unwrap();
    assert_eq!(
        game.small_entity_cauldron(game.world.block_contact(bounds, false), pos, 0, |_| true),
        (0, None)
    );
}

fn burn_packets(packets: &mut OutboundReceiver) -> usize {
    let burn = i32::from(
        SoundEventId::from_name("minecraft:entity.generic.burn")
            .unwrap()
            .0,
    ) + 1;
    let mut count = 0;
    while let Ok(bytes) = packets.try_recv() {
        let mut reader = Reader::new(&bytes);
        if reader.varint().unwrap() == Sound::ID && reader.varint().unwrap() == burn {
            assert_eq!(reader.varint().unwrap(), 6, "neutral sound category");
            count += 1;
        }
    }
    count
}

#[test]
fn lava_burns_items_on_the_tenth_tick_or_on_death_and_orbs_on_each_hit() {
    let (_dir, mut game) = test_world();
    let pos = [3.5, -59.75, 4.5];
    let mut packets = join(&mut game);
    game.players[0].position = [3.5, -58.0, 4.5];
    game.world.set_block(CLICK, block::LAVA_CAULDRON).unwrap();
    for (age, sounds_on_first_hit) in [(1, 0), (10, 1)] {
        game.spawn_item(pos, [0.0; 3], stack("stick", 1), 0, None);
        let slot = game.entities.at(game.entities.len() - 1);
        game.entities.item_mut(slot).age = age;
        game.tick_item_cauldron(slot);
        assert!(!game.entities.item(slot).removed);
        assert_eq!(burn_packets(&mut packets), sounds_on_first_hit);
        game.tick_item_cauldron(slot);
        assert!(game.entities.item(slot).removed);
        assert_eq!(burn_packets(&mut packets), 1);
    }
    game.add_experience_orb(pos, 3);
    let slot = game.entities.orb_slots().next().unwrap();
    for remaining in [1, 0] {
        game.tick_orb_cauldron(slot);
        assert_eq!(game.entities.orb(slot).count, remaining);
        assert_eq!(burn_packets(&mut packets), 1);
    }
}

#[test]
fn experience_orb_pairing_omits_the_default_fire_flag() {
    let (_dir, mut game) = test_world();
    game.add_experience_orb([3.5, -59.75, 4.5], 3);
    let slot = game.entities.orb_slots().next().unwrap();
    let orb = game.entities.orb_mut(slot);
    orb.id = 9;
    for (fire, expected) in [
        (0, &[9, 8, 1, 3, 0xff][..]),
        (300, &[9, 0, 0, 1, 8, 1, 3, 0xff][..]),
    ] {
        orb.saved.fire = fire;
        let [_, data] = orb.pairing(0);
        let mut reader = Reader::new(&data);
        assert_eq!(reader.varint().unwrap(), play::SetEntityData::ID);
        for &byte in expected {
            assert_eq!(reader.u8().unwrap(), byte);
        }
        assert!(reader.u8().is_err());
    }
}
