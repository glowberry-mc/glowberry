//! A worker owns its generator and scratch. Only the scheduler owns the
//! world, including the parts of a loan the worker does not need.

use super::{transfer, *};
use crate::host::Host;
use bytes::{Buf, BufMut};
use generation::{Decoration, Done, Job, Staged};
use glowberry_terrain::Scratch;
use pipeline::around;
use std::{
    cell::Cell,
    sync::atomic::{AtomicU64, Ordering},
};

const TERRAIN: u8 = 0;
const DECORATE: u8 = 1;
const LIGHT: u8 = 2;
const NEEDS_STORAGE: u8 = 3;

// The common prefix is echoed even for light jobs. The host supplies a
// fresh entropy seed per instance, the serial separates loans within it.
const STAGE: usize = 16;
pub(crate) const HEADER: usize = STAGE + 2 + 8;
const REPLY: u8 = 0x80;

const FOOTER: usize = 8;

fn seal(bytes: &mut Vec<u8>) {
    bytes.put_u32(bytes.len() as u32);
    bytes.put_u32(crc32fast::hash(bytes));
}

fn intact(bytes: &[u8]) -> bool {
    if bytes.len() < HEADER + FOOTER {
        return false;
    }
    let (payload, mut footer) = bytes.split_at(bytes.len() - FOOTER);
    footer.get_u32() as usize == payload.len()
        && footer.get_u32() == crc32fast::hash(&bytes[..bytes.len() - 4])
}

/// A trusted job for a worker running the same build. Keep a copy for retries.
#[derive(Clone)]
pub struct WorldgenJob(Vec<u8>);

impl WorldgenJob {
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, String> {
        if !intact(&bytes)
            || bytes[STAGE] > LIGHT
            || bytes[STAGE + 1] as usize >= Dimension::ALL.len()
        {
            return Err("expected a worldgen job".into());
        }
        Ok(Self(bytes))
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.0
    }

    #[cfg(all(test, feature = "embedded"))]
    pub(crate) fn stage(&self) -> u8 {
        self.0[STAGE]
    }
}

impl AsRef<[u8]> for WorldgenJob {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

/// A worker result. The checksum catches accidental changes in transit.
/// This is a private, trusted format, not a decoder for client input.
pub struct WorldgenReply(Vec<u8>);

impl WorldgenReply {
    fn seal(mut bytes: Vec<u8>) -> Self {
        bytes[STAGE] |= REPLY;
        seal(&mut bytes);
        Self(bytes)
    }

    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, String> {
        if !intact(&bytes) || bytes[STAGE] & REPLY == 0 {
            return Err("expected a worldgen reply".into());
        }
        Ok(Self(bytes))
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.0
    }

    pub(crate) fn payload(&self) -> &[u8] {
        &self.0[..self.0.len() - FOOTER]
    }
}

impl AsRef<[u8]> for WorldgenReply {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

struct Source {
    dimension: Dimension,
    settings: Box<[u8]>,
    generator: Arc<dyn Staged>,
}

impl Source {
    fn open(dimension: Dimension, settings: &[u8]) -> Self {
        let mut data = settings;
        let seed = data.get_i64();
        let structures = data.get_u8() != 0;
        let source = if data.get_u8() != 0 {
            let saved =
                glowberry_nbt::read_disk_compound_slice(&mut data, Limits::unlimited()).unwrap();
            preset::Source::read(dimension, &saved).unwrap()
        } else {
            preset::Source::OWN
        };
        let terrain = source.terrain(dimension, seed, structures);
        let generator = terrain.staged().unwrap();
        Self {
            dimension,
            settings: settings.into(),
            generator,
        }
    }
}

/// Make one per worker after opening content in that instance. Drop it
/// when retiring the worker to release the generator caches and scratch.
pub struct WorldgenWorker {
    source: Option<Source>,
    scratch: Option<Scratch>,
    light: Option<Relighter>,
    #[cfg(test)]
    pub(crate) force_storage: bool,
}

impl WorldgenWorker {
    pub fn new(_: crate::game::embedded::Content) -> Self {
        Self {
            source: None,
            scratch: None,
            light: None,
            #[cfg(test)]
            force_storage: false,
        }
    }

