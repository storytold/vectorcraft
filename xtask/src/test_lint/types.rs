//! Types and fields as the source writes them.
//!
//! [`type_at`] reads a type and counts how complex Clippy's `type_complexity` finds it. A named type, a
//! tuple, a slice and an array count 10 times their depth, a function pointer 50 times, a `dyn` 20 times,
//! or 50 times when its trait binds a lifetime, and a reference or a pointer counts 1. The arguments of a
//! type and the parts of a tuple are one level deeper than the type. The parameters of `Fn(A) -> B` are a
//! tuple. `impl Trait` counts nothing here: Clippy counts the parameter it stands for as one named type.

use super::{angle_end, body_open, enclosing_open, is_ident, matching, name_byte, skip_ws, without_leading_attributes, words};

/// The deepest type that is read.
const MAX_DEPTH: u64 = 64;

/// A type: where it is, and its complexity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Type {
    pub(super) at: usize,
    pub(super) end: usize,
    pub(super) score: u64,
}

/// A field of a struct or of a variant.
#[derive(Debug)]
pub(super) struct Field {
    /// Empty in a tuple.
    pub(super) name: String,
    /// Whether a `cfg` leaves it out of some builds.
    pub(super) gated: bool,
    pub(super) ty: Type,
}

/// The type that starts at `from` in the masked text `m`. `None` for code that is no type, or that a macro
/// completes.
pub(super) fn type_at(m: &[u8], from: usize) -> Option<Type> {
    let at = skip_ws(m, from);
    let mut reader = Reader { m, at, score: 0 };
    reader.ty(1)?;
    let end = at + m[at..reader.at].trim_ascii_end().len();
    Some(Type { at, end, score: reader.score })
}

/// The length of the name at `at`. It is 1 for the `r` of a raw name ([`plain_name`]).
pub(super) fn name_len(m: &[u8], at: usize) -> usize {
    m[at.min(m.len())..].iter().take_while(|&&c| name_byte(c)).count()
}

/// Where the name at `at` starts and ends, without the `r#` of a raw one (`r#type`).
pub(super) fn plain_name(m: &[u8], at: usize) -> (usize, usize) {
    let from = if m[at.min(m.len())..].starts_with(b"r#") { at + "r#".len() } else { at };
    (from, from + name_len(m, from))
}

/// Where the item, the field or the parameter at `from` starts after its attributes, within `to`.
pub(super) fn after_attributes(m: &[u8], from: usize, to: usize) -> usize {
    skip_ws(m, to - without_leading_attributes(&m[from..to]).len()).min(to)
}

/// Where the item or the field at `at` goes on after its `pub` or `pub(crate)`.
fn after_visibility(m: &[u8], at: usize) -> usize {
    if &m[at..at + name_len(m, at)] != b"pub" {
        return at;
    }
    let after = skip_ws(m, at + "pub".len());
    // `pub(crate)`, and not the tuple of `pub (u8, u8)`.
    let inside = skip_ws(m, after + 1);
    let is_limited = m.get(after) == Some(&b'(') && [&b"crate"[..], b"super", b"self", b"in"].contains(&&m[inside..inside + name_len(m, inside)]);
    matching(m, after).filter(|_| is_limited).map_or(after, |close| skip_ws(m, close + 1))
}

/// The fields between the bracket at `open` and the one that closes it. `None` when one cannot be read.
pub(super) fn fields(m: &[u8], open: usize) -> Option<Vec<Field>> {
    let close = matching(m, open)?;
    let mut found = vec![];
    let mut from = open + 1;
    loop {
        let mut at = after_attributes(m, from, close);
        if at >= close {
            return Some(found);
        }
        let gated = [&b"cfg"[..], b"cfg_attr"].iter().any(|word| !words(m, word, from, at).is_empty());
        at = after_visibility(m, at);
        let mut name = String::new();
        if m[open] == b'{' {
            let (start, end) = plain_name(m, at);
            name = String::from_utf8_lossy(&m[start..end]).into_owned();
            let colon = skip_ws(m, end);
            if name.is_empty() || m.get(colon) != Some(&b':') {
                return None;
            }
            at = colon + 1;
        }
        let ty = type_at(m, at)?;
        from = skip_ws(m, ty.end);
        match m.get(from) {
            Some(b',') => from += 1,
            _ if from == close => {}
            _ => return None,
        }
        found.push(Field { name, gated, ty });
    }
}

