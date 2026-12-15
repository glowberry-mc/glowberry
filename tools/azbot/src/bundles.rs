//! Exercise the server's menu state without Azalea predicting ordinary swaps.
use super::buckets::{select, wait_for, wait_for_spawn};
use azalea::{
    prelude::*,
    protocol::packets::game::{
        s_bundle_item_selected::ServerboundBundleItemSelected,
        s_container_click::{HashedStack, ServerboundContainerClick},
        s_interact::InteractionHand,
        s_use_item::ServerboundUseItem,
    },
    registry::{builtin::ItemKind, item::components::BundleContents},
};
use azalea_inventory::operations::ClickType;
use eyre::{Result, ensure};

pub(super) async fn handle(bot: Client, event: Event, restart: bool) -> Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = check(&bot, restart).await {
                eprintln!("Bundle test failed: {error:#}");
                std::process::exit(1);
            }
            std::process::exit(0)
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            std::process::exit(1)
        }
        _ => Ok(()),
    }
}

async fn check(bot: &Client, restart: bool) -> Result<()> {
    use ItemKind::*;
    wait_for_spawn(bot).await?;
    if !restart {
        for item in [
            "bundle",
            "stone 48",
            "ender_pearl 4",
            "red_bundle",
            "iron_helmet",
            "diamond_helmet",
            "elytra",
            "iron_chestplate",
        ] {
            bot.write_command_packet(&format!("give @s {item}"));
        }
        select(bot, "minecraft:iron_chestplate").await?;
        let click = |slot_num, button_num| {
            bot.write_packet(ServerboundContainerClick {
                container_id: 0,
                state_id: 0,
                slot_num,
                button_num,
                click_type: ClickType::Pickup,
                changed_slots: Default::default(),
                carried_item: HashedStack(None),
            })
        };
        for slot in [37, 36, 38, 36] {
            click(slot, 0);
        }
        wait_for(bot, "Bundle did not fill", || {
            Ok(bot.menu()?.slots()[36]
                .get_component::<BundleContents>()
                .is_some_and(|b| b.items.len() == 2))
        })
        .await?;
        bot.write_packet(ServerboundBundleItemSelected {
            slot_id: 36,
            selected_item_index: 1,
        });
        click(36, 1);
        click(37, 0);
        click(36, 0);
        click(39, 0);
        click(36, 0);
        for (seq, item, slot, kind) in [
            (1, "iron_helmet", 5, IronHelmet),
            (2, "diamond_helmet", 5, DiamondHelmet),
            (3, "elytra", 6, Elytra),
            (4, "iron_chestplate", 6, IronChestplate),
        ] {
            select(bot, &format!("minecraft:{item}")).await?;
            bot.write_packet(ServerboundUseItem {
                hand: InteractionHand::MainHand,
                seq,
                y_rot: 0.,
                x_rot: 0.,
            });
            wait_for(bot, "Equipment mismatch", || {
                Ok(bot.menu()?.slots()[slot].kind() == kind)
            })
            .await?;
        }
    }
    wait_for(bot, "Missing equipped items", || {
        Ok(bot.menu()?.slots()[5].kind() == DiamondHelmet)
    })
    .await?;
    let slots = bot.menu()?.slots();
    for (slot, kind, count) in [
        (5, DiamondHelmet, 1),
        (6, IronChestplate, 1),
        (36, Bundle, 1),
        (37, Stone, 48),
        (41, IronHelmet, 1),
        (43, Elytra, 1),
    ] {
        ensure!(
            slots[slot].kind() == kind && slots[slot].count() == count,
            "Slot {slot}: {:?}",
            slots[slot]
        );
    }
    let bundle = slots[36].get_component::<BundleContents>().unwrap();
    ensure!(
        bundle.items.len() == 2
            && bundle.items[0].kind == RedBundle
            && bundle.items[1].kind == EnderPearl
            && bundle.items[1].count == 4,
        "Wrong contents: {bundle:?}"
    );
    if restart {
        println!("Bundles and equipment survived restart");
    }
    Ok(())
}
