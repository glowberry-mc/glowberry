//! Sections of blocks and biomes against a plain array of their entries.
use std::{collections::BTreeMap, fmt::Debug};

use super::*;
use crate::{
    checks::{Checked, compare},
    rng::Rng,
};
use glowberry_protocol::Reader;

/// `kinds` entries are in play, counted from `first`. That is how a palette
/// grows, shrinks and comes to hold entries nothing uses any more.
#[derive(Clone, Copy, Debug)]
struct Choice {
    first: u16,
    kinds: u16,
}

#[derive(Clone, Copy, Debug)]
enum Step {
    /// One entry everywhere.
    Fill(u16),
    Set(usize, u16),
    /// `count` entries, spread by `seed`.
    Scatter {
        choice: Choice,
        count: usize,
        seed: u64,
    },
    /// Turns the entries at the heights in `mask` into `to`, all but one kind
    /// in `skip`. With `alike` they don't depend on the height.
    Column {
        at: usize,
        mask: u16,
        choice: Choice,
        skip: u16,
        alike: bool,
    },
    /// Packs the array again in one go.
    Pack,
    /// Rows of one entry mixed with others, packed in one go.
    PackRows {
        choice: Choice,
        seed: u64,
    },
    Compact,
    Reload,
}

impl Choice {
    fn draw(rng: &mut Rng, ids: u16) -> Self {
        // Often within a few of where the entries get wider.
        let kinds = match rng.below(2) {
            0 => [2, 4, 8, 16, 32, 64, 128, 256][rng.below(8) as usize] - rng.below(2) as u16,
            _ => {
                let most = [5, 20, 300, 900][rng.below(4) as usize];
                1 + rng.below(most) as u16
            }
        };
        let kinds = kinds.min(ids);
        // The last ids set the most bits.
        let first = match rng.below(3) {
            0 => 0,
            1 => ids - kinds,
            _ => rng.below(u32::from(ids - kinds) + 1) as u16,
        };
        Self { first, kinds }
    }

    fn pick(self, rng: &mut Rng) -> u16 {
        self.first + rng.below(self.kinds.into()) as u16
    }

    fn simpler(self) -> Vec<Self> {
        let fewer = [1, self.kinds / 2, self.kinds - 1]
            .into_iter()
            .filter(|&kinds| kinds > 0 && kinds < self.kinds)
            .map(|kinds| Self { kinds, ..self });
        let lower = (self.first > 0).then_some(Self { first: 0, ..self });
        lower.into_iter().chain(fewer).collect()
    }
}

fn draw(rng: &mut Rng, ids: u16) -> Vec<Step> {
    // Mostly the same few entries, or little would meet.
    let usual = Choice::draw(rng, ids);
    let choice = |rng: &mut Rng| match rng.below(3) {
        0 => Choice::draw(rng, ids),
        _ => usual,
    };
    (0..2 + rng.below(10))
        .map(|_| match rng.below(16) {
            0 => Step::Fill(choice(rng).pick(rng)),
            1..5 => Step::Set(rng.below(ENTRIES as u32) as usize, choice(rng).pick(rng)),
            5..9 => Step::Scatter {
                choice: choice(rng),
                count: [3, 40, 1000, 3 * ENTRIES][rng.below(4) as usize],
                seed: rng.next_u64(),
            },
            9..12 => Step::Column {
                at: rng.below(256) as usize,
                mask: match rng.below(3) {
                    0 => u16::MAX,
                    _ => rng.between(1, u16::MAX.into()) as u16,
                },
                choice: choice(rng),
                skip: choice(rng).pick(rng),
                alike: rng.below(2) == 0,
            },
            12 => Step::Pack,
            13 => Step::PackRows {
                choice: choice(rng),
                seed: rng.next_u64(),
            },
            14 => Step::Compact,
            _ => Step::Reload,
        })
        .collect()
}

fn simpler(step: &Step) -> Vec<Step> {
    match *step {
        Step::Fill(1..) => vec![Step::Fill(0)],
        Step::Set(1.., id) => vec![Step::Set(0, id)],
        Step::Scatter {
            choice,
            count,
            seed,
        } => (choice.simpler().into_iter())
            .map(|choice| (choice, count))
            .chain([(choice, count / 2), (choice, count - 1)])
            .filter(|&(_, count)| count > 0)
            .map(|(choice, count)| Step::Scatter {
                choice,
                count,
                seed,
            })
            .collect(),
        Step::Column {
            at,
            mask,
            choice,
            skip,
            alike,
        } => (choice.simpler().into_iter())
            .map(|choice| (choice, mask))
            .chain(
                (0..16)
                    .map(|bit| (choice, mask & !(1 << bit)))
                    .filter(|&(_, fewer)| fewer != mask && fewer != 0),
            )
            .map(|(choice, mask)| Step::Column {
                at,
                mask,
                choice,
                skip,
                alike,
            })
            .collect(),
        Step::PackRows { choice, seed } => (choice.simpler().into_iter())
            .map(|choice| Step::PackRows { choice, seed })
            .collect(),
        _ => Vec::new(),
    }
}

