//! Check what a survival client actually receives, including the patches
//! sent after walking and the global position used by recovery compasses.
use super::{
    buckets::{select, wait_for, wait_for_spawn},
    workstations::{insert, open, shift},
};
use azalea::{
    BlockPos, Vec3, WalkDirection,
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket as Packet,
        c_map_item_data::DecorationType,
        s_interact::{InteractionHand, ServerboundInteract},
        s_use_item::ServerboundUseItem,
    },
    registry::{
        builtin::{EntityKind, ItemKind},
        item::components::{LodestoneTracker, MapId},
    },
};
use eyre::{Result, ensure, eyre};
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub(super) struct Seen {
    pixels: bool,
    partial: bool,
    player: bool,
    frame: Option<i32>,
    framed: bool,
    displayed: bool,
    locked: Option<u32>,
    zoomed: Option<u32>,
    death: Option<(String, BlockPos)>,
}
pub(super) type Wire = Arc<Mutex<Seen>>;

pub(super) async fn handle(bot: Client, event: Event, wire: Wire) -> Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = check(&bot, &wire).await {
                eprintln!("[{}] maps failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => {
            let mut seen = wire.lock().unwrap();
            match &*packet {
                Packet::MapItemData(map) => {
                    if map.scale == 1 {
                        if map.locked {
                            seen.locked = Some(map.map_id)
                        } else {
                            seen.zoomed = Some(map.map_id)
                        }
                    }
                    if let Some(patch) = &map.color_patch.0 {
                        seen.pixels |= patch.map_colors.iter().any(|&c| c != 0);
                        seen.partial |= patch.width < 128 || patch.height < 128;
                    }
                    for icon in map.decorations.iter().flatten() {
                        seen.player |= icon.decoration_type == DecorationType::Player;
                        seen.framed |= map.locked && icon.decoration_type == DecorationType::Frame;
                    }
                }
                Packet::AddEntity(add) if add.entity_type == EntityKind::ItemFrame => {
                    seen.frame = Some(add.id.0)
                }
                Packet::SetEntityData(data) if seen.frame == Some(data.id.0) => {
                    let locked = seen.locked;
                    seen.displayed |= data.packed_items.0.iter().any(|item| {
                        let azalea::entity::EntityDataValue::ItemStack(stack) = &item.value else {
                            return false;
                        };
                        item.index == 9
                            && stack
                                .get_component::<MapId>()
                                .is_some_and(|map| Some(map.id as u32) == locked)
                    });
                }
                Packet::Respawn(packet) => {
                    seen.death = packet
                        .common
                        .last_death_location
                        .as_ref()
                        .map(|p| (p.dimension.to_string(), p.pos))
                }
                _ => {}
            }
        }
        Event::Disconnect(_) | Event::ConnectionFailed(_) => eyre::bail!("disconnected: {event:?}"),
        _ => {}
    }
    Ok(())
}

async fn check(bot: &Client, wire: &Wire) -> Result<()> {
    use ItemKind::*;
    wait_for_spawn(bot).await?;
    bot.write_command_packet("gamerule immediate_respawn true");
    for item in [
        "map",
        "paper",
        "glass_pane",
        "item_frame",
        "compass",
        "recovery_compass",
    ] {
        bot.write_command_packet(&format!("give @s {item}"));
    }
    select(bot, "minecraft:map").await?;
    bot.write_packet(ServerboundUseItem {
        hand: InteractionHand::MainHand,
        y_rot: 0.,
        x_rot: 0.,
        seq: 1,
    });
    wait_for(bot, "no terrain or player arrow", || {
        let seen = wire.lock().unwrap();
        Ok(seen.pixels && seen.player)
    })
    .await?;
    let start = bot.position()?;
    bot.walk(WalkDirection::Forward);
    bot.wait_ticks(24).await;
    bot.walk(WalkDirection::None);
    ensure!((bot.position()? - start).length() > 1., "did not walk");
    wire.lock().unwrap().partial = false;
    bot.write_command_packet("setblock 3 -60 3 diamond_block");
    wait_for(bot, "no partial map update", || {
        Ok(wire.lock().unwrap().partial)
    })
    .await?;
    bot.write_command_packet("tp @s 0.5 -60 0.5");
    bot.wait_ticks(8).await;
    for ingredient in [Paper, GlassPane] {
        let table = open(bot, "cartography_table").await?;
        insert(bot, &table, &[FilledMap, ingredient]).await?;
        let slots = shift(bot, &table, 2).await?;
        ensure!(
            slots[0].is_empty() && slots[1].is_empty(),
            "ingredients not spent"
        );
        let id = slots
            .iter()
            .skip(3)
            .find_map(|s| s.get_component::<MapId>())
            .ok_or_else(|| eyre!("missing table output"))?
            .id as u32;
        drop(table);
        bot.wait_ticks(5).await;
        wait_for(bot, "wrong scale, id or lock", || {
            let seen = wire.lock().unwrap();
            Ok(if ingredient == Paper {
                seen.zoomed == Some(id)
            } else {
                seen.locked == Some(id) && seen.zoomed != seen.locked
            })
        })
        .await?;
    }
    bot.write_command_packet("setblock 1 -60 1 lodestone");
    bot.write_command_packet("setblock 0 -60 2 stone");
    bot.wait_ticks(6).await;
    select(bot, "minecraft:item_frame").await?;
    super::sleep::click(bot, BlockPos::new(0, -60, 2), 2);
    wait_for(bot, "no frame", || Ok(wire.lock().unwrap().frame.is_some())).await?;
    select(bot, "minecraft:filled_map").await?;
    let id = wire.lock().unwrap().frame.unwrap();
    bot.write_packet(ServerboundInteract {
        entity_id: id.into(),
        hand: InteractionHand::MainHand,
        location: Vec3::new(0., 0., 0.).into(),
        using_secondary_action: false,
    });
    wait_for(bot, "no frame decoration", || {
        let seen = wire.lock().unwrap();
        Ok(seen.framed && seen.displayed)
    })
    .await?;
    let slot = select(bot, "minecraft:compass").await?;
    let pos = BlockPos::new(1, -60, 1);
    super::sleep::click(bot, pos, 3);
    wait_for(bot, "missing lodestone target", || {
        Ok(bot.menu()?.slots()[slot]
            .get_component::<LodestoneTracker>()
            .is_some_and(|c| {
                c.tracked
                    && c.target.as_ref().is_some_and(|p| {
                        p.pos == pos && p.dimension.to_string() == "minecraft:overworld"
                    })
            }))
    })
    .await?;
    bot.write_command_packet("setblock 1 -60 1 air");
    wait_for(bot, "lodestone target survived removal", || {
        Ok(bot.menu()?.slots()[slot]
            .get_component::<LodestoneTracker>()
            .is_some_and(|c| c.tracked && c.target.is_none()))
    })
    .await?;
    select(bot, "minecraft:recovery_compass").await?;
    bot.write_command_packet("kill @s");
    wait_for(bot, "wrong recovery target", || {
        Ok(wire
            .lock()
            .unwrap()
            .death
            .as_ref()
            .is_some_and(|(dim, pos)| {
                dim == "minecraft:overworld" && *pos == BlockPos::new(0, -60, 0)
            }))
    })
    .await?;
    println!(
        "[{}] explored, zoomed, locked and framed a map and checked both compass targets",
        bot.username()
    );
    Ok(())
}
