use std::{
    fmt::Write as _,
    fs::{self, File},
    io::{BufWriter, Write},
    path::Path,
};

use serde::Serialize;

use super::{
    MARGIN, Options, Square,
    compare::{Match, Report},
    structures,
};
use crate::{MC_VERSION, Result};

#[derive(Serialize)]
struct Summary<'a> {
    minecraft_version: &'static str,
    dimension: &'static str,
    level_type: &'a str,
    generator_settings: &'a str,
    seed: i64,
    centre: [i32; 2],
    radius: i32,
    margin: i32,
    exact_order: bool,
    bounds: [i32; 4],
    elapsed_seconds: f64,
    generation_seconds_vanilla_glowberry: Vec<[f64; 2]>,
    block_state_match_percent: f64,
    block_id_match_percent: f64,
    biome_match_percent: f64,
    vanilla_vs_glowberry: &'a Report,
    vanilla_self_diff: Option<&'a Report>,
    glowberry_self_diff: Option<&'a Report>,
    structures: Option<&'a structures::Report>,
}

/// What a seed's comparisons found.
pub struct Results<'a> {
    pub primary: &'a Report,
    /// Each server against its own second run.
    pub noise: Option<&'a [Report; 2]>,
    pub structures: Option<&'a structures::Report>,
}

