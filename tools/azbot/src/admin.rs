use super::buckets::{wait_for, wait_for_spawn};
use azalea::{FormattedText, prelude::*, protocol::packets::game::ClientboundGamePacket as Packet};
use eyre::Result;
use std::{io::Write, sync::Mutex};

#[derive(Default)]
struct Seen {
    trees: Vec<(bool, bool)>,
    feedback: Vec<String>,
}
static SEEN: Mutex<Seen> = Mutex::new(Seen {
    trees: vec![],
    feedback: vec![],
});

async fn expect(bot: &Client, key: &str) -> Result<()> {
    wait_for(bot, key, || {
        Ok(SEEN.lock().unwrap().feedback.iter().any(|k| k == key))
    })
    .await
}

async fn run(bot: &Client, observer: bool) -> Result<()> {
    wait_for_spawn(bot).await?;
    if observer {
        println!("Ready for admin");
        bot.wait_ticks(1200).await;
        eyre::bail!("Missing whitelist disconnect");
    }
    let mut console = std::fs::OpenOptions::new().write(true).open("console")?;
    writeln!(console, "op observer")?;
    expect(bot, "chat.type.admin").await?;
    bot.write_command_packet("deop observer");
    expect(bot, "commands.deop.success").await?;
    bot.write_command_packet("ban absent testing");
    expect(bot, "commands.ban.success").await?;
    bot.write_command_packet("pardon absent");
    expect(bot, "commands.pardon.success").await?;
    bot.write_command_packet("whitelist on");
    expect(bot, "commands.whitelist.enabled").await?;
    Ok(())
}

pub(super) async fn handle(bot: Client, event: Event, observer: bool) -> Result<()> {
    match event {
        Event::Init => {
            if let Err(e) = run(&bot, observer).await {
                eprintln!(
                    "Admin failed {e:#}, feedback {:?}",
                    SEEN.lock().unwrap().feedback
                );
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Packet(packet) => match &*packet {
            Packet::Commands(p) => {
                let has = |id: &str| p.entries.iter().any(|e| e.id() == Some(id));
                SEEN.lock()
                    .unwrap()
                    .trees
                    .push((has("fetchprofile"), has("ban")));
            }
            Packet::SystemChat(p) => {
                if let FormattedText::Translatable(t) = &p.content {
                    SEEN.lock().unwrap().feedback.push(t.key.clone());
                }
            }
            _ => {}
        },
        Event::Disconnect(Some(FormattedText::Translatable(reason)))
            if observer && reason.key == "multiplayer.disconnect.not_whitelisted" =>
        {
            let seen = SEEN.lock().unwrap();
            if seen.trees != [(false, false), (true, false), (false, false)] {
                eprintln!("Unexpected command trees {:?}", seen.trees);
                std::process::exit(1);
            }
            println!("Permission changes and whitelist disconnect verified");
            std::process::exit(0);
        }
        Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("{event:?}");
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}
