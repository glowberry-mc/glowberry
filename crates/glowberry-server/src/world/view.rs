use super::chunk::ChunkPos;

/// A rounded area around a centre. Only chunk delivery adds a border.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct View {
    pub center: ChunkPos,
    pub radius: i32,
}

impl View {
    pub fn contains(self, pos: ChunkPos) -> bool {
        self.distance(pos, 0).is_some()
    }

    /// Squared distance to the closest chunk in this view within `margin`
    /// chunks of `pos`. The view shrinks monotonically away from its centre.
    pub(super) fn distance(self, pos: ChunkPos, margin: u32) -> Option<u32> {
        let dx = pos.x.abs_diff(self.center.x).saturating_sub(margin);
        let dz = pos.z.abs_diff(self.center.z).saturating_sub(margin);
        let radius = self.radius as u32;
        if dx > radius || dz > radius {
            return None;
        }
        // Vanilla measures distances from the edge of the centre's neighbours.
        let x = dx.saturating_sub(1);
        let z = dz.saturating_sub(1);
        (x * x + z * z < radius * radius).then_some(dx * dx + dz * dz)
    }

    pub fn chunks(self) -> impl Iterator<Item = ChunkPos> {
        self.with_margin(0)
    }

    /// The client gets one neighbour in every direction, including diagonals.
    /// Increasing the radius would round the corners differently.
    pub(crate) fn sends(self, pos: ChunkPos) -> bool {
        self.distance(pos, 1).is_some()
    }

    pub(crate) fn sent_chunks(self) -> impl Iterator<Item = ChunkPos> {
        self.with_margin(1)
    }

    fn with_margin(self, margin: u32) -> impl Iterator<Item = ChunkPos> {
        let r = self.radius + margin as i32;
        (-r..=r)
            .flat_map(move |dx| {
                (-r..=r).map(move |dz| ChunkPos {
                    x: self.center.x + dx,
                    z: self.center.z + dz,
                })
            })
            .filter(move |&pos| self.distance(pos, margin).is_some())
    }
}