    /// Run one trusted job from the same server build. Return the bytes
    /// unchanged to the server that issued the job. Invalid input can panic.
    pub fn run(&mut self, job: WorldgenJob) -> WorldgenReply {
        let mut bytes = job.0;
        bytes.truncate(bytes.len() - FOOTER);
        let mut input = bytes.as_slice();
        input.advance(STAGE);
        let stage = input.get_u8();
        let dimension = Dimension::ALL[input.get_u8() as usize];
        let height = dimension.height();
        let centre = transfer::pos(&mut input).expect("valid worldgen job");
        if stage == LIGHT {
            let mut region: [Option<Chunk>; 9] = std::array::from_fn(|_| None);
            let mut borders: [Option<glowberry_light::BorderFaces>; 9] =
                std::array::from_fn(|_| None);
            let mut was_prelit = [false; 9];
            for (slot_idx, (slot, border_slot)) in
                region.iter_mut().zip(borders.iter_mut()).enumerate()
            {
                let tag = input.get_u8();
                match tag {
                    0 => {}
                    1 | 2 => {
                        let mut chunk = Chunk::empty_in(height);
                        for section in &mut chunk.sections {
                            *section = chunk::Section::read_job(&mut input, false, false)
                                .expect("valid worldgen job");
                        }
                        if slot_idx == 4 {
                            for kind in [2usize, 3] {
                                for word in &mut chunk.heightmaps[kind].0 {
                                    *word = input.get_u64();
                                }
                            }
                        }
                        if tag == 2 {
                            chunk.light = ChunkLight::read_prelit(height, &mut input)
                                .expect("valid worldgen job");
                            was_prelit[slot_idx] = true;
                        }
                        *slot = Some(chunk);
                    }
                    3 => {
                        *border_slot = Some(
                            glowberry_light::BorderFaces::read(height, &mut input)
                                .expect("valid worldgen job"),
                        );
                    }
                    _ => panic!("unknown light slot tag"),
                }
            }
            bytes.truncate(HEADER);
            let (centre_borders, pop_light) =
                generation::prelight_region_chunks(&mut region, &borders, &mut self.light);
            for (slot_idx, chunk) in region.iter().enumerate() {
                if let Some(chunk) = chunk
                    && !was_prelit[slot_idx]
                {
                    chunk.light.write_prelit(&mut bytes);
                }
            }
            centre_borders.write(&mut bytes);
            if let Some(pop_light) = pop_light {
                bytes.put_u8(1);
                pop_light.write(&mut bytes);
            } else {
                bytes.put_u8(0);
            }
            return WorldgenReply::seal(bytes);
        }

        let entropy = input.get_u64();
        let peaceful = input.get_u8() != 0;
        let len = input.get_u32() as usize;
        let (settings, rest) = input.split_at(len);
        input = rest;
        let source = match &mut self.source {
            Some(previous)
                if previous.dimension == dimension && previous.settings.as_ref() == settings =>
            {
                previous
            }
            slot => slot.insert(Source::open(dimension, settings)),
        };
        let generator = &source.generator;
        generator.set_peaceful(peaceful);
        let payload = bytes.len() - input.len();
        let job = match stage {
            TERRAIN => Job::Terrain(centre, None),
            DECORATE => {
                let mut region = Box::new(std::array::from_fn(|_| None));
                for (at, slot) in around(centre, 1).zip(region.iter_mut()) {
                    if input.get_u8() != 0 {
                        let chunk = slot.insert(Box::new(Chunk::empty_in(height)));
                        transfer::decode(&mut input, height, false, false)
                            .expect("valid worldgen job")
                            .commit(at, chunk, false);
                    }
                }
                Job::Decorate(centre, region)
            }
            _ => panic!("unknown generation stage"),
        };
        // A mineshaft corridor can reach beyond the loan. Only the
        // scheduler can check saved chunks and atomically claim a spawner.
        // Return the original loan for local execution in that rare case.
        let needs_storage = Cell::new(false);
        let host = Host::new(Box::new(|| Duration::ZERO), entropy);
        let done = host.run(|| {
            job.run(&**generator, &mut self.scratch, &|_, _| {
                needs_storage.set(true);
                false
            })
        });
        #[cfg(test)]
        if stage == DECORATE && self.force_storage {
            needs_storage.set(true);
        }
        if needs_storage.get() {
            bytes[STAGE] = NEEDS_STORAGE;
            bytes.drain(HEADER..payload);
            return WorldgenReply::seal(bytes);
        }
        bytes.truncate(HEADER);
        match done {
            Done::Terrain(at, mut chunk) => transfer::write(&mut bytes, at, &mut chunk, true),
            Done::Decorated {
                centre,
                mut region,
                decoration,
            } => {
                for written in decoration.written {
                    bytes.put_u8(written as u8);
                }
                bytes.put_u32(decoration.room_starts.len() as u32);
                for pos in decoration.room_starts {
                    transfer::put_pos(&mut bytes, pos);
                }
                bytes.put_u32(decoration.cave_spawners.len() as u32);
                for at in decoration.cave_spawners {
                    for coord in at {
                        bytes.put_i32(coord);
                    }
                }
                for (at, slot) in around(centre, 1).zip(region.iter_mut()) {
                    if let Some(chunk) = slot {
                        transfer::write(&mut bytes, at, chunk, false);
                    }
                }
            }
        }
        WorldgenReply::seal(bytes)
    }
}

pub(in crate::world) struct Loans {
    base: u64,
    dimension: Dimension,
    settings: Box<[u8]>,
    pending: Vec<(u64, Job)>,
}

impl Loans {
    pub(in crate::world) fn new(dimension: Dimension, terrain: &Terrain, base: u64) -> Self {
        let (seed, structures, saved) = terrain.worker_settings();
        let mut settings = Vec::new();
        settings.put_i64(seed);
        settings.put_u8(structures as u8);
        settings.put_u8(saved.is_some() as u8);
        if let Some(saved) = saved {
            glowberry_nbt::write_disk_buf(&mut settings, "", &Tag::compound(saved)).unwrap();
        }
        Self {
            dimension,
            base,
            settings: settings.into_boxed_slice(),
            pending: Vec::new(),
        }
    }

