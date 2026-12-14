//! Exercise the three menus using the recipes the server sent on join.

use std::sync::{Arc, OnceLock};

use azalea::{
    BlockPos,
    container::ContainerHandle,
    prelude::*,
    protocol::{
        common::recipe::SlotDisplayData,
        packets::game::{
            ClientboundGamePacket, s_container_button_click::ServerboundContainerButtonClick,
        },
    },
    registry::{
        Holder,
        builtin::ItemKind,
        data::{BannerPatternKind, Enchantment, TrimMaterial, TrimPattern},
        item::{
            ItemStack,
            components::{BannerPatterns, Damage, DyeColor, Enchantments, Trim},
        },
    },
};
use azalea_inventory::operations::QuickMoveClick;
use eyre::{Result, ensure, eyre};

pub(super) type Stairs = Arc<OnceLock<u32>>;

pub(super) async fn handle(bot: Client, event: Event, stairs: Stairs) -> Result<()> {
    match event {
        Event::Packet(packet) => {
            if let ClientboundGamePacket::UpdateRecipes(update) = &*packet
                && let Some(index) = update.stonecutter_recipes.iter()
                    .filter(|entry| entry.input.allowed.contains(ItemKind::Stone))
                    .position(|entry| matches!(&entry.recipe.option_display,
                        SlotDisplayData::ItemStack(result) if result.stack.kind == ItemKind::StoneStairs))
            {
                _ = stairs.set(index as u32);
            }
        }
        Event::Spawn => {
            if let Err(error) = check(&bot, &stairs).await {
                eprintln!("[{}] workstation test failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Chat(message) => println!("[{}] chat: {}", bot.username(), message.message()),
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] workstation test failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

pub(super) async fn open(bot: &Client, block: &str) -> Result<ContainerHandle> {
    bot.write_command_packet(&format!("setblock 2 -60 0 {block}"));
    bot.wait_ticks(6).await;
    bot.open_container_at(BlockPos::new(2, -60, 0))
        .await?
        .ok_or_else(|| eyre!("{block} did not open"))
}

pub(super) async fn shift(
    bot: &Client,
    menu: &ContainerHandle,
    slot: usize,
) -> Result<Vec<ItemStack>> {
    menu.click(QuickMoveClick::Left { slot: slot as u16 });
    bot.wait_ticks(5).await;
    menu.slots().ok_or_else(|| eyre!("menu closed"))
}

pub(super) async fn insert(
    bot: &Client,
    menu: &ContainerHandle,
    inputs: &[ItemKind],
) -> Result<()> {
    for (target, &kind) in inputs.iter().enumerate() {
        let slots = menu.slots().ok_or_else(|| eyre!("menu closed"))?;
        let slot = (slots.len() - 36..slots.len())
            .find(|&i| slots[i].kind() == kind)
            .ok_or_else(|| eyre!("missing {kind}"))?;
        let slots = shift(bot, menu, slot).await?;
        ensure!(
            slots[target].kind() == kind,
            "{kind} did not enter slot {target}"
        );
    }
    Ok(())
}

async fn check(bot: &Client, stairs: &OnceLock<u32>) -> Result<()> {
    use ItemKind::*;
    bot.wait_ticks(15).await;
    for item in [
        "stone 64",
        "netherite_upgrade_smithing_template",
        r#"diamond_sword[damage=137,enchantments={"minecraft:sharpness":4}]"#,
        "netherite_ingot",
        "coast_armor_trim_smithing_template",
        "diamond_chestplate",
        "gold_ingot",
        "white_banner",
        "red_dye",
    ] {
        bot.write_command_packet(&format!("give @s {item}"));
    }
    bot.wait_ticks(8).await;
    let cutter = open(bot, "stonecutter").await?;
    insert(bot, &cutter, &[Stone]).await?;
    bot.write_packet(ServerboundContainerButtonClick {
        container_id: cutter.id(),
        button_id: *stairs
            .get()
            .ok_or_else(|| eyre!("stone stairs absent from update_recipes"))?,
    });
    bot.wait_ticks(5).await;
    let slots = shift(bot, &cutter, 1).await?;
    ensure!(
        slots[0].count() == 0
            && slots[1].count() == 0
            && slots
                .iter()
                .any(|s| s.kind() == StoneStairs && s.count() == 64),
        "expected 64 stone stairs"
    );
    drop(cutter);
    println!("[{}] shift-clicked 64 stone stairs", bot.username());

    let table = open(bot, "smithing_table").await?;
    insert(
        bot,
        &table,
        &[
            NetheriteUpgradeSmithingTemplate,
            DiamondSword,
            NetheriteIngot,
        ],
    )
    .await?;
    let slots = shift(bot, &table, 3).await?;
    let sword = slots[4..]
        .iter()
        .find(|s| s.kind() == NetheriteSword)
        .ok_or_else(|| eyre!("no netherite sword"))?;
    ensure!(
        sword
            .get_component::<Enchantments>()
            .and_then(|e| e.levels.get(&Enchantment::Sharpness))
            == Some(&4)
            && sword
                .get_component::<Damage>()
                .is_some_and(|d| d.amount == 137),
        "upgrade lost Sharpness IV or damage"
    );
    insert(
        bot,
        &table,
        &[CoastArmorTrimSmithingTemplate, DiamondChestplate, GoldIngot],
    )
    .await?;
    let slots = shift(bot, &table, 3).await?;
    ensure!(
        slots[4..].iter().any(|s| s.kind() == DiamondChestplate
            && matches!(
                s.get_component::<Trim>(),
                Some(Trim {
                    material: Holder::Reference(TrimMaterial::Gold),
                    pattern: Holder::Reference(TrimPattern::Coast)
                })
            )),
        "expected a gold coast trim"
    );
    drop(table);
    println!(
        "[{}] upgraded a Sharpness IV sword and applied a gold coast trim",
        bot.username()
    );

    let loom = open(bot, "loom").await?;
    insert(bot, &loom, &[WhiteBanner, RedDye]).await?;
    bot.write_packet(ServerboundContainerButtonClick {
        container_id: loom.id(),
        button_id: 0,
    });
    bot.wait_ticks(5).await;
    let slots = shift(bot, &loom, 3).await?;
    ensure!(
        slots[4..].iter().any(|s| s.kind() == WhiteBanner
            && s.get_component::<BannerPatterns>().is_some_and(|layers| {
                layers.patterns.len() == 1
                    && layers.patterns[0].color == DyeColor::Red
                    && layers.patterns[0].pattern
                        == Holder::Reference(BannerPatternKind::SquareBottomLeft)
            })),
        "expected a white banner with a red square at the bottom left"
    );
    println!("[{}] wove a red square onto a white banner", bot.username());
    Ok(())
}