/// The structs that `m` declares, by their names, and the variants with fields of its enums
/// (`Kind::Variant`), each with the bracket that opens its fields.
pub(super) fn declared(m: &[u8]) -> Vec<(String, usize)> {
    let mut found = vec![];
    for (keyword, is_enum) in [(b"struct".as_slice(), false), (b"enum".as_slice(), true)] {
        for at in words(m, keyword, 0, m.len()) {
            let (from, end) = plain_name(m, skip_ws(m, at + keyword.len()));
            let name = String::from_utf8_lossy(&m[from..end]).into_owned();
            let mut open = skip_ws(m, end);
            if m.get(open) == Some(&b'<') {
                open = skip_ws(m, angle_end(m, open));
            }
            if &m[open..open + name_len(m, open)] == b"where" {
                let Some(body) = body_open(m, open) else { continue };
                open = body;
            }
            if name.is_empty() || !matches!(m.get(open), Some(b'{' | b'(')) {
                continue;
            }
            if is_enum {
                found.extend(variants(m, open).into_iter().map(|(variant, open)| (format!("{name}::{variant}"), open)));
            } else {
                found.push((name, open));
            }
        }
    }
    found
}

/// The variants with fields of the enum whose `{` is at `open`, each with the bracket that opens its fields.
fn variants(m: &[u8], open: usize) -> Vec<(String, usize)> {
    let Some(close) = matching(m, open) else { return vec![] };
    let mut found = vec![];
    let mut at = open + 1;
    loop {
        at = after_attributes(m, at, close);
        let (from, end) = plain_name(m, at);
        if at >= close || end == from {
            return found;
        }
        let bracket = skip_ws(m, end);
        if matches!(m[bracket], b'{' | b'(') {
            found.push((String::from_utf8_lossy(&m[from..end]).into_owned(), bracket));
        }
        at = end;
        while at < close && m[at] != b',' {
            at = matching(m, at).unwrap_or(at) + 1;
        }
        at = (at + 1).min(close);
    }
}

pub(super) const DEAD_CODE: &[&str] = &["dead_code", "unused"];
pub(super) const TYPE_COMPLEXITY: &[&str] = &["type_complexity", "clippy::complexity", "clippy::all"];
/// `#[allow(warnings)]` turns off each lint that would warn, also one with a `warn` further in. A lint with an
/// `allow` or a `deny` of its own is no warning, so `#[deny(warnings)]` does not take such an `allow` back.
pub(super) const WARNINGS: &[&str] = &["warnings"];

/// The level that an attribute gives a lint.
#[derive(Clone, Copy, PartialEq)]
enum Level {
    /// `allow` and `expect`.
    Off,
    Warn,
    /// `deny` and `forbid`.
    Deny,
}

/// Whether an attribute that turns a lint off (`#[allow(dead_code)]`) covers the code at `at`: one of the item, or
/// of an item or a block around it, or an inner attribute of the enclosing block or file. The innermost one that
/// names the lint or one of its groups counts, also inside a `cfg_attr`. Without a level, or with `warn`, the
/// innermost one that names [`WARNINGS`] counts.
pub(super) fn turned_off(m: &[u8], names: &[&str], at: usize) -> bool {
    match level(m, names, at) {
        Some(Level::Off) => true,
        Some(Level::Deny) => false,
        Some(Level::Warn) | None => level(m, WARNINGS, at) == Some(Level::Off),
    }
}

/// Whether an attribute that turns a lint on (`#[deny(dead_code)]`) covers the code at `at`, as in [`turned_off`].
/// It takes back an `allow` of a file above.
pub(super) fn turned_on(m: &[u8], names: &[&str], at: usize) -> bool {
    matches!(level(m, names, at), Some(Level::Warn | Level::Deny))
}

/// The level of the innermost attribute that names the lint or a group and covers `at`.
/// An `allow` inside `cfg_attr` counts. Levels that turn the lint on there apply only in some builds, so they are skipped.
fn level(m: &[u8], names: &[&str], at: usize) -> Option<Level> {
    let set = |named: usize| {
        // The `[` around the name, outside the `(` of `allow(…)` and `cfg_attr(…)`.
        let level_open = enclosing_open(m, named)?;
        let written = m[..level_open].trim_ascii_end();
        let is_one = |levels: &[&str]| levels.iter().any(|own| written.ends_with(own.as_bytes()));
        let level = if is_one(&["allow", "expect"]) {
            Level::Off
        } else if is_one(&["warn"]) {
            Level::Warn
        } else if is_one(&["deny", "forbid"]) {
            Level::Deny
        } else {
            return None;
        };
        let mut open = enclosing_open(m, level_open);
        while let Some(around) = open.filter(|&open| m[open] == b'(') {
            if level != Level::Off {
                return None;
            }
            open = enclosing_open(m, around);
        }
        let open = open.filter(|&open| m[open] == b'[')?;
        let close = matching(m, open)?;
        let before = m[..open].trim_ascii_end();
        let (from, is_covered) = if before.strip_suffix(b"!").is_some_and(|prefix| prefix.trim_ascii_end().ends_with(b"#")) {
            let around = enclosing_open(m, open);
            (around.unwrap_or(0), around.is_none_or(|around| around < at && matching(m, around).is_some_and(|end| at <= end)))
        } else {
            (open, before.ends_with(b"#") && close < at && at <= item_end(m, close + 1))
        };
        // Of two that cover the code, the inner one starts later. On one item the later attribute counts.
        is_covered.then_some(((from, named), level))
    };
    let named = names.iter().flat_map(|name| words(m, name.as_bytes(), 0, m.len()));
    named.filter_map(set).max_by_key(|&(place, _)| place).map(|(_, level)| level)
}

