//! Preprocessor lines (`#target acme-12`, `//@include "lib.jsxinc"`): their names and values, the
//! values a run ends at ([`run_value`], [`refused`]), the parts of a target's application specifier, and the
//! folders an `#includepath` line names.

use crate::catalog;
use crate::lex::{ident_part, ident_start};

/// A preprocessor line.
pub(crate) struct Line<'s> {
    /// `#` or `//@`.
    pub form: &'static str,
    /// The name as written.
    pub name: &'s str,
    /// The documented directive the name is (compared without case), if it is one.
    pub known: Option<&'static str>,
    /// Its value: the text after the name, without quotes around it, or else without a trailing
    /// `//` comment and `;`.
    pub value: &'s str,
    /// The text after the name as a run reads it: quotes, comment and `;` included, without the
    /// blanks around it.
    pub raw: &'s str,
}

/// The line `text`, which starts with `#` or `//@`.
pub(crate) fn parse(text: &str) -> Line<'_> {
    let (form, rest) = match text.strip_prefix("//@") {
        Some(rest) => ("//@", rest),
        None => ("#", text.strip_prefix('#').unwrap_or(text)),
    };
    let end = rest.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(rest.len());
    let (name, rest) = (rest.get(..end).unwrap_or(rest), rest.get(end..).unwrap_or_default());
    let known = catalog::DIRECTIVES.iter().copied().find(|d| d.eq_ignore_ascii_case(name));
    Line { form, name, known, value: value(rest), raw: rest.trim() }
}

/// The longest text after a directive's name that a run reads, in bytes.
const MAX_VALUE: usize = 4096;

/// The longest engine name a run takes, in bytes.
const MAX_ENGINE_NAME: usize = 64;

/// The value a run reads from `raw`, the text after a directive's name, and the quote it is written
/// in: `None` when `script.run` ends at the line before it looks at the value, since the text is
/// too long or starts with a quote and doesn't end with it.
pub(crate) fn run_value(raw: &str) -> Option<(&str, Option<char>)> {
    if raw.len() > MAX_VALUE {
        return None;
    }
    match raw.chars().next().filter(|c| matches!(c, '"' | '\'')) {
        Some(quote) => raw.get(1..)?.strip_suffix(quote).map(|value| (value, Some(quote))),
        None => Some((raw, None)),
    }
}

/// Whether `script.run` ends at a line of the directive `known` for its value `value`, written in
/// `quote`: no file, name or value where the directive needs one, a `#strict` value other than `on`
/// and `off`, or an engine name that [`engine_name`] does not take. `crates/script/src/include.rs`
/// holds the run's rules, and `crates/engine/tests/it/script_host_vs_scriptcheck.rs` compares the two.
pub(crate) fn refused(known: &str, value: &str, quote: Option<char>) -> bool {
    match known {
        "include" | "script" | "target" => value.is_empty(),
        "strict" => !value.eq_ignore_ascii_case("on") && !value.eq_ignore_ascii_case("off"),
        "targetengine" | "engine" => !engine_name(value, quote, known == "engine"),
        _ => false,
    }
}

/// Whether a run takes `name`, written in quotes of the kind `quote` or without any, as the name on
/// a `#targetengine` line, or on an `#engine` line with `identifier`. An `#engine` name is a
/// JavaScript identifier without escapes, and a `#targetengine` name without quotes is made of
/// ASCII letters, digits and `_` and doesn't start with a digit.
fn engine_name(name: &str, quote: Option<char>, identifier: bool) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else { return false };
    name.len() <= MAX_ENGINE_NAME
        && match quote {
            _ if identifier => ident_start(first) && chars.all(ident_part),
            Some(quote) => !name.contains(|c: char| c == quote || c.is_control()),
            None => (first.is_ascii_alphabetic() || first == '_') && chars.all(|c| c.is_ascii_alphanumeric() || c == '_'),
        }
}

fn value(rest: &str) -> &str {
    let v = rest.trim();
    if let Some(quote) = v.chars().next().filter(|c| matches!(c, '"' | '\'')) {
        let inner = v.get(1..).unwrap_or_default();
        return inner.find(quote).and_then(|i| inner.get(..i)).unwrap_or(inner);
    }
    let v = v.find("//").and_then(|i| v.get(..i)).unwrap_or(v);
    v.trim_end().trim_end_matches(';').trim_end()
}

/// The parts of an application specifier, `name_instance-version-locale`, every part after the name
/// optional, as
/// https://extendscript.docsforadobe.dev/interapplication-communication/application-and-namespace-specifiers/
/// lays it out.
pub(crate) struct Specifier<'s> {
    pub app: &'s str,
    pub instance: Option<&'s str>,
    pub version: Option<&'s str>,
    pub locale: Option<&'s str>,
}

pub(crate) fn target(value: &str) -> Specifier<'_> {
    let (head, tail) = match value.split_once('-') {
        Some((head, tail)) => (head, Some(tail)),
        None => (value, None),
    };
    let (app, instance) = match head.split_once('_') {
        Some((app, instance)) => (app, Some(instance)),
        None => (head, None),
    };
    let (version, locale) = match tail.map(|t| t.split_once('-').map_or((t, None), |(v, l)| (v, Some(l)))) {
        Some((version, locale)) => (Some(version), locale),
        None => (None, None),
    };
    fn part(s: Option<&str>) -> Option<&str> {
        s.filter(|s| !s.is_empty())
    }
    Specifier { app, instance: part(instance), version: part(version), locale: part(locale) }
}

/// The most folders an `#includepath` line names that are kept.
const MAX_PATHS: usize = 64;

/// The longest `#include` name or `#includepath` folder followed, in bytes.
pub(crate) const MAX_PATH: usize = 4096;

/// The folders an `#includepath` value names, separated by `;`: the first [`MAX_PATHS`] of those
/// no longer than [`MAX_PATH`].
pub(crate) fn include_paths(value: &str) -> Vec<String> {
    value
        .split(';')
        .map(|p| p.trim().trim_matches(['"', '\'']))
        .filter(|p| !p.is_empty() && p.len() <= MAX_PATH)
        .take(MAX_PATHS)
        .map(str::to_string)
        .collect()
}
