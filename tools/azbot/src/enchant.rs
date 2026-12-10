//! A survival enchanting, repair, consumption and mining run.

use std::{
    collections::{BTreeMap, HashSet},
    sync::{Arc, Mutex},
};

use azalea::{
    BlockPos,
    buf::{AzBuf, Ctx},
    core::direction::Direction,
    entity::Physics,
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket,
        s_container_button_click::ServerboundContainerButtonClick,
        s_interact::InteractionHand,
        s_player_action::{Action, ServerboundPlayerAction},
        s_rename_item::ServerboundRenameItem,
        s_use_item::ServerboundUseItem,
        s_use_item_on::{BlockHit, ServerboundUseItemOn},
    },
    registry::{
        builtin::{Attribute, BlockKind, MobEffect},
        item::components::{CustomName, Damage, Enchantments},
    },
};
use azalea_inventory::operations::{ClickOperation, PickupClick, QuickMoveClick};

#[derive(Default)]
pub(super) struct Heard {
    properties: BTreeMap<(i32, u16), u16>,
    effects: HashSet<MobEffect>,
    removed: HashSet<MobEffect>,
    broken: HashSet<BlockPos>,
    mining_efficiency: Option<f64>,
}

pub(super) type Wire = Arc<Mutex<Heard>>;

