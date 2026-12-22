//! Macro lines: `$` lines whose `$(name)` parts are filled in from a compound
//! when the function is called.

use glowberry_nbt::{Compound, Tag};

use super::super::data;

/// As much as a whole line may hold.
const MAX_VALUE: usize = 2_000_000;

/// A line's text up to each variable, then the variable's name.
fn parts(line: &str) -> impl Iterator<Item = Result<(&str, Option<&str>), ()>> {
    let mut rest = Some(line);
    std::iter::from_fn(move || {
        let text = rest?;
        let Some((before, after)) = text.split_once("$(") else {
            rest = None;
            return Some(Ok((text, None)));
        };
        let Some((name, after)) = after.split_once(')') else {
            rest = None;
            return Some(Err(()));
        };
        rest = Some(after);
        let valid = name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        Some(if valid {
            Ok((before, Some(name)))
        } else {
            Err(())
        })
    })
}

/// Whether a line, without its `$`, has a variable and closes them all.
pub(super) fn valid(line: &str) -> bool {
    let mut variables = 0;
    parts(line).all(|part| {
        part.map(|(_, name)| variables += usize::from(name.is_some()))
            .is_ok()
    }) && variables > 0
}

/// Fills a valid line in, or names the first argument it lacks.
pub(super) fn expand<'a>(line: &'a str, arguments: &Compound) -> Result<String, &'a str> {
    let mut out = String::with_capacity(line.len());
    for (text, name) in parts(line).flatten() {
        out.push_str(text);
        if let Some(name) = name {
            append(&mut out, arguments.get(name).ok_or(name)?);
        }
    }
    Ok(out)
}

/// Numbers lose their type and strings their quotes. The rest stays SNBT.
fn append(out: &mut String, value: &Tag) {
    match value {
        Tag::Byte(n) => out.push_str(&n.to_string()),
        Tag::Short(n) => out.push_str(&n.to_string()),
        Tag::Int(n) => out.push_str(&n.to_string()),
        Tag::Long(n) => out.push_str(&n.to_string()),
        Tag::Float(n) => out.push_str(&decimal(f64::from(*n))),
        Tag::Double(n) => out.push_str(&decimal(*n)),
        Tag::String(text) => out.push_str(text),
        other => out.push_str(&data::snbt_within(other, MAX_VALUE).unwrap_or_default()),
    }
}

/// No exponent, at most 15 decimal places and no zero before the point.
fn decimal(n: f64) -> String {
    let mut text = n.to_string();
    if text
        .split_once('.')
        .is_some_and(|(_, decimals)| decimals.len() > 15)
    {
        text = format!("{n:.15}");
        text.truncate(text.trim_end_matches('0').trim_end_matches('.').len());
    }
    if n == 0. {
        return "0".into();
    }
    match text.split_once("0.") {
        Some((sign @ ("" | "-"), decimals)) => format!("{sign}.{decimals}"),
        _ => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_lose_their_types() {
        // From vanilla.
        for (value, text) in [
            (Tag::Byte(1), "1"),
            (Tag::Float(0.1), ".100000001490116"),
            (Tag::Double(1.), "1"),
            (Tag::Double(-0.5), "-.5"),
            (Tag::Double(-1e-20), "-0"),
            (Tag::Double(2.5e-15), ".000000000000002"),
            (Tag::Double(1.2345678901234568), "1.234567890123457"),
            (Tag::Double(1e15), "1000000000000000"),
            (Tag::from("it's"), "it's"),
            (Tag::list([Tag::Byte(1), Tag::Byte(2)]), "[1b,2b]"),
        ] {
            let arguments = Compound::new().with("v", value);
            assert_eq!(expand("$(v)", &arguments).unwrap(), text);
        }
    }

    #[test]
    fn a_line_needs_closed_variables() {
        assert!(valid("say $(a)$() $ ( )"));
        for line in [
            "say hi",
            "say $(a",
            "say $(a) $(b",
            "say $( a )",
            "say $(a-b)",
        ] {
            assert!(!valid(line), "{line}");
        }
        assert_eq!(expand("$(a) $(b)", &Compound::new().with("a", 1)), Err("b"));
    }
}
