//! Which of the packs found are on, and in what order.
//!
//! `level.dat` holds the lists. Packs in `mods/` stay out of it: they are
//! always on and sit directly above vanilla's own.

use glowberry_data::packs::experiment_packs;
use tracing::{info, warn};

use super::{
    CARTS, Features, Found, Listed, Lists, Look, Origin, Packs, Place, TRADES, VANILLA, WIRES,
};

/// Why a pack can't be turned on or off.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    Unknown(String),
    AlreadyOn(String),
    /// Also for a pack named as a place that isn't on.
    Off(String),
    /// The features the world lacks.
    NoFlags(String, String),
    /// It comes with a feature the world has.
    Feature(String),
    /// Something only Glowberry refuses, in words.
    Plain(String),
}

impl From<String> for Refusal {
    fn from(reason: String) -> Self {
        Self::Plain(reason)
    }
}

/// What the world has saved about its packs.
#[derive(Clone, Debug, Default)]
pub struct Saved {
    pub lists: Option<Lists>,
    pub features: Features,
}

/// A pack in the order `level.dat` keeps.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    Vanilla,
    Flag(&'static str),
    Trades,
    /// One of the world's own, by its place among those found.
    World(usize),
}

pub(super) enum Input<'a> {
    Vanilla,
    Trades,
    Folder(&'a Found),
}

pub struct Selection {
    mods: Vec<Found>,
    /// The world's packs, on or off, in id order.
    world: Vec<Found>,
    /// Those that are on, lowest first.
    on: Vec<Slot>,
    features: Features,
    /// Whether `level.dat` has lists at all.
    listed: bool,
    /// Nothing is on and vanilla is turned off. Vanilla's pack is used all
    /// the same, and the choice stays in `level.dat`.
    fallback: bool,
    /// Packs an earlier look found that are no longer there, and whether they
    /// were on. Vanilla remembers them until the next look.
    gone: Vec<(String, bool)>,
}

impl Selection {
    /// The saved order first, then packs seen for the first time, by id.
    pub fn new(
        saved: Saved,
        mods: Vec<Found>,
        mut world: Vec<Found>,
        look: Look<'_>,
    ) -> Result<Self, String> {
        let mut gone = Vec::new();
        if let Look::Known(packs) = look {
            world.retain(|pack| packs.knows(&pack.id));
            let own = packs
                .listed
                .iter()
                .filter(|pack| pack.origin == Origin::World);
            let missing = own.filter(|pack| world.iter().all(|found| found.id != pack.id));
            gone.extend(missing.map(|pack| (pack.id.to_string(), pack.enabled)));
        }
        let Saved { lists, features } = saved;
        let listed = lists.is_some();
        let Lists { enabled, disabled } = lists.unwrap_or_else(|| Lists {
            enabled: vec![VANILLA.to_owned()],
            disabled: Vec::new(),
        });
        if let Some(experiment) = enabled.iter().find(|id| {
            !matches!(id.as_str(), CARTS | TRADES | WIRES)
                && experiment_packs().any(|pack| pack == *id)
        }) {
            return Err(format!(
                "this world turns on the experimental data pack {experiment}, which Glowberry \
                 doesn't have"
            ));
        }
        let mut selection = Self {
            mods,
            world,
            on: Vec::new(),
            features,
            listed,
            fallback: false,
            gone,
        };
        for id in &enabled {
            let slot = match id.as_str() {
                VANILLA => Slot::Vanilla,
                CARTS if features.carts => Slot::Flag(CARTS),
                WIRES if features.wires => Slot::Flag(WIRES),
                TRADES if features.trades => Slot::Trades,
                CARTS | TRADES | WIRES => continue,
                _ => match selection.find(id) {
                    Some(at) => Slot::World(at),
                    None => {
                        if matches!(look, Look::Load) {
                            warn!("data pack {id} is missing");
                        }
                        continue;
                    }
                },
            };
            if !selection.on.contains(&slot) && selection.missing(slot).is_none() {
                selection.on.push(slot);
            }
        }
        if matches!(look, Look::Load) {
            for at in 0..selection.world.len() {
                let slot = Slot::World(at);
                let id = &selection.world[at].id;
                if selection.on.contains(&slot) || disabled.contains(id) {
                    continue;
                }
                if let Some(flags) = selection.missing(slot) {
                    warn!("data pack {id} needs {flags}, which this world doesn't have");
                    continue;
                }
                info!("found new data pack {id}, turning it on");
                selection.on.push(slot);
            }
        }
        if !selection.on.contains(&Slot::Vanilla) {
            // Vanilla's own pack goes on top when no list mentions it.
            if !disabled.iter().any(|id| id == VANILLA) {
                selection.on.push(Slot::Vanilla);
            } else if selection.on.is_empty() {
                selection.on.push(Slot::Vanilla);
                selection.fallback = true;
            } else {
                return Err(
                    "this world turns vanilla's own data pack off, which Glowberry can't do".into(),
                );
            }
        }
        Ok(selection)
    }

