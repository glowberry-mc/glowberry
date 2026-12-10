use azalea::{
    BlockPos,
    core::direction::Direction,
    ecs::query::With,
    entity::metadata::FallingBlock,
    prelude::*,
    protocol::packets::game::{
        s_interact::InteractionHand,
        s_player_action::{Action, ServerboundPlayerAction},
        s_use_item_on::{BlockHit, ServerboundUseItemOn},
    },
    registry::builtin::BlockKind,
};

use super::buckets::{select, wait_for};

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Spawn => match check_gravity(&bot).await {
            Ok(()) => std::process::exit(0),
            Err(error) => {
                eprintln!("[{}] gravity test failed: {error}", bot.username());
                std::process::exit(1)
            }
        },
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] gravity test failed: {event:?}", bot.username());
            std::process::exit(1)
        }
        _ => Ok(()),
    }
}

async fn check_gravity(bot: &Client) -> eyre::Result<()> {
    bot.write_command_packet("tp @s 64.5 -60 40.5");
    let world = bot.world()?;
    let state = |pos| world.read().get_block_state(pos).map(BlockKind::from);
    let edit = |pos: BlockPos, block: &str| {
        bot.write_command_packet(&format!("setblock {} {} {} {block}", pos.x, pos.y, pos.z));
    };
    let support = BlockPos::new(66, -59, 40);
    wait_for(bot, "Gravity plot did not load", || {
        Ok(bot.position()?.x > 64.0 && state(support).is_some())
    })
    .await?;

    for (y, block) in [(-59, "dirt"), (-58, "sand"), (-57, "sand")] {
        edit(BlockPos::new(66, y, 40), block);
    }
    wait_for(bot, "Sand column did not appear", || {
        Ok(state(BlockPos::new(66, -57, 40)) == Some(BlockKind::Sand))
    })
    .await?;
    bot.look_at(support.center());
    for (seq, action) in [
        (300, Action::StartDestroyBlock),
        (301, Action::StopDestroyBlock),
    ] {
        bot.write_packet(ServerboundPlayerAction {
            action,
            pos: support,
            direction: Direction::West,
            seq,
        });
        bot.wait_ticks(20).await;
    }
    wait_for(bot, "Sand did not settle in a column on the ground", || {
        Ok(state(BlockPos::new(66, -60, 40)) == Some(BlockKind::Sand)
            && state(support) == Some(BlockKind::Sand)
            && state(BlockPos::new(66, -58, 40)) == Some(BlockKind::Air)
            && state(BlockPos::new(66, -57, 40)) == Some(BlockKind::Air))
    })
    .await?;
    println!(
        "[{}] mined the support and both sand blocks landed",
        bot.username()
    );

    let torch = BlockPos::new(68, -60, 40);
    edit(torch, "torch");
    edit(BlockPos::new(68, -24, 40), "sand");
    bot.write_command_packet("tp @s 68.5 -60 40.5");
    let mut tracked = None;
    wait_for(bot, "Falling sand entity did not spawn", || {
        if let Some(falling) = bot.nearest_entity_by::<(), With<FallingBlock>>(|_| true)? {
            tracked = Some((falling.minecraft_id()?, falling.position()?.y));
        }
        Ok(tracked.is_some())
    })
    .await?;
    let (id, initial_y) = tracked.expect("tracked falling block");
    wait_for(bot, "Falling sand entity did not move", || {
        let Some(falling) = bot.entity_by_minecraft_id(id)? else {
            return Ok(false);
        };
        Ok(falling.position()?.y < initial_y - 1.0)
    })
    .await?;
    wait_for(
        bot,
        "Sand did not drop onto the torch and enter inventory",
        || {
            Ok(state(torch) == Some(BlockKind::Torch)
                && bot.menu()?.slots().into_iter().any(|stack| {
                    stack.kind().to_string() == "minecraft:sand" && stack.count() == 1
                }))
        },
    )
    .await?;
    eyre::ensure!(
        bot.entity_by_minecraft_id(id)?.is_none(),
        "Landed sand is still tracked"
    );
    println!(
        "[{}] falling sand spawned, moved and disappeared, collected minecraft:sand x1 and the torch stayed lit",
        bot.username()
    );

    let log = BlockPos::new(69, -57, 40);
    let leaves = [BlockPos::new(70, -57, 40), BlockPos::new(71, -57, 40)];
    let persistent = BlockPos::new(72, -57, 40);
    edit(log, "oak_log");
    edit(leaves[0], "oak_leaves[distance=1,persistent=false]");
    edit(leaves[1], "oak_leaves[distance=2,persistent=false]");
    edit(persistent, "oak_leaves[distance=3,persistent=true]");
    wait_for(bot, "Leaf plot did not appear", || {
        Ok(leaves
            .into_iter()
            .all(|pos| state(pos) == Some(BlockKind::OakLeaves)))
    })
    .await?;
    bot.write_command_packet("gamerule random_tick_speed 4096");
    edit(log, "air");
    wait_for(bot, "Leaves did not decay after removing their log", || {
        Ok(leaves
            .into_iter()
            .all(|pos| state(pos) == Some(BlockKind::Air))
            && state(persistent) == Some(BlockKind::OakLeaves))
    })
    .await?;
    bot.write_command_packet("give @s oak_leaves 1");
    select(bot, "minecraft:oak_leaves").await?;
    let grass = BlockPos::new(69, -61, 40);
    let placed = BlockPos::new(69, -60, 40);
    let mut location = grass.center();
    location.y += 0.5;
    bot.write_packet(ServerboundUseItemOn {
        hand: InteractionHand::MainHand,
        block_hit: BlockHit {
            block_pos: grass,
            direction: Direction::Up,
            location,
            inside: false,
            world_border: false,
        },
        seq: 302,
    });
    wait_for(bot, "Leaf item did not place", || {
        Ok(state(placed) == Some(BlockKind::OakLeaves))
    })
    .await?;
    bot.wait_ticks(20).await;
    eyre::ensure!(
        state(placed) == Some(BlockKind::OakLeaves),
        "Leaf placed by a player decayed"
    );
    bot.write_command_packet("gamerule random_tick_speed 3");
    println!(
        "[{}] both natural leaves decayed and the persistent and player-placed leaves stayed",
        bot.username()
    );
    Ok(())
}