/// The words that an item or a `let` starts with. Commas can come before its end, as in its `where`.
const ITEMS: &[&[u8]] =
    &[b"async", b"const", b"enum", b"extern", b"fn", b"impl", b"let", b"mod", b"static", b"struct", b"trait", b"type", b"unsafe", b"use"];

/// The end of what starts at `from`, with its attributes: the `;` or the end of the block of an item, and the `,`
/// of a field, a variant, a parameter or an arm. The last one of a list ends at the bracket that closes the list.
fn item_end(m: &[u8], from: usize) -> usize {
    let mut at = after_visibility(m, after_attributes(m, from, m.len()));
    let first = &m[at..at + name_len(m, at)];
    let is_item = ITEMS.contains(&first);
    let in_types = || is_item || is_typed(m, from);
    // Whether a value comes before `at`: after a `=`, except the one of a `type`, and in the guard of an arm.
    let mut is_value = false;
    while let Some(&c) = m.get(at) {
        match c {
            b';' | b')' | b']' | b'}' => return at,
            b',' if !is_item => return at,
            b'{' => return matching(m, at).unwrap_or(m.len()),
            b'(' | b'[' => at = matching(m, at).unwrap_or(m.len()),
            b'=' => is_value |= first != b"type",
            b'<' if opens_arguments(&m[from..at], is_value || !is_item && !words(m, b"if", from, at).is_empty(), &in_types) => {
                at = angle_end(m, at);
                continue;
            }
            _ => {}
        }
        at += 1;
    }
    m.len()
}

/// Whether a `<` after `before` opens generic arguments (`Row<{ 4 }>`, `: <T as Kit>::Row`) and is no comparison
/// (`a < b`) and no part of a shift. In a value, arguments come only after `::` or start a path, as `a<b` compares.
/// `in_types` tells whether the code before its value can only be a type, where a space can come before the `<`.
fn opens_arguments(before: &[u8], is_value: bool, in_types: &dyn Fn() -> bool) -> bool {
    let code = before.trim_ascii_end();
    let after_operand = code.last().is_some_and(|&c| name_byte(c) || matches!(c, b')' | b']' | b'?' | b'"' | b'\''));
    !code.ends_with(b"<") && (!after_operand || !is_value && (code.len() == before.len() || in_types()))
}

/// Whether the list around `at` has the fields of a struct or of a variant, or the parameters of a function.
fn is_typed(m: &[u8], at: usize) -> bool {
    let Some(open) = enclosing_open(m, at) else { return false };
    let is_function = || {
        let from = enclosing_open(m, open).unwrap_or(0);
        words(m, b"fn", from, open).pop().is_some_and(|own| {
            let (_, end) = plain_name(m, skip_ws(m, own + "fn".len()));
            let next = skip_ws(m, end);
            open == if m.get(next) == Some(&b'<') { skip_ws(m, angle_end(m, next)) } else { next }
        })
    };
    is_function() || declared(m).iter().any(|&(_, fields)| fields == open)
}

/// Reads one type from left to right.
struct Reader<'a> {
    m: &'a [u8],
    at: usize,
    score: u64,
}

