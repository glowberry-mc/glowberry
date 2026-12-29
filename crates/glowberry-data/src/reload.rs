//! Puts data packs over the baked tags, recipes and advancements: at startup
//! when a world has packs that change them, and on every `/reload`.
//!
//! [`prepare`] does the work and can run on any thread. The game sees none of
//! it until [`Prepared::install`], so a pack that doesn't load leaves the last
//! one in place. What loads is kept for the life of the process, because
//! readers borrow it as `'static`, and is found again by its contents: going
//! back to an earlier set of packs, or reloading the same one, keeps nothing
//! new. Until nothing more can go wrong it is only [`Staged`], which owns all
//! it has built, so a set that fails takes no memory and no tag indices.

mod trades;

use std::{
    borrow::Cow,
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    sync::{Mutex, MutexGuard, PoisonError},
};

use glowberry_bake::{Error, Loose, MemorySource, Pod, View, Zeroable, bake_loose};
use serde_json::Value;
use tracing::{error, warn};
use xxhash_rust::xxh3::Xxh3;

use crate::{
    StaticRegistry, SyncedRegistry, TagKey,
    bake::{
        self, AdvancementSections, AdvancementViews, RecipeFiles, RecipeSections, RecipeViews,
        recipes::CookingRoot,
    },
    definitions::{self, Definitions, Kind, Record},
    generation::{self, BAKED, Generation, RegistryTags, Tag},
};

/// What the replaced tables may hold in memory before the server has to be
/// restarted to load more. A full set of recipes and advancements takes
/// about a megabyte, and only a set nobody has loaded before counts.
const ROOM: usize = 128 << 20;

/// The most the tags may take in the packet every client is sent. The client
/// refuses one past 8 MiB.
const TAG_BYTES: usize = 6 << 20;

/// One pack's files that a reload can apply, by jar path, such as
/// `data/minecraft/tags/item/logs.json`.
pub struct Layer {
    pub pack: String,
    pub files: BTreeMap<String, Vec<u8>>,
    /// The filter: whether the pack hides a file of the packs below it, given
    /// its namespace and the path below that.
    pub hides: Option<Hides>,
}

pub type Hides = Box<dyn Fn(&str, &str) -> bool + Send + Sync>;

/// Tables kept and ready to swap in.
#[must_use]
pub struct Prepared(&'static Generation<'static>);

impl Prepared {
    /// Whether these are the tables in use already.
    pub fn is_current(&self) -> bool {
        std::ptr::eq(self.0, generation::current())
    }

    /// Swaps the tables in. Recipe and advancement indices and display ids
    /// from before mean nothing afterwards.
    pub fn install(self) {
        generation::install(self.0);
    }
}

/// Everything ever swapped in, so none of it is built twice.
struct Kept {
    /// The tags packs have added, by registry. A tag keeps its place here, so
    /// a key made before a reload still names the same tag after it.
    names: [Vec<String>; crate::TAGS.len()],
    tags: Vec<(usize, RegistryTags<'static>)>,
    recipes: Vec<(u128, &'static RecipeViews)>,
    advancements: Vec<(u128, &'static AdvancementViews)>,
    definitions: Vec<(u128, &'static Definitions<'static>)>,
    generations: Vec<&'static Generation<'static>>,
    bytes: usize,
}

fn kept() -> MutexGuard<'static, Kept> {
    static KEPT: Mutex<Kept> = Mutex::new(Kept {
        names: [const { Vec::new() }; crate::TAGS.len()],
        tags: Vec::new(),
        recipes: Vec::new(),
        advancements: Vec::new(),
        definitions: Vec::new(),
        generations: Vec::new(),
        bytes: 0,
    });
    KEPT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The cooking tables of every reload. Apart from the rest, so the game can
/// name a recipe while another reload is being prepared.
static COOKING: Mutex<Vec<View<CookingRoot>>> = Mutex::new(Vec::new());

/// What the tables swapped in since the server started hold in memory.
pub fn kept_bytes() -> usize {
    kept().bytes
}

/// The cooking recipes of the reload a record came from.
pub(crate) fn replaced_cooking(
    wanted: impl Fn(&View<CookingRoot>) -> bool,
) -> Option<View<CookingRoot>> {
    let cooking = COOKING.lock().unwrap_or_else(PoisonError::into_inner);
    cooking.iter().copied().find(wanted)
}

/// One registry's tags: a table kept already, or a new one.
enum Table {
    Known(RegistryTags<'static>),
    New {
        registry: &'static str,
        tags: Vec<Tag>,
        members: Vec<u16>,
        names: String,
        by_name: Vec<u16>,
        /// The tags no pack has had before.
        added: Vec<String>,
    },
}

impl Table {
    fn view(&self) -> RegistryTags<'_> {
        match self {
            Self::Known(tags) => *tags,
            Self::New {
                registry,
                tags,
                members,
                names,
                by_name,
                ..
            } => RegistryTags {
                registry,
                tags,
                members,
                names,
                by_name,
            },
        }
    }

    fn keep(self, at: usize, kept: &mut Kept) -> RegistryTags<'static> {
        match self {
            Self::Known(tags) => tags,
            Self::New {
                registry,
                tags,
                members,
                names,
                by_name,
                added,
            } => {
                let tags = RegistryTags {
                    registry,
                    tags: tags.leak(),
                    members: members.leak(),
                    names: names.leak(),
                    by_name: by_name.leak(),
                };
                kept.names[at].extend(added);
                kept.tags.push((at, tags));
                tags
            }
        }
    }
}

/// The recipes or the advancements: a set kept already, or a new one under
/// the hash of what it was baked from.
enum Records<R, V: 'static> {
    Known(&'static V),
    New(u128, Loose<R>),
}

impl<R: Pod, V> Records<R, V> {
    fn known(&self) -> Option<&'static V> {
        match self {
            Self::Known(views) => Some(views),
            Self::New(..) => None,
        }
    }

    fn keep(
        self,
        kept: &mut Vec<(u128, &'static V)>,
        open: impl FnOnce(View<R>) -> V,
    ) -> &'static V {
        match self {
            Self::Known(views) => views,
            Self::New(key, records) => {
                let views: &'static V = Box::leak(Box::new(open(records.keep())));
                kept.push((key, views));
                views
            }
        }
    }
}

/// What packs define by name: a set kept already, or a new one.
enum Named {
    Known(&'static Definitions<'static>),
    New {
        key: u128,
        blob: String,
        records: Vec<Record>,
    },
}

impl Named {
    fn view(&self) -> Definitions<'_> {
        match self {
            Self::Known(found) => **found,
            Self::New { blob, records, .. } => Definitions { blob, records },
        }
    }

    fn keep(self, kept: &mut Kept) -> &'static Definitions<'static> {
        match self {
            Self::Known(found) => found,
            Self::New { key, blob, records } => {
                let found: &'static Definitions<'static> = Box::leak(Box::new(Definitions {
                    blob: blob.leak(),
                    records: records.leak(),
                }));
                kept.definitions.push((key, found));
                found
            }
        }
    }
}

