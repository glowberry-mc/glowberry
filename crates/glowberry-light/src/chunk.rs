//! A chunk's light and the bookkeeping the engine keeps beside it.

use bytes::{BufMut, BytesMut};
use glowberry_protocol::{WriteExt, packets::play::LightData};

use crate::{Channel, Height, SectionLight};

/// Bits per column top: enough for 31 light sections.
const TOP_BITS: u32 = 9;
const TOPS_PER_WORD: usize = 64 / TOP_BITS as usize;
const TOP_WORDS: usize = 256usize.div_ceil(TOPS_PER_WORD);

/// Lighting lifecycle of a chunk column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LitState {
    /// Needs lighting from scratch when loaded.
    Unlit,
    /// Interior lit in isolation on a worker; seams and `isLightOn` settle on the game thread.
    Prelit,
    /// Fully lit (`isLightOn = 1`).
    Lit,
}

/// Light for one chunk column. Every section has a layer for each channel;
/// `stored` says which of them vanilla would keep, and only those are saved
/// and sent.
#[derive(Clone, Debug)]
pub struct ChunkLight {
    height: Height,
    layers: [Box<[SectionLight]>; 2],
    /// For each column, the lowest y that sky light reaches undimmed, as an
    /// offset from the bottom of the light range. Packed 9 bits each.
    tops: [u64; TOP_WORDS],
    /// Light sections holding blocks, as the engine last saw them.
    pub(crate) non_empty: u64,
    /// Light sections vanilla keeps layers for.
    pub(crate) stored: u64,
    /// Stored layers that hold data, per channel. A stored layer that was
    /// never lit is vanilla's empty layer: it reads 0, isn't saved, and goes
    /// in the empty mask on the wire. One that went dark again is still data.
    pub(crate) written: [u64; 2],
    /// Sections whose light changed since the last [`take_changed`](Self::take_changed),
    /// as vanilla reports them for light update packets.
    pub(crate) changed: [u64; 2],
    /// Layers written during the current drain, for compaction afterwards.
    pub(crate) touched: [u64; 2],
    lit: LitState,
    settled_faces: u8,
    unsaved: bool,
    /// Part of the current drain's work area.
    pub(crate) in_area: bool,
}

impl ChunkLight {
    /// A chunk that hasn't been lit yet.
    pub fn new(height: Height) -> Self {
        let layers = || {
            (0..height.light_sections())
                .map(|_| SectionLight::Uniform(0))
                .collect()
        };
        Self {
            height,
            layers: [layers(), layers()],
            tops: [0; TOP_WORDS],
            non_empty: 0,
            stored: 0,
            written: [0; 2],
            changed: [0; 2],
            touched: [0; 2],
            lit: LitState::Unlit,
            settled_faces: 0,
            unsaved: false,
            in_area: false,
        }
    }

    /// Light as Anvil stores it, one optional 2,048 byte array per light
    /// section and channel, lowest first. With `lit` false the arrays are
    /// dropped and the engine lights the chunk afresh, as vanilla does.
    /// Settled face bits live in memory only and always start unset on load.
    pub fn from_saved(
        height: Height,
        lit: bool,
        sky: Vec<Option<Box<[u8; 2048]>>>,
        block: Vec<Option<Box<[u8; 2048]>>>,
    ) -> Self {
        let mut light = Self::new(height);
        if !lit {
            return light;
        }
        light.lit = LitState::Lit;
        for (channel, arrays) in [(Channel::Sky, sky), (Channel::Block, block)] {
            for (index, array) in arrays.into_iter().enumerate() {
                let layer = &mut light.layers[channel as usize][index];
                match array {
                    Some(array) => {
                        *layer = SectionLight::from_nibbles(array);
                        light.stored |= 1 << index;
                        light.written[channel as usize] |= 1 << index;
                    }
                    // Unsaved sky in open air settles to what the layers above imply.
                    None if channel == Channel::Sky && height.sky => {
                        *layer = SectionLight::Implied;
                    }
                    None => {}
                }
            }
        }
        light
    }