impl Reader<'_> {
    /// The next byte that is no space.
    fn peek(&mut self) -> Option<u8> {
        self.at = skip_ws(self.m, self.at);
        self.m.get(self.at).copied()
    }

    /// Goes past `text` when it is next. A word does not match the start of a longer one.
    fn eat(&mut self, text: &str) -> bool {
        self.peek();
        let end = self.at + text.len();
        let is_longer = text.bytes().all(is_ident) && self.m.get(end).copied().is_some_and(name_byte);
        let is_next = self.m[self.at..].starts_with(text.as_bytes()) && !is_longer;
        if is_next {
            self.at = end;
        }
        is_next
    }

    fn lifetime(&mut self) -> bool {
        let is_quote = self.peek() == Some(b'\'');
        let name = name_len(self.m, self.at + 1);
        if is_quote && name > 0 {
            self.at += 1 + name;
        }
        is_quote && name > 0
    }

    /// Whether the next part of a list follows, or its `end`.
    fn goes_on(&mut self, end: u8) -> Option<()> {
        (self.eat(",") || self.peek() == Some(end)).then_some(())
    }

    /// Reads a type at the depth `depth`.
    fn ty(&mut self, depth: u64) -> Option<()> {
        if depth > MAX_DEPTH {
            return None;
        }
        match self.peek()? {
            b'&' => {
                self.at += 1;
                self.score += 1;
                self.lifetime();
                self.eat("mut");
                self.ty(depth)
            }
            b'*' => {
                self.at += 1;
                self.score += 1;
                (self.eat("const") || self.eat("mut")).then_some(())?;
                self.ty(depth)
            }
            b'!' => {
                self.at += 1;
                Some(())
            }
            b'(' => self.tuple(depth),
            b'[' => self.array(depth),
            b'<' => {
                self.score += 10 * depth;
                self.at += 1;
                self.ty(depth + 1)?;
                if self.eat("as") {
                    self.path(depth + 1)?;
                }
                self.eat(">").then_some(())?;
                self.path(depth + 1)
            }
            _ => self.named(depth),
        }
    }

    /// A tuple, or a type in parentheses.
    fn tuple(&mut self, depth: u64) -> Option<()> {
        let close = matching(self.m, self.at)?;
        self.at += 1;
        if self.peek() != Some(b')') && !has_comma(&self.m[self.at..close]) {
            self.ty(depth)?;
            return self.eat(")").then_some(());
        }
        self.score += 10 * depth;
        self.list(depth + 1)
    }

    /// Types with commas between them, up to the `)`.
    fn list(&mut self, depth: u64) -> Option<()> {
        while !self.eat(")") {
            self.ty(depth)?;
            self.goes_on(b')')?;
        }
        Some(())
    }

    /// A slice or an array.
    fn array(&mut self, depth: u64) -> Option<()> {
        let close = matching(self.m, self.at)?;
        self.score += 10 * depth;
        self.at += 1;
        self.ty(depth + 1)?;
        if self.eat(";") {
            self.at = close;
        }
        self.eat("]").then_some(())
    }

    /// A type that starts with a word.
    fn named(&mut self, depth: u64) -> Option<()> {
        if self.eat("_") {
            self.score += 1;
            return Some(());
        }
        if self.eat("dyn") {
            let binds = binds_lifetime(self.m, self.at);
            let each = if binds { 50 } else { 20 };
            self.score += each * depth;
            return self.bounds(depth + u64::from(binds));
        }
        if self.eat("impl") {
            let score = self.score;
            self.bounds(depth)?;
            self.score = score;
            return Some(());
        }
        let binds = self.eat("for");
        if binds {
            self.binder()?;
        }
        let is_unsafe = self.eat("unsafe");
        let is_extern = self.eat("extern");
        let mut foreign = is_extern;
        if is_extern && self.peek() == Some(b'"') {
            // The masked text keeps the length of the name. `Rust` is the only ABI of four letters.
            let abi = self.m[self.at + 1..].iter().position(|&c| c == b'"')?;
            foreign = abi != "Rust".len();
            self.at += 2 + abi;
        }
        if self.eat("fn") {
            return self.function(depth, foreign);
        }
        if binds || is_unsafe || is_extern {
            return None;
        }
        self.score += 10 * depth;
        self.path(depth + 1)
    }

    /// The lifetimes after a `for`.
    fn binder(&mut self) -> Option<()> {
        if self.peek() != Some(b'<') {
            return None;
        }
        self.at = angle_end(self.m, self.at);
        Some(())
    }

    /// The parameters and the result of a function pointer. Clippy counts only one of the Rust ABI.
    fn function(&mut self, depth: u64, foreign: bool) -> Option<()> {
        let inner = if foreign { depth } else { depth + 1 };
        if !foreign {
            self.score += 50 * depth;
        }
        self.eat("(").then_some(())?;
        while !self.eat(")") {
            // A parameter can have a name.
            self.peek();
            let colon = skip_ws(self.m, plain_name(self.m, self.at).1);
            if colon > self.at && self.m.get(colon) == Some(&b':') && self.m.get(colon + 1) != Some(&b':') {
                self.at = colon + 1;
            }
            self.ty(inner)?;
            self.goes_on(b')')?;
        }
        if self.eat("->") { self.ty(inner) } else { Some(()) }
    }

    /// A path. Its arguments are at the depth `depth`.
    fn path(&mut self, depth: u64) -> Option<()> {
        self.eat("::");
        loop {
            if self.peek()?.is_ascii_digit() {
                return None;
            }
            let name = name_len(self.m, self.at);
            self.at += name;
            // `matches!`, `r#type` and a part of a macro are no name of a type.
            if name == 0 || matches!(self.m.get(self.at), Some(b'!' | b'#')) {
                return None;
            }
            let colons = self.at;
            // `Vec::<u8>`
            if self.eat("::") && self.peek() != Some(b'<') {
                self.at = colons;
            }
            match self.peek() {
                Some(b'<') => self.arguments(depth)?,
                Some(b'(') => self.fn_trait(depth)?,
                _ => {}
            }
            if !self.eat("::") {
                return Some(());
            }
        }
    }

    /// The `(A) -> B` of a function trait.
    fn fn_trait(&mut self, depth: u64) -> Option<()> {
        self.score += 10 * depth;
        self.at += 1;
        self.list(depth + 1)?;
        if self.eat("->") {
            return self.ty(depth);
        }
        self.score += 10 * depth;
        Some(())
    }

    /// The `<…>` of a path.
    fn arguments(&mut self, depth: u64) -> Option<()> {
        self.at += 1;
        while !self.eat(">") {
            if !self.lifetime() {
                self.argument(depth)?;
            }
            self.goes_on(b'>')?;
        }
        Some(())
    }

    /// A type, a value or the `Item = T` of a trait.
    fn argument(&mut self, depth: u64) -> Option<()> {
        let first = self.peek()?;
        if first == b'{' {
            self.at = matching(self.m, self.at)? + 1;
            return Some(());
        }
        if first == b'-' {
            self.at += 1;
        }
        let name = name_len(self.m, self.at);
        let word = &self.m[self.at..self.at + name];
        let mut after = skip_ws(self.m, self.at + name);
        // A name in capitals is a constant. When it is a type parameter, the score is too low.
        let is_constant = name > 1 && word.iter().all(|c| !c.is_ascii_lowercase()) && matches!(self.m.get(after), Some(b',' | b'>'));
        if first == b'-' || first.is_ascii_digit() || is_constant || matches!(word, b"true" | b"false") {
            self.at += name;
            return (name > 0).then_some(());
        }
        if name > 0 && self.m.get(after) == Some(&b'<') {
            // `Item<'a> = T`
            after = Some(skip_ws(self.m, angle_end(self.m, after))).filter(|&equals| self.m.get(equals) == Some(&b'=')).unwrap_or(after);
        }
        match (self.m.get(after), self.m.get(after + 1)) {
            (Some(b'='), _) if name > 0 => {
                self.at = after + 1;
                self.ty(depth)
            }
            (Some(b':'), next) if name > 0 && next != Some(&b':') => {
                self.at = after + 1;
                self.bounds(depth)
            }
            _ => self.ty(depth),
        }
    }

    /// Traits and lifetimes with `+` between them.
    fn bounds(&mut self, depth: u64) -> Option<()> {
        loop {
            self.bound(depth)?;
            if !self.eat("+") {
                return Some(());
            }
        }
    }

    fn bound(&mut self, depth: u64) -> Option<()> {
        if self.lifetime() {
            return Some(());
        }
        if self.eat("(") {
            self.bound(depth)?;
            return self.eat(")").then_some(());
        }
        self.eat("?");
        if self.eat("use") {
            return self.binder();
        }
        if self.eat("for") {
            self.binder()?;
        }
        self.path(depth)
    }
}

