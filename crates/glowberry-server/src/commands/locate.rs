use std::sync::mpsc::Receiver;

use glowberry_data::{StaticRegistry, SyncedRegistry, TagKey};
use glowberry_protocol::packets::block::BlockPos;

use super::{
    later::{Job, Outcome},
    *,
};
use crate::world::{MapSearch, locate, poi};

pub(super) const STRUCTURES: &str = "minecraft:worldgen/structure";
const BIOMES: &str = "minecraft:worldgen/biome";

pub(super) fn register(commands: &mut Dispatcher) {
    let target = |name, registry| {
        Builder::literal(name)
            .then(Builder::argument(name, CommandArgument::ResourceOrTag(registry)).executes(start))
    };
    commands.register(
        Builder::literal("locate")
            .requires(later::LEVEL)
            .then(target("structure", STRUCTURES))
            .then(target("biome", BIOMES))
            .then(target("poi", poi::REGISTRY)),
    );
}

/// The entries of a registry, by id.
fn entries(registry: &str) -> &'static [&'static str] {
    StaticRegistry::get(registry)
        .map(|r| r.entries)
        .or_else(|| SyncedRegistry::get(registry).map(|r| r.entries))
        .unwrap_or_default()
}

/// Whether the registry has this entry, or this tag if it starts with `#`.
pub(super) fn known(registry: &str, key: &str) -> bool {
    if registry == STRUCTURES {
        return glowberry_structures::named(key).is_some();
    }
    if registry == place::POOLS {
        return glowberry_structures::command::pools().any(|pool| pool == key);
    }
    match key.strip_prefix('#') {
        Some(tag) => TagKey::lookup(registry, tag).is_some(),
        None => entries(registry).contains(&key),
    }
}

/// The registry ids that a key [`known`] to exist stands for.
pub(super) fn members(registry: &str, key: &str) -> Vec<u16> {
    match key.strip_prefix('#') {
        Some(tag) => TagKey::lookup(registry, tag).map_or_else(Vec::new, |tag| tag.ids().to_vec()),
        None => entries(registry)
            .iter()
            .position(|&entry| entry == key)
            .map(|id| id as u16)
            .into_iter()
            .collect(),
    }
}

/// Whether a name could be what somebody started to type.
pub(super) fn fits(name: &str, path: &str) -> bool {
    if path.contains(':') {
        return name.starts_with(path);
    }
    // Any word of the path will do.
    let (_, own) = name.split_once(':').unwrap_or(("", name));
    name.starts_with(path)
        || own.starts_with(path)
        || own
            .match_indices(['_', '/', '.'])
            .any(|(at, _)| own[at + 1..].starts_with(path))
}

/// The entries of a registry an argument could finish as.
pub(super) fn suggest_ids(registry: &str, prefix: &str, out: &mut Vec<Suggestion>) {
    let mut add = |ids: &mut dyn Iterator<Item = &'static str>| {
        out.extend(first_ids(ids.filter(|id| fits(id, prefix))).map(suggestion));
    };
    match registry {
        place::FEATURES => add(&mut glowberry_features::Worldgen::feature_ids()),
        place::POOLS => add(&mut glowberry_structures::command::pools()),
        STRUCTURES => add(&mut glowberry_structures::all_names().0),
        _ => add(&mut entries(registry).iter().copied()),
    }
}

/// The names an argument that also takes tags could finish as.
pub(super) fn suggest(registry: &str, prefix: &str, out: &mut Vec<Suggestion>) {
    let (path, only_tags) = match prefix.strip_prefix('#') {
        Some(rest) => (rest, true),
        None => (prefix, false),
    };
    // A tag needs its `#` typed, but an empty argument lists everything.
    let with_tags = only_tags || prefix.is_empty();
    if with_tags {
        let mut add = |tags: &mut dyn Iterator<Item = &'static str>| {
            let tags = first_ids(tags.filter(|tag| fits(tag, path)));
            out.extend(tags.map(|tag| suggestion(&format!("#{tag}"))));
        };
        if registry == STRUCTURES {
            add(&mut glowberry_structures::all_names().1);
        } else {
            add(&mut TagKey::registries()
                .filter(|(name, _)| *name == registry)
                .flat_map(|(_, tags)| tags.map(|(name, _)| name)));
        }
    }
    if !only_tags {
        suggest_ids(registry, path, out);
    }
}

/// A search under way.
pub(super) struct Search {
    from: BlockPos,
    /// What was asked for, as the reply prints it.
    key: String,
    place: Place,
}

enum Place {
    /// `None` in a world without structures.
    Structure(Option<MapSearch>),
    Biome(Receiver<Option<locate::Found>>),
    Poi(poi::Search),
}