/// Everything one set of packs needs, built but not kept.
struct Staged {
    /// In the order of the registries.
    tags: Vec<Table>,
    /// Also there when only the advancements changed.
    recipes: Option<Records<RecipeRoot, RecipeViews>>,
    recipes_changed: bool,
    advancements: Option<Records<AdvancementRoot, AdvancementViews>>,
    definitions: Option<Named>,
    trades: Option<Cow<'static, crate::villagers::Book>>,
    trades_changed: bool,
    /// The same tables from an earlier reload.
    known: Option<&'static Generation<'static>>,
    /// What [`Kept::bytes`] comes to with all of this.
    bytes: usize,
}

impl Staged {
    fn lookup(&self, registry: &str, name: &str) -> Option<TagKey> {
        let mut tables = self.tags.iter().map(Table::view).enumerate();
        let (at, tags) = tables.find(|(_, tags)| tags.registry == registry)?;
        tags.key(at, name)
    }

    /// Finds the tables among those kept, if every part of them is.
    fn find(&self, kept: &Kept) -> Option<&'static Generation<'static>> {
        let baked: &'static Generation<'static> = &BAKED;
        let recipes = self.recipes.as_ref().filter(|_| self.recipes_changed);
        std::iter::once(baked)
            .chain(kept.generations.iter().copied())
            .find(|known| {
                (match (&self.trades, known.trades) {
                    (None, None) => true,
                    (Some(Cow::Borrowed(a)), Some(b)) => std::ptr::eq(*a, b),
                    _ => false,
                }) && same(known.recipes, recipes)
                    && same(known.advancements, self.advancements.as_ref())
                    && match (known.definitions, &self.definitions) {
                        (None, None) => true,
                        (Some(known), Some(Named::Known(new))) => std::ptr::eq(known, *new),
                        _ => false,
                    }
                    && known.tags.iter().zip(&self.tags).all(|(known, new)| {
                        matches!(new, Table::Known(new) if std::ptr::eq(known.tags, new.tags))
                    })
            })
    }

    /// Keeps it all for good. Nothing here can fail.
    fn keep(self, kept: &mut Kept) -> &'static Generation<'static> {
        kept.bytes = self.bytes;
        let mut tags = BAKED.tags;
        for (at, table) in self.tags.into_iter().enumerate() {
            tags[at] = table.keep(at, kept);
        }
        let recipes = self.recipes.map(|records| {
            records.keep(&mut kept.recipes, |root| {
                let RecipeRoot(sections) = *root;
                let image = root.image();
                let views = RecipeViews {
                    book: image.section(sections.book),
                    crafting: image.section(sections.crafting),
                    brewing: image.section(sections.brewing),
                    cooking: image.section(sections.cooking),
                };
                COOKING
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(views.cooking);
                views
            })
        });
        let advancements = self.advancements.map(|records| {
            records.keep(&mut kept.advancements, |root| {
                let AdvancementRoot(sections) = *root;
                AdvancementViews {
                    index: root.image().section(sections.index),
                    details: root.image().section(sections.details),
                }
            })
        });
        let definitions = self.definitions.map(|definitions| definitions.keep(kept));
        if let Some(known) = self.known {
            return known;
        }
        let next: &'static Generation<'static> = Box::leak(Box::new(Generation {
            tags,
            recipes: recipes.filter(|_| self.recipes_changed),
            advancements,
            trades: self.trades.map(|book| match book {
                Cow::Borrowed(known) => known,
                Cow::Owned(book) => Box::leak(Box::new(book)),
            }),
            definitions,
        }));
        kept.generations.push(next);
        next
    }
}

/// Whether a generation has these very records.
fn same<R: Pod, V>(known: Option<&'static V>, new: Option<&Records<R, V>>) -> bool {
    match (known, new) {
        (None, None) => true,
        (Some(known), Some(new)) => new.known().is_some_and(|new| std::ptr::eq(known, new)),
        _ => false,
    }
}

thread_local! {
    /// The tables [`preview`] is showing this thread. Boxed, as every thread
    /// has room for one.
    static PREVIEW: RefCell<Option<Box<Staged>>> = const { RefCell::new(None) };
}

/// Runs `check` with tag names looked up in tables that aren't in use yet.
/// Only the names: a tag's members still come from the tables in use, so one
/// that only the new tables have reads as empty.
fn preview<T>(staged: Box<Staged>, check: impl FnOnce() -> T) -> (Box<Staged>, T) {
    /// Ends the preview even if `check` panics.
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            PREVIEW.take();
        }
    }
    PREVIEW.set(Some(staged));
    let _reset = Reset;
    let checked = check();
    let staged = PREVIEW.take().expect("only this takes it back");
    (staged, checked)
}

/// What a preview on this thread makes of a tag's name. `None` without one.
pub(crate) fn previewed(registry: &str, name: &str) -> Option<Option<TagKey>> {
    PREVIEW.with_borrow(|staged| Some(staged.as_ref()?.lookup(registry, name)))
}

/// Whether this thread is being shown tables that aren't in use yet.
pub(crate) fn previewing() -> bool {
    PREVIEW.with_borrow(Option::is_some)
}