/// Whether the types in `text` have a comma between them.
fn has_comma(text: &[u8]) -> bool {
    let mut at = 0;
    while let Some(&c) = text.get(at) {
        at = match c {
            b',' => return true,
            b'(' | b'[' | b'{' => matching(text, at).unwrap_or(text.len()) + 1,
            b'<' => angle_end(text, at),
            _ => at + 1,
        };
    }
    false
}

/// Whether a trait of the `dyn` whose traits start at `from` binds a lifetime: `for<'a>`, or a reference
/// without a lifetime among the parameters of `Fn(&A)`.
fn binds_lifetime(m: &[u8], from: usize) -> bool {
    let mut at = from;
    while let Some(&c) = m.get(at) {
        at = match c {
            b',' | b'>' | b')' | b']' | b';' | b'=' | b'{' | b'}' => return false,
            b'-' if m.get(at + 1) == Some(&b'>') => at + 2,
            b'<' => angle_end(m, at),
            b'(' => {
                let Some(close) = matching(m, at) else { return false };
                if leaves_out_lifetime(&m[at + 1..close]) {
                    return true;
                }
                close + 1
            }
            _ => {
                let name = name_len(m, at);
                if &m[at..at + name] == b"for" {
                    return true;
                }
                at + name.max(1)
            }
        };
    }
    false
}

