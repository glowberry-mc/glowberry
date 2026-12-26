//! Structure definitions and their placement grids.

use std::collections::BTreeSet;

use bytemuck::CheckedBitPattern;
use glowberry_bake::{Error, Pod, Section, Source, Span, Str, View, Writer, Zeroable};

use super::{TagRecord, flag, int, number, text};
use crate::definition::{
    BiomeList, Biomes, Definition, Kind, PortalGround, PortalSetup, PortalSetups, Reduction,
    RingSpread, Set, SetMember, Spread,
};

use super::pools::{SettingsRecord, bake_settings};

const STEPS: [&str; 11] = [
    "raw_generation",
    "lakes",
    "local_modifications",
    "underground_structures",
    "surface_structures",
    "strongholds",
    "underground_ores",
    "underground_decoration",
    "fluid_springs",
    "vegetal_decoration",
    "top_layer_modification",
];

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct DefinitionRecord {
    pub id: Str,
    biome_tag: Str,
    biome_list: Span<Str>,
    jigsaw: Span<SettingsRecord>,
    portals: Span<PortalRecord>,
    values: [u32; 2],
    kind: u8,
    pub step: u8,
    variant: u8,
    padding: u8,
}

#[repr(u8)]
#[derive(Clone, Copy, CheckedBitPattern)]
enum KindCode {
    Unsupported,
    Igloo,
    SwampHut,
    DesertPyramid,
    JungleTemple,
    BuriedTreasure,
    Shipwreck,
    OceanRuin,
    RuinedPortal,
    Jigsaw,
    Stronghold,
    Fortress,
    Mineshaft,
    Monument,
    Mansion,
    NetherFossil,
    EndCity,
}

impl Definition {
    pub fn kind(self) -> Kind {
        let view = self.0;
        match bytemuck::checked::cast(view.kind) {
            KindCode::Unsupported => Kind::Unsupported,
            KindCode::Igloo => Kind::Igloo,
            KindCode::SwampHut => Kind::SwampHut,
            KindCode::DesertPyramid => Kind::DesertPyramid,
            KindCode::JungleTemple => Kind::JungleTemple,
            KindCode::BuriedTreasure => Kind::BuriedTreasure,
            KindCode::Shipwreck => Kind::Shipwreck {
                beached: view.variant != 0,
            },
            KindCode::OceanRuin => Kind::OceanRuin {
                warm: view.variant != 0,
                large: f32::from_bits(view.values[0]),
                cluster: f32::from_bits(view.values[1]),
            },
            KindCode::RuinedPortal => Kind::RuinedPortal {
                setups: PortalSetups(view.slice(view.portals)),
            },
            KindCode::Jigsaw => Kind::Jigsaw(super::pools::decode_settings(
                view.image().view(&view.slice(view.jigsaw)[0]),
            )),
            KindCode::Stronghold => Kind::Stronghold,
            KindCode::Fortress => Kind::Fortress,
            KindCode::Mineshaft => Kind::Mineshaft {
                mesa: view.variant != 0,
            },
            KindCode::Monument => Kind::Monument,
            KindCode::EndCity => Kind::EndCity,
            KindCode::Mansion => Kind::Mansion,
            KindCode::NetherFossil => Kind::NetherFossil {
                lowest: view.values[0] as i32,
                below_top: view.values[1] as i32,
            },
        }
    }

