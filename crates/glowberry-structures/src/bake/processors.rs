//! Block processor lists referenced by the jigsaw elements.

use std::collections::BTreeSet;

use bytemuck::CheckedBitPattern;
use glowberry_bake::{Error, Pod, Source, Span, Str, View, Writer, Zeroable, resource_path};
use glowberry_data::{BlockState, TagKey};
use glowberry_features::block::state;
use serde_json::Value;

use super::{int, number, text};
use crate::pieces::jigsaw::{Fade, Pattern, Processor, Rule};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct ListRecord {
    pub id: Str,
    entries: Span<ProcessorRecord>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ProcessorRecord {
    rules: Span<RuleRecord>,
    name: Str,
    integrity: f32,
    limit: u32,
    kind: u8,
    padding: [u8; 3],
}

#[repr(u8)]
#[derive(Clone, Copy, CheckedBitPattern)]
enum ProcessorCode {
    Rules,
    Loss,
    Protected,
    Capped,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct RuleRecord {
    input: PatternRecord,
    location: PatternRecord,
    far: i32,
    most: f32,
    output: BlockState,
    fades: u8,
    padding: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PatternRecord {
    tag: Str,
    chance: f32,
    state: BlockState,
    kind: u8,
    padding: u8,
}

#[repr(u8)]
#[derive(Clone, Copy, CheckedBitPattern)]
enum PatternCode {
    Any,
    Block,
    State,
    Tag,
    Chance,
}

fn block_tag(name: &str) -> TagKey {
    super::tag("minecraft:block", name)
}

// Resolve tag keys once before placing a piece. The block loop reuses these
// processors without reading any names or looking up tags by name.
pub(super) fn decode(view: View<ListRecord>) -> Vec<Processor> {
    let rule = |rule: &RuleRecord| {
        let pattern = |pattern: &PatternRecord| match bytemuck::checked::cast(pattern.kind) {
            PatternCode::Any => Pattern::Any,
            PatternCode::Block => Pattern::Block(pattern.state),
            PatternCode::State => Pattern::State(pattern.state),
            PatternCode::Tag => Pattern::Tag(block_tag(view.str(pattern.tag))),
            PatternCode::Chance => Pattern::Chance(pattern.state, pattern.chance),
        };
        Rule {
            input: pattern(&rule.input),
            location: pattern(&rule.location),
            fade: (rule.fades != 0).then_some(Fade {
                far: rule.far,
                most: rule.most,
            }),
            output: rule.output,
        }
    };
    view.slice(view.entries)
        .iter()
        .map(|entry| match bytemuck::checked::cast(entry.kind) {
            ProcessorCode::Rules => {
                Processor::Rules(view.slice(entry.rules).iter().map(rule).collect())
            }
            ProcessorCode::Loss => {
                let name = view.str(entry.name);
                Processor::Loss {
                    integrity: entry.integrity,
                    filter: (!name.is_empty()).then(|| block_tag(name)),
                }
            }
            ProcessorCode::Protected => Processor::Protected(block_tag(view.str(entry.name))),
            ProcessorCode::Capped => Processor::Capped {
                rule: rule(&view.slice(entry.rules)[0]),
                limit: entry.limit as usize,
                loot: view.str(entry.name),
            },
        })
        .collect()
}

pub(super) fn read<'a>(
    source: &dyn Source,
    ids: BTreeSet<&'a str>,
) -> Result<Vec<(&'a str, Value)>, Error> {
    ids.into_iter()
        .map(|id| {
            source
                .json(&resource_path("worldgen/processor_list", id))
                .map(|json| (id, json))
        })
        .collect()
}

#[cold]
pub(super) fn bake(out: &mut Writer, json_lists: &[(&str, Value)]) -> Span<ListRecord> {
    let mut lists = Vec::with_capacity(json_lists.len());
    for (id, json) in json_lists {
        let mut entries = Vec::new();
        for processor in json["processors"].as_array().expect("a processor list") {
            let mut record = ProcessorRecord::zeroed();
            record.kind = match text(processor, "processor_type") {
                "minecraft:block_rot" => {
                    record.integrity = number(processor, "integrity");
                    record.name = if let Some(tag) = processor["rottable_blocks"].as_str() {
                        bake_tag(out, tag.strip_prefix('#').expect("a block tag"))
                    } else {
                        out.str("")
                    };
                    ProcessorCode::Loss
                }
                "minecraft:protected_blocks" => {
                    record.name = bake_tag(
                        out,
                        text(processor, "value")
                            .strip_prefix('#')
                            .expect("a block tag"),
                    );
                    ProcessorCode::Protected
                }
                "minecraft:rule" => {
                    let rules: Vec<_> = processor["rules"]
                        .as_array()
                        .expect("processor rules")
                        .iter()
                        .map(|value| bake_rule(out, value))
                        .collect();
                    record.rules = out.slice(&rules);
                    ProcessorCode::Rules
                }
                "minecraft:capped" => {
                    let delegate = &processor["delegate"];
                    assert_eq!(delegate["processor_type"], "minecraft:rule");
                    let [rule] = delegate["rules"]
                        .as_array()
                        .expect("capped rules")
                        .as_slice()
                    else {
                        panic!("expected one capped rule in {id}");
                    };
                    let modifier = &rule["block_entity_modifier"];
                    assert_eq!(modifier["type"], "minecraft:append_loot");
                    let rule = bake_rule(out, rule);
                    record.rules = out.slice(&[rule]);
                    record.limit =
                        u32::try_from(int(processor, "limit")).expect("a processor limit");
                    record.name = out.str(text(modifier, "loot_table"));
                    ProcessorCode::Capped
                }
                other => panic!("unknown jigsaw processor {other} in {id}"),
            } as u8;
            entries.push(record);
        }
        lists.push(ListRecord {
            id: out.str(id),
            entries: out.slice(&entries),
        });
    }
    out.slice(&lists)
}

fn bake_tag(out: &mut Writer, name: &str) -> Str {
    let name = name.trim_start_matches('#');
    block_tag(name);
    out.str(name)
}

fn bake_rule(out: &mut Writer, value: &Value) -> RuleRecord {
    let mut rule = RuleRecord {
        input: bake_pattern(out, &value["input_predicate"]),
        location: bake_pattern(out, &value["location_predicate"]),
        output: state(&value["output_state"]),
        ..RuleRecord::zeroed()
    };
    if let Some(fade) = value.get("position_predicate") {
        assert_eq!(fade["predicate_type"], "minecraft:axis_aligned_linear_pos");
        // Unset, the fade runs up the y axis from no chance at all.
        assert!(fade.get("axis").is_none() && fade.get("min_dist").is_none());
        assert!(fade.get("min_chance").is_none());
        rule.far = int(fade, "max_dist");
        rule.most = number(fade, "max_chance");
        rule.fades = 1;
    }
    rule
}

fn bake_pattern(out: &mut Writer, value: &Value) -> PatternRecord {
    let mut record = PatternRecord::zeroed();
    record.kind = match text(value, "predicate_type") {
        "minecraft:always_true" => PatternCode::Any,
        "minecraft:block_match" => {
            record.state = state(&value["block"]);
            PatternCode::Block
        }
        "minecraft:random_block_match" => {
            record.state = state(&value["block"]);
            record.chance = number(value, "probability");
            PatternCode::Chance
        }
        "minecraft:blockstate_match" => {
            record.state = state(&value["block_state"]);
            PatternCode::State
        }
        "minecraft:tag_match" => {
            record.tag = bake_tag(out, text(value, "tag"));
            PatternCode::Tag
        }
        other => panic!("unknown jigsaw processor predicate {other}"),
    } as u8;
    record
}