    pub(in crate::world) fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    pub(in crate::world) fn len(&self) -> usize {
        self.pending.len()
    }

    pub(in crate::world) fn issue(&mut self, mut job: Job, peaceful: bool) -> WorldgenJob {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let mut out = Vec::new();
        out.put_u64(self.base);
        out.put_u64(id);
        out.put_u8(stage_of(&job));
        out.put_u8(self.dimension as u8);
        transfer::put_pos(&mut out, job.target().0);
        if let Job::Prelight(_, _, region, borders) = &job {
            // Read-only blocks (and any cached isolated prelight on neighbours)
            // or finished neighbours' outer faces go out once. Only newly
            // computed isolated light, centre borders and population light come back.
            for (slot_idx, (slot, border)) in region.iter().zip(borders.iter()).enumerate() {
                match (slot, border) {
                    (Some(chunk), _) => {
                        let prelit = chunk.light.is_prelit();
                        out.put_u8(if prelit { 2 } else { 1 });
                        for section in &chunk.sections {
                            section.write_job(&mut out, false);
                        }
                        if slot_idx == 4 {
                            for kind in [2usize, 3] {
                                for word in chunk.heightmaps[kind].0 {
                                    out.put_u64(word);
                                }
                            }
                        }
                        if prelit {
                            chunk.light.write_prelit(&mut out);
                        }
                    }
                    (None, Some(border)) => {
                        out.put_u8(3);
                        border.write(&mut out);
                    }
                    (None, None) => out.put_u8(0),
                }
            }
        } else {
            out.put_u64(crate::host::entropy().unwrap());
            out.put_u8(peaceful as u8);
            out.put_u32(self.settings.len() as u32);
            out.extend_from_slice(&self.settings);
            if let Job::Decorate(centre, region) = &mut job {
                for (at, slot) in around(*centre, 1).zip(region.iter_mut()) {
                    out.put_u8(slot.is_some() as u8);
                    if let Some(chunk) = slot {
                        transfer::write(&mut out, at, chunk, false);
                    }
                }
            }
        }
        self.pending.push((id, job));
        seal(&mut out);
        WorldgenJob(out)
    }

