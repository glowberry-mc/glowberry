//! Each side waits for a message from the other before changing settings.
use super::buckets::{wait_for, wait_for_spawn};
use azalea::{
    FormattedText,
    prelude::*,
    protocol::{
        common::client_information::{ChatVisibility, ClientInformation},
        packets::game::{
            ClientboundGamePacket as Packet, s_client_information::ServerboundClientInformation,
        },
    },
};
use eyre::Result;
use std::sync::Mutex;

static RECEIVED: Mutex<Vec<String>> = Mutex::new(Vec::new());

async fn expect(bot: &Client, text: &str) -> Result<()> {
    wait_for(bot, text, || {
        Ok(RECEIVED.lock().unwrap().iter().any(|s| s == text))
    })
    .await
}

async fn run(bot: &Client, observer: bool) -> Result<()> {
    wait_for_spawn(bot).await?;
    if observer {
        println!("Ready for chat");
        for msg in ["hello", "private", "waves", "announcement"] {
            expect(bot, msg).await?;
        }
        bot.write_packet(ServerboundClientInformation {
            client_information: ClientInformation {
                chat_visibility: ChatVisibility::System,
                ..Default::default()
            },
        });
        bot.write_chat_packet("reply");
        bot.wait_ticks(16).await;
        for _ in 0..6 {
            bot.write_chat_packet("burst");
        }
        bot.wait_ticks(60).await;
        eyre::bail!("No spam disconnect");
    }
    bot.write_chat_packet("hello");
    bot.write_command_packet("msg observer private");
    bot.write_command_packet("me waves");
    bot.write_command_packet("say announcement");
    expect(bot, "reply").await?;
    bot.write_command_packet("msg observer suppressed");
    bot.write_chat_packet("suppressed");
    expect(bot, "burst").await?;
    bot.wait_ticks(5).await;
    Ok(())
}

pub(super) async fn handle(bot: Client, event: Event, observer: bool) -> Result<()> {
    match event {
        Event::Init => {
            if let Err(e) = run(&bot, observer).await {
                eprintln!(
                    "Chat failed: {e:#}, received {:?}",
                    RECEIVED.lock().unwrap()
                );
                std::process::exit(1)
            }
            std::process::exit(0)
        }
        Event::Packet(packet) => match &*packet {
            Packet::PlayerChat(p) => {
                if p.signature.is_some() || (observer && p.body.content == "suppressed") {
                    eprintln!("Unexpected packet {p:?}");
                    std::process::exit(1)
                }
                RECEIVED.lock().unwrap().push(p.body.content.clone());
            }
            _ => {}
        },
        Event::Disconnect(Some(FormattedText::Translatable(reason)))
            if observer && reason.key == "disconnect.spam" =>
        {
            println!("Chat spam disconnect");
            std::process::exit(0)
        }
        Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("{event:?}");
            std::process::exit(1)
        }
        _ => {}
    }
    Ok(())
}
