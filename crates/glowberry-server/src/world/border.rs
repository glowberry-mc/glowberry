//! The shared level clock keeps shrinking borders moving even while a dimension is closed.
use super::{Dimension, World};
use glowberry_nbt::Compound;
use glowberry_protocol::packets::{block::BlockPos, play::InitializeBorder};

pub(crate) const LIMIT: i32 = 29_999_984;
pub(crate) const MAX_SIZE: f64 = (LIMIT * 2) as f64;
const FILES: [&str; 3] = [
    "dimensions/minecraft/overworld/data/minecraft/world_border.dat",
    "dimensions/minecraft/the_nether/data/minecraft/world_border.dat",
    "dimensions/minecraft/the_end/data/minecraft/world_border.dat",
];

#[derive(Clone, Copy)]
pub(crate) struct Border {
    pub packet: InitializeBorder,
    pub damage: f64,
    pub buffer: f64,
    start: i64,
    writable: bool,
}

impl Default for Border {
    fn default() -> Self {
        Self {
            packet: InitializeBorder {
                center: [0.; 2],
                size: MAX_SIZE,
                target: MAX_SIZE,
                ticks: 0,
                limit: LIMIT,
                warning_blocks: 5,
                warning_time: 300,
            },
            damage: 0.2,
            buffer: 5.,
            start: 0,
            writable: true,
        }
    }
}

impl Border {
    pub(super) fn load<E: std::fmt::Display>(
        time: i64,
        limit: i32,
        mut read: impl FnMut(&'static str) -> Result<Option<Compound>, E>,
    ) -> [Self; 3] {
        FILES.map(|path| {
            let mut b = Self {
                start: time,
                ..Self::default()
            };
            let p = &mut b.packet;
            p.limit = limit;
            match read(path) {
                Ok(Some(data)) => {
                    let number = |key, default| {
                        data.double(key)
                            .filter(|n| n.is_finite())
                            .unwrap_or(default)
                    };
                    p.center = ["center_x", "center_z"]
                        .map(|key| number(key, 0.).clamp(-MAX_SIZE / 2., MAX_SIZE / 2.));
                    p.size = number("size", MAX_SIZE).clamp(1., MAX_SIZE);
                    p.ticks = data.long("lerp_time").unwrap_or(0).max(0);
                    p.target = number("lerp_target", p.size).clamp(1., MAX_SIZE);
                    p.warning_time = data.int("warning_time").unwrap_or(p.warning_time);
                    p.warning_blocks = data.int("warning_blocks").unwrap_or(p.warning_blocks);
                    b.damage = number("damage_per_block", b.damage);
                    b.buffer = number("safe_zone", b.buffer);
                }
                Ok(None) => {}
                Err(error) => {
                    tracing::warn!(%path,%error,"leaving unreadable border untouched");
                    b.writable = false;
                }
            }
            b
        })
    }

    fn at(mut self, time: i64) -> Self {
        let p = &mut self.packet;
        if p.ticks > 0 {
            let elapsed = time.saturating_sub(self.start).clamp(0, p.ticks);
            p.size = if elapsed == p.ticks {
                p.target
            } else {
                p.size + (p.target - p.size) * (elapsed as f64 / p.ticks as f64)
            };
            p.ticks -= elapsed;
        }
        self.start = time;
        self
    }

    fn snapshot(self) -> Compound {
        let p = self.packet;
        Compound::new()
            .with("center_x", p.center[0])
            .with("center_z", p.center[1])
            .with("size", p.size)
            .with("lerp_target", p.target)
            .with("lerp_time", p.ticks)
            .with("warning_blocks", p.warning_blocks)
            .with("warning_time", p.warning_time)
            .with("damage_per_block", self.damage)
            .with("safe_zone", self.buffer)
    }

    pub fn bounds(self) -> [[f64; 2]; 2] {
        let half = self.packet.size * 0.5;
        let limit = f64::from(self.packet.limit);
        self.packet.center.map(|c| {
            [
                (c - half).clamp(-limit, limit),
                (c + half).clamp(-limit, limit),
            ]
        })
    }

    /// A block is tested at its integer coordinates. The collision shape
    /// instead rounds outwards, including the partial column at the low end.
    pub fn columns(self) -> [[i32; 2]; 2] {
        self.bounds()
            .map(|[lo, hi]| [lo.ceil() as i32, hi.ceil() as i32])
    }

    pub fn clamp_column(self, point: [f64; 2]) -> [i32; 2] {
        let bounds = self.bounds();
        std::array::from_fn(|i| {
            let [lo, hi] = bounds[i];
            let min = lo.floor() as i32;
            (point[i].floor() as i32).clamp(min, (hi.ceil() as i32 - 1).max(min))
        })
    }

    pub fn contains(self, pos: BlockPos) -> bool {
        let [[x0, x1], [z0, z1]] = self.columns();
        (x0..x1).contains(&pos.x) && (z0..z1).contains(&pos.z)
    }

    pub fn distance(self, x: f64, z: f64) -> f64 {
        let [[x0, x1], [z0, z1]] = self.bounds();
        (x - x0).min(x1 - x).min(z - z0).min(z1 - z)
    }
}

impl World {
    pub(crate) fn border_in(&self, dimension: Dimension) -> Border {
        self.state().borders[dimension as usize].at(self.time)
    }
    pub(crate) fn border(&self) -> Border {
        self.border_in(self.dimension)
    }
    pub(crate) fn set_border(&mut self, border: Border) {
        let index = self.dimension as usize;
        self.state_mut().borders[index] = border;
    }

    pub(super) fn save_borders(&self) {
        for (path, border) in FILES.into_iter().zip(self.state().borders) {
            if border.writable {
                self.save_file(super::LevelFile::SavedData(
                    path,
                    border.at(self.time).snapshot(),
                ));
            }
        }
    }
}
