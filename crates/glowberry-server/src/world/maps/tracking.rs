use glowberry_data::StaticRegistry;
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{
    item::{Component, ComponentValue, ItemStack},
    packets::{
        block::BlockPos,
        inventory::{MapDecoration, MapItemData, MapPatch},
    },
};

use super::{Header, MapFile, Maps, World, raster::Bounds};

pub(super) struct Active {
    pub file: MapFile,
    pub dirty: bool,
    pub keep: bool,
    viewers: Vec<Viewer>,
    targets: Vec<MapDecoration>,
    markers: Vec<MapDecoration>,
    // Transient Nether rotations in file order (banners, then frames).
    spins: Vec<Option<i8>>,
    changed: bool,
}

struct Viewer {
    entity: i32,
    arrow: Option<MapDecoration>,
    present: bool,
    carried: bool,
    phase: u8,
    patch: Option<Bounds>,
    markers: bool,
    delay: u8,
}

impl Header {
    fn spin(&self, time: i64) -> Option<i8> {
        // The probe fits the low 19 bits of a quadratic in game time.
        (self.dimension.as_ref() == crate::world::Dimension::Nether.id()).then(|| {
            let step = (time / 10) as u32;
            let spin = step.wrapping_mul(step.wrapping_mul(108_401).wrapping_add(121));
            ((spin >> 15) & 15) as i8
        })
    }

    fn marker(&self, kind: &str, x: f64, z: f64, angle: f32) -> Option<MapDecoration> {
        let scale = f64::from(1 << self.scale);
        let dx = (x - f64::from(self.x)) / scale;
        let dz = (z - f64::from(self.z)) / scale;
        let distance = dx.abs().max(dz.abs());
        let kind = if distance <= 63. {
            kind
        } else if kind != "minecraft:player" {
            return None;
        } else if distance < 320. {
            "minecraft:player_off_map"
        } else if self.unlimited.unwrap_or_default() != 0 {
            "minecraft:player_off_limits"
        } else {
            return None;
        };
        let rotation = ((angle + angle.signum() * 8.) / 22.5) as i32 as i8 & 15;
        let axis = |d: f64| {
            if d < -63. {
                -128
            } else if d > 63. {
                127
            } else {
                (d * 2. + 0.5) as i8
            }
        };
        Some(MapDecoration {
            kind: StaticRegistry::get("minecraft:map_decoration_type")?.id_of(kind)? as i32,
            x: axis(dx),
            z: axis(dz),
            rotation,
            label: None,
        })
    }

    fn targets<'a>(&'a self, markers: &'a Compound) -> impl Iterator<Item = MapDecoration> + 'a {
        markers.iter().filter_map(|(_, tag)| {
            let m = tag.as_compound()?;
            self.marker(
                m.str("type")?,
                m.double("x")?,
                m.double("z")?,
                m.float("rotation")?,
            )
        })
    }
}

impl Active {
    pub fn new(file: MapFile) -> Self {
        Self {
            file,
            dirty: false,
            keep: false,
            viewers: Vec::new(),
            targets: Vec::new(),
            markers: Vec::new(),
            spins: Vec::new(),
            changed: true,
        }
    }

    fn view(&mut self, entity: i32) -> usize {
        if let Some(i) = self.viewers.iter().position(|v| v.entity == entity) {
            self.viewers[i].present = true;
            return i;
        }
        self.viewers.push(Viewer {
            entity,
            arrow: None,
            present: true,
            carried: false,
            phase: 0,
            patch: Some(Bounds::FULL),
            markers: true,
            delay: 0,
        });
        self.viewers.len() - 1
    }

    fn add_targets(&mut self, stack: &ItemStack) {
        if self.targets.is_empty()
            && let Some(Some(Component::Other(ComponentValue::Nbt(tag)))) =
                crate::enchantments::component(stack, "minecraft:map_decorations")
            && let Some(data) = tag.as_compound()
        {
            self.targets.extend(self.file.header.targets(data));
            self.changed = true;
        }
    }