    /// Light as Anvil stores it, borrowing each 2,048 byte slice directly from
    /// decompressed chunk bytes so uniform and sparse layers never allocate a
    /// temporary 2 KiB array.
    pub fn from_saved_slices(
        height: Height,
        lit: bool,
        sky: &[Option<&[u8; 2048]>],
        block: &[Option<&[u8; 2048]>],
    ) -> Self {
        let mut light = Self::new(height);
        if !lit {
            return light;
        }
        light.lit = LitState::Lit;
        for (channel, arrays) in [(Channel::Sky, sky), (Channel::Block, block)] {
            for (index, array) in arrays.iter().copied().enumerate() {
                let layer = &mut light.layers[channel as usize][index];
                match array {
                    Some(array) => {
                        *layer = SectionLight::from_nibbles_slice(array);
                        light.stored |= 1 << index;
                        light.written[channel as usize] |= 1 << index;
                    }
                    // Unsaved sky in open air settles to what the layers above imply.
                    None if channel == Channel::Sky && height.sky => {
                        *layer = SectionLight::Implied;
                    }
                    None => {}
                }
            }
        }
        light
    }

    /// Transfer a worker's interior lighting before any neighbour has
    /// settled. Anvil intentionally omits these provisional layers.
    pub fn write_prelit(&self, out: &mut Vec<u8>) {
        assert!(self.is_prelit());
        for word in self.tops {
            out.put_u64(word);
        }
        out.put_u64(self.non_empty);
        out.put_u64(self.stored);
        for mask in self.written.into_iter().chain(self.changed) {
            out.put_u64(mask);
        }
        for layer in self.layers.iter().flatten() {
            match layer {
                SectionLight::Uniform(n) => out.put_u8(*n),
                SectionLight::Implied => out.put_u8(16),
                layer => {
                    out.put_u8(17);
                    out.extend_from_slice(&*layer.to_nibbles());
                }
            }
        }
    }

    /// Restore bytes produced by [Self::write_prelit] at this height, returning
    /// `None` if the payload is truncated or violates light invariants.
    pub fn read_prelit(height: Height, input: &mut &[u8]) -> Option<Self> {
        use bytes::Buf;
        let mut light = Self::new(height);
        for slot in &mut light.tops {
            *slot = input.try_get_u64().ok()?;
        }
        light.non_empty = input.try_get_u64().ok()?;
        light.stored = input.try_get_u64().ok()?;
        for slot in &mut light.written {
            *slot = input.try_get_u64().ok()?;
        }
        for slot in &mut light.changed {
            *slot = input.try_get_u64().ok()?;
        }
        let valid = mask_range(0, height.light_sections());
        let all_masks = light.non_empty
            | light.stored
            | light.written[0]
            | light.written[1]
            | light.changed[0]
            | light.changed[1];
        if all_masks & !valid != 0 {
            return None;
        }
        for (channel, layers) in light.layers.iter_mut().enumerate() {
            for (index, layer) in layers.iter_mut().enumerate() {
                *layer = match input.try_get_u8().ok()? {
                    n @ 0..=15 => SectionLight::Uniform(n),
                    16 if channel == Channel::Sky as usize
                        && height.sky
                        && ((light.stored | light.written[0]) >> index) & 1 == 0 =>
                    {
                        SectionLight::Implied
                    }
                    17 => {
                        let (bytes, rest) = input.split_first_chunk::<2048>()?;
                        *input = rest;
                        SectionLight::from_nibbles_slice(bytes)
                    }
                    _ => return None,
                };
            }
        }
        light.collapse_touched();
        light.set_prelit();
        Some(light)
    }

    pub fn height(&self) -> Height {
        self.height
    }

    /// Whether the light is complete, stored as `isLightOn` in chunk NBT.
    pub fn is_lit(&self) -> bool {
        self.lit == LitState::Lit
    }

    pub fn is_prelit(&self) -> bool {
        self.lit == LitState::Prelit
    }

    /// Whether the chunk already holds computed light levels (either pre-lit or fully lit).
    pub fn has_levels(&self) -> bool {
        self.lit != LitState::Unlit
    }

    pub(crate) fn set_prelit(&mut self) {
        self.lit = LitState::Prelit;
        self.unsaved = true;
    }

    pub(crate) fn set_lit(&mut self) {
        if self.lit != LitState::Lit {
            self.lit = LitState::Lit;
            self.unsaved = true;
        }
    }

    /// Settled horizontal faces in north, south, west, east bit order, lowest first.
    pub fn settled_faces(&self) -> u8 {
        self.settled_faces
    }

    /// Records a face whose seam has been checked while both neighbours are
    /// loaded. Kept in memory only, so it never marks a chunk unsaved and is
    /// never persisted to disk.
    pub(crate) fn settle_face(&mut self, bit: u8) {
        self.settled_faces |= bit;
    }

