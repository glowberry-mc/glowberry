//! Structure templates: fixed arrangements of blocks with the save data
//! and entities they carry.
//!
//! `cargo xtask datagen` copies the templates out of the server jar and the
//! build script turns them into static tables, so none of them is on the
//! heap.

//!
//! How vanilla lays one down was read off `tools/structure-probe place`
//! traces:
//!
//! - Blocks are set in the file's order, each turned with the template,
//!   and only inside the box being placed: the chunk being decorated.
//! - A block with save data gets it once set. A container then draws a
//!   long from the decoration's random, whether or not anything uses it.
//! - Entities come next, turned about the middle of the pivot block.
//! - Structure blocks in data mode are never set. Each is handed to the
//!   piece afterwards as a marker, by its `metadata`.

use patinamc_data::{BlockState, block};
use patinamc_features::random::FeatureRandom;
use patinamc_nbt::{Compound, Limits, Tag, read_disk_compound_slice};

use crate::{World, start::Bounds, transform::Rotation};

/// A template as its file holds it. One this crate doesn't place yet has
/// its size and nothing else.
#[derive(Debug)]
pub struct Template {
    pub size: [u8; 3],
    /// One list of states, or several of the same length to pick from.
    pub palettes: &'static [&'static [BlockState]],
    /// Each block's place and its index into a palette, in the file's
    /// order. Space the file leaves out is left as the world has it.
    pub blocks: &'static [([u8; 3], u16)],
    /// Save data by index into `blocks`, as unnamed binary NBT.
    pub data: &'static [(u16, &'static [u8])],
    /// Entities: where they stand, the block they are in, and their save
    /// data as unnamed binary NBT.
    pub entities: &'static [([f64; 3], [i32; 3], &'static [u8])],
}

include!(concat!(env!("OUT_DIR"), "/templates.rs"));

/// An index into [`TEMPLATES`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TemplateId(u16);

/// The template with this namespaced id.
pub fn find(id: &str) -> Option<TemplateId> {
    TEMPLATES
        .binary_search_by_key(&id, |(name, _)| name)
        .ok()
        .map(|index| TemplateId(index as u16))
}

/// As [`find`], for ids this crate names itself.
pub fn known(id: &str) -> TemplateId {
    find(id).unwrap_or_else(|| panic!("no template {id}"))
}

impl TemplateId {
    /// The template's namespaced id.
    pub fn name(self) -> &'static str {
        TEMPLATES[usize::from(self.0)].0
    }

    pub fn get(self) -> &'static Template {
        &TEMPLATES[usize::from(self.0)].1
    }
}

impl Template {
    /// The box the template fills once turned about `pivot` and moved so
    /// that its first block is at `origin`.
    pub fn bounds(&self, origin: [i32; 3], rotation: Rotation, pivot: [i32; 2]) -> Bounds {
        let far = self.size.map(|side| i32::from(side) - 1);
        let [x1, z1] = rotation.turn([0, 0], pivot);
        let [x2, z2] = rotation.turn([far[0], far[2]], pivot);
        Bounds::spanning([x1, 0, z1], [x2, far[1], z2]).moved(origin)
    }
}

/// Where a template goes: its first block at `origin`, turned about
/// `pivot`, and only what falls inside `clip`.
pub struct Laying<'a> {
    pub origin: [i32; 3],
    pub rotation: Rotation,
    pub pivot: [i32; 2],
    pub clip: &'a Bounds,
}

impl Laying<'_> {
    /// Where a block of the template lands in the world.
    pub fn block(&self, [x, y, z]: [i32; 3]) -> [i32; 3] {
        let [x, z] = self.rotation.turn([x, z], self.pivot);
        [self.origin[0] + x, self.origin[1] + y, self.origin[2] + z]
    }

    /// Where a point of the template lands: turned about the middle of the
    /// pivot block.
    fn point(&self, [x, y, z]: [f64; 3]) -> [f64; 3] {
        let [pivot_x, pivot_z] = self.pivot.map(f64::from);
        let [x, z] = match self.rotation {
            Rotation::None => [x, z],
            Rotation::Quarter => [pivot_x + pivot_z + 1.0 - z, pivot_z - pivot_x + x],
            Rotation::Half => [2.0 * pivot_x + 1.0 - x, 2.0 * pivot_z + 1.0 - z],
            Rotation::ThreeQuarters => [pivot_x - pivot_z + z, pivot_x + pivot_z + 1.0 - x],
        };
        [
            f64::from(self.origin[0]) + x,
            f64::from(self.origin[1]) + y,
            f64::from(self.origin[2]) + z,
        ]
    }
}

