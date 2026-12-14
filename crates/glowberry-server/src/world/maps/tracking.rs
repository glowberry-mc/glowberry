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
    fn marker(&self, kind: &str, x: f64, z: f64, angle: f32) -> Option<MapDecoration> {
        let scale = f64::from(1 << self.scale);
        let dx = (x - f64::from(self.x)) / scale;
        let dz = (z - f64::from(self.z)) / scale;
        let distance = dx.abs().max(dz.abs());
        let (kind, rotation) = if distance <= 63. {
            (
                kind,
                ((angle + angle.signum() * 8.) / 22.5) as i32 as i8 & 15,
            )
        } else if kind != "minecraft:player" {
            return None;
        } else if distance < 320. {
            ("minecraft:player_off_map", 0)
        } else if self.unlimited.unwrap_or_default() != 0 {
            ("minecraft:player_off_limits", 0)
        } else {
            return None;
        };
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
        for key in ["banners", "frames"] {
            for tag in self.file.extra.list(key).unwrap_or_default() {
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
            let decorations = if v.markers && v.delay == 0 {
                v.delay = 5;
                v.markers = false;
                Some(self.markers.as_slice())
            } else {
                None
            };
            v.delay = v.delay.saturating_sub(1);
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

    fn edit_marker(&mut self, key: &str, pos: BlockPos, marker: Option<Compound>, toggle: bool) {
        let coords = [pos.x, pos.y, pos.z];
        let list = self.file.extra.list(key).unwrap_or_default();
        let index = list
            .iter()
            .position(|t| t.as_compound().and_then(|t| t.int_array("pos")) == Some(&coords));
        let marker = marker.map(|m| Tag::compound(m.with("pos", Tag::int_array(coords))));
        let same = index.map(|i| &list[i]) == marker.as_ref();
        if same && !toggle || index.is_none() && list.len() >= 256 {
            return;
        }
        let mut entries = list.to_vec();
        if let Some(i) = index {
            entries.remove(i);
        }
        if !same && let Some(marker) = marker {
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
        let map = self.header(id)??;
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
        let Some(map) = self.state.as_mut().unwrap().maps.open(id) else {
            return;
        };
        let i = map.view(entity);
        map.add_targets(stack);
        let header = &map.file.header;
        let here = header.dimension.as_ref() == self.dimension.id();
        let arrow = if here && header.tracking != Some(0) {
            header.marker("minecraft:player", position[0], position[2], yaw)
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
        let (change, stale) = map.file.scan(&self.chunks, position, viewer.phase);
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
        let dimension = self.dimension.id();
        if let Some(map) = self.maps().open(id)
            && map.file.header.dimension.as_ref() == dimension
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
            map.edit_marker("banners", pos, Some(marker), true);
        }
        true
    }
}

impl Maps {
    pub(crate) fn display(
        &mut self,
        frame: &crate::entity::frame::Frame,
        viewers: impl Iterator<Item = i32>,
    ) {
        let Some(id) = crate::crafting::maps::id(&frame.item) else {
            return;
        };
        let Some(map) = self.open(id) else { return };
        map.keep = true;
        map.add_targets(&frame.item);
        if map.file.header.tracking != Some(0)
            && !map
                .file
                .extra
                .list("frames")
                .unwrap_or_default()
                .iter()
                .any(|tag| {
                    tag.as_compound().is_some_and(|c| {
                        c.int("entity_id") == Some(frame.id)
                            && c.int_array("pos")
                                == Some(&[frame.anchor.x, frame.anchor.y, frame.anchor.z])
                    })
                })
        {
            let marker = Compound::new()
                .with("entity_id", frame.id)
                .with("rotation", frame.rotation()[0] as i32);
            map.edit_marker("frames", frame.anchor, Some(marker), false);
        }
        for entity in viewers {
            map.view(entity);
        }
    }

    pub(crate) fn remove_frame(&mut self, frame: &crate::entity::frame::Frame) {
        if let Some(id) = crate::crafting::maps::id(&frame.item)
            && let Some(map) = self.open(id)
        {
            map.edit_marker("frames", frame.anchor, None, false);
        }
    }
}