    fn find(&self, id: &str) -> Option<usize> {
        self.world.iter().position(|pack| pack.id == id)
    }

    /// The features a pack needs and the world doesn't have.
    fn missing(&self, slot: Slot) -> Option<String> {
        let Slot::World(at) = slot else { return None };
        let missing: Vec<_> = self.world[at]
            .meta
            .features
            .iter()
            .filter(|flag| {
                !flag
                    .strip_prefix("minecraft:")
                    .is_some_and(|id| self.features.allows(id))
            })
            .map(String::as_str)
            .collect();
        (!missing.is_empty()).then(|| missing.join(", "))
    }

    /// The slot an id in a command names.
    fn named(&self, id: &str) -> Result<Slot, Refusal> {
        match id {
            VANILLA => Ok(Slot::Vanilla),
            CARTS => Ok(Slot::Flag(CARTS)),
            WIRES => Ok(Slot::Flag(WIRES)),
            TRADES => Ok(Slot::Trades),
            _ => match self.find(id) {
                Some(at) => Ok(Slot::World(at)),
                None => Err(Refusal::Unknown(id.to_owned())),
            },
        }
    }

    fn is_global(&self, id: &str) -> bool {
        self.mods.iter().any(|pack| pack.id == id)
    }

    pub fn enable(&mut self, id: &str, place: &Place) -> Result<(), Refusal> {
        if self.is_global(id) {
            return Err(Refusal::AlreadyOn(id.to_owned()));
        }
        // Experiments ship with the game but only come on with a new world.
        if experiment_packs().any(|pack| pack == id) && !self.features.allows(id) {
            return Err(Refusal::NoFlags(id.to_owned(), format!("minecraft:{id}")));
        }
        let slot = self.named(id)?;
        if self.on.contains(&slot) {
            return Err(Refusal::AlreadyOn(id.to_owned()));
        }
        if let Some(flags) = self.missing(slot) {
            return Err(Refusal::NoFlags(id.to_owned(), flags));
        }
        let beside = |other: &String| {
            if self.is_global(other) {
                return Err(Refusal::Plain(format!(
                    "{other} is on for every world and stays right above vanilla. Name another \
                     pack"
                )));
            }
            if experiment_packs().any(|pack| pack == other) && !self.features.allows(other) {
                return Err(Refusal::Off(other.clone()));
            }
            let slot = self.named(other)?;
            let at = self.on.iter().position(|on| *on == slot);
            at.ok_or_else(|| Refusal::Off(other.clone()))
        };
        let at = match place {
            Place::First => 0,
            Place::Last => self.on.len(),
            Place::Before(other) => beside(other)?,
            Place::After(other) => beside(other)? + 1,
        };
        self.on.insert(at, slot);
        self.fallback = false;
        Ok(())
    }

    pub fn disable(&mut self, id: &str) -> Result<(), Refusal> {
        if self.is_global(id) {
            return Err(Refusal::Plain(format!(
                "{id} is on for every world. Take it out of the mods folder and restart to turn \
                 it off"
            )));
        }
        if !self.features.allows(id) && experiment_packs().any(|pack| pack == id) {
            return Err(Refusal::Off(id.to_owned()));
        }
        if let Some((_, on)) = self.gone.iter_mut().find(|(gone, _)| gone == id) {
            let on = std::mem::take(on);
            return on.then_some(()).ok_or_else(|| Refusal::Off(id.to_owned()));
        }
        let slot = self.named(id)?;
        let Some(at) = self.on.iter().position(|on| *on == slot) else {
            return Err(Refusal::Off(id.to_owned()));
        };
        match slot {
            Slot::Vanilla => Err(Refusal::Plain(
                "Glowberry can't run without vanilla's own data pack".into(),
            )),
            Slot::Flag(_) | Slot::Trades => Err(Refusal::Feature(id.to_owned())),
            Slot::World(_) => {
                self.on.remove(at);
                Ok(())
            }
        }
    }