/// Whether the parameters `text` have a reference without a lifetime, or a `'_`. The parameters of a
/// function among them bind their own.
fn leaves_out_lifetime(text: &[u8]) -> bool {
    let mut at = 0;
    while let Some(&c) = text.get(at) {
        at = match c {
            b'&' if text.get(skip_ws(text, at + 1)) != Some(&b'\'') => return true,
            b'\'' if &text[at + 1..at + 1 + name_len(text, at + 1)] == b"_" => return true,
            b'(' if [&b"fn"[..], b"Fn", b"FnMut", b"FnOnce"].iter().any(|name| text[..at].trim_ascii_end().ends_with(name)) => {
                matching(text, at).unwrap_or(text.len()) + 1
            }
            _ => at + 1,
        };
    }
    false
}

#[cfg(test)]
mod tests {
    use super::super::mask;
    use super::{DEAD_CODE, TYPE_COMPLEXITY, declared, fields, turned_off, turned_on, type_at};

    fn score(ty: &str) -> Option<u64> {
        let text = format!("{ty};");
        type_at(&mask(&text), 0).filter(|read| read.end == ty.len()).map(|read| read.score)
    }

    #[test]
    fn a_type_counts_what_clippy_counts() {
        for (ty, counted) in [
            ("u8", 10),
            ("&'a mut u8", 11),
            ("*const u8", 11),
            ("()", 10),
            ("(u8)", 10),
            ("(u8,)", 30),
            ("[u8; 4]", 30),
            ("[_; _]", 11),
            ("Vec<u8>", 30),
            ("std::vec::Vec::<u8>", 30),
            ("Foo<'a, 4, LIMIT, { 1 + 2 }, -1, true>", 10),
            ("<T as Iterator>::Item", 30),
            ("fn(u8, name: u8) -> u8", 50 + 3 * 20),
            ("extern \"C\" fn(u8)", 10),
            ("extern fn(u8)", 10),
            ("extern \"C-unwind\" fn(u8)", 10),
            ("extern \"Rust\" fn(u8)", 50 + 20),
            ("unsafe extern \"Rust\" fn(r#type: u8) -> u8", 50 + 2 * 20),
            ("Box<dyn Any + Send>", 10 + 40),
            // The unit after `Fn()`, and the tuple of its parameters.
            ("Box<dyn Fn()>", 10 + 40 + 20 + 20),
            ("Box<dyn Fn(u8) -> bool>", 10 + 40 + 20 + 30 + 20),
            // The parameter binds a lifetime, and the trait is one level deeper.
            ("Box<dyn Fn(&u8) -> bool>", 10 + 100 + 30 + 41 + 30),
            ("Box<dyn for<'a> Fn(&'a u8) -> bool>", 10 + 100 + 30 + 41 + 30),
            ("impl Fn(&mut Vec<u8>) -> Option<u8>", 0),
            ("(impl Fn(u8), u8)", 10 + 20),
            ("Box<dyn Iterator<Item = (u8, u8)> + 'a>", 10 + 40 + 20 + 30 + 30),
            // Four pairs of points are as complex as the lint accepts.
            ("Vec<((f64, f64), (f64, f64))>", 250),
            ("Option<(Vec<(String, usize)>, usize)>", 10 + 20 + 30 + 40 + 50 + 50 + 30),
            ("Result<Vec<(Arc<str>, u8)>>", 10 + 20 + 30 + 40 + 50 + 40),
        ] {
            assert_eq!(score(ty), Some(counted), "{ty}");
        }
    }

    #[test]
    fn code_that_is_no_type_is_not_read() {
        for text in ["", "$ty", "Vec<$ty>", "vec![1]", "4", "Vec<u8", "(u8, ", "a + b", "r#type"] {
            assert_eq!(score(text), None, "{text}");
        }
        let deep = format!("{}u8{}", "Vec<".repeat(100), ">".repeat(100));
        assert_eq!(score(&deep), None);
    }