/// What packs define in the tables a preview shows this thread.
pub(crate) fn previewed_definitions<R>(read: impl FnOnce(Option<&Definitions<'_>>) -> R) -> R {
    PREVIEW.with_borrow(|staged| {
        let staged = staged
            .as_ref()
            .and_then(|staged| staged.definitions.as_ref());
        read(staged.map(Named::view).as_ref())
    })
}

/// Builds the tables for these packs, lowest first. `stock` says how many of
/// them sit below vanilla's own data.
///
/// `check` has the last word, and can parse commands that name the new tags.
/// If it or anything before it fails, nothing is kept.
pub fn prepare<T>(
    layers: Vec<Layer>,
    stock: usize,
    check: impl FnOnce() -> Result<T, Error>,
) -> Result<(Prepared, T), Error> {
    build(layers, stock, check, false).map(|(tables, result, _)| (tables, result))
}

/// A running world keeps the trade registries it started with. Only
/// their tags reload. The last result says whether to request a restart.
pub fn prepare_reload<T>(
    layers: Vec<Layer>,
    stock: usize,
    check: impl FnOnce() -> Result<T, Error>,
) -> Result<(Prepared, T, bool), Error> {
    build(layers, stock, check, true)
}

/// Check even trades that no set happens to use.
pub fn check_trades(mut check: impl FnMut(&str, &str) -> Result<(), String>) -> Result<(), String> {
    PREVIEW.with_borrow(|preview| {
        if let Some(book) = preview.as_ref().and_then(|staged| staged.trades.as_deref()) {
            for file in book.files.iter() {
                if file.path.split('/').nth(2) == Some("villager_trade")
                    && let Some(text) = &file.text
                {
                    check(&file.path, text).map_err(|why| format!("{}: {why}", file.path))?;
                }
            }
        }
        Ok(())
    })
}

fn build<T>(
    layers: Vec<Layer>,
    stock: usize,
    check: impl FnOnce() -> Result<T, Error>,
    running: bool,
) -> Result<(Prepared, T, bool), Error> {
    let mut kept = kept();
    let staged = Box::new(stage(&layers, stock, &kept, running)?);
    drop(layers);
    let (staged, checked) = preview(staged, check);
    let checked = checked?;
    let restart = staged.trades_changed;
    Ok((Prepared(staged.keep(&mut kept)), checked, restart))
}

fn stage(layers: &[Layer], stock: usize, kept: &Kept, running: bool) -> Result<Staged, Error> {
    if (!running || generation::current().trades.is_none())
        && kept.names.iter().all(Vec::is_empty)
        && layers
            .iter()
            .all(|layer| layer.files.is_empty() && layer.hides.is_none())
    {
        return Ok(Staged {
            tags: BAKED.tags.map(Table::Known).into(),
            recipes: None,
            recipes_changed: false,
            advancements: None,
            definitions: None,
            trades: None,
            trades_changed: false,
            known: Some(&BAKED),
            bytes: kept.bytes,
        });
    }
    let sources = bake::section_data(|root| root.sources);
    let stock_files = MemorySource::unpack(sources.slice(*sources.root()))
        .map_err(|e| Error::new(format!("reading vanilla's files: {e}")))?
        .into_files();
    drop(sources);
    let (below, above) = layers.split_at(stock);

    let mut bytes = kept.bytes;
    let tables = tables(&stock_files, below, above, kept, &mut bytes)?;
    let next = Generation {
        tags: std::array::from_fn(|at| tables[at].view()),
        recipes: None,
        advancements: None,
        trades: None,
        definitions: None,
    };
    check_generation_tags(&next, layers)?;
    let definitions = named(below, above, kept, &mut bytes)?;

    // A filter can hide any file, so work out what is left of each kind.
    let files = stack(&stock_files, below, above, |path, bytes, pack| {
        let Some(pack) = pack else { return true };
        let kind = path.split('/').nth(2);
        if kind != Some("recipe") {
            return true;
        }
        let brewing = serde_json::from_slice::<Value>(bytes).is_ok_and(|doc| {
            doc["type"] == "minecraft:brewing" && !crate::brewing::supported(&next, &doc)
        });
        if brewing {
            warn!("data pack {pack} has an unsupported brewing recipe at {path}");
        }
        !brewing
    });
    let (trades, trades_changed) = trades::prepare(
        &stock_files,
        &files,
        below,
        above,
        running,
        kept,
        &mut bytes,
    )?;
    for (path, (bytes, pack)) in &files {
        if let Some(pack) = pack {
            check(path, bytes)
                .map_err(|why| Error::new(format!("data pack {pack} has {why} in {path}")))?;
        }
    }
    {
        let vanilla = Definitions::default();
        let definitions = definitions.as_ref().map_or(vanilla, Named::view);
        let hides = definitions.iter().any(|(_, _, text)| text.is_none());
        let advancements = files
            .iter()
            .filter(|(path, (_, pack))| {
                path.split('/').nth(2) == Some("advancement") && (hides || pack.is_some())
            })
            .filter_map(|(path, (bytes, _))| Some((path, serde_json::from_slice(bytes).ok()?)));
        for (path, doc) in advancements {
            if let Some((kind, name)) = missing(&doc, &definitions) {
                return Err(Error::new(format!(
                    "{path} refers to the {} {name}, which doesn't exist",
                    kind.dir().replace('_', " ")
                )));
            }
        }
    }
    // The bakers name the file they stopped at, but not whose it is.
    let blame = |error: Error| {
        let message = error.to_string();
        let own = files.iter().find_map(|(path, (_, pack))| {
            let (namespace, rest) = split(path)?;
            let name = rest.split_once('/')?.1.strip_suffix(".json")?;
            message
                .split(' ')
                .any(|word| {
                    let word = word.trim_matches(|c: char| c.is_ascii_punctuation() && c != '/');
                    word == *path || word.split_once(':') == Some((namespace, name))
                })
                .then_some((*pack)?)
        });
        own.map_or(error, |pack| {
            Error::new(format!("data pack {pack} doesn't load: {message}"))
        })
    };
    let of = |kind: &'static str| {
        files
            .iter()
            .filter(move |(path, _)| path.split('/').nth(2) == Some(kind))
            .map(|(path, (bytes, _))| (*path, *bytes))
    };
    let stock_of = |kind: &'static str| {
        stock_files
            .iter()
            .filter(move |(path, _)| path.split('/').nth(2) == Some(kind))
            .map(|(path, bytes)| (path.as_str(), bytes.as_slice()))
    };

    // Smithing, stonecutting and brewing hold their tags' members.
    let flattened = ["minecraft:item", "minecraft:potion"].map(|name| {
        let at = BAKED.tags.iter().position(|tags| tags.registry == name);
        let at = at.expect("a baked registry");
        (at, same_tags(&next.tags[at], &BAKED.tags[at]))
    });
    let recipes_changed =
        flattened.iter().any(|(_, same)| !same) || !of("recipe").eq(stock_of("recipe"));
    let advancements_changed = recipes_changed || !of("advancement").eq(stock_of("advancement"));
    let mut recipes = None;
    let mut advancements = None;
    if recipes_changed || advancements_changed {
        // Fuels keep vanilla's number providers whatever a pack makes of them.
        let named = |path: &str| path.split('/').nth(2).and_then(Kind::of_dir).is_some();
        let stock = stock_files.iter().filter(|(path, _)| named(path));
        let source = MemorySource::new(
            files
                .iter()
                .filter(|(path, _)| path.split('/').nth(2) != Some("tags") && !named(path))
                .map(|(path, (bytes, _))| ((*path).to_owned(), bytes.to_vec()))
                .chain(stock.map(|(path, bytes)| (path.clone(), bytes.clone()))),
        );
        let docs = bake::recipe_docs(&source).map_err(blame)?;
        let docs = RecipeFiles {
            docs: &docs,
            tags: &next,
        };
        let mut hash = Xxh3::new();
        for (path, bytes) in of("recipe") {
            feed(&mut hash, path.as_bytes());
            feed(&mut hash, bytes);
        }
        for (at, _) in flattened {
            let tags = &next.tags[at];
            for (index, tag) in tags
                .tags
                .iter()
                .enumerate()
                .filter(|(_, tag)| tag.present())
            {
                feed(&mut hash, tags.name(index).as_bytes());
                feed(
                    &mut hash,
                    bytemuck::cast_slice(tags.members(tag, tag.ordered)),
                );
            }
        }
        let key = hash.digest128();
        let known = kept.recipes.iter().find(|(known, _)| *known == key);
        // Even if only the advancements changed, they need the list of what
        // a player can learn.
        let mut learnable = Vec::new();
        recipes = Some(match known {
            Some(&(_, views)) => {
                learnable.extend(
                    views
                        .book
                        .slice(views.book.recipes)
                        .iter()
                        .map(|recipe| views.book.str(recipe.id)),
                );
                Records::Known(views)
            }
            None => {
                let records = bake_loose("recipes", |out| {
                    let (sections, ids) = bake::bake_recipes(&source, docs, out)?;
                    learnable = ids;
                    Ok(RecipeRoot(sections))
                })
                .map_err(blame)?;
                room(&mut bytes, records.size())?;
                Records::New(key, records)
            }
        });

        // Advancements refer to recipes by their place in the book.
        let mut hash = Xxh3::new();
        for (path, bytes) in of("advancement") {
            feed(&mut hash, path.as_bytes());
            feed(&mut hash, bytes);
        }
        for id in &learnable {
            feed(&mut hash, id.as_bytes());
        }
        let key = hash.digest128();
        let known = kept.advancements.iter().find(|(known, _)| *known == key);
        advancements = Some(match known {
            Some(&(_, views)) => Records::Known(views),
            None => {
                let records = bake_loose("advancements", |out| {
                    bake::bake_advancements(&source, &learnable, out).map(AdvancementRoot)
                })
                .map_err(blame)?;
                room(&mut bytes, records.size())?;
                Records::New(key, records)
            }
        });
    }

    let mut staged = Staged {
        tags: tables,
        recipes,
        recipes_changed,
        advancements,
        definitions,
        trades,
        trades_changed,
        known: None,
        bytes,
    };
    staged.known = staged.find(kept);
    if staged.known.is_none() {
        room(&mut staged.bytes, size_of::<Generation<'_>>())?;
    }
    Ok(staged)
}