pub fn write(
    out: &Path,
    seed: i64,
    square: Square,
    options: &Options,
    elapsed: f64,
    generation_seconds: Vec<[f64; 2]>,
    results: Results<'_>,
) -> Result<()> {
    let Results {
        primary,
        noise,
        structures,
    } = results;
    let summary = Summary {
        minecraft_version: MC_VERSION,
        dimension: square.dimension.name(),
        level_type: &options.level_type,
        generator_settings: &options.generator_settings,
        seed,
        centre: [square.x, square.z],
        radius: square.radius,
        margin: MARGIN,
        exact_order: options.exact_order,
        bounds: square.bounds(),
        elapsed_seconds: elapsed,
        generation_seconds_vanilla_glowberry: generation_seconds,
        block_state_match_percent: primary.blocks.percent(),
        block_id_match_percent: primary.block_ids.percent(),
        biome_match_percent: primary.biomes.percent(),
        vanilla_vs_glowberry: primary,
        vanilla_self_diff: noise.map(|pair| &pair[0]),
        glowberry_self_diff: noise.map(|pair| &pair[1]),
        structures,
    };
    let mut json = BufWriter::new(File::create(out.join("report.json"))?);
    serde_json::to_writer_pretty(&mut json, &summary)?;
    json.flush()?;

    let [min_x, min_z, max_x, max_z] = summary.bounds;
    let mut md = format!(
        "# World comparison for seed {seed}\n\n\
        Minecraft {MC_VERSION}, {} chunks ({min_x}, {min_z}) to ({max_x}, {max_z}) inclusive. \
        Generated with a {MARGIN}-chunk margin. Elapsed {elapsed:.1}s after the server build.\n\n\
        Compared {} chunks. Skipped {}.\n\n",
        square.dimension.name(),
        primary.compared_chunks,
        primary.skipped_chunks.len()
    );
    writeln!(md, "| Run | Vanilla generation | Glowberry generation |")?;
    writeln!(md, "| --- | ---: | ---: |")?;
    for (index, [vanilla, glowberry]) in summary
        .generation_seconds_vanilla_glowberry
        .iter()
        .enumerate()
    {
        writeln!(md, "| {} | {vanilla:.1}s | {glowberry:.1}s |", index + 1)?;
    }
    writeln!(md)?;
    match_header(&mut md)?;
    for (name, stat) in [
        ("Block states", &primary.blocks),
        ("Block IDs", &primary.block_ids),
        ("Surface height and top block ID", &primary.surface),
        ("Block biomes", &primary.biomes),
    ] {
        match_row(&mut md, name, stat)?;
    }
    let saved = &primary.saved_data;
    for (name, stat) in [
        ("Sky light values", &saved.sky_light),
        ("Block light values", &saved.block_light),
        ("Block entities by chunk", &saved.block_entities),
        ("Block tick queues by chunk", &saved.block_ticks),
        ("Fluid tick queues by chunk", &saved.fluid_ticks),
    ] {
        match_row(&mut md, name, stat)?;
    }
    if saved.end_crystals.total > 0 {
        match_row(
            &mut md,
            "End crystal positions by occupied chunk",
            &saved.end_crystals,
        )?;
    }
    let [vanilla_lit, glowberry_lit] = saved.chunks_with_light_on;
    writeln!(
        md,
        "\nSaved with light on: {vanilla_lit} vanilla chunks, {glowberry_lit} Glowberry chunks."
    )?;

    if options.exact_order {
        writeln!(
            md,
            "\nBoth worlds replayed the [recorded decoration order](decoration-order.txt)."
        )?;
    }
    if let Some([vanilla, glowberry]) = noise {
        if options.exact_order {
            writeln!(md, "\n## Repeatability\n")?;
            writeln!(md, "The second run uses the same decoration order.")?;
        } else {
            writeln!(md, "\n## Generation order noise\n")?;
            writeln!(
                md,
                "The second run reverses the ticket order. Vanilla reverses its forceload tiles."
            )?;
        }
        writeln!(md, "Each server is compared with its own first run.\n")?;
        match_header(&mut md)?;
        for (name, diff) in [("Vanilla", vanilla), ("Glowberry", glowberry)] {
            match_row(&mut md, &format!("{name} block states"), &diff.blocks)?;
            match_row(&mut md, &format!("{name} block IDs"), &diff.block_ids)?;
            match_row(&mut md, &format!("{name} surface columns"), &diff.surface)?;
            match_row(&mut md, &format!("{name} block biomes"), &diff.biomes)?;
        }
    }

    if let Some(structures) = structures {
        structure_section(&mut md, structures)?;
    }

    writeln!(md, "\n## Blocks by elevation and vanilla material\n")?;
    match_header(&mut md)?;
    for (name, stat) in &primary.by_sea_level {
        match_row(&mut md, name, stat)?;
    }
    for (name, stat) in &primary.by_left_class {
        match_row(&mut md, name, stat)?;
    }
    for (y, stat) in &primary.by_y {
        match_row(&mut md, &format!("Y {y} to {}", y + 15), stat)?;
    }

    writeln!(md, "\n## Heightmaps\n")?;
    writeln!(
        md,
        "| Heightmap | Different columns | Compared columns | Max height gap | Missing vanilla chunks | Missing Glowberry chunks |"
    )?;
    writeln!(md, "| --- | ---: | ---: | ---: | ---: | ---: |")?;
    for (name, map) in &primary.heightmaps {
        writeln!(
            md,
            "| {name} | {} | {} | {} | {} | {} |",
            map.columns.mismatches,
            map.columns.total,
            map.max_delta,
            map.missing_left,
            map.missing_right
        )?;
    }

    writeln!(md, "\n## Top 15 block ID substitutions\n")?;
    writeln!(md, "| Vanilla | Glowberry | Blocks |")?;
    writeln!(md, "| --- | --- | ---: |")?;
    for row in primary.confusions.iter().take(15) {
        writeln!(
            md,
            "| {} | {} | {} |",
            short(&row.left),
            short(&row.right),
            row.count
        )?;
    }
    writeln!(
        md,
        "\n{} positions have the same block ID with different properties. Counts by block ID are in the JSON report.",
        primary.blocks.mismatches - primary.block_ids.mismatches
    )?;

    writeln!(md, "\n## Feature block counts\n")?;
    writeln!(
        md,
        "| Block | Vanilla | Glowberry | Glowberry minus vanilla |"
    )?;
    writeln!(md, "| --- | ---: | ---: | ---: |")?;
    for row in primary.block_counts.iter().filter(|row| row.feature) {
        writeln!(
            md,
            "| {} | {} | {} | {:+} |",
            short(&row.block),
            row.left,
            row.right,
            row.right as i64 - row.left as i64
        )?;
    }

    writeln!(md, "\n## Worst chunks\n")?;
    writeln!(md, "| Chunk X | Chunk Z | Different block states |")?;
    writeln!(md, "| ---: | ---: | ---: |")?;
    for row in primary.worst_chunks.iter().take(15) {
        writeln!(md, "| {} | {} | {} |", row.x, row.z, row.blocks)?;
    }
    if let Some([vanilla, glowberry]) = noise {
        writeln!(
            md,
            "\nSkipped chunks in self-comparisons: {} vanilla, {} Glowberry.",
            vanilla.skipped_chunks.len(),
            glowberry.skipped_chunks.len()
        )?;
    }
    writeln!(
        md,
        "\n[JSON report](report.json) · [Vanilla surface](surface-vanilla.png) · \
        [Glowberry surface](surface-glowberry.png) · [Column diff](surface-diff.png)"
    )?;
    fs::write(out.join("summary.md"), md)?;
    Ok(())
}