    fn rebuild(&mut self) {
        self.markers.clear();
        let header = &self.file.header;
        let mut spins = self.spins.iter();
        for key in ["banners", "frames"] {
            for tag in self.file.extra.list(key).unwrap_or_default() {
                let spin = spins.next();
                let Some(data) = tag.as_compound() else {
                    continue;
                };
                let Some(&[x, _, z]) = data.int_array("pos") else {
                    continue;
                };
                let pos = |v: i32| f64::from(v);
                let marker = if key == "frames" {
                    header.marker(
                        "minecraft:frame",
                        pos(x),
                        pos(z),
                        data.int("rotation").unwrap_or_default() as f32,
                    )
                } else {
                    let name = format!("minecraft:banner_{}", data.str("color").unwrap_or("white"));
                    header.marker(&name, pos(x) + 0.5, pos(z) + 0.5, 180.)
                };
                if let Some(mut marker) = marker {
                    if let Some(&Some(rotation)) = spin {
                        marker.rotation = rotation;
                    }
                    marker.label = data.get("name").cloned();
                    self.markers.push(marker);
                }
            }
        }
        self.markers
            .extend(self.viewers.iter().filter_map(|v| v.arrow.clone()));
        self.markers.extend_from_slice(&self.targets);
        for v in &mut self.viewers {
            v.markers = true
        }
        self.changed = false;
    }

    fn send(&mut self, id: i32, send: &mut impl FnMut(i32, MapItemData<'_>)) {
        self.viewers.retain_mut(|v| {
            self.changed |= !std::mem::take(&mut v.carried) && v.arrow.take().is_some();
            std::mem::take(&mut v.present)
        });
        if self.changed {
            self.rebuild()
        }
        for v in &mut self.viewers {
            let decorations = if !v.markers {
                None
            } else if v.delay == 0 {
                v.delay = 4;
                v.markers = false;
                Some(self.markers.as_slice())
            } else {
                v.delay -= 1;
                None
            };
            let patch = v.patch.take().map(|bounds| MapPatch {
                pixels: &self.file.pixels,
                min: bounds.min,
                max: bounds.max,
            });
            if decorations.is_some() || patch.is_some() {
                send(
                    v.entity,
                    MapItemData {
                        id,
                        scale: self.file.header.scale,
                        locked: self.file.header.locked,
                        decorations,
                        patch,
                    },
                );
            }
        }
    }

    fn edit_marker(
        &mut self,
        key: &str,
        pos: BlockPos,
        marker: Option<(Compound, i64)>,
        toggle: bool,
    ) {
        let coords = [pos.x, pos.y, pos.z];
        let list = self.file.extra.list(key).unwrap_or_default();
        let index = list
            .iter()
            .position(|t| t.as_compound().and_then(|t| t.int_array("pos")) == Some(&coords));
        let (marker, time) = marker.unzip();
        let marker = marker.map(|m| Tag::compound(m.with("pos", Tag::int_array(coords))));
        let same = index.map(|i| &list[i]) == marker.as_ref();
        if same && !toggle || index.is_none() && list.len() >= 256 {
            return;
        }
        let start = if key == "frames" {
            self.file.extra.list("banners").unwrap_or_default().len()
        } else {
            0
        };
        let mut entries = list.to_vec();
        if let Some(i) = index {
            entries.remove(i);
            if start + i < self.spins.len() {
                self.spins.remove(start + i);
            }
        }
        if !same && let Some(marker) = marker {
            if let Some(spin) = time.and_then(|time| self.file.header.spin(time)) {
                let slot = start + entries.len();
                if slot > self.spins.len() {
                    self.spins.resize(slot, None);
                }
                self.spins.insert(slot, Some(spin));
            }
            entries.push(marker);
        }
        if entries.is_empty() {
            self.file.extra.remove(key);
        } else {
            self.file.extra.insert(key, Tag::list(entries));
        }
        self.changed = true;
        self.dirty = true;
    }
}

impl Maps {
    #[cfg(test)]
    pub(crate) fn decorations(
        &mut self,
        id: i32,
        markers: &Compound,
    ) -> Option<(i8, Vec<MapDecoration>)> {
        let map = self.cached_header(id)??;
        Some((map.scale, map.targets(markers).collect()))
    }

    pub(crate) fn finish_tick(&mut self, mut send: impl FnMut(i32, MapItemData<'_>)) {
        self.active.retain(|&id, map| {
            map.send(id, &mut send);
            std::mem::take(&mut map.keep) || map.dirty || !map.viewers.is_empty()
        });
    }
}

impl World {
    pub(crate) fn carry_map(
        &mut self,
        stack: &ItemStack,
        entity: i32,
        position: [f64; 3],
        yaw: f32,
        held: bool,
    ) {
        let Some(id) = crate::crafting::maps::id(stack) else {
            return;
        };
        let time = self.game_time();
        let Some(map) = self.state.as_mut().unwrap().maps.open(id) else {
            return;
        };
        let i = map.view(entity);
        map.add_targets(stack);
        let header = &map.file.header;
        let here = header.dimension.as_ref() == self.dimension.id();
        let arrow = if here && header.tracking != Some(0) {
            header
                .marker("minecraft:player", position[0], position[2], yaw)
                .map(|mut marker| {
                    if let Some(rotation) = header.spin(time) {
                        marker.rotation = rotation;
                    }
                    marker
                })
        } else {
            None
        };
        let viewer = &mut map.viewers[i];
        viewer.carried = true;
        if viewer.arrow != arrow {
            viewer.arrow = arrow;
            map.changed = true;
        }
        if !held || !here || header.locked {
            return;
        }
        viewer.phase = viewer.phase.wrapping_add(1);
        let (change, stale) = map.file.scan(
            &self.chunks,
            position,
            viewer.phase,
            self.dimension.has_ceiling(),
        );
        if let Some(pos) = stale {
            map.edit_marker("banners", pos, None, false);
        }
        if let Some(change) = change {
            map.dirty = true;
            for v in &mut map.viewers {
                v.patch = Some(v.patch.map_or(change, |old| old.include(change)));
            }
        }
    }