/// How many bits vanilla gives each entry for `kinds` of them.
fn width(kinds: usize, least: u8) -> u8 {
    match (0..).find(|&bits| kinds <= 1 << bits).unwrap() {
        0 => 0,
        bits => bits.max(least),
    }
}

/// Packs one entry at a time, starting a new word when the next won't fit.
fn packed(values: impl Iterator<Item = u64>, bits: u8) -> Vec<u64> {
    let mut words = vec![0];
    let mut used = 0;
    for value in values {
        if used + bits > 64 {
            words.push(0);
            used = 0;
        }
        *words.last_mut().unwrap() |= value << used;
        used += bits;
    }
    words
}

/// The palette in order of first appearance and the words to go with it.
fn stored(plain: &[u16], least: u8) -> (Vec<u16>, Option<Vec<u64>>) {
    let mut palette = Vec::new();
    let mut places = vec![None; usize::from(*plain.iter().max().unwrap()) + 1];
    let indices: Vec<_> = (plain.iter())
        .map(|&id| {
            *places[usize::from(id)].get_or_insert_with(|| {
                palette.push(id);
                palette.len() as u64 - 1
            })
        })
        .collect();
    let bits = width(palette.len(), least);
    let words = (bits > 0).then(|| packed(indices.into_iter(), bits));
    (palette, words)
}

/// Reads a section off the wire as a client does.
fn sent<T: Entry>(container: &Container<T>) -> Result<Vec<u16>, String> {
    let mut out = BytesMut::new();
    container.write(&mut out);
    if out.len() != container.wire_len() {
        return Err(format!(
            "wire_len {} did not match written {} bytes",
            container.wire_len(),
            out.len()
        ));
    }
    let mut reader = Reader::new(&out);
    let varint = |reader: &mut Reader| reader.varint().unwrap() as u16;
    let bits = reader.u8().unwrap();
    if bits == 0 {
        let id = varint(&mut reader);
        assert_eq!(reader.remaining(), 0);
        return Ok(vec![id; ENTRIES]);
    }
    let whole = width(T::id_count(), 0);
    // A palette of 256 or fewer comes along. Biomes always have one.
    let palette: Vec<_> = if bits == whole && T::id_count() > 256 {
        Vec::new()
    } else {
        (0..varint(&mut reader))
            .map(|_| varint(&mut reader))
            .collect()
    };
    if !palette.is_empty() && bits != width(palette.len(), T::MIN_BITS) {
        return Err(format!("{bits} bits for {} entries", palette.len()));
    }
    let words = reader.bytes(reader.remaining()).unwrap();
    let mut words: Vec<_> = (words.as_chunks::<8>().0.iter())
        .map(|&word| u64::from_be_bytes(word))
        .collect();
    let mut entries = Vec::new();
    'words: for word in &mut words {
        for _ in 0..64 / bits {
            if entries.len() == ENTRIES {
                break 'words;
            }
            let value = *word & ((1 << bits) - 1);
            *word >>= bits;
            entries.push(match palette[..] {
                [] => value as u16,
                _ => palette[value as usize],
            });
        }
    }
    if words.iter().any(|&word| word != 0) {
        return Err(format!("the padding holds something at {bits} bits"));
    }
    Ok(entries)
}

fn same<T: PartialEq + Debug>(what: &str, ours: &[T], plain: &[T]) -> Checked {
    let differs = (0..ours.len().max(plain.len())).find(|&i| ours.get(i) != plain.get(i));
    differs.map_or(Ok(()), |i| {
        let (ours, plain) = (ours.get(i), plain.get(i));
        Err(format!("{what}: entry {i} is {ours:?}, not {plain:?}"))
    })
}

fn check<T: Entry>(container: &Container<T>, plain: &[u16; ENTRIES]) -> Checked {
    let read: Vec<_> = (0..ENTRIES).map(|i| container.get(i).id()).collect();
    same("read", &read, plain)?;
    same("sent", &sent(container)?, plain)?;

    let (palette, words) = stored(plain, T::MIN_BITS);
    let disk = container.to_disk();
    let ids = |entries: &[T]| entries.iter().map(|entry| entry.id()).collect::<Vec<_>>();
    same("saved palette", &ids(&disk.palette), &palette)?;
    let some = |words: Option<&[u64]>| words.unwrap_or_default().to_vec();
    let plain_words = some(words.as_deref());
    same("saved words", &some(disk.data.as_deref()), &plain_words)?;
    container.for_disk(|entries, words| {
        same("borrowed palette", &ids(entries), &palette)?;
        same("borrowed words", &some(words), &plain_words)
    })?;

    let mut counts = BTreeMap::<_, u16>::new();
    container.count(|entry, count| *counts.entry(entry.id()).or_default() += count);
    let mut plain_counts = BTreeMap::new();
    plain
        .iter()
        .for_each(|&id| *plain_counts.entry(id).or_default() += 1);
    if counts != plain_counts {
        return Err(format!("counted {counts:?}, not {plain_counts:?}"));
    }
    if let Some(id) = (palette.iter()).find(|&&id| !container.any_state(|other| other.id() == id)) {
        return Err(format!("missed {id}"));
    }
    let odd = |id: u16| (id % 3) as u8;
    let mut visited = vec![0; ENTRIES];
    container.for_each_nonzero(|entry| odd(entry.id()), |i, value| visited[i] = value);
    same("visited", &visited, &plain.map(odd))
}

