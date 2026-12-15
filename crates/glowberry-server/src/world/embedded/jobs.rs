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

#[derive(PartialEq)]
struct Source {
    dimension: Dimension,
    seed: i64,
    structures: bool,
    flat: Option<FlatGenerator>,
}

impl Source {
    fn open(&self) -> Arc<dyn Staged> {
        match self.dimension {
            Dimension::Overworld => match &self.flat {
                Some(flat) => Terrain::flat(flat.clone(), self.seed, true)
                    .staged()
                    .unwrap(),
                None => Arc::new(Overworld::new(self.seed, self.structures)),
            },
            Dimension::Nether => Arc::new(Nether::new(self.seed, self.structures)),
            Dimension::End => Arc::new(generation::End::new(self.seed)),
        }
    }
}

/// Make one per worker after opening content in that instance. Drop it
/// when retiring the worker to release the generator caches and scratch.
pub struct WorldgenWorker {
    generator: Option<(Source, Arc<dyn Staged>)>,
    scratch: Option<Scratch>,
    light: Option<Relighter>,
}

impl WorldgenWorker {
    pub fn new(_: crate::game::embedded::Content) -> Self {
        Self {
            generator: None,
            scratch: None,
            light: None,
        }
    }

    /// Run one trusted job from the same server build. Return the bytes
    /// unchanged to the server that issued the job. Invalid input can panic.
    pub fn run(&mut self, mut bytes: Vec<u8>) -> Vec<u8> {
        let mut input = bytes.as_slice();
        input.advance(8);
        let stage = input.get_u8();
        let dimension = Dimension::ALL[input.get_u8() as usize];
        let height = dimension.height();
        if stage == LIGHT {
            let mut chunk = Chunk::empty_in(height);
            for section in &mut chunk.sections {
                *section = chunk::Section::read_job(&mut input, false);
            }
            bytes.truncate(9);
            generation::prelight(&mut chunk, &mut self.light);
            chunk.light.write_prelit(&mut bytes);
            return bytes;
        }
        let centre = transfer::pos(&mut input);
        let entropy = input.get_u64();
        let peaceful = input.get_u8() != 0;
        let source = Source {
            dimension,
            seed: input.get_i64(),
            structures: input.get_u8() != 0,
            flat: (input.get_u8() != 0).then(|| {
                let settings =
                    glowberry_nbt::read_disk_compound_slice(&mut input, Limits::unlimited())
                        .unwrap();
                FlatGenerator::from_settings(settings.compound("settings").unwrap()).unwrap()
            }),
        };
        let generator = match &mut self.generator {
            Some((previous, generator)) if *previous == source => generator,
            slot => {
                let generator = source.open();
                &mut slot.insert((source, generator)).1
            }
        };
        generator.set_peaceful(peaceful);
        let payload = bytes.len() - input.len();
        let job = match stage {
            TERRAIN => Job::Terrain(centre, None),
            DECORATE => {
                let mut region = Box::new(std::array::from_fn(|_| None));
                for (at, slot) in around(centre, 1).zip(region.iter_mut()) {
                    if input.get_u8() != 0 {
                        let chunk = slot.insert(Box::new(Chunk::empty_in(height)));
                        transfer::read(&mut input, at, chunk, false);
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
        if needs_storage.get() {
            bytes[8] = NEEDS_STORAGE;
            bytes.drain(9..payload);
            return bytes;
        }
        bytes.truncate(9);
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
        bytes
    }
}

pub(in crate::world) struct Loans {
    dimension: Dimension,
    settings: Box<[u8]>,
    pending: Vec<(u64, Job)>,
}

impl Loans {
    pub(in crate::world) fn new(dimension: Dimension, terrain: &Terrain) -> Self {
        let (seed, structures, flat) = terrain.worker_settings();
        let mut settings = Vec::new();
        settings.put_i64(seed);
        settings.put_u8(structures as u8);
        settings.put_u8(flat.is_some() as u8);
        if let Some(flat) = flat {
            glowberry_nbt::write_disk_buf(&mut settings, "", &Tag::compound(flat.settings()))
                .unwrap();
        }
        Self {
            dimension,
            settings: settings.into_boxed_slice(),
            pending: Vec::new(),
        }
    }

    pub(in crate::world) fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    pub(in crate::world) fn issue(&mut self, mut job: Job, peaceful: bool) -> Vec<u8> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let mut out = Vec::new();
        out.put_u64(id);
        out.put_u8(match job {
            Job::Terrain(..) => TERRAIN,
            Job::Decorate(..) => DECORATE,
            Job::Prelight(..) => LIGHT,
            _ => unreachable!(),
        });
        out.put_u8(self.dimension as u8);
        if let Job::Prelight(_, chunk) = &job {
            // Read-only blocks go out once. Only light comes back.
            for section in &chunk.sections {
                section.write_job(&mut out, false);
            }
        } else {
            transfer::put_pos(&mut out, job.target().0);
            out.put_u64(crate::host::entropy().unwrap());
            out.put_u8(peaceful as u8);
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
        out
    }

    pub(in crate::world) fn complete(
        &mut self,
        mut input: &[u8],
        height: Height,
    ) -> Option<Result<Request, Job>> {
        if input.len() < 9 {
            return None;
        }
        let id = input.get_u64();
        let stage = input.get_u8();
        let index = self.pending.iter().position(|(issued, _)| *issued == id)?;
        let (_, job) = self.pending.swap_remove(index);
        Some(Ok(match job {
            Job::Prelight(at, mut chunk) => {
                chunk.light = ChunkLight::read_prelit(height, input);
                Request::Prelit(at, chunk)
            }
            Job::Terrain(at, _) => {
                let mut chunk = Box::new(Chunk::empty_in(height));
                transfer::read(&mut input, at, &mut chunk, true);
                Request::Generated(Done::Terrain(at, chunk))
            }
            Job::Decorate(centre, mut region) => {
                if stage == NEEDS_STORAGE {
                    for (at, slot) in around(centre, 1).zip(region.iter_mut()) {
                        if input.get_u8() != 0 {
                            transfer::read(&mut input, at, slot.as_mut().unwrap(), false);
                        }
                    }
                    return Some(Err(Job::Decorate(centre, region)));
                }
                let decoration = Decoration {
                    written: std::array::from_fn(|_| input.get_u8() != 0),
                    room_starts: (0..input.get_u32())
                        .map(|_| transfer::pos(&mut input))
                        .collect(),
                    cave_spawners: (0..input.get_u32())
                        .map(|_| std::array::from_fn(|_| input.get_i32()))
                        .collect(),
                };
                for (at, slot) in around(centre, 1).zip(region.iter_mut()) {
                    if let Some(chunk) = slot {
                        transfer::read(&mut input, at, chunk, false);
                    }
                }
                Request::Generated(Done::Decorated {
                    centre,
                    region,
                    decoration,
                })
            }
            _ => unreachable!(),
        }))
    }
}
