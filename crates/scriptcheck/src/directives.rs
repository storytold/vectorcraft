//! Preprocessor lines (`#target acme-12`, `//@include "lib.jsxinc"`): their names and values, the
//! values a run ends at ([`Value::unreadable`], [`Value::refused`]), the parts of a target's application
//! specifier, and the folders an `#includepath` line names.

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
    /// Its value, also when a run doesn't take it.
    pub value: Value<'s>,
}

/// The value of a preprocessor line: the text up to the closing quote when it starts with a quote,
/// and otherwise without trailing comments, semicolons and blanks.
pub(crate) struct Value<'s> {
    /// The value, without the quotes around it. When the opening quote is not closed
    /// ([`Value::unreadable`]), the text after it.
    pub text: &'s str,
    /// The value starts with a quote.
    quoted: bool,
    /// The value has no quotes, or its quote is closed.
    closed: bool,
    /// Text other than `;` and comments follows the closing quote.
    more: bool,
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
    Line { form, name, known, value: read(rest) }
}

/// The longest value a run takes, in bytes.
const MAX_VALUE: usize = 4096;

/// The longest engine name a run takes, in bytes.
const MAX_ENGINE_NAME: usize = 64;

impl Value<'_> {
    /// Whether `script.run` ends at a line for the text of its value, before it looks at what the
    /// value names: a quote is not closed, or the value is too long.
    pub(crate) fn unreadable(&self) -> bool {
        !self.closed || self.text.len() > MAX_VALUE
    }

    /// Whether `script.run` ends at a line of the directive `known` for this value: no file, name or
    /// value where the directive needs one, a `#strict` value other than `on` and `off`, or an
    /// engine name that [`Value::names_engine`] does not take. `crates/script/src/include.rs` holds
    /// the run's rules, and `crates/engine/tests/it/script_host_vs_scriptcheck.rs` compares the two.
    pub(crate) fn refused(&self, known: &str) -> bool {
        match known {
            "include" | "script" | "target" => self.text.is_empty(),
            "strict" => !self.text.eq_ignore_ascii_case("on") && !self.text.eq_ignore_ascii_case("off"),
            "targetengine" | "engine" => !self.names_engine(known == "engine"),
            _ => false,
        }
    }

    /// Whether a run takes the value as the name on a `#targetengine` line, or on an `#engine` line
    /// with `identifier`. An `#engine` name is a JavaScript identifier without escapes, and a
    /// `#targetengine` name without quotes is made of ASCII letters, digits and `_` and doesn't
    /// start with a digit.
    fn names_engine(&self, identifier: bool) -> bool {
        let mut chars = self.text.chars();
        let Some(first) = chars.next() else { return false };
        let name = if identifier {
            ident_start(first) && chars.all(ident_part)
        } else if self.quoted {
            !self.text.contains(char::is_control)
        } else {
            (first.is_ascii_alphabetic() || first == '_') && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        };
        name && !self.more && self.text.len() <= MAX_ENGINE_NAME
    }
}

/// Whether `c` ends a value: a `;` or a blank.
fn ends_value(c: char) -> bool {
    c == ';' || c.is_whitespace()
}

/// `text` without the comments, `;` and blanks that end it. A `//` or `/*` comment starts after a
/// blank, a `;` or another comment. A closed block with more value text after it stays in the
/// value, and so does an unclosed block with all that follows it.
fn unquoted_value(text: &str) -> &str {
    let mut rest = text;
    let mut end = 0;
    let mut may_start = false;
    while let Some(c) = rest.chars().next() {
        if may_start && c == '/' {
            if rest.starts_with("//") {
                break;
            }
            if let Some(block) = rest.strip_prefix("/*") {
                let Some((_, after)) = block.split_once("*/") else { return text.trim_end_matches(ends_value) };
                rest = after;
                continue;
            }
        }
        rest = &rest[c.len_utf8()..];
        may_start = ends_value(c);
        if !may_start {
            end = text.len() - rest.len();
        }
    }
    &text[..end]
}

/// Whether there is text other than blanks, `;` and comments in `rest`. A `/*` comment that the line
/// does not close is such text.
fn has_more(rest: &str) -> bool {
    let mut rest = rest.trim_start_matches(ends_value);
    while let Some(comment) = rest.strip_prefix("/*") {
        let Some((_, after)) = comment.split_once("*/") else { return true };
        rest = after.trim_start_matches(ends_value);
    }
    !rest.is_empty() && !rest.starts_with("//")
}

/// The value after a directive's name, as a run reads it. Interior and unclosed block comments stay.
fn read(rest: &str) -> Value<'_> {
    let rest = rest.trim();
    let Some(quote) = rest.chars().next().filter(|c| matches!(c, '"' | '\'')) else {
        return Value { text: unquoted_value(rest), quoted: false, closed: true, more: false };
    };
    let inner = rest.get(1..).unwrap_or_default();
    let Some((text, after)) = inner.split_once(quote) else {
        return Value { text: inner, quoted: true, closed: false, more: false };
    };
    Value { text, quoted: true, closed: true, more: has_more(after) }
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

/// The folders an `#includepath` line names.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct IncludePaths {
    /// The first [`MAX_PATHS`] folders, leaving out empty folders and those longer than [`MAX_PATH`].
    pub folders: Vec<String>,
    /// The line names more folders than [`MAX_PATHS`]: the ones after those were left out.
    pub cut: bool,
}

/// The folders an `#includepath` value names, separated by `;`: the first [`MAX_PATHS`] of those
/// no longer than [`MAX_PATH`].
pub(crate) fn include_paths(value: &str) -> IncludePaths {
    let mut named = value.split(';').map(str::trim).filter(|p| !p.is_empty() && p.len() <= MAX_PATH);
    let folders = named.by_ref().take(MAX_PATHS).map(str::to_string).collect();
    IncludePaths { folders, cut: named.next().is_some() }
}
