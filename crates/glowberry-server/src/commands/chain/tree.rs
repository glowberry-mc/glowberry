use super::*;
use CommandArgument as A;
use vanilla::{ENTITIES, ENTITY};

pub(in crate::game::commands) fn storage(name: &'static str) -> Builder {
    Builder::argument(name, A::ResourceId).suggests(|game, _, prefix| {
        game.world
            .command_storage_ids()
            .filter(|id| id.starts_with(prefix))
            .map(|id| suggestion(&id))
            .collect()
    })
}

pub(crate) fn register(commands: &mut Dispatcher) {
    let lit = Builder::literal;
    let arg = Builder::argument;
    let root = commands.nodes.len();
    let resume = |node: Builder| node.redirect(root);
    let test = |mut node: Builder| {
        node.node.execute = Some(Execute::Condition);
        resume(node)
    };
    let holder = |name, multiple| arg(name, A::ScoreHolder { multiple }).suggests(suggest_entities);
    let condition = |keyword| {
        let mut objective = arg("targetObjective", A::Objective);
        for op in ["=", "<", "<=", ">", ">="] {
            objective = objective
                .then(lit(op).then(
                    holder("source", false).then(test(arg("sourceObjective", A::Objective))),
                ));
        }
        objective = objective.then(lit("matches").then(test(arg("range", A::IntRange))));
        let mut data = lit("data");
        for (name, source) in [
            ("entity", arg("source", ENTITY)),
            ("block", arg("source", A::BlockPos)),
            ("storage", storage("source")),
        ] {
            data = data.then(lit(name).then(source.then(test(arg("path", A::NbtPath)))));
        }
        let slots = |name, items| {
            let mut node = lit(name);
            for (kind, ty) in [("entity", ENTITIES), ("block", A::BlockPos)] {
                let slots = arg("slots", A::SlotSource);
                let end = if items {
                    slots.then(test(arg("item_predicate", A::ItemPredicate)))
                } else {
                    test(slots)
                };
                node = node.then(lit(kind).then(arg("source", ty).then(end)));
            }
            node
        };
        let pos = || arg("pos", A::BlockPos);
        let dest = arg("destination", A::BlockPos)
            .then(test(lit("all")))
            .then(test(lit("masked")));
        lit(keyword)
            .then(lit("block").then(pos().then(test(arg("block", A::BlockPredicate)))))
            .then(lit("biome").then(pos().then(test(arg(
                "biome",
                A::ResourceOrTag("minecraft:worldgen/biome"),
            )))))
            .then(lit("loaded").then(test(pos())))
            .then(lit("dimension").then(test(arg("dimension", A::Dimension))))
            .then(lit("score").then(holder("target", false).then(objective)))
            .then(
                lit("blocks")
                    .then(arg("start", A::BlockPos).then(arg("end", A::BlockPos).then(dest))),
            )
            .then(lit("entity").then(test(arg("entities", ENTITIES))))
            .then(lit("predicate").then(test(arg("predicate", A::LootPredicate))))
            .then(lit("function").then(resume(
                arg("name", A::Function).suggests(functions::suggest),
            )))
            .then(
                lit("stopwatch").then(
                    arg("id", A::ResourceId)
                        .suggests(stopwatch::suggest)
                        .then(test(arg("range", A::FloatRange))),
                ),
            )
            .then(data)
            .then(slots("items", true))
            .then(slots("slots", false))
    };
    let store = |name| {
        let bar = arg("id", A::ResourceId).suggests(|g, _, prefix| {
            g.world
                .board()
                .bars
                .keys()
                .filter(|id| id.starts_with(prefix))
                .map(|id| suggestion(id))
                .collect()
        });
        let mut node = lit(name)
            .then(
                lit("score")
                    .then(holder("targets", true).then(resume(arg("objective", A::Objective)))),
            )
            .then(lit("bossbar").then(bar.then(resume(lit("value"))).then(resume(lit("max")))));
        for (kind, target) in [
            ("entity", arg("target", ENTITY)),
            ("block", arg("target", A::BlockPos)),
            ("storage", storage("target")),
        ] {
            let mut path = arg("path", A::NbtPath);
            for ty in ["int", "float", "short", "long", "double", "byte"] {
                path = path.then(lit(ty).then(resume(arg("scale", A::Double))));
            }
            node = node.then(lit(kind).then(target.then(path)));
        }
        node
    };
    let mut on = lit("on");
    for relation in [
        "owner",
        "leasher",
        "target",
        "attacker",
        "vehicle",
        "controller",
        "origin",
        "passengers",
    ] {
        on = on.then(resume(lit(relation)));
    }
    let targets = || arg("targets", ENTITIES);
    let pos = || resume(arg("pos", A::Vec3 { auto_center: true }));
    let anchor = || resume(arg("anchor", A::EntityAnchor));
    let mut summon =
        arg("entity", A::Resource("minecraft:entity_type")).suggests(summon::suggest_types);
    summon.node.hints = Hints::Summonable;
    commands.register(
        lit("execute")
            .requires(2)
            .then(lit("run").redirect(ROOT))
            .then(condition("if"))
            .then(condition("unless"))
            .then(lit("as").then(resume(targets())))
            .then(lit("at").then(resume(targets())))
            .then(lit("store").then(store("result")).then(store("success")))
            .then(
                lit("positioned")
                    .then(pos())
                    .then(lit("as").then(resume(targets())))
                    .then(lit("over").then(resume(arg("heightmap", A::Heightmap)))),
            )
            .then(
                lit("rotated")
                    .then(resume(arg("rot", A::Rotation)))
                    .then(lit("as").then(resume(targets()))),
            )
            .then(
                lit("facing")
                    .then(lit("entity").then(targets().then(anchor())))
                    .then(pos()),
            )
            .then(lit("align").then(resume(arg("axes", A::Swizzle))))
            .then(lit("anchored").then(anchor()))
            .then(lit("in").then(resume(arg("dimension", A::Dimension))))
            .then(lit("summon").then(resume(summon)))
            .then(on),
    );
}
