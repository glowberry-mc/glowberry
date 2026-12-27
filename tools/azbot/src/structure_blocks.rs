//! Saves a small build from a structure block, loads it turned round from
//! another, grows a street from a jigsaw block and loses the right to edit.
//! After a restart it loads the saved structure again.
use std::sync::Mutex;

use azalea::{
    BlockPos,
    core::{direction::Direction, position::Vec3i},
    prelude::*,
    protocol::packets::game::{
        s_interact::InteractionHand,
        s_jigsaw_generate::ServerboundJigsawGenerate,
        s_set_jigsaw_block::ServerboundSetJigsawBlock,
        s_set_structure_block::{
            BytePosition, Flags, Mirror, Rotation, ServerboundSetStructureBlock, StructureMode,
            UpdateType,
        },
        s_set_test_block::{ServerboundSetTestBlock, TestBlockMode},
        s_test_instance_block_action::{
            Action, ServerboundTestInstanceBlockAction, TestInstanceBlockEntityData,
        },
        s_use_item_on::{BlockHit, ServerboundUseItemOn},
    },
    registry::builtin::{BlockKind, ItemKind},
};

use super::buckets::{select, visit_plot, wait_for, wait_for_spawn};

const SAVER: BlockPos = BlockPos::new(43, -60, 40);
const LOADER: BlockPos = BlockPos::new(43, -60, 46);
const AFTER_RESTART: BlockPos = BlockPos::new(30, -60, 40);
const TEST: BlockPos = BlockPos::new(42, -60, 42);
const JIGSAW: BlockPos = BlockPos::new(40, -60, 60);