/// Blocks have a faster way of packing an array, which also counts.
type PackArray<T> = fn(&[u16; ENTRIES]) -> Result<Container<T>, String>;

fn pack_blocks(plain: &[u16; ENTRIES]) -> Result<Blocks, String> {
    let (blocks, non_air, fluids, random) = Blocks::from_states_counted(plain);
    let mut counts = [0; 3];
    for data in plain.map(|id| BlockState(id).data()) {
        counts[0] += u16::from(!data.is_air());
        counts[1] += u16::from(!data.is_air() && !data.fluid.is_empty());
        counts[2] += u16::from(data.takes_random_ticks());
    }
    let ours = [non_air, fluids, random];
    if ours != counts {
        return Err(format!("counted {ours:?} while packing, not {counts:?}"));
    }
    check(&Blocks::from_entries(&plain.map(BlockState)), plain)?;
    Ok(blocks)
}

fn run<T: Entry + Debug>(steps: &[Step], pack: PackArray<T>) -> Checked {
    let mut plain = [0; ENTRIES];
    let mut container = Container::Uniform(T::from_id(0));
    for step in steps {
        match *step {
            Step::Fill(id) => {
                plain.fill(id);
                container = Container::Uniform(T::from_id(id));
            }
            Step::Set(at, id) => {
                let old = container.set(at, T::from_id(id)).id();
                let was = std::mem::replace(&mut plain[at], id);
                if old != was {
                    return Err(format!("{step:?} took out {old}, not {was}"));
                }
            }
            Step::Scatter {
                choice,
                count,
                seed,
            } => {
                let mut rng = Rng::seeded(seed);
                for _ in 0..count {
                    let at = rng.below(ENTRIES as u32) as usize;
                    plain[at] = choice.pick(&mut rng);
                    container.set(at, T::from_id(plain[at]));
                }
            }
            Step::Column {
                at,
                mask,
                choice,
                skip,
                alike,
            } => {
                let to = |y: i32| choice.first + (y as u16 * 7) % choice.kinds;
                let pick = |id: u16, y: i32| (id != skip).then(|| to(if alike { 0 } else { y }));
                let mut changed = Vec::new();
                let matched = container.replace_column_bits(
                    at,
                    0,
                    mask,
                    alike,
                    |old, y| pick(old.id(), y).map(T::from_id),
                    |y, old, new| changed.push((y, old.id(), new.id())),
                );
                let mut plain_changed = Vec::new();
                let mut plain_matched = false;
                for y in (0..16).filter(|y| mask & (1 << y) != 0) {
                    let entry = &mut plain[y << 8 | at];
                    if let Some(new) = pick(*entry, y as i32) {
                        plain_matched = true;
                        let old = std::mem::replace(entry, new);
                        if old != new {
                            plain_changed.push((y, old, new));
                        }
                    }
                }
                same("changed", &changed, &plain_changed)?;
                same("matched", &[matched], &[plain_matched])?;
                let mut column = Vec::new();
                container.read_column_bits(at, mask, |y, entry| column.push((y, entry.id())));
                let plain_column: Vec<_> = (0..16)
                    .filter(|y| mask & (1 << y) != 0)
                    .map(|y| (y, plain[y << 8 | at]))
                    .collect();
                same("column", &column, &plain_column)?;
            }
            Step::Pack => container = pack(&plain)?,
            Step::PackRows { choice, seed } => {
                let mut rng = Rng::seeded(seed);
                for row in plain.as_chunks_mut::<16>().0 {
                    row.fill(choice.pick(&mut rng));
                    if rng.below(3) == 0 {
                        row[rng.below(16) as usize] = choice.pick(&mut rng);
                    }
                }
                container = pack(&plain)?;
            }
            Step::Compact => container.compact(),
            Step::Reload => {
                container =
                    Container::from_disk(container.to_disk()).map_err(|error| error.to_string())?;
            }
        }
        check(&container, &plain).map_err(|fault| format!("after {step:?}: {fault}"))?;
    }
    Ok(())
}

#[test]
fn block_sections_match_a_plain_array() {
    let ids = BLOCK_STATE_COUNT as u16;
    compare(
        0..70,
        |rng| draw(rng, ids),
        simpler,
        |steps| run(steps, pack_blocks),
    );
}

#[test]
fn biome_sections_match_a_plain_array() {
    let ids = *BIOME_COUNT as u16;
    compare(
        0..40,
        |rng| draw(rng, ids),
        simpler,
        |steps| run::<u16>(steps, |plain| Ok(Biomes::from_entries(plain))),
    );
}
