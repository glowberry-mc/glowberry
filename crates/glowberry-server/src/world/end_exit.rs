//! Until the fight runs, an active fountain has the same effect on a save
//! as vanilla finding one when it first scans an existing End.

use glowberry_nbt::{Compound, Tag};
use glowberry_terrain::random::{Legacy, Rng};

use super::{ChunkPos, LevelFile, Request, World, block};

pub(super) const FILE: &str = "dimensions/minecraft/the_end/data/minecraft/ender_dragon_fight.dat";
pub(crate) const EXIT_CHUNKS: [ChunkPos; 4] = [
    ChunkPos { x: 0, z: 0 },
    ChunkPos { x: -1, z: 0 },
    ChunkPos { x: 0, z: -1 },
    ChunkPos { x: -1, z: -1 },
];

pub(super) enum Exit {
    Pending(Option<Box<Compound>>),
    Checked { unsaved: Option<Box<Compound>> },
}

impl Exit {
    pub(super) const IDLE: Self = Self::Checked { unsaved: None };

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn read(world: &std::path::Path) -> Self {
        let saved = glowberry_anvil::world_state::read_saved_data(&world.join(FILE))
            .map_err(|error| error.to_string())
            .and_then(|file| match file {
                Some((_, version)) if version != glowberry_data::WORLD_VERSION => {
                    Err(format!("unsupported data version {version}"))
                }
                _ => Ok(file.map(|(data, _)| data)),
            });
        Self::load(saved)
    }

    pub(super) fn load(result: Result<Option<Compound>, String>) -> Self {
        match result {
            Ok(None) => Self::Pending(None),
            Ok(Some(data))
                if data.bool("needs_state_scanning") == Some(true)
                    && data.bool("dragon_killed") != Some(true)
                    && data.bool("previously_killed") != Some(true)
                    && !data.contains("exit_portal_location")
                    && !data.contains("dragon_uuid") =>
            {
                Self::Pending(Some(Box::new(data)))
            }
            Ok(Some(_)) => Self::IDLE,
            Err(error) => {
                tracing::warn!("leaving the End exit alone, cannot read {FILE}: {error}");
                Self::IDLE
            }
        }
    }
}

impl World {
    pub(crate) fn needs_end_exit(&self) -> bool {
        matches!(self.end_exit, Exit::Pending(_))
    }

    /// Request all four chunks together, including ones outside player views.
    pub(crate) fn load_end_exit(&mut self) -> bool {
        if !self.needs_end_exit() {
            return false;
        }
        let mut ready = true;
        for pos in EXIT_CHUNKS {
            ready &= self.chunk(pos).is_some();
        }
        ready
    }

    pub(crate) fn has_end_exit(&self) -> bool {
        EXIT_CHUNKS.into_iter().any(|pos| {
            let chunk = self.loaded(pos).expect("exit chunks loaded");
            chunk
                .block_entities
                .iter()
                .any(|entity| self.block(entity.pos.world_pos(pos)) == block::END_PORTAL)
        })
    }

    pub(crate) fn finish_end_exit(&mut self, active: bool) {
        let Exit::Pending(data) = &mut self.end_exit else {
            return;
        };
        let data = data.take();
        self.end_exit = Exit::Checked {
            unsaved: active.then(|| {
                let mut data = data.unwrap_or_default();
                record_active_exit(&mut data, self.seed());
                data
            }),
        };
    }

    pub(super) fn save_end_exit(&mut self) {
        if let Exit::Checked { unsaved } = &mut self.end_exit
            && let Some(data) = unsaved.take()
        {
            self.io.send(Request::File(LevelFile::EndFight(data)));
        }
    }
}

fn record_active_exit(data: &mut Compound, seed: i64) {
    data.insert("needs_state_scanning", false);
    data.insert("dragon_killed", true);
    data.insert("previously_killed", true);
    if !data.contains("respawn_time") {
        data.insert("respawn_time", 0);
    }
    // A scan consumes no gateway and records neither a dragon UUID nor
    // a portal location. Keep a pre-existing gateway order unchanged.
    if !data.contains("gateways") {
        let mut random = Legacy::new(seed);
        let mut order: Vec<_> = (0..20).map(Tag::Int).collect();
        for end in (1..order.len()).rev() {
            order.swap(end, random.next_int_below(end as i32 + 1) as usize);
        }
        data.insert("gateways", order);
    }
}

#[cfg(test)]
#[test]
fn active_exit_matches_vanilla() {
    let Ok(dir) = std::env::var("GLOWBERRY_END_PROBE") else {
        return;
    };
    let path = std::path::Path::new(&dir)
        .join("worlds/explosion")
        .join(FILE);
    let (expected, version) = glowberry_anvil::world_state::read_saved_data(&path)
        .unwrap()
        .unwrap();
    assert_eq!(version, glowberry_data::WORLD_VERSION);
    let mut actual = Compound::new();
    record_active_exit(&mut actual, 0);
    assert_eq!(actual, expected);
}