    /// Clears the in-memory settled face cache, as if the chunk were loaded
    /// fresh from disk.
    pub fn clear_settled_faces(&mut self) {
        self.settled_faces = 0;
    }

    /// Whether light changed since it was last saved.
    pub fn is_unsaved(&self) -> bool {
        self.unsaved
    }

    pub(crate) fn set_unsaved(&mut self, unsaved: bool) {
        self.unsaved = unsaved;
    }

    /// Takes a copy of a chunk out of the drain it was made during: out of
    /// the work area, its layers as compact as a finished drain leaves
    /// them and with no sections to report. A world that copies a chunk as
    /// its light is about to change calls this on the copy, which may later
    /// be read back as a chunk and mustn't look half-drained.
    pub fn leave_drain(&mut self) {
        if std::mem::take(&mut self.in_area) {
            self.compact();
        }
        self.changed = [0; 2];
    }

    /// Whether light changed since this was last cleared, so the chunk needs saving.
    pub fn take_unsaved(&mut self) -> bool {
        std::mem::take(&mut self.unsaved)
    }

    /// Sections whose light changed since the last call, as `[sky, block]`
    /// masks by light section. These are the filters for a light update packet.
    pub fn take_changed(&mut self) -> [u64; 2] {
        std::mem::take(&mut self.changed)
    }

    /// Whether vanilla keeps a layer for this light section.
    pub fn is_stored(&self, index: usize) -> bool {
        self.stored >> index & 1 != 0
    }

    /// The layer to save for a light section, if vanilla would save one.
    pub fn saved_layer(&self, channel: Channel, index: usize) -> Option<&SectionLight> {
        (!self.is_prelit() && self.written[channel as usize] >> index & 1 != 0)
            .then(|| &self.layers[channel as usize][index])
    }

    /// The level at chunk-local `x` and `z` and world `y`. Outside the light
    /// range the sky is open above and dark below, and there is no block light.
    pub fn level(&self, channel: Channel, x: usize, y: i32, z: usize) -> u8 {
        match self.height.light_index(y) {
            Some(index) => self.get(channel, index, local_index(x, y, z)),
            None if channel == Channel::Sky && self.height.sky && y >= self.height.max_y() => 15,
            None => 0,
        }
    }

    pub(crate) fn layer(&self, channel: Channel, index: usize) -> &SectionLight {
        &self.layers[channel as usize][index]
    }

    pub(crate) fn layer_mut(&mut self, channel: Channel, index: usize) -> &mut SectionLight {
        &mut self.layers[channel as usize][index]
    }

    /// The level at a light section and section index.
    #[inline]
    pub(crate) fn get(&self, channel: Channel, index: usize, local: usize) -> u8 {
        let layers = &self.layers[channel as usize];
        // Compaction can look one section above the light range.
        let Some(layer) = layers.get(index) else {
            return 15;
        };
        layer.get(local).unwrap_or_else(|| {
            // Implied layers take the bottom row of the nearest concrete layer above.
            let column = local & 0xFF;
            layers[index + 1..]
                .iter()
                .find_map(|layer| layer.get(column))
                .unwrap_or(15)
        })
    }

    /// Sets a level, returning whether it changed.
    pub(crate) fn set(&mut self, channel: Channel, index: usize, local: usize, level: u8) -> bool {
        if matches!(self.layers[channel as usize][index], SectionLight::Implied) {
            self.make_concrete(index);
        }
        let changed = self.layers[channel as usize][index].set(local, level);
        if changed {
            self.touched[channel as usize] |= 1 << index;
            self.unsaved = true;
            if level > 0 {
                self.written[channel as usize] |= 1 << index;
            }
        }
        changed
    }

    /// Replaces a whole layer, as the first light of a fresh chunk does.
    pub(crate) fn fill(&mut self, channel: Channel, index: usize, level: u8) {
        self.layers[channel as usize][index] = SectionLight::Uniform(level);
        self.touched[channel as usize] |= 1 << index;
        self.unsaved = true;
        if level > 0 {
            self.written[channel as usize] |= 1 << index;
        }
    }