#[repr(transparent)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct RecipeRoot(RecipeSections);

#[repr(transparent)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct AdvancementRoot(AdvancementSections);

/// What is left of the packs' loot tables, predicates, item modifiers and
/// number providers. `None` if that is what vanilla has.
fn named(
    below: &[Layer],
    above: &[Layer],
    kept: &Kept,
    bytes: &mut usize,
) -> Result<Option<Named>, Error> {
    let mut found: BTreeMap<(Kind, String), Option<&str>> = BTreeMap::new();
    let file = |(kind, name): &(Kind, String)| {
        let (namespace, path) = name.split_once(':').expect("a full name");
        (namespace.to_owned(), format!("{}/{path}.json", kind.dir()))
    };
    let vanilla = std::cell::OnceCell::new();
    let vanilla = || {
        vanilla.get_or_init(|| {
            let names = |kind| {
                let names = definitions::stock_names(kind).into_iter();
                names.map(move |name| (kind, name))
            };
            Kind::ALL.into_iter().flat_map(names).collect::<Vec<_>>()
        })
    };
    for (at, layer) in below.iter().chain(above).enumerate() {
        if at == below.len() && !found.is_empty() {
            for entry in vanilla() {
                found.remove(entry);
            }
        }
        if let Some(hides) = &layer.hides {
            let hidden = |entry: &(Kind, String)| {
                let (namespace, path) = file(entry);
                hides(&namespace, &path)
            };
            found.retain(|entry, _| !hidden(entry));
            if at >= below.len() {
                let gone = vanilla().iter().filter(|entry| hidden(entry));
                found.extend(gone.map(|entry| (entry.clone(), None)));
            }
        }
        for (path, bytes) in &layer.files {
            let Some((namespace, rest)) = split(path) else {
                continue;
            };
            let Some((dir, name)) = rest.split_once('/') else {
                continue;
            };
            let Some((kind, name)) = Kind::of_dir(dir).zip(name.strip_suffix(".json")) else {
                continue;
            };
            let text = std::str::from_utf8(bytes).map_err(|_| {
                Error::new(format!(
                    "data pack {} has {path} in no encoding that can be read",
                    layer.pack
                ))
            })?;
            found.insert((kind, format!("{namespace}:{name}")), Some(text));
        }
    }
    if above.is_empty() && !found.is_empty() {
        for entry in vanilla() {
            found.remove(entry);
        }
    }
    if found.is_empty() {
        return Ok(None);
    }
    let mut hash = Xxh3::new();
    let mut blob = String::new();
    let mut add = |text: &str| {
        let start = blob.len();
        blob.push_str(text);
        u32::try_from(blob.len()).map(|_| (start as u32, text.len() as u32))
    };
    let mut records = Vec::with_capacity(found.len());
    for ((kind, name), text) in &found {
        feed(&mut hash, &[*kind as u8, u8::from(text.is_some())]);
        feed(&mut hash, name.as_bytes());
        feed(&mut hash, text.unwrap_or_default().as_bytes());
        let name = add(name).map_err(|_| full())?;
        let text = text.map(&mut add).transpose().map_err(|_| full())?;
        records.push(Record {
            kind: *kind,
            name,
            text,
        });
    }
    let key = hash.digest128();
    if let Some(&(_, known)) = kept.definitions.iter().find(|(known, _)| *known == key) {
        return Ok(Some(Named::Known(known)));
    }
    blob.shrink_to_fit();
    room(bytes, blob.len() + size_of_val(records.as_slice()))?;
    Ok(Some(Named::New { key, blob, records }))
}

/// The first loot table or predicate an advancement names that isn't there.
fn missing<'a>(doc: &'a Value, definitions: &Definitions<'_>) -> Option<(Kind, Cow<'a, str>)> {
    let gone = |kind, name: &'a str| {
        let full = if name.contains(':') {
            Cow::from(name)
        } else {
            format!("minecraft:{name}").into()
        };
        let found = definitions.find(kind, &full).is_some();
        (!found).then_some((kind, full))
    };
    /// The names among a condition, or a list of them.
    fn names<'a>(test: &'a Value, found: &mut Vec<&'a str>) {
        match test {
            Value::String(name) => found.push(name),
            Value::Array(tests) => tests.iter().for_each(|test| names(test, found)),
            Value::Object(fields) => {
                for key in ["term", "terms"] {
                    if let Some(test) = fields.get(key) {
                        names(test, found);
                    }
                }
            }
            _ => {}
        }
    }
    let tables = doc["rewards"]["loot"].as_array().into_iter().flatten();
    let mut tables = tables.filter_map(Value::as_str);
    if let Some(gone) = tables.find_map(|name| gone(Kind::LootTable, name)) {
        return Some(gone);
    }
    let mut found = Vec::new();
    for criterion in doc["criteria"].as_object()?.values() {
        // The conditions about who is involved.
        for key in [
            "player",
            "entity",
            "parent",
            "partner",
            "child",
            "victims",
            "bystander",
            "lightning",
            "source",
            "villager",
            "zombie",
            "projectile",
            "cause",
            "shooter",
        ] {
            names(&criterion["conditions"][key], &mut found);
        }
    }
    found
        .into_iter()
        .find_map(|name| gone(Kind::Predicate, name))
}

