//! What Glowberry does about pack content. The whole policy
//! lives in this file, so changing it is one edit.

use glowberry_data::definitions::Kind as Definition;

use super::{meta::Filter, report::Kind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Read and applied.
    Apply,
    /// The world doesn't open and a reload fails.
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

/// The verdict on one file. `baked` says whether
/// a built-in pack has a file of the same name.
pub fn verdict(kind: Kind<'_>, namespace: &str, baked: bool) -> Verdict {
    match kind {
        Kind::Tags("trade_set") => Verdict::Warn,
        Kind::Tags(kind)
            if !changes_world_generation(kind, namespace)
                && !(baked && matches!(kind, "block" | "fluid")) =>
        {
            Verdict::Apply
        }
        Kind::Tags(_) => Verdict::Refuse,
        // Generating vanilla terrain into a world made with other terrain
        // leaves seams that never go away, so this is never just a warning.
        Kind::Element(kind) if changes_world_generation(kind, namespace) => Verdict::Refuse,
        Kind::Element("structure" | "recipe" | "advancement" | "villager_trade" | "trade_set") => {
            Verdict::Apply
        }
        Kind::Element(kind) if Definition::of_dir(kind).is_some() => Verdict::Apply,
        Kind::Element(_) if baked => UNAPPLIED_OVERRIDE,
        // Inert without the system that reads it, such as a custom clock.
        Kind::Element(_) => Verdict::Count,
        Kind::Legacy(_) | Kind::Other => Verdict::Count,
    }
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

/// An anchored choice of registry files can only hide those registries.
/// Inside a directory allow grouped names, but no escapes or flags that
/// could change where a branch starts.
fn registry_choices(pattern: &str) -> bool {
    let Some(paths) = pattern
        .strip_prefix("^(")
        .and_then(|p| p.strip_suffix(r")\.json$"))
    else {
        return false;
    };
    let mut depth = 0;
    let mut start = 0;
    for (at, byte) in paths.bytes().enumerate() {
        match byte {
            b'(' => depth += 1,
            b')' if depth > 0 => depth -= 1,
            b'|' if depth == 0 => {
                if !paths[start..at]
                    .split_once('/')
                    .is_some_and(|(kind, _)| glowberry_data::registries::is_open(kind))
                {
                    return false;
                }
                start = at + 1;
            }
            b'a'..=b'z' | b'0'..=b'9' | b'/' | b'_' | b'-' | b'|' => {}
            _ => return false,
        }
    }
    depth == 0
        && paths[start..]
            .split_once('/')
            .is_some_and(|(kind, _)| glowberry_data::registries::is_open(kind))
}

fn outside_generation(pattern: &str) -> bool {
    if registry_choices(pattern) {
        return true;
    }
    let Some(path) = pattern.strip_prefix('^') else {
        return false;
    };
    let path = path.strip_suffix(".*").unwrap_or(path);
    let path = path.strip_suffix('$').unwrap_or(path).replace(r"\.", ".");
    path.split_once('/').is_some_and(|(directory, rest)| {
        !directory.is_empty()
            && directory
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b == b'_')
            && rest
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_./-".contains(&b))
            && !changes_world_generation(directory, "minecraft")
            && directory != "worldgen"
            && (directory != "tags" || leaves_generation_tags(rest))
    })
}

/// Whether a path below `tags/` names one registry that generation doesn't
/// read the tags of.
fn leaves_generation_tags(path: &str) -> bool {
    path.split_once('/').is_some_and(|(registry, _)| {
        !matches!(registry, "block" | "fluid" | "worldgen")
            && !registry.contains('.')
            && !changes_world_generation(registry, "minecraft")
    })
}

/// Whether a filter keeps to the directories Glowberry applies it to.
pub fn applied(filter: &Filter) -> bool {
    filter.path.as_deref().is_some_and(|path| {
        registry_choices(path)
            || [
                "structure",
                "recipe",
                "advancement",
                "function",
                "tags",
                "block_transformer",
                "test_instance",
                "test_environment",
                "villager_trade",
                "trade_set",
            ]
            .into_iter()
            .chain(Definition::ALL.map(Definition::dir))
            .chain(glowberry_data::registries::open_kinds())
            .any(|kind| {
                path.strip_prefix('^')
                    .and_then(|path| path.strip_prefix(kind))
                    .is_some_and(|rest| rest.starts_with('/'))
            })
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