    /// Fills open sky (level 15) for every voxel with `y >= tops[column]` in a
    /// transition section of a fresh chunk, avoiding per-voxel enum dispatch.
    pub(crate) fn fill_sky_partial(&mut self, index: usize, bottom: i32, tops: &[i32; 256]) {
        let mut nibbles = Box::new([0u8; 2048]);
        for ly in 0..16 {
            let y = bottom + ly as i32;
            let row = &mut nibbles[ly * 128..(ly + 1) * 128];
            for (byte_idx, slot) in row.iter_mut().enumerate() {
                let col = byte_idx * 2;
                let lo = if y >= tops[col] { 0x0F } else { 0 };
                let hi = if y >= tops[col + 1] { 0xF0 } else { 0 };
                *slot = lo | hi;
            }
        }
        self.layers[Channel::Sky as usize][index] = SectionLight::Nibbles(nibbles);
        self.touched[Channel::Sky as usize] |= 1 << index;
        self.unsaved = true;
        self.written[Channel::Sky as usize] |= 1 << index;
    }

    /// Collapses touched uniform layers without thinning to `Sparse`, used at
    /// the end of worker pre-lighting before seam settling runs.
    pub(crate) fn collapse_touched(&mut self) {
        let touched = std::mem::take(&mut self.touched);
        for channel in Channel::BOTH {
            for index in bits(touched[channel as usize]) {
                self.layers[channel as usize][index].collapse();
            }
        }
        // Leave `touched` marking any remaining `Nibbles` so the main-thread
        // drain compacts and thins them once seams settle.
        for channel in Channel::BOTH {
            let mut remaining = 0u64;
            for (index, layer) in self.layers[channel as usize].iter().enumerate() {
                if matches!(layer, SectionLight::Nibbles(_)) {
                    remaining |= 1 << index;
                }
            }
            self.touched[channel as usize] = remaining;
        }
    }

    /// Clears `written` for layers that settled back to all-zero on a fresh
    /// chunk that had block edits before its first drain completed.
    pub(crate) fn clear_empty_written(&mut self) {
        for channel in Channel::BOTH {
            let mut mask = self.written[channel as usize];
            for index in bits(mask) {
                if self.layers[channel as usize][index].is_zero() {
                    mask &= !(1 << index);
                }
            }
            self.written[channel as usize] = mask;
        }
    }

    /// Turns an implied sky layer, and any implied ones above it, into real levels.
    pub(crate) fn make_concrete(&mut self, index: usize) {
        let sky = &mut self.layers[Channel::Sky as usize];
        let Some(source) = (index..sky.len()).find(|&i| !matches!(sky[i], SectionLight::Implied))
        else {
            sky[index..].fill(SectionLight::Uniform(15));
            return;
        };
        let layer = match &sky[source] {
            SectionLight::Uniform(level) => SectionLight::Uniform(*level),
            SectionLight::Implied => unreachable!(),
            concrete => {
                let mut copy = concrete.to_nibbles();
                let (bottom, above) = copy.split_at_mut(128);
                for row in above.as_chunks_mut::<128>().0 {
                    row.copy_from_slice(bottom);
                }
                SectionLight::Nibbles(copy)
            }
        };
        sky[index..source].fill(layer);
        self.touched[Channel::Sky as usize] |= mask_range(index, source);
    }

    /// Turns every implied layer into real levels.
    pub(crate) fn make_all_concrete(&mut self) {
        let sky = &self.layers[Channel::Sky as usize];
        if let Some(index) = sky.iter().rposition(|l| matches!(l, SectionLight::Implied)) {
            // Working down means each copy comes from a concrete layer.
            for i in (0..=index).rev() {
                if matches!(self.layers[Channel::Sky as usize][i], SectionLight::Implied) {
                    self.make_concrete(i);
                }
            }
        }
    }

    /// Collapses the layers written this drain: uniform ones lose their
    /// arrays, sky in sections nothing stores becomes implied again where
    /// it matches what the layers above imply, and what is left goes sparse
    /// where that is smaller.
    pub(crate) fn compact(&mut self) {
        let touched = std::mem::take(&mut self.touched);
        if touched == [0; 2] {
            return;
        }
        for channel in Channel::BOTH {
            for index in bits(touched[channel as usize]) {
                self.layers[channel as usize][index].collapse();
            }
        }
        if touched[Channel::Sky as usize] != 0 {
            let sky_len = self.layers[Channel::Sky as usize].len();
            let mut scratch = None;
            for index in (0..sky_len).rev() {
                if self.stored >> index & 1 != 0 {
                    continue;
                }
                let implied = match &self.layers[Channel::Sky as usize][index] {
                    SectionLight::Nibbles(nibbles) => self.rows_match_above(index, nibbles),
                    layer @ SectionLight::Sparse(_) => {
                        let buf = match &mut scratch {
                            Some(buf) => buf,
                            None => scratch.insert([0u8; 2048]),
                        };
                        layer.write_nibbles(buf);
                        self.rows_match_above(index, buf)
                    }
                    SectionLight::Uniform(_) | SectionLight::Implied => false,
                };
                if implied {
                    self.layers[Channel::Sky as usize][index] = SectionLight::Implied;
                    // The layer now inherits light and has no array to save.
                    self.written[Channel::Sky as usize] &= !(1 << index);
                }
            }
        }
        for channel in Channel::BOTH {
            for index in bits(touched[channel as usize]) {
                self.layers[channel as usize][index].thin();
            }
        }
    }

