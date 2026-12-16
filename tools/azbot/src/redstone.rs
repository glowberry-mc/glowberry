use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use azalea::{
    BlockPos,
    core::direction::Direction,
    ecs::query::With,
    entity::metadata::{OakBoat, Sheep, SheepSheared, Tnt},
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket,
        s_interact::InteractionHand,
        s_use_item_on::{BlockHit, ServerboundUseItemOn},
    },
    registry::builtin::{BlockKind, ItemKind},
};

use super::buckets::wait_for;

static PISTON_EVENTS: AtomicU32 = AtomicU32::new(0);
static SAW_EXPLOSION: AtomicBool = AtomicBool::new(false);

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Init => match check(&bot).await {
            Ok(()) => std::process::exit(0),
            Err(error) => {
                eprintln!("[{}] redstone test failed: {error:#}", bot.username());
                std::process::exit(1)
            }
        },
        Event::Packet(packet) => match &*packet {
            ClientboundGamePacket::BlockEvent(_) => {
                PISTON_EVENTS.fetch_add(1, Ordering::Relaxed);
            }
            ClientboundGamePacket::Explode(explode) if explode.radius == 4.0 => {
                SAW_EXPLOSION.store(true, Ordering::Relaxed);
            }
            _ => {}
        },
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] redstone test failed: {event:?}", bot.username());
            std::process::exit(1)
        }
        _ => {}
    }
    Ok(())
}

async fn check(bot: &Client) -> eyre::Result<()> {
    super::buckets::wait_for_spawn(bot).await?;
    let world = bot.world()?;
    let state = |pos| world.read().get_block_state(pos).map(BlockKind::from);
    let property = |pos, name: &str| {
        world
            .read()
            .get_block_state(pos)
            .and_then(|state| state.to_trait().get_property(name))
    };
    let edit = |pos: BlockPos, block: &str| {
        bot.write_command_packet(&format!("setblock {} {} {} {block}", pos.x, pos.y, pos.z));
    };
    let mut seq = 400;
    let mut click = |pos: BlockPos| {
        seq += 1;
        bot.write_packet(ServerboundUseItemOn {
            hand: InteractionHand::MainHand,
            block_hit: BlockHit {
                block_pos: pos,
                direction: Direction::Up,
                location: pos.center(),
                inside: false,
                world_border: false,
            },
            seq,
        });
    };

    // A lever lights a lamp through three wires.
    super::buckets::visit_plot(bot, 96, 40).await?;
    let lever = BlockPos::new(98, -60, 40);
    let lamp = BlockPos::new(102, -60, 40);
    wait_for(bot, "Redstone plot did not load", || {
        Ok(bot.position()?.x > 95.0 && state(lamp).is_some())
    })
    .await?;
    edit(lever, "lever[face=floor,facing=north]");
    for x in 99..=101 {
        edit(BlockPos::new(x, -60, 40), "redstone_wire");
    }
    edit(lamp, "redstone_lamp");
    wait_for(bot, "Lever circuit did not appear", || {
        Ok(state(lamp) == Some(BlockKind::RedstoneLamp))
    })
    .await?;
    let last_wire = BlockPos::new(101, -60, 40);
    click(lever);
    wait_for(bot, "Lever did not light the lamp", || {
        Ok(property(lamp, "lit") == Some("true") && property(last_wire, "power") == Some("13"))
    })
    .await?;
    click(lever);
    wait_for(bot, "Lever did not darken the lamp", || {
        Ok(property(lamp, "lit") == Some("false") && property(last_wire, "power") == Some("0"))
    })
    .await?;
    println!(
        "[{}] lever lit the lamp through three wires and darkened it again",
        bot.username()
    );

    // Two repeaters in a loop keep a pulse going round.
    let west = BlockPos::new(98, -60, 44);
    let east = BlockPos::new(98, -60, 46);
    edit(west, "repeater[facing=west,delay=4]");
    edit(east, "repeater[facing=east,delay=4]");
    for z in 44..=46 {
        edit(BlockPos::new(99, -60, z), "redstone_wire");
        edit(BlockPos::new(97, -60, z), "redstone_wire");
    }
    wait_for(bot, "Repeater clock did not appear", || {
        Ok(state(east) == Some(BlockKind::Repeater))
    })
    .await?;
    // An observer gives a two-server-tick pulse. Timing the pulse with
    // client ticks can leave both repeaters powered and latch the loop.
    edit(BlockPos::new(97, -60, 43), "observer[facing=north]");
    edit(BlockPos::new(97, -60, 42), "stone");
    let mut toggles = 0;
    let mut lit = property(west, "powered");
    for _ in 0..120 {
        bot.wait_ticks(1).await;
        let now = property(west, "powered");
        if now != lit {
            toggles += 1;
            lit = now;
        }
    }
    eyre::ensure!(
        toggles >= 6,
        "Repeater clock stopped: {toggles} changes in 120 ticks"
    );
    println!(
        "[{}] repeater clock switched {toggles} times in 120 ticks",
        bot.username()
    );

    // A sticky piston pushes a block out and pulls it back.
    bot.write_command_packet("tp @s 96.5 -60 49.5");
    let piston = BlockPos::new(98, -60, 50);
    let near = BlockPos::new(99, -60, 50);
    let far = BlockPos::new(100, -60, 50);
    let lever = BlockPos::new(98, -60, 49);
    edit(piston, "sticky_piston[facing=east]");
    edit(near, "stone");
    edit(lever, "lever[face=floor,facing=north]");
    wait_for(bot, "Piston did not appear", || {
        Ok(state(lever) == Some(BlockKind::Lever) && state(near) == Some(BlockKind::Stone))
    })
    .await?;
    click(lever);
    wait_for(bot, "Piston did not push the block", || {
        Ok(state(far) == Some(BlockKind::Stone)
            && state(near) == Some(BlockKind::PistonHead)
            && property(piston, "extended") == Some("true"))
    })
    .await?;
    click(lever);
    wait_for(bot, "Sticky piston did not pull the block back", || {
        Ok(state(near) == Some(BlockKind::Stone)
            && state(far) == Some(BlockKind::Air)
            && property(piston, "extended") == Some("false"))
    })
    .await?;
    wait_for(bot, "Expected a block event for each piston stroke", || {
        Ok(PISTON_EVENTS.load(Ordering::Relaxed) >= 2)
    })
    .await?;
    let events = PISTON_EVENTS.load(Ordering::Relaxed);
    println!(
        "[{}] sticky piston pushed and pulled a block, with {events} block events",
        bot.username()
    );

    // A button sets off TNT.
    bot.write_command_packet("tp @s 96.5 -60 56.5");
    let mount = BlockPos::new(98, -60, 56);
    let button = BlockPos::new(98, -59, 56);
    let tnt = BlockPos::new(99, -60, 56);
    edit(mount, "stone");
    edit(button, "stone_button[face=floor,facing=north]");
    edit(tnt, "tnt");
    wait_for(bot, "TNT did not appear", || {
        Ok(state(tnt) == Some(BlockKind::Tnt) && state(button) == Some(BlockKind::StoneButton))
    })
    .await?;
    click(button);
    wait_for(bot, "Button did not prime the TNT", || {
        Ok(state(tnt) == Some(BlockKind::Air)
            && bot.nearest_entity_by::<(), With<Tnt>>(|_| true)?.is_some())
    })
    .await?;
    bot.write_command_packet("tp @s 96.5 -60 30.5");
    let crater = BlockPos::new(99, -61, 56);
    for _ in 0..80 {
        if SAW_EXPLOSION.load(Ordering::Relaxed) && state(crater) == Some(BlockKind::Air) {
            break;
        }
        bot.wait_ticks(2).await;
    }
    eyre::ensure!(
        SAW_EXPLOSION.load(Ordering::Relaxed),
        "No explosion packet with radius 4"
    );
    eyre::ensure!(
        state(crater) == Some(BlockKind::Air),
        "The blast left the ground whole"
    );
    println!(
        "[{}] button primed the TNT, which exploded and left a crater",
        bot.username()
    );
    dispensers(bot).await
}