    pub(crate) fn mark_banner(&mut self, id: i32, pos: BlockPos) -> bool {
        let name = self.block(pos).block().name();
        let Some(colour) = super::raster::banner_colour(name) else {
            return false;
        };
        let mut marker = Compound::new().with("color", colour);
        if let Some(label) = self.block_entity(pos).and_then(|be| be.custom_name()) {
            marker.insert("name", label.to_nbt());
        }
        let time = self.game_time();
        if let Some(map) = self.maps().open(id)
            && map
                .file
                .header
                .marker(
                    "minecraft:frame",
                    f64::from(pos.x) + 0.5,
                    f64::from(pos.z) + 0.5,
                    0.,
                )
                .is_some()
        {
            map.edit_marker("banners", pos, Some((marker, time)), true);
        }
        true
    }
}

impl Maps {
    pub(crate) fn display(
        &mut self,
        frame: &crate::entity::frame::Frame,
        viewers: impl Iterator<Item = i32>,
        time: i64,
    ) {
        let Some(id) = crate::crafting::maps::id(&frame.item) else {
            return;
        };
        let Some(map) = self.open(id) else { return };
        map.keep = true;
        map.add_targets(&frame.item);
        let mut viewers = viewers.peekable();
        if map.file.header.tracking != Some(0) {
            let frames = map.file.extra.list("frames").unwrap_or_default();
            if let Some(index) = frames.iter().position(|tag| {
                tag.as_compound().is_some_and(|c| {
                    c.int("entity_id") == Some(frame.id)
                        && c.int_array("pos")
                            == Some(&[frame.anchor.x, frame.anchor.y, frame.anchor.z])
                })
            }) {
                if let Some(spin) = map.file.header.spin(time)
                    && viewers.peek().is_some()
                    && map
                        .file
                        .header
                        .marker(
                            "minecraft:frame",
                            f64::from(frame.anchor.x),
                            f64::from(frame.anchor.z),
                            0.,
                        )
                        .is_some()
                {
                    let slot = map.file.extra.list("banners").unwrap_or_default().len() + index;
                    if slot >= map.spins.len() {
                        map.spins.resize(slot + 1, None);
                    }
                    map.changed |= map.spins[slot].replace(spin) != Some(spin);
                }
            } else {
                let [yaw, pitch] = crate::entity::frame::Frame::aligned(frame.face);
                let rotation = if pitch == 0. { yaw as i32 } else { 270 };
                let marker = Compound::new()
                    .with("entity_id", frame.id)
                    .with("rotation", rotation);
                map.edit_marker("frames", frame.anchor, Some((marker, time)), false);
            }
        }
        for entity in viewers {
            map.view(entity);
        }
    }

    pub(crate) fn remove_frame(&mut self, frame: &crate::entity::frame::Frame) {
        let Some(id) = crate::crafting::maps::id(&frame.item) else {
            return;
        };
        if let Some(map) = self.active.get_mut(&id) {
            map.edit_marker("frames", frame.anchor, None, false);
        } else if (0..=self.last).contains(&id) {
            // A command can kill a newly loaded frame before its map arrives.
            // Queue the edit even if the level is about to shut down.
            if let Some(stale) = self.pending.get_mut(&id) {
                *stale = true;
            }
            let _ = self
                .files
                .send(super::Request::RemoveMapFrame(id, frame.anchor));
        }
    }
}

impl MapFile {
    pub(in crate::world) fn without_frame(
        self,
        id: i32,
        pos: BlockPos,
    ) -> Option<super::LevelFile> {
        let mut map = Active::new(self);
        map.edit_marker("frames", pos, None, false);
        map.dirty.then(|| {
            super::LevelFile::Maps(Box::new(super::MapSave {
                first: id,
                last: id,
                allocate: false,
                map: map.file.header.clone(),
                content: Some(map.file),
            }))
        })
    }
}