/// Adds to what would be kept, if there is room.
fn room(bytes: &mut usize, more: usize) -> Result<(), Error> {
    if *bytes + more > ROOM {
        return Err(full());
    }
    *bytes += more;
    Ok(())
}

fn full() -> Error {
    Error::new(
        "too many different versions of the data packs have been loaded since the server \
         started. Restart it to load more",
    )
}

/// Lengths keep one field from running into the next.
fn feed(hash: &mut Xxh3, bytes: &[u8]) {
    hash.update(&(bytes.len() as u64).to_le_bytes());
    hash.update(bytes);
}

fn split(path: &str) -> Option<(&str, &str)> {
    path.strip_prefix("data/")?.split_once('/')
}

/// The files left once every pack is applied. A later file of the same path
/// wins and a filter hides those of the packs below. `keep` can turn a pack's
/// file down, which leaves the one below it.
fn stack<'a>(
    stock: &'a BTreeMap<String, Vec<u8>>,
    below: &'a [Layer],
    above: &'a [Layer],
    keep: impl Fn(&str, &[u8], Option<&str>) -> bool,
) -> BTreeMap<&'a str, (&'a [u8], Option<&'a str>)> {
    let mut files: BTreeMap<&str, (&[u8], Option<&str>)> = BTreeMap::new();
    let mut add = |layer: &'a BTreeMap<String, Vec<u8>>, pack: Option<&'a Layer>| {
        if let Some(hides) = pack.and_then(|pack| pack.hides.as_ref()) {
            files.retain(|path, _| {
                split(path).is_none_or(|(namespace, rest)| !hides(namespace, rest))
            });
        }
        for (path, bytes) in layer {
            let pack = pack.map(|pack| pack.pack.as_str());
            if keep(path, bytes, pack) {
                files.insert(path, (bytes, pack));
            }
        }
    };
    for layer in below {
        add(&layer.files, Some(layer));
    }
    add(stock, None);
    for layer in above {
        add(&layer.files, Some(layer));
    }
    files
}

/// Checks what the bakers take for granted in vanilla's own files. Vanilla
/// refuses these too.
fn check(path: &str, bytes: &[u8]) -> Result<(), String> {
    let kind = path.split('/').nth(2);
    if !matches!(kind, Some("recipe" | "advancement")) {
        return Ok(());
    }
    let doc: Value =
        serde_json::from_slice(bytes).map_err(|error| format!("invalid JSON ({error})"))?;
    let known = |registry: &str, name: Option<&str>| {
        name.and_then(resource_id).is_some_and(|name| {
            StaticRegistry::get(registry).is_some_and(|r| r.id_of(&name).is_some())
        })
    };
    if kind == Some("recipe") {
        return match doc["type"].as_str() {
            kind if known("minecraft:recipe_serializer", kind) => Ok(()),
            Some(kind) => Err(format!("an unknown recipe type, {kind},")),
            None => Err("no recipe type".into()),
        };
    }
    let criteria = doc["criteria"]
        .as_object()
        .filter(|criteria| !criteria.is_empty());
    let criteria = criteria.ok_or("no criteria")?;
    match criteria
        .iter()
        .find(|(_, criterion)| !known("minecraft:trigger_type", criterion["trigger"].as_str()))
    {
        Some((name, _)) => Err(format!("a criterion, {name}, with an unknown trigger")),
        None => Ok(()),
    }
}

/// One entry of a tag file, and which pack it came from.
struct Entry<'a> {
    id: String,
    tag: bool,
    required: bool,
    pack: &'a str,
}

/// Reads a tag file: whether it clears the packs below, and its entries.
fn read_tag<'a>(doc: &Value, pack: &'a str) -> Option<(bool, Vec<Entry<'a>>)> {
    let replace = match doc.get("replace") {
        None => false,
        Some(value) => value.as_bool()?,
    };
    let entries = doc.get("values")?.as_array()?.iter().map(|value| {
        let (id, required) = match value {
            Value::String(id) => (id.as_str(), true),
            _ => (
                value.get("id")?.as_str()?,
                value.get("required").map_or(Some(true), Value::as_bool)?,
            ),
        };
        let (name, tag) = match id.strip_prefix('#') {
            Some(name) => (name, true),
            None => (id, false),
        };
        Some(Entry {
            id: resource_id(name)?,
            tag,
            required,
            pack,
        })
    });
    Some((replace, entries.collect::<Option<_>>()?))
}

/// Fills in the namespace a name leaves out. `None` if it isn't one.
fn resource_id(name: &str) -> Option<String> {
    let (namespace, path) = name.split_once(':').unwrap_or(("", name));
    let allowed = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_.-".contains(&b);
    let namespace = if namespace.is_empty() {
        "minecraft"
    } else {
        namespace
    };
    (namespace.bytes().all(allowed) && path.bytes().all(|b| allowed(b) || b == b'/'))
        .then(|| format!("{namespace}:{path}"))
}

/// A tag's members, or `None` if it was dropped.
type Members = Option<Vec<u16>>;

