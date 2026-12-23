//! `/version`: the Minecraft release this server speaks.

use super::*;

pub(super) fn register(commands: &mut Dispatcher) {
    commands.register(
        Builder::literal("version")
            .requires(2)
            .executes_world(version),
    );
}

fn version(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<(), CommandError> {
    use glowberry_data::{
        BUILD_TIME, DATA_PACK_VERSION, PROTOCOL_VERSION, RESOURCE_PACK_VERSION, SERIES, STABLE,
        VERSION_ID, VERSION_NAME, WORLD_VERSION,
    };
    let pack = |(major, minor): (u32, u32)| format!("{major}.{minor}").into();
    let lines = [
        Text::translate("commands.version.header", []),
        Text::translate("commands.version.id", [VERSION_ID.into()]),
        Text::translate("commands.version.name", [VERSION_NAME.into()]),
        Text::translate("commands.version.data", [WORLD_VERSION.into()]),
        Text::translate("commands.version.series", [SERIES.into()]),
        Text::translate(
            "commands.version.protocol",
            [
                PROTOCOL_VERSION.into(),
                format!("{PROTOCOL_VERSION:#x}").into(),
            ],
        ),
        Text::translate("commands.version.build_time", [BUILD_TIME.into()]),
        Text::translate(
            "commands.version.pack.resource",
            [pack(RESOURCE_PACK_VERSION)],
        ),
        Text::translate("commands.version.pack.data", [pack(DATA_PACK_VERSION)]),
        Text::translate(
            if STABLE {
                "commands.version.stable.yes"
            } else {
                "commands.version.stable.no"
            },
            [],
        ),
    ];
    for line in lines {
        source.reply(game, line);
    }
    ctx.result.set(Some(1));
    Ok(())
}
