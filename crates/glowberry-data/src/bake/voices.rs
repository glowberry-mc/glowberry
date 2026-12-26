//! What animals sound like with a sound variant from a pack. The server knows
//! vanilla's own variants, so those take no room here.

use std::sync::OnceLock;

use glowberry_bake::{Error, Pod, Source, Span, Str, Writer, Zeroable};

use super::entries::{self, Reader};
use crate::SyncedRegistry;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct Root {
    voices: Span<Voice>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Voice {
    registry: Str,
    key: Str,
    sound: Str,
    id: u32,
    baby: u32,
    /// How far it carries, or not a number if that is left to its volume.
    range: f32,
}

/// A registry, an entry's id, whether it is for the young, and which sound.
type Key = (&'static str, u32, bool, &'static str);

pub(super) fn bake(
    source: &dyn Source,
    reader: &mut Reader,
    out: &mut Writer,
) -> Result<Root, Error> {
    let mut voices = Vec::new();
    for registry in SyncedRegistry::all() {
        if !registry.name.ends_with("_sound_variant") {
            continue;
        }
        for (id, name) in registry.entries.iter().enumerate() {
            if registry.is_vanilla(id) {
                continue;
            }
            let entry = entries::read(reader, source, registry.name, name)?;
            for (baby, age) in ["adult_sounds", "baby_sounds"].into_iter().enumerate() {
                // Some animals sound the same at any age.
                let sounds = entry.get(age).unwrap_or(&entry);
                for (key, sound) in sounds.as_object().into_iter().flatten() {
                    let range = sound.get("range").and_then(|range| range.as_f64());
                    let sound = sound.as_str().or_else(|| sound["sound_id"].as_str());
                    voices.push(Voice {
                        range: range.map_or(f32::NAN, |range| range as f32),
                        registry: out.str_shared(registry.name),
                        key: out.str_shared(key),
                        sound: out.str_shared(sound.unwrap_or_default()),
                        id: id as u32,
                        baby: baby as u32,
                    });
                }
            }
        }
    }
    Ok(Root {
        voices: out.slice(&voices),
    })
}

/// The sound a pack's entry has under a key such as `ambient_sound`.
pub(crate) fn voice(
    registry: &str,
    id: u32,
    baby: bool,
    key: &str,
) -> Option<(&'static str, Option<f32>)> {
    static VOICES: OnceLock<Vec<(Key, &str, f32)>> = OnceLock::new();
    let voices = VOICES.get_or_init(|| {
        let view = super::section(|root| root.voices);
        let voices = view.slice(view.voices).iter().map(|voice| {
            let key = (
                view.str(voice.registry),
                voice.id,
                voice.baby != 0,
                view.str(voice.key),
            );
            (key, view.str(voice.sound), voice.range)
        });
        let mut voices: Vec<_> = voices.collect();
        voices.sort_unstable_by_key(|&(key, ..)| key);
        voices
    });
    let found = voices.binary_search_by_key(&(registry, id, baby, key), |&(key, ..)| key);
    let (_, sound, range) = voices[found.ok()?];
    Some((sound, (!range.is_nan()).then_some(range)))
}
