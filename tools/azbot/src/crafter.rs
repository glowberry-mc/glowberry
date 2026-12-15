use azalea::{BlockPos, prelude::*, registry::builtin::BlockKind};

use super::buckets::wait_for;

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Spawn => match check(&bot).await {
            Ok(()) => std::process::exit(0),
            Err(error) => {
                eprintln!("[{}] crafter test failed: {error:#}", bot.username());
                std::process::exit(1)
            }
        },
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] crafter test failed: {event:?}", bot.username());
            std::process::exit(1)
        }
        _ => Ok(()),
    }
}

async fn check(bot: &Client) -> eyre::Result<()> {
    use azalea::protocol::packets::game::s_container_slot_state_changed::ServerboundContainerSlotStateChanged;
    let world = bot.world()?;
    let block = |pos| world.read().get_block_state(pos);
    let pos = BlockPos::new(1, -60, 2);
    let wire = BlockPos::new(1, -60, 4);
    let chest = BlockPos::new(2, -60, 2);
    bot.write_command_packet("gamerule spawn_mobs false");
    wait_for(
        bot,
        "Crafter plot did not load",
        || Ok(block(pos).is_some()),
    )
    .await?;
    let set = |placement| bot.write_command_packet(&format!("setblock {placement}"));
    set("1 -60 2 crafter[orientation=east_up]");
    set("2 -60 2 chest");
    set("1 -60 3 comparator[facing=north]");
    set("1 -60 4 redstone_wire");
    wait_for(bot, "Crafter did not appear", || {
        Ok(block(pos).map(BlockKind::from) == Some(BlockKind::Crafter))
    })
    .await?;
    let menu = super::storage::open_menu(bot, pos, 46).await?;
    for slot_id in [0, 2, 3, 5, 6, 7, 8] {
        bot.write_packet(ServerboundContainerSlotStateChanged {
            slot_id,
            container_id: menu.id(),
            new_state: false,
        });
    }
    let power = || block(wire).and_then(|state| state.to_trait().get_property("power"));
    wait_for(bot, "Disabled slots should give signal 7", || {
        Ok(power() == Some("7"))
    })
    .await?;
    set(r#"1 -59 2 hopper{Items:[{Slot:0b,id:"minecraft:oak_planks",count:2}]}"#);
    wait_for(bot, "Expected balanced planks and a stick preview", || {
        Ok(power() == Some("9")
            && menu.slots().is_some_and(|s| {
                s[1].count() == 1
                    && s[4].count() == 1
                    && s.get(45).is_some_and(|item| {
                        item.kind().to_string() == "minecraft:stick" && item.count() == 4
                    })
            }))
    })
    .await?;
    drop(menu);
    set("0 -60 2 redstone_block");
    wait_for(bot, "Crafter did not consume both planks", || {
        Ok(power() == Some("7"))
    })
    .await?;
    let menu = super::storage::open(bot, chest).await?;
    wait_for(bot, "Expected four sticks in the chest", || {
        Ok(menu
            .slots()
            .is_some_and(|s| s[0].kind().to_string() == "minecraft:stick" && s[0].count() == 4))
    })
    .await?;
    println!("Checked crafter slots, comparator and output");
    Ok(())
}