/// Workers may still be placing a chunk when we swap. Compare resolved
/// members, including order wherever a reader can pick by index.
fn check_generation_tags(next: &Generation<'_>, layers: &[Layer]) -> Result<(), Error> {
    use crate::tags::{block, fluid};
    // Direct reads in the terrain, feature and structure code. Data-driven
    // reads come from the worldgen files scanned by the build script.
    const READS: &[TagKey] = &[
        block::BANNERS,
        block::BASE_STONE_OVERWORLD,
        block::BENEATH_BAMBOO_PODZOL_REPLACEABLE,
        block::BENEATH_TREE_PODZOL_REPLACEABLE,
        block::CANNOT_SUPPORT_SNOW_LAYER,
        block::CORALS,
        block::CROPS,
        block::DOORS,
        block::FEATURES_CANNOT_REPLACE,
        block::FENCES,
        block::FENCE_GATES,
        block::FIRE,
        block::ICE,
        block::JUNGLE_LOGS,
        block::LEAVES,
        block::LOGS,
        block::REPLACEABLE_BY_MUSHROOMS,
        block::REPLACEABLE_BY_TREES,
        block::SAPLINGS,
        block::SCULK_GROWTH_INHIBITORS,
        block::SCULK_REPLACEABLE,
        block::SCULK_REPLACEABLE_WORLD_GEN,
        block::SHULKER_BOXES,
        block::SMALL_FLOWERS,
        block::SNOW,
        block::SOUL_FIRE_BASE_BLOCKS,
        block::STAIRS,
        block::STANDING_SIGNS,
        block::SUPPORTS_AZALEA,
        block::SUPPORTS_BAMBOO,
        block::SUPPORTS_CACTUS,
        block::SUPPORTS_CHORUS_PLANT,
        block::SUPPORTS_CRIMSON_FUNGUS,
        block::SUPPORTS_CRIMSON_ROOTS,
        block::SUPPORTS_CROPS,
        block::SUPPORTS_DRY_VEGETATION,
        block::SUPPORTS_LILY_PAD,
        block::SUPPORTS_NETHER_SPROUTS,
        block::SUPPORTS_SMALL_DRIPLEAF,
        block::SUPPORTS_SUGAR_CANE,
        block::SUPPORTS_SUGAR_CANE_ADJACENTLY,
        block::SUPPORTS_VEGETATION,
        block::SUPPORTS_WARPED_FUNGUS,
        block::SUPPORTS_WARPED_ROOTS,
        block::SUPPORT_OVERRIDE_SNOW_LAYER,
        block::UNCARVABLE,
        block::WALLS,
        block::WALL_CORALS,
        block::WALL_POST_OVERRIDE,
        block::WALL_SIGNS,
        block::WOODEN_FENCES,
        fluid::WATER,
        fluid::LAVA,
    ];
    // Extract measures these predicates on whole states. Membership alone
    // cannot recover the result for a previously excluded state.
    const BAKED_FLAGS: &[TagKey] = &[
        block::BLOCKS_MOTION,
        block::BLOCKS_MOTION_IN_HEIGHTMAP,
        block::BLOCKS_MOTION_IN_HEIGHTMAP_NO_LEAVES,
        block::REPLACEABLE,
        block::CAUSES_SUFFOCATION,
        block::CAMPFIRES,
        block::DEFAULT_IMMUNE_TO,
    ];
    let membership = |&key| (key, false);
    for (key, ordered) in READS
        .iter()
        .map(membership)
        .chain(crate::WORLDGEN_TAGS.iter().copied())
        .chain(BAKED_FLAGS.iter().map(membership))
    {
        let tags = &next.tags[usize::from(key.registry)];
        let at = usize::from(key.index);
        let changed = if ordered {
            next.ids(key) != BAKED.ids(key)
        } else {
            next.sorted(key) != BAKED.sorted(key)
        };
        if !tags.tags[at].present() || changed {
            let path = bake::tag_dir(tags.registry);
            let file = glowberry_bake::resource_path(&path, tags.name(at));
            let packs: Vec<_> = layers
                .iter()
                .filter(|layer| {
                    layer.hides.is_some()
                        || layer.files.keys().any(|name| {
                            split(name).is_some_and(|(_, rest)| rest.starts_with(&path))
                        })
                })
                .map(|layer| layer.pack.as_str())
                .collect();
            let reason = if BAKED_FLAGS.contains(&key) {
                "the server uses fixed block state flags for it"
            } else {
                "world generation reads it"
            };
            return Err(Error::new(format!(
                "data packs [{}] cannot change {file} because {reason}",
                packs.join(", ")
            )));
        }
    }
    Ok(())
}

/// Every registry's tags with the packs applied. A registry no pack touches
/// keeps its baked table.
fn tables(
    stock: &BTreeMap<String, Vec<u8>>,
    below: &[Layer],
    above: &[Layer],
    kept: &Kept,
    bytes: &mut usize,
) -> Result<Vec<Table>, Error> {
    let dirs: Vec<String> = BAKED
        .tags
        .iter()
        .map(|tags| bake::tag_dir(tags.registry) + "/")
        .collect();
    // Registry folders nest, so the longest match is the right one.
    let place = |path: &str| {
        let (namespace, rest) = split(path)?;
        let (registry, name) = dirs
            .iter()
            .enumerate()
            .filter_map(|(at, dir)| Some((at, rest.strip_prefix(dir.as_str())?)))
            .min_by_key(|(_, name)| name.len())?;
        Some((
            registry,
            format!("{namespace}:{}", name.strip_suffix(".json")?),
        ))
    };

    let mut changed = vec![false; dirs.len()];
    let mut stacks: Vec<BTreeMap<String, Vec<Entry<'_>>>> =
        dirs.iter().map(|_| BTreeMap::new()).collect();
    let layers = (below.iter().map(Some))
        .chain([None])
        .chain(above.iter().map(Some));
    for layer in layers {
        let (files, pack) = match layer {
            Some(layer) => (&layer.files, layer.pack.as_str()),
            None => (stock, "vanilla"),
        };
        if let Some(hides) = layer.and_then(|layer| layer.hides.as_ref()) {
            for (at, tags) in stacks.iter_mut().enumerate() {
                let before = tags.len();
                tags.retain(|name, _| {
                    let (namespace, name) = name.split_once(':').expect("a full name");
                    !hides(namespace, &format!("{}{name}.json", dirs[at]))
                });
                changed[at] |= tags.len() != before;
            }
        }
        for (path, bytes) in files {
            let Some((at, name)) = place(path) else {
                continue;
            };
            changed[at] |= layer.is_some();
            let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
            let doc = serde_json::from_slice::<Value>(bytes);
            let unreadable =
                || error!("data pack {pack} has a tag file that can't be read: {path}");
            // Vanilla has no tag at all for a file that isn't JSON. One that
            // stops short or makes no sense leaves its tag there, empty.
            if doc.as_ref().is_err_and(serde_json::Error::is_syntax) {
                unreadable();
                continue;
            }
            let entries = stacks[at].entry(name).or_default();
            match doc.ok().and_then(|doc| read_tag(&doc, pack)) {
                Some((replace, new)) => {
                    if replace {
                        entries.clear();
                    }
                    entries.extend(new);
                }
                None => unreadable(),
            }
        }
    }

    // An entry loaded at startup can outlive its pack. A new client
    // still needs every tag that entry refers to, even when now empty.
    if kept.names.iter().any(|names| !names.is_empty()) {
        let data = bake::content();
        for reference in data.slice(data.registry_tags) {
            let [registry, name, _] = reference.map(|text| data.str(text));
            if let Some(key) = TagKey::lookup(registry, name) {
                stacks[usize::from(key.registry)]
                    .entry(name.to_owned())
                    .or_default();
            }
        }
    }

    let mut size = 0;
    let mut next = Vec::with_capacity(stacks.len());
    for (at, stack) in stacks.iter().enumerate() {
        let baked = &BAKED.tags[at];
        // Once packs have added a tag here, its place is kept even without
        // them, since something may still hold its key.
        let extended = !kept.names[at].is_empty();
        if !changed[at] && !extended {
            size += baked.members.len().min(1 << 16);
            next.push(Table::Known(*baked));
            continue;
        }
        let tags = resolve(baked.registry, stack)?;
        size += tags
            .iter()
            .map(|(name, ids)| name.len() + 8 + ids.as_ref().map_or(0, |ids| ids.len() * 3))
            .sum::<usize>();
        if size > TAG_BYTES {
            return Err(Error::new(format!(
                "the tags for {} hold more than a client can be sent",
                baked.registry
            )));
        }
        next.push(table(at, tags, kept, bytes)?);
    }
    Ok(next)
}

