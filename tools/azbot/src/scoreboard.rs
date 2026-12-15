//! One viewer belongs to the bossbar, both see the same sidebar and team.
use super::buckets::{wait_for, wait_for_spawn};
use azalea::{
    core::entity_id::MinecraftEntityId,
    ecs::query::With,
    entity::metadata::Player,
    prelude::*,
    protocol::packets::game::{
        ClientboundGamePacket as Packet, c_boss_event::Operation,
        c_set_display_objective::DisplaySlot, c_set_player_team::Method,
        s_attack::ServerboundAttack,
    },
    registry::builtin::EntityKind,
};
use std::sync::Mutex;
#[derive(Clone, Copy)]
pub(super) enum Role {
    Player,
    Observer,
    Restart,
}
#[derive(Default, Debug)]
struct Seen {
    team: bool,
    sidebar: bool,
    score: bool,
    incremented: bool,
    progress: bool,
    bar: bool,
    removed: bool,
    chat: bool,
    hurt: bool,

    pig: i32,
}
static SEEN: Mutex<Seen> = Mutex::new(Seen {
    team: false,
    sidebar: false,
    score: false,
    incremented: false,
    progress: false,
    bar: false,
    removed: false,
    chat: false,
    hurt: false,

    pig: 0,
});
async fn expect(bot: &Client, label: &str, ready: impl Fn(&Seen) -> bool) -> eyre::Result<()> {
    wait_for(bot, label, || Ok(ready(&SEEN.lock().unwrap()))).await
}
async fn run(bot: &Client, role: Role) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    match role {
        Role::Observer => {
            println!("Ready for scoreboard");
            expect(bot, "team message", |s| s.chat).await?;
            for _ in 0..200 {
                if SEEN.lock().unwrap().score {
                    break;
                }
                bot.wait_ticks(2).await;
            }
            let s = SEEN.lock().unwrap();
            eyre::ensure!(
                s.score && s.team && s.sidebar && !s.hurt && !s.bar,
                "unexpected viewer state {s:?}"
            );
        }
        Role::Restart => {
            // A mutation checks that the restored state is still live. Azalea can
            // install its packet listener after the first game packet batch.
            for command in [
                "scoreboard players add alice kills 1",
                "team modify red prefix '[Red]'",
                "tm scoreboard",
                "bossbar set probe value 25",
            ] {
                bot.write_command_packet(command);
            }
            expect(bot, "restored sidebar, team and bossbar", |s| {
                s.team && s.incremented && s.chat && s.progress
            })
            .await?;
            bot.write_command_packet("bossbar remove probe");
            expect(bot, "bossbar removal", |s| s.removed).await?;
            println!("Sidebar, team and bossbar survived restart");
        }
        Role::Player => {
            for command in [
                "gamerule spawn_mobs false",
                "tp @s 8.5 -60 4.5 0 0",
                "tp observer 8.5 -60 6.5 180 0",
                "team add red",
                "team join red @a",
                "team modify red friendlyFire false",
                "scoreboard objectives add kills totalKillCount",
                "scoreboard objectives setdisplay sidebar kills",
                "bossbar add probe 'Probe'",
                "bossbar set probe players alice",
                "teammsg scoreboard",
            ] {
                bot.write_command_packet(command);
            }
            expect(bot, "initial packets", |s| {
                s.team && s.sidebar && s.bar && s.chat
            })
            .await?;
            let own = bot.minecraft_id()?;
            let mut observer = None;
            wait_for(bot, "observer", || {
                let mut ecs = bot.ecs.write();
                observer = ecs
                    .query_filtered::<&MinecraftEntityId, With<Player>>()
                    .iter(&ecs)
                    .copied()
                    .find(|id| *id != own);
                Ok(observer.is_some())
            })
            .await?;
            bot.wait_ticks(20).await;
            bot.write_packet(ServerboundAttack {
                entity_id: observer.unwrap(),
            });
            bot.write_command_packet("summon pig 9.5 -60 6.5 {NoAI:1b,Health:1f}");
            expect(bot, "pig", |s| s.pig != 0).await?;
            bot.wait_ticks(15).await;
            bot.write_packet(ServerboundAttack {
                entity_id: MinecraftEntityId(SEEN.lock().unwrap().pig),
            });
            expect(bot, "sidebar kill", |s| s.score).await?;
        }
    }
    Ok(())
}
pub(super) async fn handle(bot: Client, event: Event, role: Role) -> eyre::Result<()> {
    match event {
        Event::Init => {
            if let Err(e) = run(&bot, role).await {
                eprintln!("Scoreboard failed {e:#} {:?}", SEEN.lock().unwrap());
                std::process::exit(1)
            }
            std::process::exit(0)
        }
        Event::Packet(p) => {
            let mut s = SEEN.lock().unwrap();
            match &*p {
                Packet::AddEntity(e) if e.entity_type == EntityKind::Pig => s.pig = e.id.0,
                Packet::SetHealth(h) => s.hurt |= h.health < 20.,
                Packet::SetDisplayObjective(d)
                    if d.objective_name == "kills" && d.slot == DisplaySlot::Sidebar =>
                {
                    s.sidebar = true
                }
                Packet::SetScore(p)
                    if p.owner == "alice" && p.objective_name == "kills" && p.score == 2 =>
                {
                    s.incremented = true
                }
                Packet::SetScore(p)
                    if p.owner == "alice" && p.objective_name == "kills" && p.score == 1 =>
                {
                    s.score = true
                }
                Packet::SetPlayerTeam(t) if t.name == "red" => {
                    if let Method::Add((info, _)) | Method::Change(info) = &t.method {
                        s.team = info.options & 1 == 0
                    }
                }
                Packet::BossEvent(b) => match &b.operation {
                    Operation::Add(a) if a.name.to_string() == "Probe" => s.bar = true,
                    Operation::UpdateProgress(0.25) => s.progress = true,
                    Operation::Remove => s.removed = true,
                    _ => (),
                },
                Packet::PlayerChat(p) if p.body.content == "scoreboard" => s.chat = true,
                Packet::SystemChat(p) => println!("{}", p.content),
                _ => (),
            }
        }
        Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("{event:?}");
            std::process::exit(1)
        }
        _ => (),
    }
    Ok(())
}