/// Everything the server said since the last look.
static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub(super) async fn handle(bot: Client, event: Event, restart: bool) -> eyre::Result<()> {
    match event {
        Event::Init => {
            let run = if restart {
                load_again(&bot).await
            } else {
                build(&bot).await
            };
            if let Err(error) = run {
                eprintln!("Structure blocks failed: {error:#}");
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Chat(message) => {
            let line = message.message().to_string();
            println!("{line}");
            SAID.lock().unwrap().push(line);
        }
        Event::Disconnect(_) | Event::Death(_) | Event::ConnectionFailed(_) => {
            std::process::exit(1)
        }
        _ => {}
    }
    Ok(())
}

fn block(bot: &Client, pos: BlockPos) -> eyre::Result<Option<BlockKind>> {
    let world = bot.world()?;
    let state = world.read().get_block_state(pos);
    Ok(state.map(BlockKind::from))
}

async fn sees(bot: &Client, kind: BlockKind, pos: BlockPos) -> eyre::Result<()> {
    wait_for(bot, &format!("no {kind} at {pos:?}"), || {
        Ok(block(bot, pos)? == Some(kind))
    })
    .await
}

async fn hears(bot: &Client, line: &str) -> eyre::Result<()> {
    wait_for(bot, &format!("never heard {line:?}"), || {
        let mut said = SAID.lock().unwrap();
        let heard = said.iter().any(|said| said.contains(line));
        if heard {
            said.clear();
        }
        Ok(heard)
    })
    .await
}

/// Presses a button in the structure block at `pos`, whose box starts four
/// blocks to its east.
fn press(bot: &Client, pos: BlockPos, button: UpdateType, rotation: Rotation, name: &str) {
    bot.write_packet(ServerboundSetStructureBlock {
        pos,
        update_type: button,
        mode: match button {
            UpdateType::LoadArea => StructureMode::Load,
            _ => StructureMode::Save,
        },
        name: name.into(),
        offset: BytePosition { x: 4, y: 0, z: 0 },
        size: BytePosition { x: 2, y: 1, z: 2 },
        mirror: Mirror::None,
        rotation,
        data: String::new(),
        integrity: 1.0,
        seed: 0,
        flags: Flags {
            ignore_entities: true,
            show_air: false,
            show_bounding_box: true,
        },
    });
}

async fn build(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    bot.write_command_packet("gamerule spawn_mobs false");
    visit_plot(bot, 40, 38).await?;
    bot.write_command_packet("gamemode creative");
    for command in [
        "setblock 47 -60 40 gold_block",
        "setblock 48 -60 40 oak_log[axis=x]",
        "setblock 47 -60 41 chest{Items:[{Slot:0b,id:diamond,count:3}]}",
        "give @s structure_block",
    ] {
        bot.write_command_packet(command);
    }
    select(bot, "minecraft:structure_block").await?;
    bot.write_packet(ServerboundUseItemOn {
        hand: InteractionHand::MainHand,
        block_hit: BlockHit {
            block_pos: SAVER.down(1),
            direction: Direction::Up,
            location: SAVER.down(1).center(),
            inside: false,
            world_border: false,
        },
        seq: 1,
    });
    sees(bot, BlockKind::StructureBlock, SAVER).await?;
    press(bot, SAVER, UpdateType::SaveArea, Rotation::None, "shed");
    hears(bot, "Structure saved as 'minecraft:shed'").await?;

    // This loader already has the right size, so one press places it.
    bot.write_command_packet("setblock 43 -60 46 structure_block[mode=load]");
    sees(bot, BlockKind::StructureBlock, LOADER).await?;
    press(
        bot,
        LOADER,
        UpdateType::LoadArea,
        Rotation::Clockwise90,
        "shed",
    );
    hears(bot, "Structure loaded from 'minecraft:shed'").await?;
    sees(bot, BlockKind::GoldBlock, BlockPos::new(47, -60, 46)).await?;
    sees(bot, BlockKind::OakLog, BlockPos::new(47, -60, 47)).await?;
    sees(bot, BlockKind::Chest, BlockPos::new(46, -60, 46)).await?;
    holds_diamonds(bot, "46 -60 46").await?;

    bot.write_command_packet("setblock 42 -60 42 test_block");
    sees(bot, BlockKind::TestBlock, TEST).await?;
    bot.write_packet(ServerboundSetTestBlock {
        position: TEST,
        mode: TestBlockMode::Accept,
        message: "ready".into(),
    });
    wait_for(bot, "test block did not enter accept mode", || {
        Ok(bot
            .world()?
            .read()
            .get_block_state(TEST)
            .is_some_and(|s| s.to_trait().get_property("mode") == Some("accept")))
    })
    .await?;
    bot.write_command_packet("setblock 42 -60 43 redstone_block");
    bot.write_command_packet(r#"execute if block 42 -60 42 test_block[mode=accept]{message:"ready",powered:1b} run say accepted input"#);
    hears(bot, "accepted input").await?;

    let instance = BlockPos::new(41, -60, 42);
    bot.write_command_packet("setblock 41 -60 42 test_instance_block");
    sees(bot, BlockKind::TestInstanceBlock, instance).await?;
    bot.write_packet(ServerboundTestInstanceBlockAction {
        pos: instance,
        action: Action::Set,
        data: TestInstanceBlockEntityData {
            size: Vec3i { x: 2, y: 3, z: 4 },
            rotation: Rotation::Clockwise90,
            ignore_entities: true,
            ..Default::default()
        },
    });
    super::input_barrier(bot).await?;
    bot.write_command_packet(r#"execute if data block 41 -60 42 {data:{size:[I;2,3,4],rotation:"clockwise_90",ignore_entities:1b}} run say instance edited"#);
    hears(bot, "instance edited").await?;

    // Without permission none of the editors listens.
    bot.write_command_packet("setblock 40 -60 60 jigsaw[orientation=south_up]");
    sees(bot, BlockKind::Jigsaw, JIGSAW).await?;
    bot.write_command_packet("gamemode survival");
    bot.wait_ticks(4).await;
    bot.write_packet(ServerboundSetTestBlock {
        position: TEST,
        mode: TestBlockMode::Fail,
        message: "forged".into(),
    });
    super::input_barrier(bot).await?;
    bot.write_command_packet("setblock 42 -60 43 air");
    bot.write_command_packet(r#"execute if block 42 -60 42 test_block[mode=accept]{message:"ready",powered:0b} run say refused edit"#);
    hears(bot, "refused edit").await?;
    press(bot, SAVER, UpdateType::SaveArea, Rotation::None, "stolen");
    grow(bot);
    super::input_barrier(bot).await?;
    eyre::ensure!(
        !SAID
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.contains("stolen")),
        "a survival player saved a structure"
    );
    eyre::ensure!(
        block(bot, JIGSAW)? == Some(BlockKind::Jigsaw),
        "a survival player used the jigsaw block"
    );
    bot.write_command_packet(
        "execute if data block 43 -60 40 {name:\"minecraft:shed\"} run give @s paper",
    );
    holds(bot, ItemKind::Paper).await?;

    bot.write_command_packet("gamemode creative");
    bot.wait_ticks(4).await;
    grow(bot);
    sees(bot, BlockKind::DirtPath, JIGSAW).await?;
    wait_for(bot, "no street", || {
        let mut path = 0;
        for x in 30..=50 {
            for z in 61..=70 {
                let floor = [-61, -60].map(|y| block(bot, BlockPos::new(x, y, z)));
                for kind in floor {
                    path += u32::from(kind? == Some(BlockKind::DirtPath));
                }
            }
        }
        Ok(path >= 8)
    })
    .await?;
    bot.write_command_packet("test run always_pass");
    hears(bot, "always_pass passed!").await?;
    println!("Saved, loaded turned, grew a street, ran a test and refused a survival player");
    Ok(())
}

/// Fills in the jigsaw block and has it generate.
fn grow(bot: &Client) {
    bot.write_packet(ServerboundSetJigsawBlock {
        pos: JIGSAW,
        name: "minecraft:street".into(),
        target: "minecraft:street".into(),
        pool: "minecraft:village/plains/streets".into(),
        final_state: "minecraft:dirt_path".into(),
        joint: "aligned".into(),
        selection_priority: 0,
        placement_priority: 0,
    });
    bot.write_packet(ServerboundJigsawGenerate {
        pos: JIGSAW,
        levels: 1,
        keep_jigsaws: false,
    });
}

async fn load_again(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    bot.write_command_packet("setblock 30 -60 40 structure_block[mode=load]");
    sees(bot, BlockKind::StructureBlock, AFTER_RESTART).await?;
    press(
        bot,
        AFTER_RESTART,
        UpdateType::LoadArea,
        Rotation::Clockwise180,
        "shed",
    );
    hears(bot, "Structure loaded from 'minecraft:shed'").await?;
    sees(bot, BlockKind::GoldBlock, BlockPos::new(34, -60, 40)).await?;
    sees(bot, BlockKind::OakLog, BlockPos::new(33, -60, 40)).await?;
    sees(bot, BlockKind::Chest, BlockPos::new(34, -60, 39)).await?;
    holds_diamonds(bot, "34 -60 39").await?;
    println!("The saved structure loaded again after the restart");
    Ok(())
}

async fn holds_diamonds(bot: &Client, chest: &str) -> eyre::Result<()> {
    bot.write_command_packet("clear @s diamond");
    bot.write_command_packet(&format!(
        "execute if items block {chest} container.0 diamond[count=3] run give @s diamond"
    ));
    holds(bot, ItemKind::Diamond).await
}

async fn holds(bot: &Client, kind: ItemKind) -> eyre::Result<()> {
    wait_for(bot, &format!("no {kind}"), || {
        let slots = bot.menu()?.slots();
        Ok(slots[9..45].iter().any(|stack| stack.kind() == kind))
    })
    .await
}
