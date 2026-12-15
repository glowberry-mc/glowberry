use super::*;
use CommandArgument as Arg;
use scores::scoreboard as score;

fn lit(name: &'static str) -> Builder {
    Builder::literal(name)
}
fn arg(name: &'static str, kind: Arg) -> Builder {
    Builder::argument(name, kind)
}
fn integer(name: &'static str, min: Option<i32>) -> Builder {
    arg(name, Arg::Integer { min, max: None })
}
fn choices(parent: Builder, names: &[&'static str], run: NativeExecute) -> Builder {
    names
        .iter()
        .fold(parent, |parent, name| parent.then(lit(name).executes(run)))
}
fn holder(name: &'static str, multiple: bool) -> Builder {
    arg(name, Arg::ScoreHolder { multiple }).suggests(suggest_entities)
}
fn objective() -> Builder {
    arg("objective", Arg::Objective)
}
fn format(parent: Builder) -> Builder {
    parent
        .executes(score)
        .then(lit("blank").executes(score))
        .then(lit("fixed").then(arg("contents", Arg::Component).executes(score)))
        .then(lit("styled").then(arg("style", Arg::Style).executes(score)))
}
fn objectives() -> Builder {
    lit("objectives")
        .then(lit("list").executes(score))
        .then(
            lit("add").then(
                arg("objective", Arg::Word).then(
                    arg("criteria", Arg::Criteria)
                        .executes(score)
                        .then(arg("displayName", Arg::Component).executes(score)),
                ),
            ),
        )
        .then(
            lit("modify").then(
                objective()
                    .then(
                        lit("displayname").then(arg("displayName", Arg::Component).executes(score)),
                    )
                    .then(choices(lit("rendertype"), &["integer", "hearts"], score))
                    .then(lit("displayautoupdate").then(arg("value", Arg::Bool).executes(score)))
                    .then(format(lit("numberformat"))),
            ),
        )
        .then(lit("remove").then(objective().executes(score)))
        .then(
            lit("setdisplay").then(
                arg("slot", Arg::ScoreboardSlot)
                    .executes(score)
                    .then(objective().executes(score)),
            ),
        )
}
fn players() -> Builder {
    let targets = || holder("targets", true);
    let change = |action, min| {
        lit(action).then(targets().then(objective().then(integer("score", min).executes(score))))
    };
    lit("players")
        .then(
            lit("list")
                .executes(score)
                .then(holder("target", false).executes(score)),
        )
        .then(change("set", None))
        .then(lit("get").then(holder("target", false).then(objective().executes(score))))
        .then(change("add", Some(0)))
        .then(change("remove", Some(0)))
        .then(lit("reset").then(targets().executes(score).then(objective().executes(score))))
        .then(
            lit("enable").then(
                targets().then(
                    objective()
                        .suggests(|game, _, prefix| triggers(game, None, prefix))
                        .executes(score),
                ),
            ),
        )
        .then(
            lit("display")
                .then(
                    lit("name").then(
                        targets().then(
                            objective()
                                .executes(score)
                                .then(arg("name", Arg::Component).executes(score)),
                        ),
                    ),
                )
                .then(lit("numberformat").then(targets().then(format(objective())))),
        )
        .then(
            lit("operation").then(
                targets().then(
                    arg("targetObjective", Arg::Objective).then(
                        arg("operation", Arg::Operation).then(
                            holder("source", true)
                                .then(arg("sourceObjective", Arg::Objective).executes(score)),
                        ),
                    ),
                ),
            ),
        )
}
fn team() -> Builder {
    use teams::team as run;
    let name = || arg("team", Arg::Team);
    let visibility = |key| {
        choices(
            lit(key),
            &["never", "hideForOtherTeams", "hideForOwnTeam", "always"],
            run,
        )
    };
    let component = |key| lit(key).then(arg(key, Arg::Component).executes(run));
    let flag = |key| lit(key).then(arg("allowed", Arg::Bool).executes(run));
    lit("team")
        .requires(2)
        .then(lit("list").executes(run).then(name().executes(run)))
        .then(
            lit("add").then(
                arg("team", Arg::Word)
                    .executes(run)
                    .then(arg("displayName", Arg::Component).executes(run)),
            ),
        )
        .then(lit("remove").then(name().executes(run)))
        .then(lit("empty").then(name().executes(run)))
        .then(
            lit("join").then(
                name()
                    .executes(run)
                    .then(holder("members", true).executes(run)),
            ),
        )
        .then(lit("leave").then(holder("members", true).executes(run)))
        .then(
            lit("modify").then(
                name()
                    .then(component("displayName"))
                    .then(
                        lit("color")
                            .then(lit("reset").executes(run))
                            .then(arg("value", Arg::TeamColor).executes(run)),
                    )
                    .then(flag("friendlyFire"))
                    .then(flag("seeFriendlyInvisibles"))
                    .then(visibility("nametagVisibility"))
                    .then(visibility("deathMessageVisibility"))
                    .then(choices(
                        lit("collisionRule"),
                        &["never", "pushOwnTeam", "pushOtherTeams", "always"],
                        run,
                    ))
                    .then(component("prefix"))
                    .then(component("suffix")),
            ),
        )
}
fn bossbar() -> Builder {
    use bars::bossbar as run;
    let id = || {
        arg("id", Arg::ResourceId).suggests(|game, _, prefix| {
            game.world
                .board()
                .bars
                .keys()
                .filter(|id| {
                    id.starts_with(prefix)
                        || id.trim_start_matches("minecraft:").starts_with(prefix)
                })
                .map(|id| suggestion(id))
                .collect()
        })
    };
    lit("bossbar")
        .requires(2)
        .then(
            lit("add")
                .then(arg("id", Arg::ResourceId).then(arg("name", Arg::Component).executes(run))),
        )
        .then(lit("remove").then(id().executes(run)))
        .then(lit("list").executes(run))
        .then(
            lit("set").then(
                id().then(lit("name").then(arg("name", Arg::Component).executes(run)))
                    .then(choices(lit("color"), &BAR_COLOURS, run))
                    .then(choices(lit("style"), &OVERLAYS, run))
                    .then(lit("value").then(integer("value", Some(0)).executes(run)))
                    .then(lit("max").then(integer("max", Some(1)).executes(run)))
                    .then(lit("visible").then(arg("visible", Arg::Bool).executes(run)))
                    .then(
                        lit("players").executes(run).then(
                            arg(
                                "targets",
                                Arg::Entity {
                                    single: false,
                                    players_only: true,
                                },
                            )
                            .executes(run),
                        ),
                    ),
            ),
        )
        .then(lit("get").then(choices(id(), &["value", "max", "visible", "players"], run)))
}
fn waypoint() -> Builder {
    use bars::waypoint as run;
    lit("waypoint")
        .requires(2)
        .then(lit("list").executes(run))
        .then(
            lit("modify").then(
                arg(
                    "waypoint",
                    Arg::Entity {
                        single: true,
                        players_only: false,
                    },
                )
                .then(
                    lit("color")
                        .then(arg("color", Arg::TeamColor).executes(run))
                        .then(lit("hex").then(arg("color", Arg::HexColor).executes(run)))
                        .then(lit("reset").executes(run)),
                )
                .then(
                    lit("style")
                        .then(lit("reset").executes(run))
                        .then(lit("set").then(arg("style", Arg::ResourceId).executes(run))),
                ),
            ),
        )
}
pub(super) fn register(commands: &mut Dispatcher) {
    commands.register(
        lit("scoreboard")
            .requires(2)
            .then(objectives())
            .then(players()),
    );
    commands.register(
        lit("trigger").then(
            objective()
                .suggests(|game, i, prefix| triggers(game, Some(i), prefix))
                .executes(scores::trigger)
                .then(lit("add").then(integer("value", None).executes(scores::trigger)))
                .then(lit("set").then(integer("value", None).executes(scores::trigger))),
        ),
    );
    commands.register(team());
    commands.register(bossbar());
    commands.register(waypoint());
}
fn triggers(game: &Game, i: Option<usize>, prefix: &str) -> Vec<Suggestion> {
    let b = game.world.board();
    b.objectives
        .iter()
        .enumerate()
        .filter(|(id, obj)| {
            obj.str("CriteriaName") == Some("trigger")
                && i.is_none_or(|i| {
                    b.score(&game.players[i].name, *id)
                        .is_some_and(|s| s.enabled)
                })
        })
        .map(|(id, _)| b.name(id))
        .filter(|name| name.starts_with(prefix))
        .map(suggestion)
        .collect()
}
pub(in crate::game::commands) fn suggest(
    game: &Game,
    kind: Arg,
    prefix: &str,
    out: &mut Vec<Suggestion>,
) {
    let b = game.world.board();
    let mut add = |name: &str| {
        if name.to_ascii_lowercase().starts_with(prefix) {
            out.push(suggestion(name))
        }
    };
    match kind {
        Arg::Objective => (0..b.objectives.len()).for_each(|id| add(b.name(id))),
        Arg::Team => b.teams.iter().for_each(|team| add(team.name())),
        Arg::TeamColor => COLOURS.into_iter().for_each(add),
        Arg::Operation => ["=", "+=", "-=", "*=", "/=", "%=", "<", ">", "><"]
            .into_iter()
            .for_each(add),
        Arg::ScoreboardSlot => {
            ["list", "sidebar", "below_name"]
                .into_iter()
                .for_each(&mut add);
            for colour in COLOURS {
                add(&format!("sidebar.team.{colour}"))
            }
        }
        Arg::Criteria => {
            [
                "dummy",
                "trigger",
                "deathCount",
                "playerKillCount",
                "totalKillCount",
                "health",
                "food",
                "air",
                "armor",
                "xp",
                "level",
            ]
            .into_iter()
            .for_each(&mut add);
            for colour in COLOURS {
                add(&format!("teamkill.{colour}"));
                add(&format!("killedByTeam.{colour}"));
            }
            let types = glowberry_data::StaticRegistry::get("minecraft:stat_type").unwrap();
            for (id, name) in types.entries.iter().enumerate() {
                let family = format!("{}:", name.replace(':', "."));
                if !family.starts_with(prefix) && !prefix.starts_with(&family) {
                    continue;
                }
                if let Some(registry) = crate::player_data::statistics::registry(id as u8) {
                    for entry in registry.entries {
                        add(&format!("{family}{}", entry.replace(':', ".")))
                    }
                }
            }
        }
        _ => (),
    }
}

#[test]
fn scoreboard_command_packet_matches_probe() {
    let Some(world) = std::env::var_os("GLOWBERRY_SCOREBOARD_WORLD") else {
        return;
    };
    let trace =
        std::fs::read_to_string(std::path::PathBuf::from(world).join("../../vanilla.tsv")).unwrap();
    let tree = trace
        .lines()
        .find_map(|l| l.strip_prefix("tree\t"))
        .unwrap();
    let mut commands = Dispatcher::new();
    register(&mut commands);
    let nodes = commands.visible_nodes(2);
    let bytes = encode(&DeclareCommands {
        nodes: &nodes,
        root: 0,
    });
    let actual: String = bytes[1..].iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(actual, tree);
}