    fn rows_match_above(&self, index: usize, nibbles: &[u8; 2048]) -> bool {
        let rows = nibbles.as_chunks::<128>().0;
        if !rows[1..].iter().all(|row| row == &rows[0]) {
            return false;
        }
        (0..256).all(|column| {
            let level = (nibbles[column >> 1] >> ((column & 1) * 4)) & 0xF;
            level == self.get(Channel::Sky, index + 1, column)
        })
    }

    pub(crate) fn top(&self, x: usize, z: usize) -> i32 {
        let i = z * 16 + x;
        let shift = (i % TOPS_PER_WORD) as u32 * TOP_BITS;
        let offset = (self.tops[i / TOPS_PER_WORD] >> shift) & ((1 << TOP_BITS) - 1);
        self.height.min_light_y() + offset as i32
    }

    pub(crate) fn set_top(&mut self, x: usize, z: usize, y: i32) {
        let i = z * 16 + x;
        let shift = (i % TOPS_PER_WORD) as u32 * TOP_BITS;
        let offset = (y - self.height.min_light_y()) as u64;
        let word = &mut self.tops[i / TOPS_PER_WORD];
        *word = (*word & !(((1 << TOP_BITS) - 1) << shift)) | (offset << shift);
    }

    /// The light block of `light_update` and `level_chunk_with_light` for
    /// the sections in each filter.
    pub fn packet_data(&self, [sky_filter, block_filter]: [u64; 2]) -> PacketLight<'_> {
        // A dimension without sky light sends no sky layers, not even empty ones.
        let sky_filter = if self.height.sky { sky_filter } else { 0 };
        let masks = |channel: Channel, filter: u64| {
            let present = filter & self.stored;
            let data = present & self.written[channel as usize];
            (data, present & !data)
        };
        let (sky, empty_sky) = masks(Channel::Sky, sky_filter);
        let (block, empty_block) = masks(Channel::Block, block_filter);
        PacketLight {
            light: self,
            masks: [sky, block, empty_sky, empty_block],
        }
    }

    fn write_layers(&self, out: &mut BytesMut, sky: u64, block: u64) {
        for (channel, mut mask) in [(Channel::Sky, sky), (Channel::Block, block)] {
            out.put_varint(mask.count_ones() as i32);
            while mask != 0 {
                let index = mask.trailing_zeros() as usize;
                mask &= mask - 1;
                out.put_varint(2048);
                match self.layer(channel, index) {
                    SectionLight::Uniform(level) => out.put_bytes(level * 0x11, 2048),
                    SectionLight::Nibbles(nibbles) => out.put_slice(&nibbles[..]),
                    sparse @ SectionLight::Sparse(_) => {
                        let mut nibbles = [0; 2048];
                        sparse.write_nibbles(&mut nibbles);
                        out.put_slice(&nibbles);
                    }
                    SectionLight::Implied => unreachable!("stored layers are concrete"),
                }
            }
        }
    }

    /// Heap bytes held by this chunk's light, for measurements.
    pub fn heap_bytes(&self) -> usize {
        let layers = self
            .layers
            .iter()
            .map(|l| l.len() * size_of::<SectionLight>());
        let arrays = self
            .layers
            .iter()
            .flat_map(|l| l.iter())
            .map(SectionLight::heap_bytes);
        layers.sum::<usize>() + arrays.sum::<usize>()
    }
}

/// A chunk's light, filtered to some sections, ready to encode.
pub struct PacketLight<'a> {
    light: &'a ChunkLight,
    masks: [u64; 4],
}

