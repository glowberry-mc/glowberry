//! A client that answers what the server asks on the way in, then follows a
//! transfer back to the same server. It speaks the protocol directly, as
//! Azalea's own client neither declines a pack nor follows a transfer.

use azalea::{
    app::AppExit,
    protocol::{
        connect::Connection,
        packets::{
            ClientIntention, PROTOCOL_VERSION,
            config::{
                ClientboundConfigPacket, ServerboundAcceptCodeOfConduct,
                ServerboundFinishConfiguration, ServerboundResourcePack,
                ServerboundSelectKnownPacks, s_resource_pack::Action,
            },
            game::{
                ClientboundGamePacket, ServerboundChatCommand, ServerboundGamePacket,
                c_transfer::ClientboundTransfer,
            },
            handshake::ServerboundIntention,
            login::{ClientboundLoginPacket, ServerboundHello, ServerboundLoginAcknowledged},
        },
    },
    registry::registry_holder::RegistryHolder,
};
use eyre::{Result, bail, ensure};

/// A connection in play, with the registries its packets refer to.
pub(super) struct Play {
    pub conn: Connection<ClientboundGamePacket, ServerboundGamePacket>,
    registries: RegistryHolder,
}

// What run-e2e.sh writes to server.properties and codeofconduct/.
const PACK: &str = "http://127.0.0.1:9/pack.zip";
const LINK: &str = "https://example.com/bugs";
const CONDUCT: &str = "Be kind\nto others";

pub async fn run(name: &str, address: &str) -> AppExit {
    let visits = tokio::time::timeout(std::time::Duration::from_secs(120), visits(name, address));
    match visits.await {
        Ok(Ok(())) => {
            println!("Client configuration passed");
            AppExit::Success
        }
        Ok(Err(error)) => {
            eprintln!("Client configuration failed: {error:?}");
            AppExit::error()
        }
        Err(_) => {
            eprintln!("Client configuration timed out");
            AppExit::error()
        }
    }
}

/// What the server set up by run-e2e.sh asks of a client.
const ASKS: &[&str] = &["links", "conduct", "pack"];

async fn visits(name: &str, address: &str) -> Result<()> {
    let refused = join(
        name,
        address,
        ClientIntention::Login,
        Action::Declined,
        ASKS,
    )
    .await?;
    let Err(reason) = refused else {
        bail!("joined without the required pack");
    };
    ensure!(
        reason.contains("requiredTexturePrompt") || reason.contains("resource pack"),
        "unexpected reason: {reason}"
    );
    println!("Refused without the pack: {reason}");

    let accept = Action::SuccessfullyLoaded;
    let mut play = join(name, address, ClientIntention::Login, accept, ASKS)
        .await?
        .map_err(|reason| eyre::eyre!("refused with the pack: {reason}"))?;
    if std::env::var_os("GLOWBERRY_CLIENT_PLUGIN").is_some() {
        play = switch(play).await?;
    }
    let (host, port) = address.rsplit_once(':').unwrap();
    let command = format!("transfer {host} {port}");
    play.conn
        .write(Default::default(), ServerboundChatCommand { command })
        .await?;
    let ClientboundTransfer { host, port, .. } = until_transfer(&mut play).await?;
    println!("Sent to {host}:{port}");
    drop(play);

    let address = format!("{host}:{port}");
    join(name, &address, ClientIntention::Transfer, accept, ASKS)
        .await?
        .map_err(|reason| eyre::eyre!("refused after the transfer: {reason}"))?;
    println!("Joined again after the transfer");
    Ok(())
}

/// Logs in and answers up to play. The inner error is the server's reason for
/// turning the client away.
pub(super) async fn join(
    name: &str,
    address: &str,
    intention: ClientIntention,
    pack: Action,
    asks: &[&str],
) -> Result<Result<Play, String>> {
    let address = address.parse()?;
    let mut conn = Connection::new(&address).await?;
    let hello = ServerboundIntention {
        protocol_version: PROTOCOL_VERSION,
        hostname: address.ip().to_string(),
        port: address.port(),
        intention,
    };
    conn.write(Default::default(), hello).await?;
    let mut conn = conn.login();
    let hello = ServerboundHello {
        name: name.to_owned(),
        profile_id: Default::default(),
    };
    conn.write(Default::default(), hello).await?;
    let mut compression = None;
    loop {
        match conn.read(Default::default()).await? {
            ClientboundLoginPacket::SetupCompression(p) => {
                compression = Some(p.compression_threshold);
            }
            ClientboundLoginPacket::LoginFinished(_) => break,
            ClientboundLoginPacket::LoginDisconnect(p) => return Ok(Err(p.reason.to_string())),
            _ => {}
        }
    }
    conn.write(Default::default(), ServerboundLoginAcknowledged)
        .await?;
    // The acknowledgement is the last packet without it.
    if let Some(threshold) = compression {
        conn.set_compression_threshold(threshold);
    }

    let mut conn = conn.config();
    let mut asked = Vec::new();
    let mut registries = RegistryHolder::default();
    loop {
        match conn.read(Default::default()).await? {
            ClientboundConfigPacket::ServerLinks(p) => {
                ensure!(format!("{:?}", p.links).contains(LINK), "links: {p:?}");
                asked.push("links");
            }
            ClientboundConfigPacket::SelectKnownPacks(_) => {
                let known_packs = Vec::new();
                conn.write(
                    Default::default(),
                    ServerboundSelectKnownPacks { known_packs },
                )
                .await?;
            }
            ClientboundConfigPacket::RegistryData(p) => {
                let entries = p.entries.into_iter();
                let entries = entries.map(|(id, tag)| (id, tag.map(Into::into)));
                registries.append(p.registry_id, entries.collect());
            }
            ClientboundConfigPacket::CodeOfConduct(p) => {
                ensure!(p.code_of_conduct == CONDUCT, "conduct: {p:?}");
                asked.push("conduct");
                conn.write(Default::default(), ServerboundAcceptCodeOfConduct)
                    .await?;
            }
            ClientboundConfigPacket::ResourcePackPush(p) => {
                ensure!(p.url == PACK && p.required, "pack: {p:?}");
                asked.push("pack");
                for action in [Action::Accepted, pack] {
                    if action == Action::Accepted && pack == Action::Declined {
                        continue;
                    }
                    let answer = ServerboundResourcePack { id: p.id, action };
                    conn.write(Default::default(), answer).await?;
                }
            }
            ClientboundConfigPacket::Disconnect(p) => return Ok(Err(p.reason.to_string())),
            ClientboundConfigPacket::FinishConfiguration(_) => {
                ensure!(asked == asks, "asked {asked:?}");
                conn.write(Default::default(), ServerboundFinishConfiguration)
                    .await?;
                break;
            }
            _ => {}
        }
    }
    let mut play = Play {
        conn: conn.game(),
        registries,
    };
    loop {
        match play.next().await? {
            ClientboundGamePacket::Login(_) => return Ok(Ok(play)),
            ClientboundGamePacket::Disconnect(p) => return Ok(Err(p.reason.to_string())),
            _ => {}
        }
    }
}

