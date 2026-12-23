//! `/fillbiome`, built to the `biomes` recording of
//! `tools/admin-probe/world_edit.py`. Since 26.4 keeps a biome for each
//! block, a box changes exactly the blocks inside it.

use glowberry_protocol::packets::play::ChunksBiomes;

use super::{
    edit::{Area, check_volume, when_loaded},
    world::{check_pos_loaded, resolve_block_pos},
    *,
};

pub(super) const REGISTRY: &str = "minecraft:worldgen/biome";

pub(super) fn register(commands: &mut Dispatcher) {
    let argument = Builder::argument;
    commands.register(
        Builder::literal("fillbiome").requires(2).then(
            argument("from", CommandArgument::BlockPos).then(
                argument("to", CommandArgument::BlockPos).then(
                    argument("biome", CommandArgument::Resource(REGISTRY))
                        .executes_world(fill)
                        .then(
                            Builder::literal("replace").then(
                                argument("filter", CommandArgument::ResourceOrTag(REGISTRY))
                                    .executes_world(fill),
                            ),
                        ),
                ),
            ),
        ),
    );
}

fn fill(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<(), CommandError> {
    let from = resolve_block_pos(game, source, ctx, "from").expect("from argument");
    let to = resolve_block_pos(game, source, ctx, "to").expect("to argument");
    check_pos_loaded(game, from)?;
    check_pos_loaded(game, to)?;
    let area = Area::new(from, to);
    check_volume(game, &area, "commands.fillbiome.toobig")?;
    let biome = locate::members(REGISTRY, ctx.word("biome"))[0];
    let filter = ctx
        .get("filter")
        .is_some()
        .then(|| locate::members(REGISTRY, ctx.word("filter")));
    let areas = [(game.dimension(), area)];
    when_loaded(game, source, ctx, &areas, move |game, source| {
        let mut count = 0;
        let mut changed = Vec::new();
        for at in area.chunks() {
            let cells = game
                .world
                .fill_biomes(at, area.min, area.max, biome, |old| {
                    filter.as_ref().is_none_or(|filter| filter.contains(&old))
                });
            if cells > 0 {
                count += cells as i32;
                changed.push(at);
            }
        }
        if count == 0 {
            return Err(CommandError::new("commands.fillbiome.no_changes"));
        }
        let bodies: Vec<_> = changed
            .into_iter()
            .filter_map(|at| Some((at, game.world.loaded(at)?.encode_biomes())))
            .collect();
        for player in &game.players {
            let seen: Vec<_> = bodies
                .iter()
                .filter(|(at, _)| player.chunks.sent.contains(at))
                .map(|(at, data)| ((at.x, at.z), data.as_ref()))
                .collect();
            if !seen.is_empty() {
                player.send_bytes(encode(&ChunksBiomes { chunks: &seen }));
            }
        }
        let (min, max) = (area.min, area.max);
        let args = [count, min.x, min.y, min.z, max.x, max.y, max.z];
        let text = Text::translate(
            "commands.fillbiome.success.count",
            args.map(TranslationArg::from),
        );
        feedback(game, source, text);
        Ok(count)
    })
}
