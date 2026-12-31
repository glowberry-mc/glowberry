use super::buckets::{select, wait_for, wait_for_spawn};
use azalea::{
    BlockPos, Vec3,
    core::direction::Direction,
    entity::EntityDataValue,
    prelude::*,
    protocol::packets::game::ClientboundGamePacket as Packet,
    registry::{Holder, builtin::EntityKind, data::PaintingVariant},
};
use eyre::Result;
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub(super) struct Seen {
    painting: Option<(i32, String)>,
    north: bool,
    variant: Option<PaintingVariant>,
}
pub(super) type Wire = Arc<Mutex<Seen>>;

pub(super) async fn handle(bot: Client, event: Event, restart: bool, wire: Wire) -> Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = check(&bot, restart, &wire).await {
                eprintln!("[{}] decor failed: {error:#}", bot.username());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => {
            let mut seen = wire.lock().unwrap();
            match &*packet {
                Packet::AddEntity(add)
                    if add.entity_type == EntityKind::Painting
                        && add.position == Vec3::new(0., -59., 2.)
                        && add.data == 2 =>
                {
                    seen.painting = Some((add.id.0, add.uuid.to_string()));
                }
                Packet::SetEntityData(data)
                    if seen
                        .painting
                        .as_ref()
                        .is_some_and(|(id, _)| *id == data.id.0) =>
                {
                    for item in &data.packed_items.0 {
                        if item.index == 8 {
                            seen.north =
                                matches!(item.value, EntityDataValue::Direction(Direction::North));
                        }
                        if item.index == 9
                            && let EntityDataValue::PaintingVariant(value) = &item.value
                            && let Holder::Reference(variant) = &value.variant
                        {
                            seen.variant = Some(variant.clone());
                        }
                    }
                }
                _ => {}
            }
        }
        Event::Disconnect(_) | Event::ConnectionFailed(_) => eyre::bail!("disconnected: {event:?}"),
        _ => {}
    }
    Ok(())
}

async fn check(bot: &Client, restart: bool, wire: &Wire) -> Result<()> {
    wait_for_spawn(bot).await?;
    if !restart {
        bot.write_command_packet("tp @s 0.5 -60 0.5");
        wait_for(bot, "West end of the wall did not load", || {
            Ok(super::end::block(bot, BlockPos::new(-2, -60, 3))?.is_some())
        })
        .await?;
        bot.write_command_packet("fill -2 -60 3 1 -57 3 stone");
        bot.write_command_packet("give @s painting");
        let slot = select(bot, "minecraft:painting").await?;
        super::farm::click(bot, BlockPos::new(0, -59, 3), Direction::North, 1);
        wait_for(bot, "painting was not consumed", || {
            Ok(bot.menu()?.slots()[slot].is_empty())
        })
        .await?;
    }
    wait_for(bot, "missing painting metadata", || {
        let seen = wire.lock().unwrap();
        Ok(seen.north && seen.variant.is_some())
    })
    .await?;
    let seen = wire.lock().unwrap();
    println!(
        "Painting {} {:?}",
        seen.painting.as_ref().unwrap().1,
        seen.variant.as_ref().unwrap()
    );
    Ok(())
}