async fn dispensers(bot: &Client) -> eyre::Result<()> {
    let world = bot.world()?;
    let block = |z| {
        world
            .read()
            .get_block_state(BlockPos::new(96, -60, z))
            .map(BlockKind::from)
    };
    let set =
        |x, z, block: &str| bot.write_command_packet(&format!("setblock {x} -60 {z} {block}"));
    let load = |z, item: &str, count| {
        set(
            95,
            z,
            &format!(
                r#"dispenser[facing=east]{{Items:[{{Slot:0b,id:"minecraft:{item}",count:{count}}}]}}"#
            ),
        );
    };
    let pulse = |z| set(94, z, "redstone_block");
    wait_for(bot, "Dispenser plot did not load", || {
        Ok(block(24).is_some() && bot.position()?.z < 31.)
    })
    .await?;
    load(24, "lava_bucket", 1);
    pulse(24);
    wait_for(bot, "Lava bucket did not pour", || {
        Ok(block(24) == Some(BlockKind::Lava))
    })
    .await?;
    set(94, 24, "air");
    pulse(24);
    wait_for(bot, "Returned bucket did not collect lava", || {
        Ok(block(24) == Some(BlockKind::Air))
    })
    .await?;

    load(27, "shears", 1);
    bot.write_command_packet("summon sheep 96.5 -60 27.5 {NoAI:1b}");
    pulse(27);
    wait_for(bot, "Sheep was not sheared", || {
        Ok(bot
            .nearest_entity_by::<&SheepSheared, With<Sheep>>(|flag: &SheepSheared| flag.0)?
            .is_some())
    })
    .await?;

    load(30, "diamond_helmet", 1);
    pulse(30);
    wait_for(bot, "Dispenser did not equip the helmet", || {
        Ok(bot.menu()?.slots()[5].kind() == ItemKind::DiamondHelmet)
    })
    .await?;

    load(33, "oak_boat", 1);
    for (x, z) in [(96, 32), (96, 34), (97, 33)] {
        set(x, z, "stone");
    }
    set(96, 33, "water");
    pulse(33);
    wait_for(bot, "No boat appeared on the water", || {
        Ok(bot
            .nearest_entity_by::<(), With<OakBoat>>(|_| true)?
            .is_some())
    })
    .await?;

    bot.write_command_packet("gamerule random_tick_speed 0");
    load(36, "bone_meal", 64);
    set(96, 36, "oak_sapling");
    for _ in 0..48 {
        pulse(36);
        bot.wait_ticks(6).await;
        set(94, 36, "air");
        if block(36) == Some(BlockKind::OakLog) {
            println!(
                "[{}] dispensers poured and collected lava, sheared a sheep, equipped a helmet, placed a boat and grew an oak",
                bot.username()
            );
            return Ok(());
        }
    }
    eyre::bail!("Dispenser did not grow the oak sapling")
}
