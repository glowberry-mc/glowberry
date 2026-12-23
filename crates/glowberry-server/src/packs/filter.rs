//! The `filter` section of a pack, which hides files of the packs below.

use std::sync::{Mutex, PoisonError};

use glowberry_data::reload::Hides;
use regex_automata::{
    nfa::thompson::{NFA, pikevm::PikeVM},
    util::syntax,
};

use super::{Found, meta::Filter};

/// The most a pack's patterns may take once compiled. Matching takes time in
/// proportion to this and the length of a path, whatever they say.
const COMPILED: usize = 1 << 20;

/// Vanilla hides a file when any pattern is found in its namespace and any is
/// found in its path, even if two entries supply them. An entry without one
/// or the other matches everything there.
pub(super) fn compile(pack: &Found) -> Result<Option<Hides>, String> {
    let filters = &pack.meta.filters;
    if filters.is_empty() {
        return Ok(None);
    }
    let compile = |pattern: fn(&Filter) -> Option<&str>| {
        matcher(filters, pattern).map_err(|error| {
            format!(
                "data pack {} has a filter Glowberry can't use, which may be too large or need \
                 lookaround or backreferences: {error}",
                pack.id
            )
        })
    };
    let namespace = compile(|filter| filter.namespace.as_deref())?;
    let path = compile(|filter| filter.path.as_deref())?;
    Ok(Some(Box::new(move |in_namespace, in_path| {
        namespace(in_namespace) && path(in_path)
    })))
}

type Matcher = Box<dyn Fn(&str) -> bool + Send + Sync>;

fn matcher(
    filters: &[Filter],
    pattern: impl Fn(&Filter) -> Option<&str>,
) -> Result<Matcher, String> {
    let Some(patterns) = filters.iter().map(pattern).collect::<Option<Vec<_>>>() else {
        return Ok(Box::new(|_| true));
    };
    let regex = NFA::compiler()
        .syntax(syntax::Config::new().unicode(false).utf8(false))
        .configure(NFA::config().utf8(false).nfa_size_limit(Some(COMPILED)))
        .build_many(&patterns)
        .and_then(PikeVM::new_from_nfa)
        .map_err(|error| {
            let source = std::error::Error::source(&error);
            source.map_or_else(|| error.to_string(), ToString::to_string)
        })?;
    let cache = Mutex::new(regex.create_cache());
    Ok(Box::new(move |text| {
        let mut cache = cache.lock().unwrap_or_else(PoisonError::into_inner);
        regex.is_match(&mut cache, text)
    }))
}