impl PacketLight<'_> {
    /// Four byte-trimmed bitsets and two layer lists. All six counts fit
    /// in one byte, and each 2,048 byte layer has a two-byte length.
    pub fn wire_len(&self) -> usize {
        let [sky, block, ..] = self.masks;
        let layers = (sky.count_ones() + block.count_ones()) as usize;
        let masks = self.masks.map(|mask| 8 - mask.leading_zeros() as usize / 8);
        6 + masks.iter().sum::<usize>() + layers * (2 + 2048)
    }
}

impl LightData for PacketLight<'_> {
    fn write_light(&self, out: &mut BytesMut) {
        for mask in self.masks {
            out.put_bitset(&[mask]);
        }
        let [sky, block, ..] = self.masks;
        self.light.write_layers(out, sky, block);
    }
}

/// Index within a section, in vanilla's YZX order.
pub(crate) fn local_index(x: usize, y: i32, z: usize) -> usize {
    (((y & 15) as usize) << 8) | (z << 4) | x
}

/// The set bits of `mask`, lowest first.
pub(crate) fn bits(mut mask: u64) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        (mask != 0).then(|| {
            let index = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            index
        })
    })
}

/// Bits `from..to`.
pub(crate) fn mask_range(from: usize, to: usize) -> u64 {
    if to <= from {
        0
    } else {
        (u64::MAX >> (64 - (to - from))) << from
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_light_counts_only_transmitted_layers() {
        for height in [Height::OVERWORLD, Height::OVERWORLD.without_sky()] {
            let mut light = ChunkLight::new(height);
            light.stored = 1 | (1 << 8) | (1 << 25);
            light.written = [1 << 25, 1];
            light.layers[0][25] = SectionLight::Uniform(15);
            light.layers[1][0] = SectionLight::Uniform(3);
            let packet = light.packet_data([height.light_mask(), 1 | (1 << 8)]);
            let mut expected = BytesMut::new();
            expected.put_bitset(&[if height.sky { 1 << 25 } else { 0 }]);
            expected.put_bitset(&[1]);
            expected.put_bitset(&[if height.sky { 1 | (1 << 8) } else { 0 }]);
            expected.put_bitset(&[1 << 8]);
            for (present, byte) in [(height.sky, 0xff), (true, 0x33)] {
                expected.put_varint(i32::from(present));
                if present {
                    expected.put_varint(2048);
                    expected.put_bytes(byte, 2048);
                }
            }
            let mut actual = BytesMut::new();
            packet.write_light(&mut actual);
            assert_eq!(packet.wire_len(), expected.len());
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn implied_sky_copies_the_bottom_row_above() {
        let mut light = ChunkLight::new(Height::new(0, 2));
        light.layers[0] = vec![
            SectionLight::Implied,
            SectionLight::Implied,
            SectionLight::Uniform(0),
            SectionLight::Implied,
        ]
        .into();
        light.set(Channel::Sky, 2, local_index(3, 0, 4), 9);
        // Sections 0 and 1 read the bottom of section 2; section 3 is open sky.
        assert_eq!(light.level(Channel::Sky, 3, -5, 4), 9);
        assert_eq!(light.level(Channel::Sky, 3, 15, 4), 9);
        assert_eq!(light.level(Channel::Sky, 3, 1, 3), 0);
        assert_eq!(light.level(Channel::Sky, 0, 40, 0), 15);
        light.make_all_concrete();
        assert!(matches!(light.layers[0][0], SectionLight::Nibbles(_)));
        assert_eq!(light.level(Channel::Sky, 3, 7, 4), 9);
        assert_eq!(light.layers[0][3], SectionLight::Uniform(15));
    }

    #[test]
    fn a_trimmed_sky_layer_keeps_its_light_without_a_saved_array() {
        let mut light = ChunkLight::new(Height::new(0, 2));
        let column = local_index(3, 0, 4);
        light.stored = 1 << 2;
        light.set(Channel::Sky, 2, column, 9);
        for y in 0..16 {
            light.set(Channel::Sky, 1, column + y * 256, 9);
        }
        assert!(light.saved_layer(Channel::Sky, 1).is_some());

        light.compact();

        assert_eq!(light.level(Channel::Sky, 3, 12, 4), 9);
        assert!(light.saved_layer(Channel::Sky, 1).is_none());
        assert!(light.saved_layer(Channel::Sky, 2).is_some());
    }

    #[test]
    fn tops_round_trip() {
        let mut light = ChunkLight::new(Height::OVERWORLD);
        light.set_top(15, 15, 336);
        light.set_top(0, 0, -80);
        assert_eq!((light.top(15, 15), light.top(0, 0)), (336, -80));
    }
}