    pub fn biomes(self) -> Biomes {
        let view = self.0;
        let name = view.str(view.biome_tag);
        if name.is_empty() {
            Biomes::List(BiomeList(view.image(), view.slice(view.biome_list)))
        } else {
            Biomes::Tag(super::tag("minecraft:worldgen/biome", name))
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct PortalRecord {
    weight: f32,
    air_pocket: f32,
    mossiness: f32,
    ground: u8,
    flags: u8,
    padding: [u8; 2],
}

const OVERGROWN: u8 = 1;
const VINES: u8 = 2;
const CAN_BE_COLD: u8 = 4;
const BLACKSTONE: u8 = 8;

impl PortalSetups {
    pub(crate) fn iter(self) -> impl DoubleEndedIterator<Item = PortalSetup> + ExactSizeIterator {
        self.0.iter().map(|record| PortalSetup {
            ground: PortalGround::ALL[usize::from(record.ground)],
            weight: record.weight,
            air_pocket: record.air_pocket,
            mossiness: record.mossiness,
            overgrown: record.flags & OVERGROWN != 0,
            vines: record.flags & VINES != 0,
            can_be_cold: record.flags & CAN_BE_COLD != 0,
            blackstone: record.flags & BLACKSTONE != 0,
        })
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct SetRecord {
    id: Str,
    members: Span<SetMember>,
    spread: Span<SpreadRecord>,
    rings: Span<RingRecord>,
    /// Where in a chunk its starts are said to be.
    offset: [i32; 2],
}

pub(super) fn decode_set(view: View<SetRecord>) -> Set {
    Set {
        id: view.str(view.id),
        offset: view.offset,
        structures: view.slice(view.members),
        spread: (!view.spread.is_empty()).then(|| {
            let spread = &view.slice(view.spread)[0];
            Spread {
                spacing: spread.spacing,
                separation: spread.separation,
                salt: spread.salt,
                triangular: spread.triangular != 0,
                frequency: spread.frequency,
                reduction: bytemuck::checked::cast(spread.reduction),
                exclusion: (spread.excluded_set != u16::MAX)
                    .then_some((spread.excluded_set, spread.exclusion_distance)),
            }
        }),
        rings: (!view.rings.is_empty()).then(|| {
            let rings = &view.slice(view.rings)[0];
            RingSpread {
                distance: rings.distance,
                spread: rings.spread as usize,
                count: rings.count as usize,
                preferred: super::tag("minecraft:worldgen/biome", view.str(rings.preferred)),
            }
        }),
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SpreadRecord {
    spacing: i32,
    separation: i32,
    salt: i32,
    frequency: f32,
    exclusion_distance: i32,
    excluded_set: u16,
    triangular: u8,
    reduction: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct RingRecord {
    preferred: Str,
    distance: i32,
    spread: u32,
    count: u32,
}

/// Structure tags by name, with their members in registry order.
pub(super) fn bake_tags(
    source: &dyn Source,
    out: &mut Writer,
) -> Result<Section<Span<TagRecord>>, Error> {
    let structures = source.resources("worldgen/structure")?;
    let files = source.resources("tags/worldgen/structure")?;
    let mut tags = Vec::with_capacity(files.len());
    for file in &files {
        let mut members = BTreeSet::new();
        let mut seen = vec![file.id.clone()];
        let mut next = 0;
        while let Some(id) = seen.get(next).cloned() {
            next += 1;
            let file = files
                .iter()
                .find(|file| file.id == id)
                .unwrap_or_else(|| panic!("no structure tag {id}"));
            let json = source.json(&file.path)?;
            for value in json["values"].as_array().expect("a tag's values") {
                let id = value
                    .get("id")
                    .unwrap_or(value)
                    .as_str()
                    .expect("a tag member");
                if let Some(tag) = id.strip_prefix('#') {
                    if !seen.iter().any(|seen| seen == tag) {
                        seen.push(tag.to_owned());
                    }
                } else {
                    let index = structures
                        .binary_search_by(|entry| entry.id.as_str().cmp(id))
                        .unwrap_or_else(|_| panic!("no structure {id}"));
                    members.insert(u16::try_from(index).expect("a structure index"));
                }
            }
        }
        tags.push((file.id.clone(), Vec::from_iter(members)));
    }
    Ok(out.section(|out| {
        let records: Vec<_> = tags
            .iter()
            .map(|(id, members)| TagRecord {
                id: out.str(id),
                members: out.slice(members),
            })
            .collect();
        out.slice(&records)
    }))
}

pub(super) fn bake(
    source: &dyn Source,
    out: &mut Writer,
) -> Result<(Span<DefinitionRecord>, Span<SetRecord>), Error> {
    let structures = source.resources("worldgen/structure")?;
    let sets = source.resources("worldgen/structure_set")?;
    let mut definitions = Vec::with_capacity(structures.len());
    for entry in &structures {
        let json = source.json(&entry.path)?;
        let step = text(&json, "step");
        let step = STEPS
            .iter()
            .position(|&name| name == step)
            .expect("a decoration step");
        let mut record = DefinitionRecord {
            id: out.str(&entry.id),
            step: step as u8,
            ..DefinitionRecord::zeroed()
        };
        if let Some(tag) = json["biomes"].as_str() {
            let tag = tag.strip_prefix('#').expect("a biome tag");
            super::tag("minecraft:worldgen/biome", tag);
            record.biome_tag = out.str(tag);
        } else {
            record.biome_tag = out.str("");
            let biomes: Vec<_> = json["biomes"]
                .as_array()
                .expect("a biome list")
                .iter()
                .map(|biome| out.str(biome.as_str().expect("a biome id")))
                .collect();
            record.biome_list = out.slice(&biomes);
        }
        record.kind = match text(&json, "type") {
            "minecraft:igloo" => KindCode::Igloo,
            "minecraft:swamp_hut" => KindCode::SwampHut,
            "minecraft:desert_pyramid" => KindCode::DesertPyramid,
            "minecraft:jungle_temple" => KindCode::JungleTemple,
            "minecraft:buried_treasure" => KindCode::BuriedTreasure,
            "minecraft:stronghold" => KindCode::Stronghold,
            "minecraft:fortress" => KindCode::Fortress,
            "minecraft:ocean_monument" => KindCode::Monument,
            "minecraft:end_city" => KindCode::EndCity,
            "minecraft:woodland_mansion" => KindCode::Mansion,
            "minecraft:nether_fossil" => {
                let height = &json["height"];
                assert_eq!(height["type"], "minecraft:uniform");
                assert_eq!(json["terrain_adaptation"], "beard_thin");
                record.values = [
                    int(&height["min_inclusive"], "absolute") as u32,
                    int(&height["max_inclusive"], "below_top") as u32,
                ];
                KindCode::NetherFossil
            }
            "minecraft:mineshaft" => {
                record.variant = u8::from(json["mineshaft_type"] == "mesa");
                KindCode::Mineshaft
            }
            "minecraft:shipwreck" => {
                record.variant = flag(&json, "is_beached", 1);
                KindCode::Shipwreck
            }
            "minecraft:ocean_ruin" => {
                record.variant = u8::from(json["biome_temp"] == "warm");
                record.values = [
                    number(&json, "large_probability").to_bits(),
                    number(&json, "cluster_probability").to_bits(),
                ];
                KindCode::OceanRuin
            }
            "minecraft:jigsaw" if super::pools::builds(&entry.id) => {
                let settings = bake_settings(out, &json);
                record.jigsaw = out.slice(&[settings]);
                KindCode::Jigsaw
            }
            "minecraft:ruined_portal" => {
                let portals: Vec<_> = json["setups"]
                    .as_array()
                    .expect("a portal's setups")
                    .iter()
                    .map(|setup| {
                        let ground = PortalGround::ALL
                            .iter()
                            .position(|ground| ground.name() == text(setup, "placement"))
                            .expect("a ruined portal placement");
                        PortalRecord {
                            weight: number(setup, "weight"),
                            air_pocket: number(setup, "air_pocket_probability"),
                            mossiness: number(setup, "mossiness"),
                            ground: ground as u8,
                            flags: flag(setup, "overgrown", OVERGROWN)
                                | flag(setup, "vines", VINES)
                                | flag(setup, "can_be_cold", CAN_BE_COLD)
                                | flag(setup, "replace_with_blackstone", BLACKSTONE),
                            padding: [0; 2],
                        }
                    })
                    .collect();
                record.portals = out.slice(&portals);
                KindCode::RuinedPortal
            }
            _ => KindCode::Unsupported,
        } as u8;
        definitions.push(record);
    }

    let mut placements = Vec::with_capacity(sets.len());
    for entry in &sets {
        let json = source.json(&entry.path)?;
        let members: Vec<_> = json["structures"]
            .as_array()
            .expect("a set's structures")
            .iter()
            .map(|member| {
                let id = text(member, "structure");
                let index = structures
                    .binary_search_by(|entry| entry.id.as_str().cmp(id))
                    .unwrap_or_else(|_| panic!("no structure {id}"));
                SetMember {
                    weight: int(member, "weight"),
                    structure: u16::try_from(index).expect("a structure index"),
                    padding: 0,
                }
            })
            .collect();
        let json = &json["placement"];
        let mut record = SetRecord {
            id: out.str(&entry.id),
            members: out.slice(&members),
            ..SetRecord::zeroed()
        };
        if let Some(spread) = spread(json, &sets) {
            record.spread = out.slice(&[spread]);
        }
        if json["type"] == "minecraft:concentric_rings" {
            let preferred = text(json, "preferred_biomes")
                .strip_prefix('#')
                .expect("a preferred biome tag");
            super::tag("minecraft:worldgen/biome", preferred);
            let rings = RingRecord {
                preferred: out.str(preferred),
                distance: int(json, "distance"),
                spread: u32::try_from(int(json, "spread")).expect("a ring spread"),
                count: u32::try_from(int(json, "count")).expect("a ring count"),
            };
            record.rings = out.slice(&[rings]);
        }
        if let Some(offset) = json["locate_offset"].as_array() {
            record.offset = [0, 2].map(|axis| offset[axis].as_i64().expect("an offset") as i32);
        }
        placements.push(record);
    }
    Ok((out.slice(&definitions), out.slice(&placements)))
}

fn spread(json: &serde_json::Value, sets: &[glowberry_bake::Resource]) -> Option<SpreadRecord> {
    if json["type"] != "minecraft:random_spread" {
        return None;
    }
    let reduction = match json["frequency_reduction_method"].as_str() {
        None => Reduction::Default,
        Some("legacy_type_1") => Reduction::Regional,
        Some("legacy_type_2") => Reduction::Salted,
        Some("legacy_type_3") => Reduction::ChunkSeed,
        Some(_) => return None,
    };
    let frequency = json["frequency"].as_f64().unwrap_or(1.0) as f32;
    // An unchecked reduction only matters when it can turn a start down.
    if frequency < 1.0 && reduction == Reduction::Default {
        return None;
    }
    let (excluded_set, exclusion_distance) =
        json.get("exclusion_zone").map_or((u16::MAX, 0), |zone| {
            let id = text(zone, "other_set");
            let index = sets
                .binary_search_by(|entry| entry.id.as_str().cmp(id))
                .expect("a registered set");
            (
                u16::try_from(index).expect("a set index"),
                int(zone, "chunk_count"),
            )
        });
    Some(SpreadRecord {
        spacing: int(json, "spacing"),
        separation: int(json, "separation"),
        salt: int(json, "salt"),
        triangular: u8::from(json["spread_type"] == "triangular"),
        frequency,
        reduction: reduction as u8,
        excluded_set,
        exclusion_distance,
    })
}