    pub(in crate::world) fn complete(
        &mut self,
        mut input: &[u8],
        height: Height,
    ) -> Option<Result<Request, Job>> {
        if input.try_get_u64().ok()? != self.base {
            return None;
        }
        let id = input.try_get_u64().ok()?;
        let stage = input.try_get_u8().ok()? ^ REPLY;
        if input.try_get_u8().ok()? != self.dimension as u8 {
            return None;
        }
        let at = transfer::pos(&mut input)?;
        let index = self.pending.iter().position(|(issued, _)| *issued == id)?;
        let job = &self.pending[index].1;
        let expected = stage_of(job);
        if at != job.target().0
            || !(stage == expected || (expected == DECORATE && stage == NEEDS_STORAGE))
        {
            return None;
        }
        // The frame length and checksum were verified before decoding. Keep
        // the loan until the decoder has consumed precisely its payload too.
        let result = match &mut self.pending[index].1 {
            Job::Prelight(_, _, region, _) => {
                let mut lights: [Option<ChunkLight>; 9] = std::array::from_fn(|_| None);
                for (slot, out) in region.iter().zip(lights.iter_mut()) {
                    if let Some(chunk) = slot
                        && !chunk.light.is_prelit()
                    {
                        *out = Some(ChunkLight::read_prelit(height, &mut input)?);
                    }
                }
                let centre_borders = glowberry_light::BorderFaces::read(height, &mut input)?;
                let pop_light = match input.try_get_u8().ok()? {
                    0 => None,
                    1 => Some(super::population::PopulationLight::read(&mut input)?),
                    _ => return None,
                };
                if !input.is_empty() {
                    return None;
                }
                let (_, Job::Prelight(_, seq, mut region, _)) = self.pending.swap_remove(index)
                else {
                    unreachable!()
                };
                for (slot, light) in region.iter_mut().zip(lights) {
                    if let (Some(chunk), Some(light)) = (slot, light) {
                        chunk.light = light;
                    }
                }
                region[4]
                    .as_deref_mut()
                    .expect("prelight centre chunk")
                    .set_population_light(pop_light);
                Ok(Request::Prelit(
                    at,
                    seq,
                    region,
                    Some(Arc::new(centre_borders)),
                ))
            }
            Job::Terrain(..) => {
                let decoded = transfer::decode(&mut input, height, true, true)?;
                if !input.is_empty() {
                    return None;
                }
                let mut chunk = Box::new(Chunk::empty_in(height));
                decoded.commit(at, &mut chunk, true);
                self.pending.swap_remove(index);
                Ok(Request::Generated(Done::Terrain(at, chunk)))
            }
            Job::Decorate(_, region) => {
                let decoration = if stage != NEEDS_STORAGE {
                    let mut written = [false; 9];
                    for flag in &mut written {
                        *flag = match input.try_get_u8().ok()? {
                            0 => false,
                            1 => true,
                            _ => return None,
                        };
                    }
                    let room_len = input.try_get_u32().ok()? as usize;
                    if input.len() / 8 < room_len {
                        return None;
                    }
                    let mut room_starts = Vec::with_capacity(room_len);
                    for _ in 0..room_len {
                        room_starts.push(transfer::pos(&mut input)?);
                    }
                    let spawner_len = input.try_get_u32().ok()? as usize;
                    if input.len() / 12 < spawner_len {
                        return None;
                    }
                    let mut cave_spawners = Vec::with_capacity(spawner_len);
                    for _ in 0..spawner_len {
                        cave_spawners.push([
                            input.try_get_i32().ok()?,
                            input.try_get_i32().ok()?,
                            input.try_get_i32().ok()?,
                        ]);
                    }
                    Some(Decoration {
                        written,
                        room_starts,
                        cave_spawners,
                    })
                } else {
                    None
                };
                // Decode every present chunk into locals before checking for
                // trailing bytes, leaving the loan and every lent chunk
                // untouched if any part of the reply fails. `transfer::write`
                // already took the lent chunks' sections, so committing moves
                // the decoded allocations in without an extra copy.
                let mut decoded: [Option<transfer::DecodedChunk>; 9] =
                    std::array::from_fn(|_| None);
                for (slot, out) in region.iter().zip(decoded.iter_mut()) {
                    if decoration.is_none() {
                        let present = match input.try_get_u8().ok()? {
                            0 => false,
                            1 => true,
                            _ => return None,
                        };
                        if present != slot.is_some() {
                            return None;
                        }
                    }
                    if slot.is_some() {
                        *out = Some(transfer::decode(&mut input, height, false, true)?);
                    }
                }
                if !input.is_empty() {
                    return None;
                }
                let (_, Job::Decorate(_, mut region)) = self.pending.swap_remove(index) else {
                    unreachable!()
                };
                for ((pos, slot), chunk) in around(at, 1).zip(region.iter_mut()).zip(decoded) {
                    if let (Some(slot), Some(chunk)) = (slot, chunk) {
                        chunk.commit(pos, slot, false);
                    }
                }
                match decoration {
                    Some(decoration) => Ok(Request::Generated(Done::Decorated {
                        centre: at,
                        region,
                        decoration,
                    })),
                    None => Err(Job::Decorate(at, region)),
                }
            }
            _ => unreachable!(),
        };
        Some(result)
    }
}

fn stage_of(job: &Job) -> u8 {
    match job {
        Job::Terrain(..) => TERRAIN,
        Job::Decorate(..) => DECORATE,
        Job::Prelight(..) => LIGHT,
        _ => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::flat::FlatGenerator;

    #[test]
    fn mismatched_reply_headers_leave_the_loan_outstanding() {
        let dimension = Dimension::Overworld;
        let height = dimension.height();
        let terrain = Terrain::flat(FlatGenerator::classic(), 42, true);
        let mut loans = Loans::new(dimension, &terrain, 123);
        let at = ChunkPos { x: 7, z: -1 };
        let mut region: Box<[Option<Box<Chunk>>; 9]> = Box::default();
        region[4] = Some(Box::new(Chunk::empty_in(height)));
        let job = loans.issue(Job::Prelight(at, 0, region, Box::default()), false);
        let mut header = job.as_ref()[..HEADER].to_vec();
        header[STAGE] |= REPLY;
        for (offset, mask) in [
            (0, 1),
            (8, 1),
            (STAGE, 1),
            (STAGE, 2),
            (STAGE + 1, 1),
            (HEADER - 1, 1),
        ] {
            let mut wrong = header.clone();
            wrong[offset] ^= mask;
            assert!(loans.complete(&wrong, height).is_none());
            assert!(!loans.is_empty());
        }
    }
}
