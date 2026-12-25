//! An operator on a server that hides its players from the status, pauses
//! once it is empty and disconnects whoever does nothing. Azalea's own client
//! keeps itself busy, so this one speaks the protocol directly.

use azalea::{
    app::AppExit,
    ping::ping_server,
    protocol::packets::{
        ClientIntention,
        config::s_resource_pack::Action,
        game::{ClientboundGamePacket, ServerboundChatCommand, ServerboundKeepAlive},
    },
};
use eyre::{ContextCompat, Result, bail, ensure};
use std::time::{Duration, Instant};

use super::client_config::{Play, join};

/// Far longer than run-e2e.sh has the server wait before it pauses.
const AWAY: Duration = Duration::from_secs(6);

pub async fn run(name: &str, address: &str) -> AppExit {
    let visits = tokio::time::timeout(Duration::from_secs(150), visits(name, address));
    match visits.await {
        Ok(Ok(())) => {
            println!("Hidden players, a pause and an idle kick verified");
            AppExit::Success
        }
        Ok(Err(error)) => {
            eprintln!("Server settings failed: {error:?}");
            AppExit::error()
        }
        Err(_) => {
            eprintln!("Server settings timed out");
            AppExit::error()
        }
    }
}

async fn visits(name: &str, address: &str) -> Result<()> {
    let mut play = enter(name, address).await?;
    // The first ping can come before the status counts the player in.
    let players = loop {
        let players = ping_server(address).await?.players;
        let players = players.wrap_err("no player counts")?;
        if players.online > 0 {
            break players;
        }
    };
    ensure!(players.sample.is_empty(), "not hidden: {players:?}");

    let before = game_time(&mut play).await?;
    drop(play);
    tokio::time::sleep(AWAY).await;
    let players = ping_server(address).await?.players;
    ensure!(players.is_some_and(|players| players.online == 0));
    let mut play = enter(name, address).await?;
    let ran = game_time(&mut play).await? - before;
    println!("The world ran {ran} ticks over {AWAY:?} without a player");
    ensure!(ran < AWAY.as_secs() * 20 * 2 / 3, "it never paused");

    command(&mut play, "setidletimeout 1").await?;
    let since = Instant::now();
    loop {
        match play.next().await? {
            ClientboundGamePacket::Disconnect(p) => {
                let reason = format!("{:?}", p.reason);
                ensure!(reason.contains("idling"), "disconnected: {reason}");
                break;
            }
            packet => answer(&mut play, &packet).await?,
        }
    }
    let waited = since.elapsed();
    ensure!(
        (59..70).contains(&waited.as_secs()),
        "disconnected after {waited:?}"
    );
    Ok(())
}

async fn enter(name: &str, address: &str) -> Result<Play> {
    let joined = join(name, address, ClientIntention::Login, Action::Declined, &[]);
    joined
        .await?
        .map_err(|reason| eyre::eyre!("refused: {reason}"))
}

async fn command(play: &mut Play, command: &str) -> Result<()> {
    let command = command.to_owned();
    let command = ServerboundChatCommand { command };
    Ok(play.conn.write(Default::default(), command).await?)
}

/// Nothing but what keeps the connection open.
async fn answer(play: &mut Play, packet: &ClientboundGamePacket) -> Result<()> {
    if let ClientboundGamePacket::KeepAlive(p) = packet {
        let reply = ServerboundKeepAlive { id: p.id };
        play.conn.write(Default::default(), reply).await?;
    }
    Ok(())
}

async fn game_time(play: &mut Play) -> Result<u64> {
    command(play, "time query gametime").await?;
    loop {
        match play.next().await? {
            ClientboundGamePacket::SystemChat(p) => {
                let text = p.content.to_string();
                let digits = text.chars().filter(char::is_ascii_digit);
                if let Ok(time) = digits.collect::<String>().parse() {
                    return Ok(time);
                }
            }
            ClientboundGamePacket::Disconnect(p) => bail!("disconnected: {}", p.reason),
            packet => answer(play, &packet).await?,
        }
    }
}
