use super::buckets::{select, wait_for};
use azalea::{
    BlockPos, Vec3,
    core::direction::Direction,
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket,
        s_interact::InteractionHand,
        s_use_item_on::{BlockHit, ServerboundUseItemOn},
    },
};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

static SONGS: AtomicU32 = AtomicU32::new(0);

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Packet(packet) if matches!(&*packet,ClientboundGamePacket::LevelEvent(event) if event.event_type==1010) =>
        {
            SONGS.fetch_add(1, Relaxed);
        }
        Event::Spawn => match check(&bot).await {
            Ok(()) => std::process::exit(0),
            Err(error) => {
                eprintln!("Shelf check failed: {error:#}");
                std::process::exit(1)
            }
        },
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("Shelf check failed: {event:?}");
            std::process::exit(1)
        }
        _ => {}
    }
    Ok(())
}

async fn check(bot: &Client) -> eyre::Result<()> {
    let world = bot.world()?;
    let prop = |x, key, value| {
        world
            .read()
            .get_block_state(BlockPos::new(x, -60, 42))
            .is_some_and(|s| s.to_trait().get_property(key) == Some(value))
    };
    bot.write_command_packet("tp @s 42.5 -60 39.5");
    wait_for(bot, "Plot did not load", || {
        Ok(bot.position()?.x == 42.5
            && world
                .read()
                .get_block_state(BlockPos::new(42, -60, 42))
                .is_some())
    })
    .await?;
    for block in [
        "40 -60 42 oak_shelf[facing=north]",
        "41 -60 42 chiseled_bookshelf[facing=north]",
        "42 -60 42 comparator[facing=west]",
        "44 -60 42 jukebox",
        "45 -60 42 comparator[facing=west]",
    ] {
        bot.write_command_packet(&format!("setblock {block}"));
    }
    let mut seq = 100;
    let mut click = |x, offset| {
        seq += 1;
        bot.write_packet(ServerboundUseItemOn {
            hand: InteractionHand::MainHand,
            seq,
            block_hit: BlockHit {
                block_pos: BlockPos::new(x, -60, 42),
                direction: Direction::North,
                location: Vec3::new(f64::from(x) + offset, -59.75, 42.),
                inside: false,
                world_border: false,
            },
        });
    };
    for (x, item) in [(40, "diamond"), (41, "book"), (44, "music_disc_13")] {
        bot.write_command_packet(&format!("give @s {item}"));
        let name = format!("minecraft:{item}");
        let slot = select(bot, &name).await?;
        click(x, 0.125);
        wait_for(bot, "Item was not inserted", || {
            Ok(bot.menu()?.slots()[slot].count() == 0)
        })
        .await?;
        if x == 41 {
            wait_for(bot, "Lower right book or comparator missing", || {
                Ok(prop(41, "slot_5_occupied", "true") && prop(42, "powered", "true"))
            })
            .await?;
        }
        if x == 44 {
            wait_for(bot, "Disc or comparator missing", || {
                Ok(prop(44, "has_record", "true")
                    && prop(45, "powered", "true")
                    && SONGS.load(Relaxed) == 1)
            })
            .await?;
            click(x, 0.5);
            wait_for(bot, "Disc did not eject", || {
                Ok(prop(44, "has_record", "false") && prop(45, "powered", "false"))
            })
            .await?;
        } else {
            click(x, 0.875);
            bot.wait_ticks(3).await;
            eyre::ensure!(
                bot.menu()?.slots()[slot].count() == 0,
                "Wrong slot returned an item"
            );
            click(x, 0.125);
            select(bot, &name).await?;
        }
    }
    bot.write_command_packet(r#"setblock 44 -59 42 hopper[facing=down]{Items:[{Slot:0b,id:"minecraft:music_disc_cat",count:1}]}"#);
    wait_for(bot, "Hopper did not start a second song", || {
        Ok(prop(44, "has_record", "true") && SONGS.load(Relaxed) == 2)
    })
    .await?;
    println!("Checked targeted shelves, comparators and two song starts");
    Ok(())
}