    #[test]
    fn the_fields_of_structs_and_variants_are_read() {
        let src = "pub struct Plain<T: Fn(u8)> where T: Copy {\n    #[serde(default)]\n    pub(crate) a: Vec<(u8, T)>,\n    #[cfg(test)]\n    b: [u8; 2],\n}\n\
                   struct Unit;\nstruct Pair(pub u8, pub (u8, u8));\n\
                   enum Kind {\n    None,\n    /// A size, with a comma.\n    Sized { w: f64, h: f64 },\n    Held(Box<Kind>),\n    Last = 7,\n}\n";
        let m = mask(src);
        let read = |(name, open): (String, usize)| {
            let found = fields(&m, open).unwrap().into_iter().map(|field| (field.name, field.gated, field.ty.score));
            (name, found.collect::<Vec<_>>())
        };
        let field = |name: &str, gated, score| (name.to_owned(), gated, score);
        assert_eq!(
            declared(&m).into_iter().map(read).collect::<Vec<_>>(),
            [
                ("Plain".to_owned(), vec![field("a", false, 10 + 20 + 30 + 30), field("b", true, 30)]),
                ("Pair".to_owned(), vec![field("", false, 10), field("", false, 50)]),
                ("Kind::Sized".to_owned(), vec![field("w", false, 10), field("h", false, 10)]),
                ("Kind::Held".to_owned(), vec![field("", false, 30)]),
            ]
        );
        let raw = mask("struct Raw {\n    pub r#type: u8,\n    b: u8,\n}\n");
        let names = fields(&raw, declared(&raw)[0].1).unwrap().into_iter().map(|field| field.name);
        assert_eq!(names.collect::<Vec<_>>(), ["type", "b"]);
        let made = mask("struct $name {\n    $field: u8,\n}\nstruct Made {\n    $field: u8,\n}\n");
        assert_eq!(declared(&made).len(), 1);
        assert!(fields(&made, declared(&made)[0].1).is_none());
    }

    #[test]
    fn an_attribute_turns_a_lint_off_for_its_item() {
        let src = "#[cfg_attr(windows, allow(dead_code, unused))]\n#[inline]\nfn first() {\n    a();\n}\nfn second() {\n    b();\n}\n";
        let at = |text: &str| src.find(text).unwrap();
        let m = mask(src);
        assert!(turned_off(&m, DEAD_CODE, at("fn first")) && turned_off(&m, DEAD_CODE, at("a()")));
        assert!(!turned_off(&m, DEAD_CODE, at("fn second")) && !turned_off(&m, TYPE_COMPLEXITY, at("a()")));
        let whole = mask(&format!("#![allow(dead_code)]\n{src}"));
        assert!(turned_off(&whole, DEAD_CODE, whole.len() - 1));
        for src in ["fn dead_code() {}\nfn second() {}\n", "#[deny(dead_code)]\nfn second() {}\n", "#![warn(dead_code)]\nfn second() {}\n"] {
            assert!(!turned_off(&mask(src), DEAD_CODE, src.find("fn second").unwrap()), "{src}");
        }
    }

    #[test]
    fn an_attribute_covers_only_what_it_is_on() {
        for (src, is_off) in [
            ("struct Kept {\n    #[allow(dead_code)]\n    a: u8,\n}\nfn HERE() {}\n", false),
            ("struct Kept {\n    #[allow(dead_code)]\n    a: u8\n}\nfn HERE() {}\n", false),
            ("struct Kept {\n    #[allow(dead_code)]\n    a: Vec<(u8, u8)>,\n    HERE: u8,\n}\n", false),
            ("struct Kept {\n    #[allow(dead_code)]\n    pub(crate) a: Row<{ 4 }, <T as Kit<A, B>>::Row>, HERE: u8,\n}\n", false),
            ("struct Kept {\n    #[allow(dead_code)]\n    a: <T as Kit<A, B>>::HERE,\n}\n", true),
            ("struct Kept(#[allow(dead_code)] u8, HERE);\n", false),
            ("enum Kept {\n    #[allow(dead_code)]\n    A = 1 << 2,\n    HERE,\n}\n", false),
            ("enum Kept {\n    #[allow(dead_code)]\n    A { b: u8, HERE: u8 },\n}\n", true),
            ("fn kept(#[allow(dead_code)] a: u8, b: HERE) {}\n", false),
            ("#[allow(dead_code)]\nfn kept<A, B>(a: A, b: B) where A: Copy, B: Row<{ 4 }> {\n    HERE();\n}\n", true),
            ("#[allow(dead_code)]\npub(crate) const A: [u8; 2] = [1, 2];\nfn HERE() {}\n", false),
            ("fn kept() {\n    #[allow(dead_code)]\n    let a = b < c;\n    HERE();\n}\n", false),
            ("fn kept() {\n    #[allow(dead_code)]\n    let a = b<c;\n    HERE();\n}\n", false),
            ("fn kept() {\n    #[allow(dead_code)]\n    let a: Row<{ 4 }, u8> = made::<Row<{ 4 }>>(b, HERE);\n}\n", true),
            ("fn kept() {\n    match a {\n        #[allow(dead_code)]\n        Some(b) if b<c => 1,\n        HERE => 2,\n    }\n}\n", false),
            ("#[allow(dead_code)]\ntype Kept = Row<{ 4 }, HERE>;\n", true),
            // A space or a comment before the arguments of a type.
            ("struct Kept {\n    #[allow(dead_code)]\n    a: Row <u8, HERE>,\n}\n", true),
            ("struct Kept {\n    #[allow(dead_code)]\n    a: Row/* four */<u8, HERE>,\n}\n", true),
            ("struct Kept {\n    #[allow(dead_code)]\n    a: Row <u8, u8>,\n    HERE: u8,\n}\n", false),
            ("enum Kept {\n    A {\n        #[allow(dead_code)]\n        b: Row <u8, HERE>,\n    },\n}\n", true),
            ("fn kept<T>(#[allow(dead_code)] a: Row <u8, HERE>, b: u8) {}\n", true),
            ("fn kept() -> Kept {\n    Kept {\n        #[allow(dead_code)]\n        a: b < c,\n        HERE: d > e,\n    }\n}\n", false),
        ] {
            let at = src.find("HERE").unwrap();
            assert_eq!(turned_off(&mask(src), DEAD_CODE, at), is_off, "{src}");
        }
    }

