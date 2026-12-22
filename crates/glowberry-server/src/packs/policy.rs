//! What Glowberry does about pack content it can't apply. The whole policy
//! lives in this file, so changing it is one edit.

use super::{meta::Filter, report::Kind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The world doesn't open.
    Refuse,
    /// A warning naming the file.
    Warn,
    /// Counted in the pack's one line summary.
    Count,
}

/// For a pack that changes vanilla's behaviour in a way Glowberry can't apply
/// yet: a file that replaces or edits a vanilla resource, or a filter. The
/// admin expects the change (a removed TNT recipe, say) and doesn't get it.
/// `Verdict::Refuse` here turns every such pack into a startup error.
pub const UNAPPLIED_OVERRIDE: Verdict = Verdict::Warn;

/// The verdict on one file Glowberry doesn't load. `baked` says whether
/// a built-in pack has a file of the same name.
pub fn verdict(kind: Kind<'_>, namespace: &str, baked: bool) -> Verdict {
    match kind {
        // Generating vanilla terrain into a world made with other terrain
        // leaves seams that never go away, so this is never just a warning.
        Kind::Element(kind) if changes_world_generation(kind, namespace) => Verdict::Refuse,
        Kind::Tags(kind)
            if changes_world_generation(kind, namespace)
                || (baked && matches!(kind, "block" | "fluid")) =>
        {
            Verdict::Refuse
        }
        Kind::Element(_) | Kind::Tags(_) if baked => UNAPPLIED_OVERRIDE,
        // Inert without the system that reads it: a predicate nobody tests.
        Kind::Element(_) | Kind::Tags(_) => Verdict::Count,
        Kind::Legacy(_) | Kind::Other => Verdict::Count,
    }
}

/// Warn about a skipped brewing recipe even when it adds a new id.
pub fn unsupported_recipe(doc: &serde_json::Value) -> bool {
    doc["type"] == "minecraft:brewing" && !glowberry_data::brewing::supported(doc)
}

/// Vanilla searches for substrings and checks namespaces and paths
/// separately. Allow only filters we can prove leave generation alone.
pub fn refused_filters(filters: &[Filter]) -> usize {
    if UNAPPLIED_OVERRIDE == Verdict::Refuse {
        return filters.len();
    }
    let matches_minecraft = filters.iter().any(|filter| {
        filter.namespace.as_deref().is_none_or(|namespace| {
            !namespace
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-".contains(&b))
                || "minecraft".contains(namespace)
        })
    });
    if !matches_minecraft {
        return 0;
    }
    filters
        .iter()
        .filter(|filter| !filter.path.as_deref().is_some_and(outside_generation))
        .count()
}

fn outside_generation(pattern: &str) -> bool {
    let Some(path) = pattern.strip_prefix('^') else {
        return false;
    };
    let path = path.strip_suffix(".*").unwrap_or(path);
    path.split_once('/').is_some_and(|(directory, rest)| {
        !directory.is_empty()
            && directory
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b == b'_')
            && rest
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_./-".contains(&b))
            && directory != "tags"
            && !changes_world_generation(directory, "minecraft")
            && directory != "worldgen"
    })
}

fn changes_world_generation(kind: &str, namespace: &str) -> bool {
    kind.starts_with("worldgen/")
        || matches!(kind, "dimension" | "dimension_type")
        // A template of the pack's own is only placed by world generation
        // files, which are refused already. One of vanilla's is placed by
        // vanilla's structures.
        || (kind == "structure" && namespace == "minecraft")
}