async fn until_transfer(play: &mut Play) -> Result<ClientboundTransfer> {
    loop {
        match play.next().await? {
            ClientboundGamePacket::Transfer(p) => return Ok(p),
            ClientboundGamePacket::Disconnect(p) => bail!("disconnected: {}", p.reason),
            _ => {}
        }
    }
}

impl Play {
    pub async fn next(&mut self) -> Result<ClientboundGamePacket> {
        Ok(self.conn.read((&self.registries).into()).await?)
    }
}

async fn switch(mut play: Play) -> Result<Play> {
    use azalea::protocol::packets::{config, game};
    play.conn
        .write(
            Default::default(),
            ServerboundChatCommand {
                command: "clientconfig".into(),
            },
        )
        .await?;
    let mut cleared = false;
    let mut cookie = None;
    let mut pack = None;
    loop {
        match play.next().await? {
            ClientboundGamePacket::ResourcePackPop(p) => cleared = p.id.is_none(),
            ClientboundGamePacket::ResourcePackPush(p) => {
                ensure!(
                    cleared && p.url == "https://example.org/a" && p.required && p.prompt.is_some()
                );
                pack = Some(p.id);
                play.conn
                    .write(
                        Default::default(),
                        game::ServerboundResourcePack {
                            id: p.id,
                            action: game::s_resource_pack::Action::SuccessfullyLoaded,
                        },
                    )
                    .await?;
            }
            ClientboundGamePacket::StoreCookie(p) => cookie = Some(p),
            ClientboundGamePacket::CookieRequest(p) => {
                let saved = cookie
                    .take()
                    .ok_or_else(|| eyre::eyre!("cookie was not stored"))?;
                ensure!(saved.key == p.key && saved.payload == [0, 255]);
                play.conn
                    .write(
                        Default::default(),
                        game::ServerboundCookieResponse {
                            key: p.key,
                            payload: Some(saved.payload),
                        },
                    )
                    .await?;
            }
            ClientboundGamePacket::StartConfiguration(_) => break,
            ClientboundGamePacket::Disconnect(p) => bail!("disconnected: {}", p.reason),
            _ => {}
        }
    }
    play.conn
        .write(
            Default::default(),
            game::ServerboundConfigurationAcknowledged,
        )
        .await?;
    let mut conn = play.conn.config();
    let mut registries = RegistryHolder::default();
    let mut removed = false;
    let mut details = false;
    loop {
        match conn.read(Default::default()).await? {
            ClientboundConfigPacket::SelectKnownPacks(_) => {
                conn.write(
                    Default::default(),
                    ServerboundSelectKnownPacks {
                        known_packs: Vec::new(),
                    },
                )
                .await?
            }
            ClientboundConfigPacket::RegistryData(p) => {
                let entries = p
                    .entries
                    .into_iter()
                    .map(|(id, tag)| (id, tag.map(Into::into)));
                registries.append(p.registry_id, entries.collect());
            }
            ClientboundConfigPacket::ResourcePackPop(p) => removed = pack.is_some() && p.id == pack,
            ClientboundConfigPacket::CustomReportDetails(p) => {
                details = p.details.get("Build").is_some_and(|s| s == "42")
            }
            ClientboundConfigPacket::CookieRequest(p) => {
                conn.write(
                    Default::default(),
                    config::ServerboundCookieResponse {
                        key: p.key,
                        payload: None,
                    },
                )
                .await?;
            }
            ClientboundConfigPacket::FinishConfiguration(_) => {
                ensure!(removed && details);
                conn.write(Default::default(), ServerboundFinishConfiguration)
                    .await?;
                break;
            }
            ClientboundConfigPacket::Disconnect(p) => bail!("disconnected: {}", p.reason),
            _ => {}
        }
    }
    let mut play = Play {
        conn: conn.game(),
        registries,
    };
    let mut joined = false;
    loop {
        match play.next().await? {
            ClientboundGamePacket::Login(_) => joined = true,
            ClientboundGamePacket::CustomReportDetails(p) => {
                ensure!(joined && p.details.get("Result").is_some_and(|s| s == "returned"));
                return Ok(play);
            }
            ClientboundGamePacket::Disconnect(p) => bail!("disconnected: {}", p.reason),
            _ => {}
        }
    }
}
