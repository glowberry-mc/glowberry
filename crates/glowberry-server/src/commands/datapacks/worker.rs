//! The thread that looks through the packs, and what the game does with what
//! it finds.

use glowberry_data::reload::{self, Prepared};
use tracing::{error, warn};

use super::{super::functions::Library, *};
use crate::packs::{CreateError, Folders, Lists, Loaded, Look, Packs, Refusal, Saved, Selection};

/// Tables ready to swap in, and the packs they came from.
pub(super) struct Fresh {
    tables: Prepared,
    functions: Option<Library>,
    templates: std::collections::BTreeMap<String, Vec<u8>>,
    packs: Packs,
    lists: Option<Lists>,
    /// The packs change something that is only read as the server starts.
    restart: Option<String>,
}

pub(super) enum Answer {
    Reloaded(Result<Fresh, String>),
    Listed {
        packs: Packs,
        enabled: bool,
        available: bool,
    },
    /// A pack turned on or off.
    Turned {
        pack: Listed,
        on: bool,
        /// How many are on now.
        count: i32,
        fresh: Result<Fresh, String>,
    },
    Refused(Refusal),
    Created {
        name: String,
        result: Result<(), CreateError>,
    },
}

/// What the thread takes with it.
struct Work {
    folders: Folders,
    saved: Saved,
    /// What the last look through the folders found.
    known: Packs,
    /// Names the packs' registry entries in use.
    entries: Option<[u8; 20]>,
    dispatcher: Arc<Dispatcher>,
    level: u8,
}

pub(super) fn start(game: &Game, ask: Ask) -> Stage {
    let Some(folders) = game.world.pack_folders() else {
        return Stage::Folderless(ask);
    };
    let work = Work {
        folders,
        saved: game.world.saved_packs(),
        known: game.world.packs().clone(),
        entries: game.world.pack_entries(),
        dispatcher: Arc::clone(&game.commands.dispatcher),
        level: game.shared.config.function_permission_level,
    };
    let mobs = game.world.weak_mobs();
    let thread = std::thread::Builder::new()
        .name("packs".into())
        .spawn(move || {
            tables::bind_mobs(mobs);
            work.run(ask)
        });
    match thread {
        Ok(thread) => Stage::Working(thread),
        Err(error) => Stage::Done(Box::new(Answer::Reloaded(Err(format!(
            "can't start a thread for the data packs: {error}"
        ))))),
    }
}

impl Work {
    fn run(self, ask: Ask) -> Answer {
        match ask {
            Ask::Reload => {
                Answer::Reloaded(self.find(Look::Load).and_then(|packs| self.load(&packs)))
            }
            Ask::List { enabled, available } => match self.find(Look::List) {
                Ok(selection) => Answer::Listed {
                    packs: selection.packs(),
                    enabled,
                    available,
                },
                Err(reason) => Answer::Refused(Refusal::Plain(reason)),
            },
            Ask::Enable { id, place } => self.turn(id, true, |packs, id| packs.enable(id, &place)),
            Ask::Disable { id } => self.turn(id, false, |packs, id| packs.disable(id)),
            Ask::Create { name, description } => Answer::Created {
                result: packs::create(&self.folders.world, &name, description),
                name,
            },
        }
    }

    fn find(&self, look: Look<'_>) -> Result<Selection, String> {
        packs::find(&self.folders, self.saved.clone(), look)
    }

    /// Turns a pack on or off.
    fn turn(
        &self,
        id: String,
        on: bool,
        change: impl FnOnce(&mut Selection, &str) -> Result<(), Refusal>,
    ) -> Answer {
        let mut selection = match self.find(Look::Known(&self.known)) {
            Ok(selection) => selection,
            Err(reason) => return Answer::Refused(Refusal::Plain(reason)),
        };
        if let Err(refusal) = change(&mut selection, &id) {
            return Answer::Refused(refusal);
        }
        Answer::Turned {
            // Vanilla shows the pack in green either way.
            pack: Listed::new(&id, selection.origin(&id), true),
            on,
            count: selection.packs().enabled().count() as i32,
            fresh: self.load(&selection),
        }
    }