    /// Where a pack that can be turned on or off comes from.
    pub fn origin(&self, id: &str) -> Origin {
        match id {
            VANILLA => Origin::Builtin,
            CARTS | TRADES | WIRES => Origin::Feature,
            _ => Origin::World,
        }
    }

    /// The packs with content, lowest first.
    pub(super) fn enabled(&self) -> impl Iterator<Item = Input<'_>> {
        self.on
            .iter()
            .filter(|slot| !matches!(slot, Slot::Flag(_)))
            .flat_map(|&slot| {
                let (own, above) = match slot {
                    Slot::World(at) => (Input::Folder(&self.world[at]), &[][..]),
                    Slot::Trades => (Input::Trades, &[][..]),
                    _ => (Input::Vanilla, &self.mods[..]),
                };
                std::iter::once(own).chain(above.iter().map(Input::Folder))
            })
    }

    fn id(&self, slot: Slot) -> &str {
        match slot {
            Slot::Vanilla => VANILLA,
            Slot::Flag(id) => id,
            Slot::Trades => TRADES,
            Slot::World(at) => &self.world[at].id,
        }
    }

    /// The world's packs that are off.
    fn off(&self) -> impl Iterator<Item = (Slot, &Found)> {
        self.world
            .iter()
            .enumerate()
            .map(|(at, pack)| (Slot::World(at), pack))
            .filter(|(slot, _)| !self.on.contains(slot))
    }

    /// Packs that are off and no longer there. One that was on is left out of
    /// both lists, so that it comes back on with its files.
    fn forgotten(&self) -> impl Iterator<Item = &str> {
        let off = self.gone.iter().filter(|(_, on)| !on);
        off.map(|(id, _)| id.as_str())
    }

    /// What `level.dat` should say. `None` leaves it as it is, which keeps a
    /// stock world's without the lists.
    pub fn lists(&self) -> Option<Lists> {
        if self.fallback || (!self.listed && self.world.is_empty()) {
            return None;
        }
        let mut disabled: Vec<String> = experiment_packs()
            .filter(|pack| !self.on.iter().any(|&slot| self.id(slot) == *pack))
            .map(str::to_owned)
            .chain(self.off().map(|(_, pack)| pack.id.clone()))
            .chain(self.forgotten().map(str::to_owned))
            .collect();
        disabled.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        Some(Lists {
            enabled: self
                .on
                .iter()
                .map(|&slot| self.id(slot).to_owned())
                .collect(),
            disabled,
        })
    }

    /// For `/datapack list` and its completions.
    pub fn packs(&self) -> Packs {
        let mut listed = Vec::new();
        for &slot in &self.on {
            let origin = match slot {
                Slot::Vanilla => Origin::Builtin,
                Slot::Flag(_) | Slot::Trades => Origin::Feature,
                Slot::World(_) => Origin::World,
            };
            listed.push(Listed::new(self.id(slot), origin, true));
            if slot == Slot::Vanilla {
                let mods = self.mods.iter();
                listed.extend(mods.map(|pack| Listed::new(&pack.id, Origin::Mods, true)));
            }
        }
        // A pack that wants an experiment can't be turned on, so it isn't
        // offered.
        listed.extend(
            self.off()
                .filter(|(slot, _)| self.missing(*slot).is_none())
                .map(|(_, pack)| Listed::new(&pack.id, Origin::World, false)),
        );
        listed.extend(
            self.forgotten()
                .map(|id| Listed::new(id, Origin::World, false)),
        );
        let barred: Vec<String> = self
            .off()
            .filter(|(slot, _)| self.missing(*slot).is_some())
            .map(|(_, pack)| pack.id.clone())
            .collect();
        if listed.len() == 1 && barred.is_empty() {
            return Packs::default();
        }
        listed.shrink_to_fit();
        Packs { listed, barred }
    }
}
