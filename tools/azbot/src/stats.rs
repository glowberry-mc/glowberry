use super::recipe::wait_for;
use azalea::{
    BlockPos, FormattedText,
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket,
        c_award_stats::Stat,
        s_client_command::{Action, ServerboundClientCommand},
    },
    registry::builtin::{BlockKind, ItemKind},
};
use std::sync::Mutex;

struct Results {
    counts: Option<(i32, i32)>,
    xp: Option<(u32, u32, f32)>,
    query: Option<(String, String)>,
}

static RESULTS: Mutex<Results> = Mutex::new(Results {
    counts: None,
    xp: None,
    query: None,
});

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Spawn => {
            if let Err(error) = run(&bot).await {
                eprintln!("Statistics test failed: {error:#}");
                std::process::exit(1);
            }
            println!("Checked mining, pickup and experience");
            std::process::exit(0);
        }
        Event::Packet(packet) => {
            let mut results = RESULTS.lock().unwrap();
            match &*packet {
                ClientboundGamePacket::AwardStats(packet) => {
                    let count = |stat| packet.stats.get(&stat).copied().unwrap_or(0);
                    results.counts = Some((
                        count(Stat::Mined(BlockKind::GrassBlock)),
                        count(Stat::PickedUp(ItemKind::Dirt)),
                    ));
                }
                ClientboundGamePacket::SetExperience(packet) => {
                    results.xp = Some((
                        packet.experience_level,
                        packet.total_experience,
                        packet.experience_progress,
                    ));
                }
                ClientboundGamePacket::SystemChat(chat) => {
                    if let FormattedText::Translatable(text) = &chat.content
                        && let Some(unit) = text.key.strip_prefix("commands.experience.query.")
                        && let [_, value] = &text.args[..]
                    {
                        results.query = Some((unit.to_owned(), value.to_string()));
                    }
                }
                _ => {}
            }
        }
        Event::Disconnect(_) | Event::Death(_) | Event::ConnectionFailed(_) => {
            eprintln!("Statistics test interrupted: {event:?}");
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn run(bot: &Client) -> eyre::Result<()> {
    let feet = bot.position()?;
    let below = BlockPos::new(
        feet.x.floor() as i32,
        feet.y.floor() as i32 - 1,
        feet.z.floor() as i32,
    );
    bot.look_at(below.center());
    bot.wait_ticks(40).await;
    bot.mine(below).await;
    wait_for(bot, "missing dirt", || {
        Ok(bot.menu()?.slots()[9..45]
            .iter()
            .any(|s| s.kind() == ItemKind::Dirt))
    })
    .await?;
    bot.write_packet(ServerboundClientCommand {
        action: Action::RequestStats,
    });
    wait_for(bot, "missing statistics packet", || {
        Ok(RESULTS.lock().unwrap().counts.is_some())
    })
    .await?;
    eyre::ensure!(
        RESULTS.lock().unwrap().counts == Some((1, 1)),
        "wrong mined or picked up count"
    );
    for (command, level) in [("xp add @s 10", 1), ("experience set @s 15 levels", 15)] {
        bot.write_command_packet(command);
        wait_for(bot, command, || {
            Ok(RESULTS
                .lock()
                .unwrap()
                .xp
                .is_some_and(|(l, t, p)| l == level && t == 10 && (p - 1.0 / 3.0).abs() < 0.00001))
        })
        .await?;
    }
    for (unit, expected) in [("levels", "15"), ("points", "12")] {
        let command = format!("xp query @s {unit}");
        bot.write_command_packet(&command);
        wait_for(bot, &command, || {
            Ok(RESULTS
                .lock()
                .unwrap()
                .query
                .as_ref()
                .is_some_and(|(kind, value)| kind == unit && value == expected))
        })
        .await?;
    }
    Ok(())
}