    fn load(&self, selection: &Selection) -> Result<Fresh, String> {
        let loaded = Loaded::read(selection)?;
        let restart = loaded.registries.needs_restart(self.entries);
        // Validate the next start without registering levels or writing markers.
        // Vanilla still reloads recipes, functions and tags on a bad dimension.
        let dimension_error = if restart {
            loaded.registries.dimensions(&self.folders.world).err()
        } else {
            None
        };
        let Loaded {
            layers,
            below,
            functions,
            templates,
            ..
        } = loaded;
        // Commands can name tags the packs add.
        let functions = || {
            // The entries stay live even if the pack supplying their tags goes.
            glowberry_data::registries::check_tags().map_err(glowberry_bake::Error::new)?;
            tables::check()?;
            Ok(Library::load(&functions, &self.dispatcher, self.level))
        };
        let (tables, functions, trades_changed) = reload::prepare_reload(layers, below, functions)
            .map_err(|error| {
                if restart {
                    format!("{error}. Restart the server to load changed registry entries.")
                } else {
                    error.to_string()
                }
            })?;
        Ok(Fresh {
            tables,
            functions,
            templates,
            packs: selection.packs(),
            lists: selection.lists(),
            restart: (restart || trades_changed).then(|| match dimension_error {
                Some(reason) => format!("Fix before restarting: {reason}"),
                None => {
                    "The packs change what is only read as the server starts, such as enchantments \
                    and damage types. Restart the server to apply that."
                        .into()
                }
            }),
        })
    }
}

impl Answer {
    /// The panic itself has been logged.
    pub(super) fn panicked() -> Self {
        Self::Reloaded(Err(
            "reading the data packs failed. The server's log says why".into(),
        ))
    }

    pub(super) fn apply(self, game: &mut Game, source: Option<Sender>) -> Outcome {
        match self {
            Self::Reloaded(fresh) => {
                swap(game, source, fresh);
                Ok(0)
            }
            Self::Listed {
                packs,
                enabled,
                available,
            } => {
                game.world.set_packs(packs);
                Ok(source.map_or(0, |source| show(game, source, enabled, available)))
            }
            Self::Turned {
                pack,
                on,
                count,
                fresh,
            } => {
                if let Some(source) = source {
                    let key = if on {
                        "commands.datapack.modify.enable"
                    } else {
                        "commands.datapack.modify.disable"
                    };
                    feedback(game, source, Text::translate(key, [link(&pack).into()]));
                }
                swap(game, source, fresh);
                Ok(count)
            }
            Self::Refused(refusal) => Err(refused(refusal)),
            Self::Created { name, result } => {
                let args = [name.into()];
                let key = match result {
                    Ok(()) => {
                        if let Some(source) = source {
                            let key = "commands.datapack.create.success";
                            feedback(game, source, Text::translate(key, args));
                        }
                        return Ok(1);
                    }
                    Err(CreateError::Name) => "commands.datapack.create.invalid_name",
                    Err(CreateError::FullName) => "commands.datapack.create.invalid_full_name",
                    Err(CreateError::Exists) => "commands.datapack.create.already_exists",
                    Err(CreateError::Io) => "commands.datapack.create.io_failure",
                };
                Err(CommandError::with_args(key, args, None))
            }
        }
    }
}

fn refused(refusal: Refusal) -> CommandError {
    let (key, args) = match refusal {
        Refusal::Unknown(id) => ("commands.datapack.unknown", vec![id.into()]),
        Refusal::AlreadyOn(id) => ("commands.datapack.enable.failed", vec![id.into()]),
        Refusal::Off(id) => ("commands.datapack.disable.failed", vec![id.into()]),
        Refusal::NoFlags(id, flags) => (
            "commands.datapack.enable.failed.no_flags",
            vec![id.into(), flags.into()],
        ),
        Refusal::Feature(id) => ("commands.datapack.disable.failed.feature", vec![id.into()]),
        Refusal::Plain(reason) => return plain(reason),
    };
    CommandError::with_args(key, args, None)
}

/// Puts what was loaded in use, or says why there is nothing to put.
fn swap(game: &mut Game, source: Option<Sender>, fresh: Result<Fresh, String>) {
    let red = |text: Text| Text::default().color("red").append(text);
    let fresh = match fresh {
        Ok(fresh) => fresh,
        Err(reason) => {
            error!("couldn't load the data packs, keeping what was there: {reason}");
            if let Some(source) = source {
                source.complain(game, red(Text::translate("commands.reload.failure", [])));
                source.complain(game, red(Text::plain(reason)));
            }
            crate::memory::trim();
            return;
        }
    };
    game.world.set_packs(fresh.packs);
    if let Some(lists) = &fresh.lists {
        game.world.set_pack_lists(lists);
    }
    game.world.structures().set_templates(fresh.templates);
    game.swap_tables(fresh.tables);
    hold_load(game);
    functions::replace(game, fresh.functions);
    if let Some(text) = fresh.restart {
        warn!("{text}");
        if let Some(source) = source {
            source.complain(game, red(Text::plain(text)));
        }
    }
    crate::memory::trim();
}