fn structure_section(md: &mut String, report: &structures::Report) -> std::fmt::Result {
    writeln!(md, "\n## Structures\n")?;
    writeln!(
        md,
        "Starts both worlds saved, with what lies inside their pieces' boxes in the compared chunks.\n"
    )?;
    writeln!(
        md,
        "| Structure | Start chunk | Same record | Different blocks | Blocks | Different block entities | Block entities | Different entities | Entities |"
    )?;
    writeln!(
        md,
        "| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |"
    )?;
    for start in &report.shared {
        writeln!(
            md,
            "| {} | {}, {} | {} | {} | {} | {} | {} | {} | {} |",
            short(&start.id),
            start.chunk[0],
            start.chunk[1],
            if start.same_record { "yes" } else { "no" },
            start.blocks.mismatches,
            start.blocks.total,
            start.block_entities.mismatches,
            start.block_entities.total,
            start.entities.mismatches,
            start.entities.total,
        )?;
    }
    for start in report.shared.iter().filter(|s| !s.examples.is_empty()) {
        writeln!(
            md,
            "\n{} at {}, {} (vanilla / Glowberry):\n",
            short(&start.id),
            start.chunk[0],
            start.chunk[1]
        )?;
        for example in &start.examples {
            writeln!(md, "- {example}")?;
        }
    }
    for (side, only) in [
        ("vanilla", &report.left_only),
        ("Glowberry", &report.right_only),
    ] {
        writeln!(md, "\nStarts only {side} has:\n")?;
        for (id, chunks) in only {
            let chunks: Vec<_> = chunks.iter().map(|[x, z]| format!("({x}, {z})")).collect();
            writeln!(md, "- {}: {}", short(id), chunks.join(" "))?;
        }
        if only.is_empty() {
            writeln!(md, "- none")?;
        }
    }
    writeln!(md, "\nChunks whose references to a structure agree:\n")?;
    match_header(md)?;
    for (id, stat) in &report.references {
        match_row(md, short(id), stat)?;
    }
    Ok(())
}

fn match_header(md: &mut String) -> std::fmt::Result {
    writeln!(md, "| Sample | Match | Different | Compared |")?;
    writeln!(md, "| --- | ---: | ---: | ---: |")
}

fn match_row(md: &mut String, name: &str, stat: &Match) -> std::fmt::Result {
    let percent = if stat.total > 0 {
        format!("{:.4}%", stat.percent())
    } else {
        "n/a".to_owned()
    };
    writeln!(
        md,
        "| {name} | {percent} | {} | {} |",
        stat.mismatches, stat.total
    )
}

pub(super) fn short(name: &str) -> &str {
    name.strip_prefix("minecraft:").unwrap_or(name)
}
