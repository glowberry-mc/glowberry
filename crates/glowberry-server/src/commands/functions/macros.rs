//! Macro lines: `$` lines whose `$(name)` parts are filled in from a compound
//! when the function is called.

use std::borrow::Cow;

use glowberry_nbt::{Compound, Tag};

use super::{super::snbt, Command, MAX_COMMAND};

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
pub(in crate::game::commands) fn valid(line: &str) -> bool {
    let mut variables = 0;
    parts(line).all(|part| {
        part.map(|(_, name)| variables += usize::from(name.is_some()))
            .is_ok()
    }) && variables > 0
}

/// Why a line can't be filled in.
#[derive(Debug, PartialEq)]
pub(super) enum Refusal<'a> {
    Missing(&'a str),
    TooLong(String),
}

/// Fills a valid line in, as long as that fits in a command.
pub(super) fn expand<'a>(line: &'a str, arguments: &Compound) -> Result<String, Refusal<'a>> {
    let mut names = parts(line).flatten().filter_map(|(_, name)| name);
    if let Some(missing) = names.find(|name| !arguments.contains(name)) {
        return Err(Refusal::Missing(missing));
    }
    let mut out = Command::default();
    for (text, name) in parts(line).flatten() {
        out.append(text);
        if let Some(value) = name.and_then(|name| arguments.get(name)) {
            match text_of(value) {
                Some(text) => out.append(&text),
                None => out.units += MAX_COMMAND,
            }
        }
        out.check(false).map_err(Refusal::TooLong)?;
    }
    Ok(out.text)
}

/// Numbers lose their type and strings their quotes. The rest stays SNBT,
/// unless that alone is more than a line holds.
fn text_of(value: &Tag) -> Option<Cow<'_, str>> {
    Some(Cow::Owned(match value {
        Tag::Byte(n) => n.to_string(),
        Tag::Short(n) => n.to_string(),
        Tag::Int(n) => n.to_string(),
        Tag::Long(n) => n.to_string(),
        Tag::Float(n) => decimal(f64::from(*n)),
        Tag::Double(n) => decimal(*n),
        Tag::String(text) => return Some(Cow::Borrowed(text)),
        // UTF-8 takes up to three bytes for one of the units a line counts.
        other => snbt::write(other, 3 * MAX_COMMAND)?,
    }))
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
    fn a_line_holds_two_million_characters() {
        // Two units each, as Java counts them.
        let v = "😀".repeat(1000);
        let arguments = Compound::new().with("v", v.as_str()).with("w", "x");
        let line = "$(v)".repeat(MAX_COMMAND / 2000);
        let filled = expand(&line, &arguments).unwrap();
        assert_eq!(filled.encode_utf16().count(), MAX_COMMAND);
        for (more, length) in [("$(w)$(w)", 2_000_001), ("ab$(v)$(v)", 2_002_002)] {
            let head = "😀".repeat(256);
            let reason = format!("Command too long: {length} characters, contents: {head}...");
            let line = format!("{line}{more}");
            assert_eq!(expand(&line, &arguments), Err(Refusal::TooLong(reason)));
        }
        // What is missing is said first.
        assert_eq!(
            expand(&format!("{line}$(w)$(none)"), &arguments),
            Err(Refusal::Missing("none"))
        );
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
        assert_eq!(
            expand("$(a) $(b)", &Compound::new().with("a", 1)),
            Err(Refusal::Missing("b"))
        );
    }
}
