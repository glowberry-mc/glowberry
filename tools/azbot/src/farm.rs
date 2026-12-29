use std::sync::atomic::{AtomicBool, AtomicI32, Ordering::Relaxed};

use azalea::{
    BlockPos,
    core::direction::Direction,
    entity::EntityDataValue,
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket,
        s_interact::InteractionHand,
        s_player_action::{Action, ServerboundPlayerAction},
        s_use_item_on::{BlockHit, ServerboundUseItemOn},
    },
    registry::builtin::BlockKind,
};

use super::buckets::{select, wait_for, wait_for_spawn};

#[derive(Clone, Copy, Debug)]
pub(super) enum Mode {
    Farm,
    Transform,
    Adventure,
    Interact,
    Bees,
    Growth,
    Trees,
    Spread,
    Natural,
    Fire,
}

static WORKER: AtomicI32 = AtomicI32::new(0);
static NECTAR: AtomicBool = AtomicBool::new(false);

pub(super) async fn handle(bot: Client, event: Event, mode: Mode) -> eyre::Result<()> {
    match event {
        Event::Init => {
            let result = match mode {
                Mode::Bees => bees(&bot).await,
                Mode::Transform => transform(&bot).await,
                Mode::Adventure => adventure(&bot).await,
                Mode::Farm => farm(&bot).await,
                Mode::Interact => interact(&bot).await,
                Mode::Growth => grow(&bot).await,
                Mode::Trees => trees(&bot).await,
                Mode::Spread => spread(&bot).await,
                Mode::Natural => natural(&bot).await,
                Mode::Fire => fire(&bot).await,
            };
            if let Err(error) = result {
                eprintln!("[{}] {mode:?} test failed: {error}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0)
        }
        Event::Packet(packet) if matches!(mode, Mode::Bees) => {
            // The worker can re-enter the hive before the next position poll.
            // Remember its HasNectar bit even after the client removes it.
            if let ClientboundGamePacket::SetEntityData(data) = &*packet
                && data.id.0 == WORKER.load(Relaxed)
                && data.packed_items.0.iter().any(|item| {
                    item.index == 18
                        && matches!(item.value, EntityDataValue::Byte(bits) if bits & 8 != 0)
                })
            {
                NECTAR.store(true, Relaxed);
            }
            Ok(())
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] {mode:?} test failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => Ok(()),
    }
}

fn count_item(bot: &Client, item: &str) -> eyre::Result<i32> {
    Ok(bot
        .menu()?
        .slots()
        .into_iter()
        .filter(|s| s.kind().to_string() == item)
        .map(|s| s.count())
        .sum())
}

pub(super) fn click(bot: &Client, pos: BlockPos, direction: Direction, seq: u32) {
    bot.write_packet(ServerboundUseItemOn {
        hand: InteractionHand::MainHand,
        block_hit: BlockHit {
            block_pos: pos,
            direction,
            location: pos.center(),
            inside: false,
            world_border: false,
        },
        seq,
    });
}

async fn transform(bot: &Client) -> eyre::Result<()> {
    use azalea::registry::item::components::Damage;

    wait_for_spawn(bot).await?;
    let pos = BlockPos::new(41, -60, 42);
    let world = bot.world()?;
    let kind = || world.read().get_block_state(pos).map(BlockKind::from);
    let property = |name: &str| {
        world
            .read()
            .get_block_state(pos)?
            .to_trait()
            .get_property(name)
    };
    bot.write_command_packet("gamerule random_tick_speed 0");
    bot.write_command_packet("tp @s 41.5 -60 40.5");
    wait_for(bot, "Plot did not load", || {
        Ok(bot.position()?.x == 41.5 && kind().is_some())
    })
    .await?;
    for item in ["iron_axe", "iron_hoe", "iron_shovel", "honeycomb"] {
        bot.write_command_packet(&format!("give @s {item}"));
    }
    bot.write_command_packet("setblock 41 -60 42 oak_log[axis=x]");
    let axe = select(bot, "minecraft:iron_axe").await?;
    wait_for(bot, "Horizontal log missing", || {
        Ok(property("axis") == Some("x"))
    })
    .await?;
    click(bot, pos, Direction::East, 1);
    wait_for(bot, "Stripped log lost its axis", || {
        Ok(kind() == Some(BlockKind::StrippedOakLog) && property("axis") == Some("x"))
    })
    .await?;

    bot.write_command_packet("setblock 41 -60 42 dirt");
    bot.write_command_packet("setblock 41 -59 42 stone");
    let hoe = select(bot, "minecraft:iron_hoe").await?;
    let cover = BlockPos::new(41, -59, 42);
    wait_for(bot, "Covered dirt missing", || {
        Ok(kind() == Some(BlockKind::Dirt)
            && world.read().get_block_state(cover).map(BlockKind::from) == Some(BlockKind::Stone))
    })
    .await?;
    // Wait for the rejected clicks before changing their surroundings.
    click(bot, pos, Direction::East, 2);
    super::input_barrier(bot).await?;
    bot.write_command_packet("setblock 41 -59 42 air");
    wait_for(bot, "Cover still present", || {
        Ok(world.read().get_block_state(cover).map(BlockKind::from) == Some(BlockKind::Air))
    })
    .await?;
    eyre::ensure!(kind() == Some(BlockKind::Dirt), "Tilled covered dirt");
    click(bot, pos, Direction::Down, 3);
    super::input_barrier(bot).await?;
    bot.write_command_packet("setblock 42 -60 42 stone");
    wait_for(bot, "Side block missing", || {
        Ok(world
            .read()
            .get_block_state(BlockPos::new(42, -60, 42))
            .map(BlockKind::from)
            == Some(BlockKind::Stone))
    })
    .await?;
    eyre::ensure!(kind() == Some(BlockKind::Dirt), "Tilled from below");
    click(bot, pos, Direction::West, 4);
    wait_for(bot, "Did not till uncovered dirt", || {
        Ok(kind() == Some(BlockKind::Farmland))
    })
    .await?;

    bot.write_command_packet("setblock 41 -60 42 dirt");
    let shovel = select(bot, "minecraft:iron_shovel").await?;
    wait_for(bot, "Dirt missing", || Ok(kind() == Some(BlockKind::Dirt))).await?;
    click(bot, pos, Direction::Up, 5);
    wait_for(bot, "Path missing", || {
        Ok(kind() == Some(BlockKind::DirtPath))
    })
    .await?;
    bot.write_command_packet("setblock 41 -60 42 campfire");
    wait_for(bot, "Lit campfire missing", || {
        Ok(property("lit") == Some("true"))
    })
    .await?;
    click(bot, pos, Direction::Up, 6);
    wait_for(bot, "Campfire still lit", || {
        Ok(property("lit") == Some("false"))
    })
    .await?;

    bot.write_command_packet("setblock 41 -60 42 weathered_copper");
    select(bot, "minecraft:iron_axe").await?;
    wait_for(bot, "Copper missing", || {
        Ok(kind() == Some(BlockKind::WeatheredCopper))
    })
    .await?;
    click(bot, pos, Direction::Up, 7);
    wait_for(bot, "Scrape failed", || {
        Ok(kind() == Some(BlockKind::ExposedCopper))
    })
    .await?;
    select(bot, "minecraft:honeycomb").await?;
    click(bot, pos, Direction::Up, 8);
    wait_for(bot, "Waxing failed", || {
        Ok(kind() == Some(BlockKind::WaxedExposedCopper)
            && count_item(bot, "minecraft:honeycomb")? == 0)
    })
    .await?;
    for (slot, cost) in [(axe, 2), (hoe, 1), (shovel, 2)] {
        let damage = bot.menu()?.slots()[slot]
            .get_component::<Damage>()
            .map(|d| d.amount);
        eyre::ensure!(
            damage == Some(cost),
            "Slot {slot} expected {cost} wear, got {damage:?}"
        );
    }
    println!("Stripped, tilled, flattened, extinguished, scraped and waxed with expected wear");
    Ok(())
}

async fn bees(bot: &Client) -> eyre::Result<()> {
    use azalea::{
        ecs::query::With,
        entity::metadata::{Bee, BeeAngerEndTime, Item, ItemItem},
    };

    wait_for_spawn(bot).await?;
    let hive = BlockPos::new(42, -60, 40);
    let dust = BlockPos::new(44, -60, 40);
    let world = bot.world()?;
    let signal = |amount: &str| {
        world
            .read()
            .get_block_state(dust)
            .is_some_and(|state| state.to_trait().get_property("power") == Some(amount))
    };
    let bee = || bot.nearest_entity_by::<(), With<Bee>>(|_| true);
    bot.write_command_packet("tp @s 40.5 -60 40.5");
    wait_for(bot, "Bee plot did not load", || {
        Ok(bot.position()?.x == 40.5 && world.read().get_block_state(dust).is_some())
    })
    .await?;
    for command in [
        "gamerule spawn_mobs false",
        "difficulty normal",
        "time set noon",
        "weather clear",
        // The worker wanders for 20 to 60 ticks before searching within
        // five blocks. Keep the flower in range wherever it starts looking.
        "fill 38 -61 38 46 -56 46 glass hollow",
        "setblock 42 -61 43 dirt",
        "setblock 42 -60 43 poppy",
        "setblock 43 -60 40 comparator[facing=west]",
        "setblock 44 -60 40 redstone_wire",
        r#"setblock 42 -60 40 beehive[facing=south]{bees:[{entity_data:{id:"minecraft:bee"},ticks_in_hive:598,min_ticks_in_hive:600}]}"#,
    ] {
        bot.write_command_packet(command);
    }
    wait_for(bot, "No bee left the hive", || Ok(bee()?.is_some())).await?;
    let worker = bee()?.ok_or_else(|| eyre::eyre!("Bee left tracking range"))?;
    WORKER.store(worker.minecraft_id()?.0, Relaxed);
    // A trip is usually about 500 ticks, 400 of them hovering. A few workers crawl
    // to the flower, run out of time and start again after about 850.
    let mut visited = false;
    for _ in 0..1350 {
        if let Ok(pos) = worker.position() {
            visited |= (pos.x - 42.5).abs() < 0.5 && (pos.z - 43.5).abs() < 0.5;
        }
        if NECTAR.load(Relaxed) {
            break;
        }
        bot.wait_ticks(2).await;
    }
    eyre::ensure!(visited, "Bee did not visit the poppy");
    eyre::ensure!(NECTAR.load(Relaxed), "Bee did not gather nectar");
    wait_for(bot, "Bee did not return", || Ok(bee()?.is_none())).await?;

    // Start the next delivery just before its exit, skipping the two minute stay.
    bot.write_command_packet(r#"setblock 42 -60 40 beehive[facing=south,honey_level=4]{bees:[{entity_data:{id:"minecraft:bee",HasNectar:1b},ticks_in_hive:2390,min_ticks_in_hive:2400}]}"#);
    wait_for(bot, "Comparator missed the delivery", || Ok(signal("5"))).await?;
    bot.write_command_packet("kill @e[type=bee]");
    bot.write_command_packet("setblock 42 -62 40 campfire");
    let full = r#"setblock 42 -60 40 beehive[facing=south,honey_level=5]{bees:[{entity_data:{id:"minecraft:bee"},ticks_in_hive:0,min_ticks_in_hive:600}]}"#;
    bot.write_command_packet(full);
    bot.write_command_packet("give @s glass_bottle 2");
    bot.write_command_packet("give @s shears");
    wait_for(bot, "Previous bee remained", || Ok(bee()?.is_none())).await?;
    select(bot, "minecraft:glass_bottle").await?;
    click(bot, hive, Direction::West, 1);
    wait_for(bot, "Smoked hive did not fill a bottle", || {
        Ok(signal("0") && count_item(bot, "minecraft:honey_bottle")? == 1)
    })
    .await?;
    eyre::ensure!(bee()?.is_none(), "Smoke failed to keep the bees inside");

    bot.write_command_packet(full);
    wait_for(bot, "Hive did not refill", || Ok(signal("5"))).await?;
    select(bot, "minecraft:shears").await?;
    click(bot, hive, Direction::West, 2);
    wait_for(bot, "Shears did not empty the hive", || Ok(signal("0"))).await?;
    // Combs scatter and can land on the other side of the hive.
    let mut destination = None;
    wait_for(bot, "Missing combs", || {
        if count_item(bot, "minecraft:honeycomb")? == 3 {
            return Ok(true);
        }
        if let Some(drop) = bot.nearest_entity_by::<&ItemItem, With<Item>>(|stack: &ItemItem| {
            stack.0.kind().to_string() == "minecraft:honeycomb"
        })? && let Ok(at) = drop.position()
            && destination != Some(at)
        {
            bot.write_command_packet(&format!("tp @s {} {} {}", at.x, at.y, at.z));
            destination = Some(at);
        }
        Ok(false)
    })
    .await?;
    bot.write_command_packet("tp @s 39.5 -60 40.5");
    bot.write_command_packet("setblock 42 -62 40 dirt");
    bot.write_command_packet(full);
    wait_for(bot, "Comparator did not recover", || Ok(signal("5"))).await?;
    select(bot, "minecraft:glass_bottle").await?;
    click(bot, hive, Direction::West, 3);
    wait_for(bot, "Unsmoked harvest did not anger a bee", || {
        Ok(
            bee()?.is_some_and(|b| b.component::<BeeAngerEndTime>().is_ok_and(|end| end.0 > 0))
                && count_item(bot, "minecraft:honey_bottle")? == 2
                && signal("0"),
        )
    })
    .await?;
    println!(
        "Bee pollinated and returned, comparator read 5, collected two bottles and three combs. Only the unsmoked harvest angered a bee."
    );
    Ok(())
}

async fn farm(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    let soil = BlockPos::new(42, -61, 40);
    let crop = BlockPos::new(42, -60, 40);
    let bin = BlockPos::new(41, -60, 41);
    let world = bot.world()?;
    let kind = |pos| world.read().get_block_state(pos).map(BlockKind::from);
    let property = |pos, name: &str| {
        world
            .read()
            .get_block_state(pos)?
            .to_trait()
            .get_property(name)?
            .parse::<u8>()
            .ok()
    };
    let count = |item| count_item(bot, item);
    let mut sequence = 1..;
    let use_on = |pos, seq| click(bot, pos, Direction::Up, seq);
    bot.write_command_packet("tp @s 40.5 -60 40.5");
    wait_for(bot, "Plot did not load", || {
        Ok(bot.position()?.x >= 40.0 && kind(soil).is_some())
    })
    .await?;
    for command in [
        "gamerule random_tick_speed 0",
        "setblock 42 -61 40 dirt",
        "setblock 43 -61 40 water",
        "setblock 41 -60 41 composter",
        "give @s iron_hoe",
        "give @s wheat_seeds 1",
        "give @s bone_meal 8",
    ] {
        bot.write_command_packet(command);
    }
    select(bot, "minecraft:iron_hoe").await?;
    use_on(soil, sequence.next().unwrap());
    wait_for(bot, "Hoe did not till dirt", || {
        Ok(kind(soil) == Some(BlockKind::Farmland) && property(soil, "moisture") == Some(0))
    })
    .await?;
    // Wet the plot first so the accelerated ticks cannot ripen the wheat.
    bot.write_command_packet("gamerule random_tick_speed 4096");
    wait_for(bot, "Water did not hydrate farmland", || {
        Ok(property(soil, "moisture") == Some(7))
    })
    .await?;
    bot.write_command_packet("gamerule random_tick_speed 0");
    select(bot, "minecraft:wheat_seeds").await?;
    use_on(soil, sequence.next().unwrap());
    wait_for(bot, "Seed did not plant on wet soil", || {
        Ok(kind(crop) == Some(BlockKind::Wheat)
            && property(crop, "age") == Some(0)
            && property(soil, "moisture") == Some(7)
            && count("minecraft:wheat_seeds")? == 0)
    })
    .await?;
    select(bot, "minecraft:bone_meal").await?;
    let mut age = 0;
    while age < 7 {
        let before = count("minecraft:bone_meal")?;
        use_on(crop, sequence.next().unwrap());
        wait_for(bot, "Bone meal did not grow the wheat", || {
            Ok(property(crop, "age").is_some_and(|a| a > age)
                && count("minecraft:bone_meal")? == before - 1)
        })
        .await?;
        age = property(crop, "age").unwrap();
    }
    bot.write_packet(ServerboundPlayerAction {
        action: Action::StartDestroyBlock,
        pos: crop,
        direction: Direction::Up,
        seq: sequence.next().unwrap(),
    });
    wait_for(bot, "Harvest did not break wheat", || {
        Ok(kind(crop) == Some(BlockKind::Air))
    })
    .await?;
    bot.write_command_packet("tp @s 42.5 -60 40.5");
    wait_for(bot, "Missing harvest drops", || {
        Ok(count("minecraft:wheat")? == 1 && count("minecraft:wheat_seeds")? >= 1)
    })
    .await?;
    println!(
        "[{}] tilled dirt, moisture 7, grew wheat to age 7, collected wheat and {} seeds",
        bot.username(),
        count("minecraft:wheat_seeds")?
    );

    bot.write_command_packet("give @s wheat_seeds 60");
    wait_for(bot, "Missing seeds", || {
        Ok(count("minecraft:wheat_seeds")? >= 61)
    })
    .await?;
    select(bot, "minecraft:wheat_seeds").await?;
    let mut used = 0;
    while property(bin, "level").is_some_and(|level| level < 7) {
        if count("minecraft:wheat_seeds")? == 0 {
            bot.write_command_packet("give @s wheat_seeds 64");
            select(bot, "minecraft:wheat_seeds").await?;
        }
        let before = count("minecraft:wheat_seeds")?;
        use_on(bin, sequence.next().unwrap());
        wait_for(bot, "Composter did not consume a seed", || {
            Ok(count("minecraft:wheat_seeds")? == before - 1)
        })
        .await?;
        used += 1;
    }
    wait_for(bot, "Composter did not become ready", || {
        Ok(property(bin, "level") == Some(8))
    })
    .await?;
    let before = count("minecraft:bone_meal")?;
    use_on(bin, sequence.next().unwrap());
    wait_for(bot, "Composter did not empty", || {
        Ok(property(bin, "level") == Some(0))
    })
    .await?;
    bot.write_command_packet("tp @s 41.5 -59 41.5");
    wait_for(bot, "Composter did not yield bone meal", || {
        Ok(property(bin, "level") == Some(0) && count("minecraft:bone_meal")? == before + 1)
    })
    .await?;
    println!(
        "[{}] composted {used} seeds and collected one bone meal",
        bot.username()
    );
    Ok(())
}

async fn grow(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    let soil = BlockPos::new(42, -61, 40);
    let stem = BlockPos::new(42, -60, 40);
    let bush = BlockPos::new(40, -60, 42);
    let vine = BlockPos::new(42, -59, 42);
    let world = bot.world()?;
    let kind = |pos| world.read().get_block_state(pos).map(BlockKind::from);
    let property = |pos, name: &str| {
        world
            .read()
            .get_block_state(pos)?
            .to_trait()
            .get_property(name)
    };
    let mut sequence = 1..;
    let mut use_on = |pos, face| click(bot, pos, face, sequence.next().unwrap());
    let meal = "minecraft:bone_meal";
    let sweet = "minecraft:sweet_berries";
    let glow = "minecraft:glow_berries";
    bot.write_command_packet("tp @s 40.5 -60 40.5");
    wait_for(bot, "Plot did not load", || {
        Ok(bot.position()?.x >= 40.0 && kind(soil).is_some())
    })
    .await?;
    for command in [
        "gamerule random_tick_speed 0",
        "fill 41 -61 39 43 -61 41 farmland[moisture=7]",
        "setblock 44 -61 40 water",
        "give @s pumpkin_seeds",
        "give @s bone_meal 10",
        "give @s stick",
    ] {
        bot.write_command_packet(command);
    }
    select(bot, "minecraft:pumpkin_seeds").await?;
    use_on(soil, Direction::Up);
    wait_for(bot, "Seed did not plant", || {
        Ok(kind(stem) == Some(BlockKind::PumpkinStem)
            && property(stem, "age") == Some("0")
            && count_item(bot, "minecraft:pumpkin_seeds")? == 0)
    })
    .await?;
    select(bot, meal).await?;
    while let Some(age) = property(stem, "age") {
        if age == "7" {
            break;
        }
        let before = count_item(bot, meal)?;
        use_on(stem, Direction::Up);
        wait_for(bot, "Bone meal did not grow the stem", || {
            Ok(property(stem, "age") != Some(age) && count_item(bot, meal)? == before - 1)
        })
        .await?;
    }
    // Bone meal gives a newly mature stem one fruit attempt. Further
    // attempts need natural ticks, even with all four sides clear.
    if kind(stem) == Some(BlockKind::PumpkinStem) {
        bot.write_command_packet("gamerule random_tick_speed 4096");
        // Give a slow test server time to tick the field under load.
        for _ in 0..200 {
            if kind(stem) == Some(BlockKind::AttachedPumpkinStem) {
                break;
            }
            bot.wait_ticks(2).await;
        }
        bot.write_command_packet("gamerule random_tick_speed 0");
    }
    wait_for(bot, "No pumpkin on the side the stem faces", || {
        let (dx, dz) = match property(stem, "facing") {
            Some("north") => (0, -1),
            Some("south") => (0, 1),
            Some("west") => (-1, 0),
            Some("east") => (1, 0),
            _ => return Ok(false),
        };
        let fruit = BlockPos::new(stem.x + dx, stem.y, stem.z + dz);
        Ok(kind(stem) == Some(BlockKind::AttachedPumpkinStem)
            && kind(fruit) == Some(BlockKind::Pumpkin))
    })
    .await?;
    println!(
        "[{}] pumpkin attached facing {}",
        bot.username(),
        property(stem, "facing").unwrap()
    );

    for command in [
        "setblock 42 -58 42 stone",
        "give @s sweet_berries",
        "give @s glow_berries",
    ] {
        bot.write_command_packet(command);
    }
    select(bot, sweet).await?;
    use_on(BlockPos::new(40, -61, 42), Direction::Up);
    select(bot, glow).await?;
    use_on(BlockPos::new(42, -58, 42), Direction::Down);
    wait_for(bot, "Berries did not plant", || {
        Ok(kind(bush) == Some(BlockKind::SweetBerryBush)
            && property(bush, "age") == Some("0")
            && kind(vine) == Some(BlockKind::CaveVines)
            && property(vine, "berries") == Some("false")
            && count_item(bot, sweet)? == 0
            && count_item(bot, glow)? == 0)
    })
    .await?;
    select(bot, meal).await?;
    for (at, name, value) in [
        (bush, "age", "1"),
        (bush, "age", "2"),
        (bush, "age", "3"),
        (vine, "berries", "true"),
    ] {
        let before = count_item(bot, meal)?;
        use_on(at, Direction::Up);
        wait_for(bot, "Bone meal did not grow berries", || {
            Ok(property(at, name) == Some(value) && count_item(bot, meal)? == before - 1)
        })
        .await?;
    }
    select(bot, "minecraft:stick").await?;
    use_on(bush, Direction::Up);
    use_on(vine, Direction::Up);
    wait_for(bot, "Harvest did not reset the bush and vine", || {
        Ok(property(bush, "age") == Some("1") && property(vine, "berries") == Some("false"))
    })
    .await?;
    bot.write_command_packet("tp @s 40.5 -60 42.5");
    wait_for(bot, "Missing sweet berries", || {
        Ok((2..=3).contains(&count_item(bot, sweet)?))
    })
    .await?;
    bot.write_command_packet("tp @s 42.5 -60 42.5");
    wait_for(
        bot,
        "Missing glow berry",
        || Ok(count_item(bot, glow)? == 1),
    )
    .await?;
    println!(
        "[{}] picked {} sweet berries and one glow berry",
        bot.username(),
        count_item(bot, sweet)?
    );
    Ok(())
}

async fn trees(bot: &Client) -> eyre::Result<()> {
    use BlockKind::{
        CrimsonFungus, CrimsonStem, NetherWartBlock, OakLeaves, OakLog, OakSapling, SpruceLeaves,
        SpruceLog, SpruceSapling,
    };

    wait_for_spawn(bot).await?;
    let world = bot.world()?;
    let kind = |pos| world.read().get_block_state(pos).map(BlockKind::from);
    let mut sequence = 1..;
    let mut use_on = |pos| click(bot, pos, Direction::Up, sequence.next().unwrap());
    let meal = "minecraft:bone_meal";
    bot.write_command_packet("gamerule random_tick_speed 0");
    bot.write_command_packet("give @s bone_meal 64");
    for (x, item, plant, trunk, crown, width) in [
        (
            42,
            "minecraft:oak_sapling",
            OakSapling,
            OakLog,
            OakLeaves,
            1,
        ),
        (
            58,
            "minecraft:spruce_sapling",
            SpruceSapling,
            SpruceLog,
            SpruceLeaves,
            2,
        ),
        (
            74,
            "minecraft:crimson_fungus",
            CrimsonFungus,
            CrimsonStem,
            NetherWartBlock,
            1,
        ),
    ] {
        let at = |dx, dy, dz| BlockPos::new(x + dx, -60 + dy, 40 + dz);
        let bases = || (0..width).flat_map(|dx| (0..width).map(move |dz| at(dx, 0, dz)));
        bot.write_command_packet(&format!("tp @s {}.5 -60 40.5", x - 2));
        wait_for(bot, "Tree plot did not load", || {
            Ok(bot.position()?.x >= (x - 2) as f64 && kind(at(0, -1, 0)).is_some())
        })
        .await?;
        if plant == CrimsonFungus {
            bot.write_command_packet(&format!("setblock {x} -61 40 crimson_nylium"));
        }
        bot.write_command_packet(&format!("give @s {item} {}", width * width));
        select(bot, item).await?;
        for base in bases() {
            use_on(BlockPos::new(base.x, base.y - 1, base.z));
        }
        wait_for(bot, &format!("Could not plant {item}"), || {
            Ok(bases().all(|p| kind(p) == Some(plant)) && count_item(bot, item)? == 0)
        })
        .await?;
        select(bot, meal).await?;
        let mut used = 0;
        while kind(at(0, 0, 0)) == Some(plant) {
            let before = count_item(bot, meal)?;
            eyre::ensure!(before > 0, "Ran out of bone meal growing {item}");
            use_on(at(0, 0, 0));
            wait_for(bot, "Bone meal was not consumed", || {
                Ok(count_item(bot, meal)? == before - 1)
            })
            .await?;
            used += 1;
            bot.wait_ticks(2).await;
        }
        wait_for(bot, &format!("Missing trunk or crown for {item}"), || {
            Ok(bases().all(|p| kind(p) == Some(trunk))
                && (1..=35).any(|dy| (-2..=2).any(|dx| kind(at(dx, dy, 0)) == Some(crown))))
        })
        .await?;
        println!(
            "[{}] {width}x{width} {trunk:?} with {crown:?} after {used} bone meal",
            bot.username()
        );
    }
    Ok(())
}

async fn spread(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    let world = bot.world()?;
    let kind = |p| world.read().get_block_state(p).map(BlockKind::from);
    let centre = BlockPos::new(42, -59, 40);
    let plot = || (41..=43).flat_map(|x| (39..=41).map(move |z| BlockPos::new(x, -59, z)));
    bot.write_command_packet("tp @s 40.5 -60 40.5");
    wait_for(bot, "Plot did not load", || {
        Ok(bot.position()?.x >= 40.0 && kind(centre).is_some())
    })
    .await?;
    // The flat world's grass is two blocks below this isolated patch.
    for command in [
        "time set noon",
        "gamerule random_tick_speed 0",
        "fill 41 -59 39 43 -59 41 dirt",
        "setblock 42 -59 40 grass_block",
        "give @s bone_meal",
    ] {
        bot.write_command_packet(command);
    }
    wait_for(
        bot,
        "Expected grass surrounded by eight dirt blocks",
        || {
            Ok(kind(centre) == Some(BlockKind::GrassBlock)
                && plot()
                    .filter(|&at| kind(at) == Some(BlockKind::Dirt))
                    .count()
                    == 8)
        },
    )
    .await?;
    bot.write_command_packet("gamerule random_tick_speed 2048");
    wait_for(bot, "Grass did not spread to dirt", || {
        Ok(plot().any(|at| at != centre && kind(at) == Some(BlockKind::GrassBlock)))
    })
    .await?;
    bot.write_command_packet("gamerule random_tick_speed 0");
    select(bot, "minecraft:bone_meal").await?;
    click(bot, centre, Direction::Up, 1);
    let plants = || {
        plot()
            .filter(|at| {
                kind(BlockPos::new(at.x, at.y + 1, at.z)).is_some_and(|k| k != BlockKind::Air)
            })
            .count()
    };
    wait_for(bot, "Bone meal did not grow plants", || {
        Ok(plants() > 0 && count_item(bot, "minecraft:bone_meal")? == 0)
    })
    .await?;
    println!(
        "[{}] grass spread to dirt and one bone meal grew plants on {} blocks",
        bot.username(),
        plants()
    );

    let leaf = BlockPos::new(38, -60, 40);
    let tilt = || {
        world
            .read()
            .get_block_state(leaf)?
            .to_trait()
            .get_property("tilt")
    };
    bot.write_command_packet("setblock 38 -61 40 clay");
    bot.write_command_packet("setblock 38 -60 40 big_dripleaf");
    wait_for(
        bot,
        "Dripleaf did not appear",
        || Ok(tilt() == Some("none")),
    )
    .await?;
    bot.write_command_packet("tp @s 38.5 -58.5 40.5");
    for stage in ["unstable", "partial", "full"] {
        wait_for(bot, "Dripleaf did not tilt", || Ok(tilt() == Some(stage))).await?;
        println!(
            "[{}] dripleaf {stage} at y {}",
            bot.username(),
            bot.position()?.y
        );
    }
    wait_for(bot, "Bot did not fall through the leaf onto clay", || {
        Ok(tilt() == Some("full") && bot.position()?.y == -60.0)
    })
    .await?;
    println!("[{}] fell through the leaf to y -60", bot.username());
    Ok(())
}

async fn natural(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    let world = bot.world()?;
    let kind = |p| world.read().get_block_state(p).map(BlockKind::from);
    let pool = BlockPos::new(42, -61, 40);
    let coral = BlockPos::new(38, -60, 40);
    bot.write_command_packet("tp @s 40.5 -60 40.5");
    wait_for(bot, "Plot did not load", || {
        Ok(bot.position()?.x >= 40.0 && kind(pool).is_some())
    })
    .await?;
    for command in [
        "gamerule random_tick_speed 0",
        "setblock 42 -62 40 sand",
        "setblock 42 -61 40 water",
        "give @s bone_meal",
        "give @s brain_coral_block",
    ] {
        bot.write_command_packet(command);
    }
    select(bot, "minecraft:bone_meal").await?;
    click(bot, BlockPos::new(42, -62, 40), Direction::Up, 1);
    wait_for(bot, "No seagrass grew on submerged sand", || {
        Ok(kind(pool) == Some(BlockKind::Seagrass) && count_item(bot, "minecraft:bone_meal")? == 0)
    })
    .await?;
    println!("[{}] bone meal grew seagrass on sand", bot.username());

    select(bot, "minecraft:brain_coral_block").await?;
    click(bot, BlockPos::new(38, -61, 40), Direction::Up, 2);
    wait_for(bot, "Live coral did not appear", || {
        Ok(kind(coral) == Some(BlockKind::BrainCoralBlock))
    })
    .await?;
    // The longest dry spell before death exceeds one wait_for window.
    bot.wait_ticks(40).await;
    wait_for(bot, "Coral survived out of water", || {
        Ok(kind(coral) == Some(BlockKind::DeadBrainCoralBlock))
    })
    .await?;
    println!("[{}] dry brain coral died", bot.username());

    // Several sources keep the wait short even with the low chance per tip.
    for command in [
        "fill 43 -55 40 52 -54 49 dripstone_block",
        "fill 44 -54 41 51 -54 48 water",
        "fill 44 -56 41 51 -56 48 pointed_dripstone[vertical_direction=down]",
        "fill 36 -58 42 39 -58 45 budding_amethyst",
    ] {
        bot.write_command_packet(command);
    }
    wait_for(bot, "Growth plots did not load", || {
        Ok(
            kind(BlockPos::new(51, -56, 48)) == Some(BlockKind::PointedDripstone)
                && kind(BlockPos::new(39, -58, 42)) == Some(BlockKind::BuddingAmethyst),
        )
    })
    .await?;
    bot.write_command_packet("gamerule random_tick_speed 2048");
    wait_for(bot, "No amethyst bud appeared", || {
        Ok((36..=39).any(|x| {
            (42..=45).any(|z| {
                matches!(
                    kind(BlockPos::new(x, -57, z)),
                    Some(
                        BlockKind::SmallAmethystBud
                            | BlockKind::MediumAmethystBud
                            | BlockKind::LargeAmethystBud
                            | BlockKind::AmethystCluster
                    )
                )
            })
        }))
    })
    .await?;
    println!("[{}] amethyst bud appeared", bot.username());
    wait_for(bot, "No stalactite grew under the water", || {
        Ok((44..=51).any(|x| {
            (41..=48).any(|z| kind(BlockPos::new(x, -57, z)) == Some(BlockKind::PointedDripstone))
        }))
    })
    .await?;
    bot.write_command_packet("gamerule random_tick_speed 0");
    println!("[{}] pointed dripstone grew downwards", bot.username());
    Ok(())
}

async fn fire(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    bot.write_command_packet("tp @s 40.5 -60 40.5");
    let world = bot.world()?;
    let kind = |x, y, z| {
        world
            .read()
            .get_block_state(BlockPos::new(x, y, z))
            .map(BlockKind::from)
    };
    wait_for(bot, "Fire plot did not load", || {
        Ok(bot.position()?.x >= 40.0 && kind(43, -61, 40).is_some())
    })
    .await?;
    // Fire can spread into air beside fuel. Leave room above three adjacent
    // planks for sparks, and keep the front open to reach the netherrack.
    for command in [
        "weather clear",
        "difficulty hard",
        "gamerule spawn_mobs false",
        "gamerule random_tick_speed 0",
        "fill 42 -61 38 45 -61 42 oak_planks",
        "fill 45 -60 38 45 -58 42 oak_planks",
        "fill 42 -60 38 44 -58 38 oak_planks",
        "fill 42 -60 42 44 -58 42 oak_planks",
        "setblock 44 -60 40 oak_planks",
        "setblock 43 -60 39 oak_planks",
        "setblock 43 -60 41 oak_planks",
        "fill 42 -57 38 45 -57 42 oak_planks",
        "setblock 43 -61 40 netherrack",
        "give @s flint_and_steel",
    ] {
        bot.write_command_packet(command);
    }
    select(bot, "minecraft:flint_and_steel").await?;
    let planks: Vec<_> = (42..=45)
        .flat_map(|x| (-61..=-57).flat_map(move |y| (38..=42).map(move |z| (x, y, z))))
        .filter(|&(x, y, z)| kind(x, y, z) == Some(BlockKind::OakPlanks))
        .collect();
    eyre::ensure!(planks.len() >= 60, "Missing plank walls or roof");
    click(bot, BlockPos::new(43, -61, 40), Direction::Up, 1);
    let eternal = || kind(43, -60, 40) == Some(BlockKind::Fire);
    wait_for(bot, "Flint and steel did not light the floor", || {
        Ok(eternal())
    })
    .await?;

    let mut spread = false;
    let mut burnt = false;
    for _ in 0..600 {
        spread |= (41..=46).any(|x| {
            (-61..=-56).any(|y| {
                (37..=43)
                    .any(|z| (x, y, z) != (43, -60, 40) && kind(x, y, z) == Some(BlockKind::Fire))
            })
        });
        burnt |= planks
            .iter()
            .any(|&(x, y, z)| kind(x, y, z) == Some(BlockKind::Air));
        if spread && burnt {
            break;
        }
        bot.wait_ticks(2).await;
    }
    eyre::ensure!(
        spread && burnt,
        "Fire spread = {spread}, planks burned away = {burnt}"
    );
    println!("[{}] fire spread and consumed planks", bot.username());

    // Separate exposed fires give rain several chances on the first tick.
    // Require the plank beneath the extinguished fire to survive.
    for z in (34..=46).step_by(2) {
        bot.write_command_packet(&format!("setblock 34 -61 {z} oak_planks"));
        bot.write_command_packet(&format!("setblock 34 -60 {z} fire[age=14]"));
    }
    wait_for(bot, "Exposed fires did not appear", || {
        Ok((34..=46)
            .step_by(2)
            .all(|z| kind(34, -60, z) == Some(BlockKind::Fire)))
    })
    .await?;
    bot.write_command_packet("weather rain");
    wait_for(bot, "Rain did not extinguish an exposed fire", || {
        Ok((34..=46).step_by(2).any(|z| {
            kind(34, -60, z) == Some(BlockKind::Air)
                && kind(34, -61, z) == Some(BlockKind::OakPlanks)
        }))
    })
    .await?;
    eyre::ensure!(eternal(), "Netherrack fire went out in rain");
    println!(
        "[{}] rain extinguished exposed fire and spared netherrack fire",
        bot.username()
    );

    for command in [
        "weather clear",
        "fill 39 -61 48 41 -61 50 oak_planks",
        "setblock 40 -61 49 lava",
        "gamerule random_tick_speed 1024",
    ] {
        bot.write_command_packet(command);
    }
    wait_for(bot, "No fire beside lava", || {
        Ok((39..=41).any(|x| {
            (48..=50).any(|z| {
                kind(x, -60, z) == Some(BlockKind::Fire)
                    && kind(x, -61, z) == Some(BlockKind::OakPlanks)
            })
        }))
    })
    .await?;
    bot.write_command_packet("gamerule random_tick_speed 0");
    println!("[{}] lava lit the planks", bot.username());
    Ok(())
}

async fn interact(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    let world = bot.world()?;
    let kind = |pos| world.read().get_block_state(pos).map(BlockKind::from);
    let property = |pos, name: &str| {
        world
            .read()
            .get_block_state(pos)?
            .to_trait()
            .get_property(name)
    };
    let mut sequence = 1..;
    let mut use_on = |pos, face| click(bot, pos, face, sequence.next().unwrap());
    let cake = BlockPos::new(42, -60, 40);
    let wire = BlockPos::new(44, -60, 40);
    let birthday = BlockPos::new(42, -60, 39);
    let pot = BlockPos::new(40, -60, 38);
    let pumpkin = BlockPos::new(39, -60, 38);
    let fire = BlockPos::new(41, -60, 42);
    let ore = BlockPos::new(38, -60, 40);
    let pond = BlockPos::new(38, -61, 42);
    let sponge = BlockPos::new(38, -60, 42);
    for command in [
        "difficulty normal",
        "gamerule spawn_mobs false",
        "gamerule random_tick_speed 0",
        "tp @s 40.5 -60 40.5",
        "effect give @s hunger 10 255 true",
    ] {
        bot.write_command_packet(command);
    }
    wait_for(
        bot,
        "Plot did not load or hunger did not take effect",
        || Ok(bot.position()?.x == 40.5 && kind(wire).is_some() && bot.hunger()?.food <= 15),
    )
    .await?;
    for command in [
        "effect clear @s hunger",
        "setblock 42 -60 40 cake",
        "setblock 43 -60 40 comparator[facing=west]",
        "setblock 44 -60 40 redstone_wire",
        "setblock 42 -60 39 cake",
        "setblock 40 -60 38 flower_pot",
        "setblock 39 -60 38 pumpkin",
        "fill 40 -60 43 42 -59 43 stone",
        "fill 40 -60 41 40 -59 42 stone",
        "fill 42 -60 41 42 -59 42 stone",
        "setblock 41 -60 42 campfire",
        "setblock 38 -60 40 redstone_ore",
        "setblock 38 -61 42 water",
        "setblock 39 -60 42 stone",
    ] {
        bot.write_command_packet(command);
    }
    wait_for(bot, "Whole cake did not supply 14", || {
        Ok(property(wire, "power") == Some("14"))
    })
    .await?;
    for (bites, power) in [("1", "12"), ("2", "10")] {
        let food = bot.hunger()?.food;
        use_on(cake, Direction::Up);
        wait_for(
            bot,
            "Slice did not feed the player and lower the signal",
            || {
                Ok(property(cake, "bites") == Some(bites)
                    && property(wire, "power") == Some(power)
                    && bot.hunger()?.food == food + 2)
            },
        )
        .await?;
    }
    use_on(ore, Direction::Up);
    wait_for(bot, "Ore did not light", || {
        Ok(property(ore, "lit") == Some("true"))
    })
    .await?;
    for item in [
        "red_candle",
        "flint_and_steel",
        "dandelion",
        "shears",
        "sponge",
        "beef",
        "iron_shovel",
    ] {
        bot.write_command_packet(&format!("give @s {item}"));
    }
    select(bot, "minecraft:red_candle").await?;
    use_on(birthday, Direction::Up);
    wait_for(bot, "Candle did not attach", || {
        Ok(kind(birthday) == Some(BlockKind::RedCandleCake))
    })
    .await?;
    select(bot, "minecraft:flint_and_steel").await?;
    use_on(birthday, Direction::Up);
    wait_for(bot, "Candle did not light", || {
        Ok(property(birthday, "lit") == Some("true"))
    })
    .await?;
    select(bot, "minecraft:dandelion").await?;
    use_on(pot, Direction::Up);
    wait_for(bot, "Flower was not potted", || {
        Ok(kind(pot) == Some(BlockKind::PottedDandelion))
    })
    .await?;
    select(bot, "minecraft:shears").await?;
    use_on(pumpkin, Direction::Up);
    wait_for(bot, "Pumpkin was not carved", || {
        Ok(kind(pumpkin) == Some(BlockKind::CarvedPumpkin))
    })
    .await?;
    select(bot, "minecraft:sponge").await?;
    eyre::ensure!(kind(pond) == Some(BlockKind::Water), "Pond is dry");
    use_on(BlockPos::new(39, -60, 42), Direction::West);
    wait_for(bot, "Sponge did not drain water underneath", || {
        Ok(kind(sponge) == Some(BlockKind::WetSponge) && kind(pond) == Some(BlockKind::Air))
    })
    .await?;
    select(bot, "minecraft:beef").await?;
    use_on(fire, Direction::Up);
    wait_for(bot, "Campfire did not take the beef", || {
        Ok(count_item(bot, "minecraft:beef")? == 0)
    })
    .await?;
    // Close the alcove behind us so the beef cannot fly past during the pickup delay.
    bot.write_command_packet("tp @s 41.5 -60 41.68");
    bot.write_command_packet("fill 41 -60 40 41 -59 40 stone");
    // The recipe takes 600 server ticks.
    for _ in 0..90 {
        if count_item(bot, "minecraft:cooked_beef")? == 1 {
            break;
        }
        bot.wait_ticks(10).await;
    }
    eyre::ensure!(
        count_item(bot, "minecraft:cooked_beef")? == 1,
        "Did not collect cooked beef"
    );
    select(bot, "minecraft:iron_shovel").await?;
    use_on(fire, Direction::Up);
    wait_for(bot, "Shovel did not put out the campfire", || {
        Ok(property(fire, "lit") == Some("false"))
    })
    .await?;
    select(bot, "minecraft:flint_and_steel").await?;
    use_on(fire, Direction::Up);
    wait_for(bot, "Campfire did not relight", || {
        Ok(property(fire, "lit") == Some("true"))
    })
    .await?;
    println!(
        "[{}] Ate two slices, checked comparator, candle, pot, pumpkin, sponge and ore, collected cooked beef and relit the fire",
        bot.username()
    );
    Ok(())
}

async fn adventure(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    let world = bot.world()?;
    let kind = |pos| world.read().get_block_state(pos).map(BlockKind::from);
    let allowed = BlockPos::new(41, -60, 42);
    let denied = BlockPos::new(42, -60, 42);
    bot.write_command_packet("tp @s 41.5 -60 40.5");
    wait_for(bot, "Adventure plot did not load", || {
        Ok(bot.position()?.x == 41.5
            && kind(BlockPos::new(41, -61, 42)) == Some(BlockKind::GrassBlock))
    })
    .await?;
    bot.write_command_packet("gamemode adventure");
    bot.write_command_packet("setblock 41 -60 42 torch");
    bot.write_command_packet("setblock 42 -60 42 redstone_torch");
    bot.write_command_packet(r#"give @s stick[can_break={blocks:"minecraft:torch"}]"#);
    bot.write_command_packet(r#"give @s stone[can_place_on={blocks:"minecraft:grass_block"}] 2"#);
    select(bot, "minecraft:stick").await?;
    wait_for(bot, "Missing torches", || {
        Ok(kind(allowed) == Some(BlockKind::Torch)
            && kind(denied) == Some(BlockKind::RedstoneTorch))
    })
    .await?;
    for (seq, pos) in [(1, denied), (2, allowed)] {
        bot.write_packet(ServerboundPlayerAction {
            action: Action::StartDestroyBlock,
            pos,
            direction: Direction::Up,
            seq,
        });
    }
    wait_for(bot, "Allowed torch survived", || {
        Ok(kind(allowed) == Some(BlockKind::Air))
    })
    .await?;
    eyre::ensure!(
        kind(denied) == Some(BlockKind::RedstoneTorch),
        "Broke the wrong torch"
    );
    bot.write_command_packet("setblock 42 -60 42 air");
    bot.write_command_packet("setblock 42 -61 42 dirt");
    select(bot, "minecraft:stone").await?;
    let dirt = BlockPos::new(42, -61, 42);
    wait_for(bot, "Missing dirt", || {
        Ok(kind(dirt) == Some(BlockKind::Dirt) && kind(denied) == Some(BlockKind::Air))
    })
    .await?;
    click(bot, dirt, Direction::Up, 3);
    click(bot, BlockPos::new(41, -61, 42), Direction::Up, 4);
    wait_for(bot, "No stone on grass", || {
        Ok(kind(allowed) == Some(BlockKind::Stone))
    })
    .await?;
    eyre::ensure!(kind(denied) == Some(BlockKind::Air), "Placed stone on dirt");
    Ok(())
}