/// Works out each tag's members, dropping a tag that requires something that
/// isn't there. Tags are taken by name and the ones they refer to come first.
/// In a loop of references, the one that closes it finds nothing yet.
fn resolve(
    registry: &str,
    stack: &BTreeMap<String, Vec<Entry<'_>>>,
) -> Result<Vec<(String, Members)>, Error> {
    let static_registry = StaticRegistry::get(registry);
    let synced = SyncedRegistry::get(registry);
    let id_of = |name: &str| {
        static_registry
            .and_then(|r| r.id_of(name))
            .or_else(|| synced.and_then(|r| r.id_of(name)))
            .and_then(|id| u16::try_from(id).ok())
    };
    let strict =
        synced.is_some() && crate::registries::is_open(&crate::bake::registry_dir(registry));
    resolve_ids(registry, stack, id_of, strict, usize::MAX)
}

fn resolve_ids(
    registry: &str,
    stack: &BTreeMap<String, Vec<Entry<'_>>>,
    id_of: impl Fn(&str) -> Option<u16>,
    strict: bool,
    mut work: usize,
) -> Result<Vec<(String, Members)>, Error> {
    let index: HashMap<&str, usize> = stack.keys().map(String::as_str).zip(0..).collect();
    let entries: Vec<_> = stack.values().collect();
    let names: Vec<_> = stack.keys().collect();
    let mut done: Vec<Members> = (0..names.len()).map(|_| None).collect();
    let mut seen = vec![false; names.len()];
    // Which tag last took each entry, to keep only the first of a repeat.
    let mut taken: Vec<u32> = Vec::new();
    let mut total = 0;
    let mut path = Vec::new();
    for root in 0..names.len() {
        if seen[root] {
            continue;
        }
        seen[root] = true;
        path.push((root, 0));
        while let Some((tag, at)) = path.last_mut() {
            let tag = *tag;
            if let Some(entry) = entries[tag].get(*at) {
                *at += 1;
                if entry.tag
                    && let Some(&next) = index.get(entry.id.as_str())
                    && !seen[next]
                {
                    seen[next] = true;
                    path.push((next, 0));
                }
                continue;
            }
            path.pop();
            let mut members = Vec::new();
            let mut missing = Vec::new();
            let mut add = |id: u16, members: &mut Vec<u16>| {
                let slot = usize::from(id);
                if slot >= taken.len() {
                    taken.resize(slot + 1, 0);
                }
                if taken[slot] != tag as u32 + 1 {
                    taken[slot] = tag as u32 + 1;
                    members.push(id);
                }
            };
            for entry in entries[tag] {
                if entry.tag {
                    match index
                        .get(entry.id.as_str())
                        .and_then(|&at| done[at].as_ref())
                    {
                        Some(ids) => {
                            work = work.checked_sub(ids.len()).ok_or_else(|| {
                                Error::new(format!(
                                    "{}: too many nested tag entries",
                                    glowberry_bake::resource_path(
                                        &bake::tag_dir(registry),
                                        names[tag]
                                    )
                                ))
                            })?;
                            for &id in ids {
                                add(id, &mut members);
                            }
                        }
                        None if entry.required => missing.push(entry),
                        None => {}
                    }
                } else {
                    match id_of(&entry.id) {
                        Some(id) => add(id, &mut members),
                        None if entry.required => missing.push(entry),
                        None => {}
                    }
                }
            }
            if missing.is_empty() {
                total += members.len();
                if total * 3 > TAG_BYTES {
                    return Err(Error::new(format!(
                        "the tags for {registry} hold more than a client can be sent"
                    )));
                }
                done[tag] = Some(members);
            } else {
                let list: Vec<_> = missing
                    .iter()
                    .take(8)
                    .map(|entry| {
                        let mark = if entry.tag { "#" } else { "" };
                        format!("{mark}{} (from {})", entry.id, entry.pack)
                    })
                    .collect();
                if strict {
                    let path =
                        glowberry_bake::resource_path(&crate::bake::tag_dir(registry), names[tag]);
                    return Err(Error::new(format!("{path}: missing {}", list.join(", "))));
                }
                error!(
                    "leaving out the {registry} tag {}, which needs {}",
                    names[tag],
                    list.join(", ")
                );
            }
        }
    }
    Ok(stack.keys().cloned().zip(done).collect())
}

/// Whether two tables say the same, whatever places they keep for tags that
/// aren't there.
fn same_tags<'a>(a: &RegistryTags<'a>, b: &RegistryTags<'a>) -> bool {
    let members = |tags: &RegistryTags<'a>, index: usize| {
        let tag = tags.tags.get(index).filter(|tag| tag.present())?;
        Some(tags.members(tag, tag.ordered))
    };
    (0..a.tags.len().max(b.tags.len())).all(|index| members(a, index) == members(b, index))
}