fn decode(nbt: &[u8]) -> Compound {
    read_disk_compound_slice(&mut &nbt[..], Limits::unlimited()).expect("baked from valid NBT")
}

/// Whether a block's save data can name a loot table: vanilla draws a seed
/// for each of these as a template sets it.
fn holds_loot(state: BlockState) -> bool {
    let name = state.block().name();
    matches!(
        name,
        "minecraft:chest"
            | "minecraft:trapped_chest"
            | "minecraft:barrel"
            | "minecraft:dispenser"
            | "minecraft:dropper"
            | "minecraft:hopper"
    ) || name.ends_with("shulker_box")
}

impl Template {
    /// Lays the template into `world`. `marker` is called for each data
    /// marker inside the clip with its name and position, after the blocks
    /// and entities.
    pub fn place<W: World>(
        &self,
        world: &mut W,
        random: &mut FeatureRandom,
        laying: &Laying<'_>,
        mut marker: impl FnMut(&mut W, &mut FeatureRandom, &str, [i32; 3]),
    ) {
        let palette = self.palettes[0];
        let mut data = self.data.iter().peekable();
        let mut markers = Vec::new();
        for (index, &(pos, state)) in self.blocks.iter().enumerate() {
            let nbt = data.next_if(|(at, _)| usize::from(*at) == index);
            let pos = laying.block(pos.map(i32::from));
            if !laying.clip.contains(pos) {
                continue;
            }
            let state = laying.rotation.state(palette[usize::from(state)]);
            if state.block() == block::STRUCTURE_BLOCK.block() {
                if let Some((_, nbt)) = nbt {
                    let nbt = decode(nbt);
                    if nbt.str("mode") == Some("DATA") {
                        markers.push((nbt.str("metadata").unwrap_or_default().to_owned(), pos));
                    }
                }
                continue;
            }
            world.set_block(pos[0], pos[1], pos[2], state);
            if let Some((_, nbt)) = nbt {
                let mut nbt = decode(nbt);
                if let Some(Tag::String(id)) = nbt.remove("id") {
                    world.set_block_entity(pos, &id, nbt);
                }
                if holds_loot(state) {
                    random.next_i64();
                }
            }
        }
        for &(point, block, nbt) in self.entities {
            if !laying.clip.contains(laying.block(block)) {
                continue;
            }
            let mut nbt = decode(nbt);
            let point = laying.point(point);
            nbt.insert("Pos", Tag::list(point.map(Tag::from).to_vec()));
            if let Some([Tag::Float(yaw), pitch]) = nbt.list("Rotation") {
                let turned = *yaw + 90.0 * laying.rotation as u8 as f32;
                let rotation = vec![Tag::from(turned), pitch.clone()];
                nbt.insert("Rotation", Tag::list(rotation));
            }
            world.add_entity(nbt);
        }
        for (name, pos) in markers {
            marker(world, random, &name, pos);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_are_sorted_for_lookup() {
        assert!(TEMPLATES.is_sorted_by_key(|(name, _)| name));
        assert_eq!(known("minecraft:igloo/top").get().size, [7, 5, 8]);
    }

    /// The baked tables are all the memory templates cost, and they sit in
    /// rodata. This keeps an eye on how much that is.
    #[test]
    fn baked_templates_stay_small() {
        let slice = |len: usize, item: usize| len * item;
        let bytes: usize = TEMPLATES
            .iter()
            .map(|(name, template)| {
                let palettes: usize = template
                    .palettes
                    .iter()
                    .map(|palette| size_of_val(*palette) + size_of::<&[BlockState]>())
                    .sum();
                let data: usize = template
                    .data
                    .iter()
                    .map(|entry| size_of_val(entry) + entry.1.len())
                    .sum();
                let entities: usize = template
                    .entities
                    .iter()
                    .map(|entry| size_of_val(entry) + entry.2.len())
                    .sum();
                size_of::<(&str, Template)>()
                    + name.len()
                    + palettes
                    + slice(template.blocks.len(), size_of::<([u8; 3], u16)>())
                    + data
                    + entities
            })
            .sum();
        eprintln!("{} templates, {bytes} bytes baked", TEMPLATES.len());
        assert!(bytes < 64 * 1024, "{bytes} bytes of templates");
    }
}