    #[test]
    fn an_inner_attribute_covers_its_module() {
        let src = "mod inner {\n    #![allow(dead_code)]\n    fn inside() {}\n}\nfn outside() {}\n";
        let m = mask(src);
        assert!(turned_off(&m, DEAD_CODE, src.find("fn inside").unwrap()));
        assert!(!turned_off(&m, DEAD_CODE, src.find("fn outside").unwrap()));
    }

    #[test]
    fn the_innermost_attribute_counts() {
        for (src, is_off) in [
            ("#![allow(dead_code)]\n#[deny(dead_code)]\nmod a;\n", false),
            ("#![allow(dead_code)]\n#[cfg_attr(windows, deny(dead_code))]\nmod a;\n", true),
            ("#![allow(unused)]\n#[deny(dead_code)]\nmod a;\n", false),
            ("#![deny(dead_code)]\n#[allow(unused)]\nmod a;\n", true),
            ("#![allow(dead_code)]\nmod b {\n    #![warn(unused)]\n    mod a;\n}\n", false),
            ("#![deny(dead_code)]\n#[allow(dead_code)]\nmod a;\n", true),
            ("#![allow(dead_code)]\nmod b {\n    #![warn(dead_code)]\n    mod a;\n}\n", false),
            ("#![allow(dead_code)]\n#[deny(dead_code)]\nmod b;\nmod a;\n", true),
        ] {
            let at = src.find("mod a").unwrap();
            let m = mask(src);
            assert_eq!((turned_off(&m, DEAD_CODE, at), turned_on(&m, DEAD_CODE, at)), (is_off, !is_off), "{src}");
        }
        assert!(!turned_on(&mask("mod a;"), DEAD_CODE, 0));
    }

    #[test]
    fn a_group_counts_for_its_lints() {
        for (src, is_off) in [
            ("#[allow(clippy::all)]\nmod a;\n", [false, true]),
            ("#[allow(clippy::complexity)]\nmod a;\n", [false, true]),
            ("#[allow(clippy::style)]\nmod a;\n", [false, false]),
            ("#![allow(clippy::all)]\n#[deny(clippy::type_complexity)]\nmod a;\n", [false, false]),
            ("#[cfg_attr(all(unix), allow(unused))]\nmod a;\n", [true, false]),
            ("#[allow(warnings)]\nmod a;\n", [true, true]),
            ("#![allow(warnings)]\n#[warn(dead_code)]\nmod a;\n", [true, true]),
            ("#![allow(warnings)]\n#[deny(dead_code)]\nmod a;\n", [false, true]),
            ("#![allow(dead_code)]\n#[deny(warnings)]\nmod a;\n", [true, false]),
            ("#![allow(warnings)]\n#[deny(warnings)]\nmod a;\n", [false, false]),
        ] {
            let at = src.find("mod a").unwrap();
            let m = mask(src);
            assert_eq!([DEAD_CODE, TYPE_COMPLEXITY].map(|names| turned_off(&m, names, at)), is_off, "{src}");
        }
    }
}