pub(super) async fn handle(bot: Client, event: Event, wire: Wire) -> eyre::Result<()> {
    match event {
        Event::Spawn => {
            if let Err(error) = check(&bot, &wire).await {
                eprintln!("[{}] enchant test failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => {
            let mut wire = wire.lock().expect("enchant wire log");
            match &*packet {
                ClientboundGamePacket::ContainerSetData(data) => {
                    wire.properties
                        .insert((data.container_id, data.id), data.value);
                }
                ClientboundGamePacket::UpdateMobEffect(effect) => {
                    wire.effects.insert(effect.mob_effect);
                }
                ClientboundGamePacket::RemoveMobEffect(effect) => {
                    wire.removed.insert(effect.effect);
                }
                ClientboundGamePacket::UpdateAttributes(update) => {
                    for attribute in &update.values {
                        if attribute.attribute == Attribute::MiningEfficiency {
                            wire.mining_efficiency = Some(
                                attribute.base
                                    + attribute
                                        .modifiers
                                        .iter()
                                        .map(|modifier| modifier.amount)
                                        .sum::<f64>(),
                            );
                        }
                    }
                }
                ClientboundGamePacket::BlockUpdate(update)
                    if BlockKind::from(update.block_state) == BlockKind::Air =>
                {
                    wire.broken.insert(update.pos);
                }
                ClientboundGamePacket::SectionBlocksUpdate(update) => {
                    for block in &update.states {
                        if BlockKind::from(block.state) == BlockKind::Air {
                            wire.broken.insert(BlockPos::new(
                                update.section_pos.x * 16 + i32::from(block.pos.x),
                                update.section_pos.y * 16 + i32::from(block.pos.y),
                                update.section_pos.z * 16 + i32::from(block.pos.z),
                            ));
                        }
                    }
                }
                _ => {}
            }
        }
        Event::Chat(chat) => println!("[{}] chat: {}", bot.username(), chat.message()),
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] enchant test failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn select(
    bot: &Client,
    name: &str,
    matches: impl Fn(&azalea::registry::item::ItemStack) -> bool,
) -> eyre::Result<()> {
    let slots = bot.menu()?.slots();
    let slot = (36..45)
        .find(|&slot| slots.get(slot).is_some_and(&matches))
        .ok_or_else(|| eyre::eyre!("missing {name} in hotbar"))?;
    bot.set_selected_hotbar_slot((slot - 36) as u8);
    bot.wait_ticks(3).await;
    Ok(())
}

async fn check(bot: &Client, wire: &Wire) -> eyre::Result<()> {
    // Move after the test floor is in the client's view. The bot predicts
    // falling until it has a collision shape for the chunk it stands in.
    let floor = BlockPos::new(48, -61, 48);
    let world = bot.world()?;
    for _ in 0..120 {
        if world
            .read()
            .get_block_state(floor)
            .is_some_and(|state| !state.is_air())
        {
            break;
        }
        bot.wait_ticks(1).await;
    }
    eyre::ensure!(
        world
            .read()
            .get_block_state(floor)
            .is_some_and(|state| !state.is_air()),
        "test floor did not load"
    );
    bot.write_command_packet("tp 48.5 -59 48.5");
    bot.wait_ticks(24).await;
    let xp = bot.experience()?.level;
    eyre::ensure!(
        xp >= 33,
        "use a player file with XpSeed 42 and at least 33 levels"
    );
    let table = BlockPos::new(50, -60, 48);
    let anvil = BlockPos::new(47, -60, 48);
    for give in [
        "enchanting_table 1",
        "diamond_pickaxe[damage=400] 1",
        "lapis_lazuli 3",
        "diamond 2",
        "golden_apple 1",
    ] {
        bot.write_command_packet(&format!("give @s {give}"));
    }
    bot.wait_ticks(8).await;

    select(bot, "enchanting table", |stack| {
        stack.kind().to_string() == "minecraft:enchanting_table"
    })
    .await?;
    let ground = BlockPos::new(table.x, table.y - 1, table.z);
    let mut hit = ground.center();
    hit.y += 0.5;
    bot.look_at(hit);
    bot.wait_ticks(2).await;
    bot.write_packet(ServerboundUseItemOn {
        hand: InteractionHand::MainHand,
        block_hit: BlockHit {
            block_pos: ground,
            direction: Direction::Up,
            location: hit,
            inside: false,
            world_border: false,
        },
        seq: 1,
    });
    for z in -2i32..=2 {
        for x in -2i32..=2 {
            if (x.abs() == 2 || z.abs() == 2) && (x, z) != (-2, 0) {
                bot.write_command_packet(&format!(
                    "setblock {} {} {} bookshelf",
                    table.x + x,
                    table.y,
                    table.z + z
                ));
            }
        }
    }
    bot.wait_ticks(10).await;
    let table_menu = bot
        .open_container_at(table)
        .await?
        .ok_or_else(|| eyre::eyre!("enchanting menu did not open"))?;
    let table_id = table_menu.id();
    let pickup = |index: usize| {
        ClickOperation::Pickup(PickupClick::Left {
            slot: Some(index as u16),
        })
    };
    let shift =
        |index: usize| ClickOperation::QuickMove(QuickMoveClick::Left { slot: index as u16 });
    for item in ["minecraft:diamond_pickaxe", "minecraft:lapis_lazuli"] {
        let slots = table_menu
            .slots()
            .ok_or_else(|| eyre::eyre!("table closed"))?;
        let slot = (2..slots.len())
            .find(|&i| slots[i].kind().to_string() == item)
            .ok_or_else(|| eyre::eyre!("missing {item}"))?;
        table_menu.click(shift(slot));
        bot.wait_ticks(5).await;
    }
    let property = |id, index| {
        wire.lock()
            .expect("enchant wire log")
            .properties
            .get(&(id, index))
            .copied()
    };
    let costs = [0, 1, 2].map(|i| property(table_id, i));
    let clues = [4, 5, 6].map(|i| property(table_id, i));
    let levels = [7, 8, 9].map(|i| property(table_id, i));
    // These registry ids and levels are the seed 42 pickaxe row from the probe.
    eyre::ensure!(
        property(table_id, 3) == Some(42)
            && costs == [Some(4), Some(9), Some(30)]
            && clues == [Some(8), Some(8), Some(13)]
            && levels == [Some(1), Some(2), Some(3)],
        "unexpected offer costs {costs:?}, clues {clues:?}, levels {levels:?}, seed {:?}",
        property(table_id, 3)
    );
    println!(
        "[{}] seed 42, 15 shelves: 4 Efficiency I, 9 Efficiency II, 30 Fortune III",
        bot.username()
    );
    bot.write_packet(ServerboundContainerButtonClick {
        container_id: table_id,
        button_id: 2,
    });
    bot.wait_ticks(10).await;
    let slots = table_menu
        .slots()
        .ok_or_else(|| eyre::eyre!("table closed"))?;
    let added = slots[0]
        .get_component::<Enchantments>()
        .ok_or_else(|| eyre::eyre!("pickaxe has no enchantments"))?;
    eyre::ensure!(
        added.levels.len() == 2
            && added.levels.values().any(|&level| level == 4)
            && slots[1].count() == 0
            && bot.experience()?.level == xp - 3
            && property(table_id, 3) != Some(42),
        "enchanting did not apply Efficiency IV and Fortune III, charge payment and reroll the seed"
    );
    println!(
        "[{}] enchanted pickaxe, paid 3 lapis and 3 levels",
        bot.username()
    );
    table_menu.click(shift(0));
    bot.wait_ticks(4).await;
    drop(table_menu);

    bot.write_command_packet("setblock 47 -60 48 anvil");
    bot.wait_ticks(8).await;
    let anvil_menu = bot
        .open_container_at(anvil)
        .await?
        .ok_or_else(|| eyre::eyre!("anvil menu did not open"))?;
    for (target, item) in [(0, "minecraft:diamond_pickaxe"), (1, "minecraft:diamond")] {
        let slots = anvil_menu
            .slots()
            .ok_or_else(|| eyre::eyre!("anvil closed"))?;
        let slot = (3..slots.len())
            .find(|&slot| slots[slot].kind().to_string() == item)
            .ok_or_else(|| eyre::eyre!("missing {item} for anvil"))?;
        anvil_menu.click(pickup(slot));
        anvil_menu.click(pickup(target));
        bot.wait_ticks(5).await;
    }
    bot.write_packet(ServerboundRenameItem {
        name: "Probe Pick".into(),
    });
    bot.wait_ticks(8).await;
    let slots = anvil_menu
        .slots()
        .ok_or_else(|| eyre::eyre!("anvil closed"))?;
    eyre::ensure!(
        slots[2].kind().to_string() == "minecraft:diamond_pickaxe"
            && slots[2]
                .get_component::<Damage>()
                .map_or(0, |damage| damage.amount)
                == 0
            && slots[2]
                .get_component::<CustomName>()
                .is_some_and(|name| name.name.to_string() == "Probe Pick")
            && property(anvil_menu.id(), 0) == Some(3),
        "anvil did not show the repaired, named output at cost 3"
    );
    anvil_menu.click(shift(2));
    bot.wait_ticks(6).await;
    eyre::ensure!(
        bot.experience()?.level == xp - 6,
        "anvil payment did not deduct levels"
    );
    drop(anvil_menu);
    bot.wait_ticks(5).await;
    println!(
        "[{}] repaired and renamed Probe Pick for 3 levels",
        bot.username()
    );

    select(bot, "golden apple", |stack| {
        stack.kind().to_string() == "minecraft:golden_apple"
    })
    .await?;
    bot.write_packet(ServerboundUseItem {
        hand: InteractionHand::MainHand,
        x_rot: 0.0,
        y_rot: 0.0,
        seq: 2,
    });
    bot.wait_ticks(42).await;
    {
        let heard = wire.lock().expect("enchant wire log");
        eyre::ensure!(
            heard.effects.contains(&MobEffect::Regeneration)
                && heard.effects.contains(&MobEffect::Absorption),
            "golden apple did not send Regeneration and Absorption packets"
        );
    }
    bot.write_command_packet("effect clear @s");
    bot.wait_ticks(5).await;
    {
        let heard = wire.lock().expect("enchant wire log");
        eyre::ensure!(
            heard.removed.contains(&MobEffect::Regeneration)
                && heard.removed.contains(&MobEffect::Absorption),
            "effect clear did not send both removals"
        );
    }
    println!(
        "[{}] golden apple applied Regeneration and Absorption, then /effect clear removed both",
        bot.username()
    );

    bot.write_command_packet("tp 40.5 -59 48.5");
    bot.write_command_packet("give @s diamond_pickaxe 1");
    bot.wait_ticks(20).await;
    eyre::ensure!(
        bot.component::<Physics>()?.on_ground(),
        "bot did not land before mining"
    );
    // Efficiency IV makes sandstone break on the start packet. Send the
    // same start with a plain pickaxe and require a separate finish packet.
    // This checks server break speed independently of Azalea's prediction.
    for (i, enchanted) in [false, true].into_iter().enumerate() {
        select(bot, "mining pickaxe", |stack| {
            stack.kind().to_string() == "minecraft:diamond_pickaxe"
                && stack.get_component::<CustomName>().is_some() == enchanted
        })
        .await?;
        let pos = BlockPos::new(40 + i as i32, -60, 50);
        bot.write_command_packet(&format!("setblock {} {} {} sandstone", pos.x, pos.y, pos.z));
        bot.wait_ticks(8).await;
        bot.look_at(pos.center());
        bot.wait_ticks(3).await;
        wire.lock().expect("enchant wire log").broken.remove(&pos);
        let start = 20 + i as u32 * 2;
        let action = |action, seq| {
            bot.write_packet(ServerboundPlayerAction {
                action,
                pos,
                direction: Direction::North,
                seq,
            })
        };
        action(Action::StartDestroyBlock, start);
        bot.wait_ticks(8).await;
        let broken = || wire.lock().expect("enchant wire log").broken.contains(&pos);
        if enchanted {
            eyre::ensure!(broken(), "Efficiency IV did not instantly break sandstone");
            eyre::ensure!(
                wire.lock().expect("enchant wire log").mining_efficiency == Some(17.0),
                "Efficiency IV did not send the +17 mining attribute"
            );
        } else {
            eyre::ensure!(!broken(), "plain diamond pickaxe broke sandstone on start");
            // 26.3 inserted ChangeDestroyDirection ahead of the stop action.
            let mut finish = vec![3];
            pos.azalea_write(Ctx::default(), &mut finish)?;
            Direction::North.azalea_write(Ctx::default(), &mut finish)?;
            finish.push((start + 1) as u8);
            super::recipe::send_raw(bot, 41, &finish).await?;
            bot.wait_ticks(8).await;
            eyre::ensure!(
                broken(),
                "plain diamond pickaxe did not finish breaking sandstone"
            );
        }
    }
    println!(
        "[{}] Efficiency IV broke sandstone on start, plain pickaxe needed a finish packet",
        bot.username()
    );
    let xp_before = bot.experience()?.total;
    let grinder = BlockPos::new(40, -60, 47);
    bot.write_command_packet("setblock 40 -60 47 grindstone");
    bot.wait_ticks(8).await;
    let grinder = bot
        .open_container_at(grinder)
        .await?
        .ok_or_else(|| eyre::eyre!("grindstone menu did not open"))?;
    let slots = grinder
        .slots()
        .ok_or_else(|| eyre::eyre!("grindstone closed"))?;
    let slot = (3..slots.len())
        .find(|&i| {
            slots[i]
                .get_component::<CustomName>()
                .is_some_and(|name| name.name.to_string() == "Probe Pick")
        })
        .ok_or_else(|| eyre::eyre!("missing repaired pickaxe"))?;
    grinder.click(shift(slot));
    bot.wait_ticks(6).await;
    let slots = grinder
        .slots()
        .ok_or_else(|| eyre::eyre!("grindstone closed"))?;
    eyre::ensure!(
        slots[2].kind().to_string() == "minecraft:diamond_pickaxe"
            && slots[2]
                .get_component::<Enchantments>()
                .is_none_or(|enchantments| enchantments.levels.is_empty()),
        "grindstone did not strip the pickaxe's enchantments"
    );
    grinder.click(shift(2));
    // Efficiency IV and Fortune III contribute 31 and 33 points. Vanilla
    // returns half that sum plus a random amount below the same half.
    for _ in 0..100 {
        if bot.experience()?.total - xp_before >= 32 {
            break;
        }
        bot.wait_ticks(1).await;
    }
    bot.wait_ticks(15).await;
    let gained = bot.experience()?.total - xp_before;
    eyre::ensure!(
        (32..=63).contains(&gained),
        "grindstone returned {gained} XP, expected 32 to 63"
    );
    println!(
        "[{}] grindstone removed enchantments and returned {gained} XP",
        bot.username()
    );
    Ok(())
}