fn start(game: &mut Game, source: Sender, ctx: &Context<'_>) -> Result<i32, CommandError> {
    // A worker would run a search even if nobody waited for its answer.
    later::room(game)?;
    let [x, y, z] = source.location(game).0.map(|n| n.floor() as i32);
    let from = BlockPos { x, y, z };
    let kind = ["structure", "biome", "poi"]
        .into_iter()
        .find(|kind| ctx.get(kind).is_some())
        .expect("something to look for");
    let key = ctx.word(kind).to_owned();
    let place = if ctx.has_literal("structure") {
        let structures = glowberry_structures::named(&key).unwrap_or_default();
        Place::Structure(game.world.search_start(from, structures))
    } else if ctx.has_literal("biome") {
        Place::Biome(game.world.search_biome([x, y, z], members(BIOMES, &key)))
    } else {
        let kinds = poi::Kinds::new(members(poi::REGISTRY, &key));
        Place::Poi(poi::Search::new(from, kinds))
    };
    later::start(game, source, ctx, Job::Locate(Search { from, key, place }))
}

impl Search {
    /// Keeps the chunk a structure may start in while it loads.
    pub fn load_view(&self) -> Option<crate::world::View> {
        match &self.place {
            Place::Structure(search) => search.as_ref()?.load_view(),
            _ => None,
        }
    }

    pub fn reading(&self) -> usize {
        match &self.place {
            Place::Poi(search) => search.reading(),
            _ => 0,
        }
    }

    pub fn poll(
        &mut self,
        game: &mut Game,
        source: Sender,
        reads: &mut usize,
    ) -> std::task::Poll<Outcome> {
        // Where it is, whether that height counts, and what was found.
        let (kind, found) = match &mut self.place {
            Place::Structure(search) => {
                let start = match search {
                    Some(search) => std::task::ready!(game.world.poll_start(search)),
                    None => None,
                };
                let found = start.map(|(chunk, id)| {
                    let [dx, dz] = glowberry_structures::locate_offset(id);
                    ([chunk.x * 16 + dx, 0, chunk.z * 16 + dz], id)
                });
                ("structure", found)
            }
            Place::Biome(result) => {
                let found = std::task::ready!(locate::poll(result));
                let named = |(at, id): locate::Found| (at, entries(BIOMES)[usize::from(id)]);
                ("biome", found.map(named))
            }
            Place::Poi(search) => {
                let found = std::task::ready!(search.poll(&game.world, reads));
                let named =
                    |point: poi::Point| (point.at, entries(poi::REGISTRY)[usize::from(point.kind)]);
                ("poi", found.map(named))
            }
        };
        std::task::Poll::Ready(self.answer(game, source, kind, found))
    }

    fn answer(
        &self,
        game: &Game,
        source: Sender,
        kind: &str,
        found: Option<([i32; 3], &'static str)>,
    ) -> Outcome {
        let key = |ending| -> &'static str {
            match (kind, ending) {
                ("structure", true) => "commands.locate.structure.success",
                ("structure", false) => "commands.locate.structure.not_found",
                ("biome", true) => "commands.locate.biome.success",
                ("biome", false) => "commands.locate.biome.not_found",
                (_, true) => "commands.locate.poi.success",
                (_, false) => "commands.locate.poi.not_found",
            }
        };
        let Some(([x, y, z], id)) = found else {
            return Err(CommandError::with_args(
                key(false),
                [self.key.clone().into()],
                None,
            ));
        };
        let name = if self.key.starts_with('#') {
            format!("{} ({id})", self.key)
        } else {
            self.key.clone()
        };
        let apart = |a: i32, b: i32| f64::from(a) - f64::from(b);
        let (height, rise) = if kind == "biome" {
            (y.to_string(), apart(y, self.from.y))
        } else {
            ("~".to_owned(), 0.)
        };
        let distance = apart(x, self.from.x).powi(2) + rise.powi(2) + apart(z, self.from.z).powi(2);
        let distance = distance.sqrt() as i32;
        let command = format!("/tp @s {x} {height} {z}");
        let coordinates = Text::translate("chat.coordinates", [x.into(), height.into(), z.into()]);
        let coordinates = Text::translate("chat.square_brackets", [coordinates.into()])
            .color("green")
            .suggest_command(command)
            .hover_text(Text::translate("chat.coordinates.tooltip", []));
        source.reply(
            game,
            Text::translate(
                key(true),
                [name.into(), coordinates.into(), distance.into()],
            ),
        );
        Ok(distance)
    }
}
