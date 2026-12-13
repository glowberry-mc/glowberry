//! A survival inventory, including the components on the items we actually take.
use super::buckets::{select, wait_for, wait_for_spawn};
use azalea::{
    container::ContainerHandle,
    prelude::*,
    protocol::packets::game::s_edit_book::ServerboundEditBook,
    registry::{
        builtin::ItemKind,
        item::{
            ItemStack,
            components::{
                BannerPatterns, BaseColor, Damage, DyeColor, DyedColor, FireworkExplosion,
                FireworkExplosionShape, Fireworks, WrittenBookContent,
            },
        },
    },
};
use azalea_inventory::operations::{PickupClick, QuickMoveClick};
use eyre::{Result, ensure, eyre};

pub(super) async fn handle(bot: Client, event: Event) -> Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = run(&bot).await {
                eprintln!("[{}] special crafting failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("[{}] special crafting failed: {event:?}", bot.username());
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn craft(
    bot: &Client,
    menu: &ContainerHandle,
    ingredients: &[ItemKind],
    kind: ItemKind,
    count: i32,
) -> Result<ItemStack> {
    for (i, &item) in ingredients.iter().enumerate() {
        let target = i + 1;
        let mut source = None;
        wait_for(bot, &format!("Missing {item}"), || {
            let slots = bot.menu()?.slots();
            source = (9..45).find(|&slot| slots[slot].kind() == item);
            Ok(source.is_some())
        })
        .await?;
        let source = source.unwrap();
        let split = bot.menu()?.slots()[source].count() > 1;
        menu.click(PickupClick::Left {
            slot: Some(source as u16),
        });
        menu.click(PickupClick::Right {
            slot: Some(target as u16),
        });
        if split {
            menu.click(PickupClick::Left {
                slot: Some(source as u16),
            });
        }
        wait_for(bot, &format!("Failed to place {item}"), || {
            Ok(bot.menu()?.slots()[target].kind() == item)
        })
        .await?;
    }
    wait_for(bot, &format!("No result for {kind}"), || {
        let slots = bot.menu()?.slots();
        Ok(slots[0].kind() == kind && slots[0].count() == count)
    })
    .await?;
    menu.click(QuickMoveClick::Left { slot: 0 });
    bot.wait_ticks(4).await;
    wait_for(bot, &format!("Failed to take {kind}"), || {
        let slots = bot.menu()?.slots();
        Ok(!slots[0].is_present()
            && slots[9..45]
                .iter()
                .any(|s| s.kind() == kind && s.count() == count))
    })
    .await?;
    let slots = bot.menu()?.slots();
    for (slot, stack) in slots[1..5].iter().enumerate() {
        if kind == ItemKind::WrittenBook && slot == 0 {
            ensure!(
                stack.kind() == kind
                    && stack.count() == 1
                    && stack
                        .get_component::<WrittenBookContent>()
                        .is_some_and(|b| b.generation == 0 && b.title.raw == "Journal"),
                "original book missing or modified"
            );
        } else {
            ensure!(
                !stack.is_present(),
                "unexpected remainder for {kind} in cell {slot}"
            );
        }
    }
    println!("[{}] took {kind} x{count}", bot.username());
    Ok(slots[9..45]
        .iter()
        .find(|s| s.kind() == kind)
        .unwrap()
        .clone())
}

async fn run(bot: &Client) -> Result<()> {
    use ItemKind::*;
    wait_for_spawn(bot).await?;
    bot.write_command_packet("give @s writable_book");
    let slot = select(bot, "minecraft:writable_book").await?;
    bot.write_packet(ServerboundEditBook {
        slot: (slot - 36) as u32,
        pages: vec!["First page".into()],
        title: Some("Journal".into()),
    });
    select(bot, "minecraft:written_book").await?;
    for item in [
        "leather_boots[damage=5]",
        "red_dye",
        "blue_dye",
        "diamond",
        "paper",
        "gunpowder 2",
        "shield",
        r#"white_banner[banner_patterns=[{pattern:"minecraft:square_bottom_left",color:"red"}]]"#,
        "iron_pickaxe[damage=201]",
        "iron_pickaxe[damage=199]",
        "writable_book",
    ] {
        bot.write_command_packet(&format!("give @s {item}"));
    }
    let menu = bot
        .open_inventory()?
        .ok_or_else(|| eyre!("inventory did not open"))?;
    let boots = craft(bot, &menu, &[LeatherBoots, RedDye], LeatherBoots, 1).await?;
    ensure!(
        boots
            .get_component::<DyedColor>()
            .is_some_and(|c| c.rgb == 0xb02e26)
            && boots
                .get_component::<Damage>()
                .is_some_and(|d| d.amount == 5),
        "wrong leather colour or wear"
    );

    let star = craft(bot, &menu, &[Gunpowder, BlueDye, Diamond], FireworkStar, 1).await?;
    let effect = star
        .get_component::<FireworkExplosion>()
        .ok_or_else(|| eyre!("missing explosion"))?;
    ensure!(
        effect.has_trail
            && !effect.has_twinkle
            && effect.colors == [0x253192]
            && effect.shape == FireworkExplosionShape::SmallBall,
        "wrong star {effect:?}"
    );
    let rockets = craft(
        bot,
        &menu,
        &[Paper, Gunpowder, FireworkStar],
        FireworkRocket,
        3,
    )
    .await?;
    ensure!(
        rockets
            .get_component::<Fireworks>()
            .is_some_and(|r| r.flight_duration == 1
                && r.explosions.as_slice() == std::slice::from_ref(effect)),
        "rocket lost its star"
    );

    let shield = craft(bot, &menu, &[WhiteBanner, Shield], Shield, 1).await?;
    ensure!(
        shield
            .get_component::<BaseColor>()
            .is_some_and(|c| c.color == DyeColor::White)
            && shield
                .get_component::<BannerPatterns>()
                .is_some_and(|p| p.patterns.len() == 1 && p.patterns[0].color == DyeColor::Red),
        "wrong shield pattern"
    );
    let tool = craft(bot, &menu, &[IronPickaxe, IronPickaxe], IronPickaxe, 1).await?;
    ensure!(
        tool.get_component::<Damage>()
            .is_some_and(|d| d.amount == 138),
        "wrong repaired durability"
    );

    let copy = craft(bot, &menu, &[WrittenBook, WritableBook], WrittenBook, 1).await?;
    ensure!(
        copy.get_component::<WrittenBookContent>()
            .is_some_and(|b| b.generation == 1
                && b.title.raw == "Journal"
                && b.author == bot.username()
                && b.pages.len() == 1),
        "wrong book copy"
    );
    Ok(())
}