/// Lays one registry's tags out, unless the same table is already baked in or
/// kept.
fn table(
    at: usize,
    tags: Vec<(String, Members)>,
    kept: &Kept,
    bytes: &mut usize,
) -> Result<Table, Error> {
    let baked = &BAKED.tags[at];
    let mut members = BTreeMap::new();
    let mut new = Vec::new();
    {
        let known: HashMap<&str, usize> = kept.names[at]
            .iter()
            .map(String::as_str)
            .zip(baked.tags.len()..)
            .collect();
        for (name, ids) in tags {
            let index = match baked
                .find(&name)
                .or_else(|| known.get(name.as_str()).copied())
            {
                Some(index) => index,
                None if ids.is_none() => continue,
                None => {
                    new.push(name);
                    baked.tags.len() + known.len() + new.len() - 1
                }
            };
            members.insert(index, ids);
        }
    }
    let count = baked.tags.len() + kept.names[at].len() + new.len();
    if count > usize::from(u16::MAX) || new.iter().any(|name| name.len() >= 1 << 15) {
        return Err(Error::new(format!(
            "too many tags, or too long a name, for {}",
            baked.registry
        )));
    }
    let added: Vec<&str> = kept.names[at]
        .iter()
        .chain(&new)
        .map(String::as_str)
        .collect();
    let mut table = Vec::with_capacity(count);
    let mut ids = Vec::new();
    let mut names = String::new();
    for index in 0..count {
        let (name, name_len) = match index.checked_sub(baked.tags.len()) {
            None => {
                let tag = &baked.tags[index];
                (tag.name, tag.name_len)
            }
            Some(at) => {
                let start = names.len() as u32;
                names.push_str(added[at]);
                (start, added[at].len() as u16)
            }
        };
        let own = members.remove(&index).flatten();
        let absent = if own.is_some() { 0 } else { Tag::ABSENT };
        let own = own.unwrap_or_default();
        let ordered = ids.len() as u32;
        ids.extend_from_slice(&own);
        let sorted = if own.is_sorted() {
            ordered
        } else {
            let start = ids.len();
            ids.extend_from_slice(&own);
            ids[start..].sort_unstable();
            start as u32
        };
        table.push(Tag {
            name,
            name_len: name_len | absent,
            len: own.len() as u16,
            ordered,
            sorted,
        });
    }
    let candidate = |tags: &RegistryTags<'_>| {
        tags.tags.len() == table.len()
            && tags.names == names
            && tags.tags.iter().zip(&table).all(|(known, new)| {
                known.present() == new.present()
                    && tags.members(known, known.ordered)
                        == &ids[new.ordered as usize..][..usize::from(new.len)]
            })
    };
    if candidate(baked) {
        return Ok(Table::Known(*baked));
    }
    if let Some((_, known)) = kept
        .tags
        .iter()
        .find(|(registry, known)| *registry == at && candidate(known))
    {
        return Ok(Table::Known(*known));
    }
    let mut by_name: Vec<u16> = (0..added.len())
        .map(|index| (baked.tags.len() + index) as u16)
        .collect();
    by_name.sort_unstable_by_key(|&index| added[usize::from(index) - baked.tags.len()]);
    let size = size_of_val(&table[..])
        + size_of_val(&ids[..])
        + size_of_val(&by_name[..])
        + names.len()
        + new
            .iter()
            .map(|name| name.len() + size_of::<String>())
            .sum::<usize>();
    room(bytes, size)?;
    Ok(Table::New {
        registry: baked.registry,
        tags: table,
        members: ids,
        names,
        by_name,
        added: new,
    })
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use super::*;
    use crate::ItemId;

    const ITEM: &str = "minecraft:item";
    const RECIPE: &str = "data/t/recipe/made.json";
    const ADVANCEMENT: &str = "data/t/advancement/kept.json";

    /// A pack with a new tag, a recipe and an advancement, and one file more
    /// or in place of its own.
    fn pack(path: &str, body: &str) -> Vec<Layer> {
        let recipe = r##"{"type": "minecraft:crafting_shapeless",
            "ingredients": ["#t:new"], "result": {"id": "minecraft:diamond"}}"##;
        let advancement = r#"{"criteria": {"a": {"trigger": "minecraft:impossible"}}}"#;
        let files = [
            ("data/t/tags/item/new.json", r#"{"values": ["apple"]}"#),
            (RECIPE, recipe),
            (ADVANCEMENT, advancement),
            (path, body),
        ];
        vec![Layer {
            pack: "p".into(),
            files: files
                .map(|(path, body)| (path.to_owned(), body.into()))
                .into(),
            hides: None,
        }]
    }

    fn good() -> Vec<Layer> {
        pack("data/t/tags/item/new.json", r#"{"values": ["apple"]}"#)
    }

    /// How much is kept, and how many of each thing.
    fn holding() -> (usize, Vec<usize>, [usize; 6]) {
        let kept = kept();
        let names = kept.names.iter().map(Vec::len).collect();
        let cooking = COOKING.lock().unwrap().len();
        let counts = [
            kept.tags.len(),
            kept.recipes.len(),
            kept.advancements.len(),
            kept.definitions.len(),
            kept.generations.len(),
            cooking,
        ];
        (kept.bytes, names, counts)
    }

    /// Nothing else in this crate's tests keeps any tables, and this one
    /// swaps none in.
    #[test]
    fn a_reload_that_fails_at_any_step_keeps_nothing() {
        let before = holding();
        let refuse = |layers, why: &str| {
            let error = prepare(layers, 0, || Ok(())).err().expect(why).to_string();
            assert!(error.contains(why), "{error}");
            assert_eq!(holding(), before, "{why}");
        };
        // In the last registry, after the new item tag has been laid out.
        let last = bake::tag_dir(BAKED.tags.last().unwrap().registry);
        let long = format!("data/t/{last}/{}.json", "a".repeat(1 << 15));
        refuse(pack(&long, r#"{"values": []}"#), "too long a name");
        let recipe = r#"{"type": "minecraft:crafting_shapeless",
            "ingredients": ["apple"], "result": {"id": "minecraft:nothing"}}"#;
        refuse(pack(RECIPE, recipe), "t:made");
        let advancement = r#"{"parent": "t:gone",
            "criteria": {"a": {"trigger": "minecraft:impossible"}}}"#;
        refuse(pack(ADVANCEMENT, advancement), "t:kept");
        let set = "data/minecraft/trade_set/farmer/level_1.json";
        refuse(pack(set, r#"{"amount":33,"trades":[]}"#), set);
        let many = vec!["farmer/1/wheat_emerald"; 257];
        let large = serde_json::json!({"amount":1, "trades": many});
        refuse(pack(set, &large.to_string()), "too many trades");
        let trade = "data/t/villager_trade/large.json";
        refuse(pack(trade, &" ".repeat(65537)), trade);
        let refused = prepare(good(), 0, || Err::<(), _>(Error::new("no")));
        assert_eq!(refused.err().unwrap().to_string(), "no");
        assert_eq!(holding(), before);
        let panicked = catch_unwind(AssertUnwindSafe(|| {
            prepare(good(), 0, || -> Result<(), Error> {
                panic!("a check that panics")
            })
        }));
        assert!(panicked.is_err() && previewed(ITEM, "t:new").is_none());
        assert_eq!(holding(), before);

        // Room for each part in turn but not for the next.
        let staged = stage(&good(), 0, &kept(), false).unwrap();
        let Some(Records::New(_, recipes)) = &staged.recipes else {
            panic!("the recipes are new")
        };
        let Some(Records::New(_, advancements)) = &staged.advancements else {
            panic!("the advancements are new")
        };
        let whole = staged.bytes - before.0;
        let generation = size_of::<Generation<'_>>();
        let tags = whole - recipes.size() - advancements.size() - generation;
        for room in [
            0,
            tags,
            tags + recipes.size(),
            whole - generation,
            whole - 1,
        ] {
            kept().bytes = ROOM - room;
            let full = holding();
            let error = prepare(good(), 0, || Ok(())).err().expect("no room");
            assert!(error.to_string().contains("Restart it"), "{error}");
            assert_eq!(holding(), full, "with {room} bytes left of {whole}");
        }

        // Exactly enough, and the tag gets the index it would have had.
        kept().bytes = ROOM - whole;
        let apple = ItemId::from_name("apple").unwrap().0;
        let (prepared, key) = prepare(good(), 0, || {
            let key = TagKey::lookup(ITEM, "t:new").expect("the preview has the name");
            assert!(key.ids().is_empty() && !key.contains(apple) && key.name().is_empty());
            Ok(key)
        })
        .unwrap();
        let at = usize::from(key.registry);
        assert_eq!(usize::from(key.index), BAKED.tags[at].tags.len());
        assert_eq!(prepared.0.ids(key), [apple]);
        assert_eq!(prepared.0.tags[at].name(key.index.into()), "t:new");
        assert_eq!(kept_bytes(), ROOM);
        assert!(TagKey::lookup(ITEM, "t:new").is_none(), "not in use yet");
        // The same again fits, as it is all there.
        let (again, ()) = prepare(good(), 0, || Ok(())).unwrap();
        assert!(std::ptr::eq(again.0, prepared.0));
    }
}
