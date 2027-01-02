//! The `complex-type` rule: a type that Clippy's `type_complexity` refuses.
//!
//! `fn read(…) -> Option<(Vec<(Vec<Seg>, Vec<f64>)>, f64, f64)>` compiles, and Clippy fails the change only
//! after it has built the workspace. The rule counts the same score from the text ([`super::types`]), with
//! Clippy's default limit: the types of parameters and results, of fields, of constants and of the `let`s
//! that write one.
//!
//! As in Clippy, a `type` alias, a method of a trait's `impl` and an item with
//! `#[allow(clippy::type_complexity)]` are left out. The `allow` can also be on the `mod` of the file or of one
//! above it, or at the top of a file above it. A change that takes such an `allow` out of a file above gives no
//! hit on a type that it leaves alone. The rule does not read the parameters of closures or code that no build
//! has (`#[cfg(any())]`), and an `impl Trait` counts nothing.

use super::flow::trait_end;
use super::loaded::LintsOff;
use super::shared_process::head_start;
use super::types::{TYPE_COMPLEXITY, Type, declared, fields, name_len, plain_name, turned_off, type_at};
use super::{File, Hit, Rule, angle_end, enclosing_open, matching, skip_ws, words};

/// The highest score that Clippy accepts: the default of `type-complexity-threshold`.
const LIMIT: u64 = 250;

pub(super) fn hits(file: &File, lints_off: &LintsOff) -> Vec<Hit> {
    let m = &file.m;
    let mut found: Vec<Type> = of_functions(m);
    found.extend(of_values(m));
    found.extend(declared(m).into_iter().filter_map(|(_, open)| fields(m, open)).flatten().map(|field| field.ty));
    found.retain(|ty| {
        let off = || turned_off(m, TYPE_COMPLEXITY, ty.at) || lints_off.covers(file.path, m, TYPE_COMPLEXITY, ty.at);
        ty.score > LIMIT && !off() && !file.is_never_built(ty.at)
    });
    let hit = |ty: Type| {
        let note = format!("the type scores {} and Clippy accepts {LIMIT}", ty.score);
        let last = file.lines.of(ty.end.saturating_sub(1));
        Hit { last, ..file.hit(ty.at, Rule::ComplexType, file.test_at(ty.at), note) }
    };
    found.into_iter().map(hit).collect()
}

/// The types of the parameters and the results of the functions of `m`.
fn of_functions(m: &[u8]) -> Vec<Type> {
    let mut found = vec![];
    for at in words(m, b"fn", 0, m.len()) {
        let (name, name_end) = plain_name(m, skip_ws(m, at + "fn".len()));
        let mut open = skip_ws(m, name_end);
        if m.get(open) == Some(&b'<') {
            open = skip_ws(m, angle_end(m, open));
        }
        // `fn(u8)` is a type.
        if name == name_end || m.get(open) != Some(&b'(') {
            continue;
        }
        let Some(close) = matching(m, open) else { continue };
        let mut types = vec![];
        let mut from = open + 1;
        while from < close {
            // `&mut self` has no type.
            let Some(colon) = annotation(m, from, close) else {
                from = m[from..close].iter().position(|&c| c == b',').map_or(close, |comma| from + comma + 1);
                continue;
            };
            let Some(ty) = type_at(m, colon + 1) else { break };
            from = skip_ws(m, ty.end) + 1;
            types.push(ty);
        }
        let result = skip_ws(m, close + 1);
        if m[result..].starts_with(b"->") {
            types.extend(type_at(m, result + "->".len()));
        }
        if types.iter().any(|ty| ty.score > LIMIT) && !in_trait_impl(m, at) {
            found.extend(types);
        }
    }
    found
}

/// The types that the constants, the statics and the `let`s of `m` write.
fn of_values(m: &[u8]) -> Vec<Type> {
    let mut found = vec![];
    for (keyword, is_pattern) in [(b"let".as_slice(), true), (b"const".as_slice(), false), (b"static".as_slice(), false)] {
        for at in words(m, keyword, 0, m.len()) {
            let mut from = skip_ws(m, at + keyword.len());
            if &m[from..from + name_len(m, from)] == b"mut" {
                from = skip_ws(m, from + "mut".len());
            }
            let colon = if is_pattern {
                annotation(m, from, m.len())
            } else {
                Some(skip_ws(m, plain_name(m, from).1)).filter(|&colon| m.get(colon) == Some(&b':'))
            };
            let Some(ty) = colon.and_then(|colon| type_at(m, colon + 1)) else { continue };
            // In a trait's `impl`, the trait gives the type of the constant.
            if ty.score > LIMIT && (is_pattern || !in_trait_impl(m, at)) {
                found.push(ty);
            }
        }
    }
    found
}

/// The `:` between the pattern that starts at `from` and its type, before `to`.
fn annotation(m: &[u8], from: usize, to: usize) -> Option<usize> {
    let mut at = from;
    while at < to {
        match m[at] {
            b'(' | b'[' | b'{' => at = matching(m, at)?,
            b':' if m.get(at + 1) == Some(&b':') => at += 1,
            b':' => return Some(at),
            b'=' | b';' | b',' | b')' | b']' | b'}' => return None,
            _ => {}
        }
        at += 1;
    }
    None
}

/// Whether the item at `at` is in the `impl` of a trait.
fn in_trait_impl(m: &[u8], at: usize) -> bool {
    let Some(open) = enclosing_open(m, at) else { return false };
    let start = head_start(m, open);
    !words(m, b"impl", start, open).is_empty() && trait_end(m, (start, open)).is_some()
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    /// A type over the limit, and one at the limit.
    const OVER: &str = "Option<(Vec<(Vec<PathSeg>, Vec<f64>)>, f64, f64)>";
    const AT_LIMIT: &str = "Vec<((f64, f64), (f64, f64))>";

    fn hits_in(src: &str) -> Vec<Hit> {
        lint_file("crates/x/src/shape.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "complex-type").collect()
    }

    #[test]
    fn a_type_over_the_limit_is_reported_wherever_clippy_reads_it() {
        for src in [
            "fn read(a: u8) -> TYPE {\n    a\n}\n",
            "fn read<T: Fn(u8) -> u8>(&self, (a, b): (u8, u8), c: TYPE) {}\n",
            "trait Reads {\n    fn read(&mut self, a: TYPE);\n}\n",
            "impl Shape {\n    pub const fn read(a: TYPE) {}\n}\n",
            "impl<T> Builder<T> where T: for <'a> Fn(&'a str) {\n    fn read(a: TYPE) {}\n}\n",
            "struct Shape {\n    pub(crate) a: TYPE,\n}\n",
            "struct Shape(u8, TYPE);\n",
            "enum Shape {\n    Empty,\n    Full { a: TYPE },\n}\n",
            "static SHAPES: Mutex<TYPE> = Mutex::new(None);\n",
            "const SHAPE: TYPE = None;\n",
            "fn f() {\n    let mut a: TYPE = None;\n}\n",
            "fn f() {\n    let Shape { a, .. }: TYPE = made();\n}\n",
            "#[cfg(test)]\nmod tests {\n    fn cases() -> TYPE {\n        None\n    }\n}\n",
            // Raw names, and names with other letters.
            "fn r#type() -> TYPE {\n    None\n}\n",
            "fn größe<T>() -> TYPE {\n    None\n}\n",
            "const r#MOD: TYPE = None;\n",
            "struct r#Shape {\n    r#type: u8,\n    größe: TYPE,\n}\n",
            "enum Shape {\n    r#Empty(u8),\n    r#Full { r#type: TYPE },\n}\n",
            // The `;` and the braces in these heads end no item, and no trait is implemented.
            "impl Shape<[u8; 4]> {\n    fn read(a: TYPE) {}\n}\n",
            "struct Shape<T> where T: Row<{ 4 }> {\n    a: TYPE,\n}\n",
            // An `allow` of the field or the variant before.
            "struct Shape {\n    #[allow(clippy::type_complexity)]\n    a: u8,\n    b: TYPE,\n}\n",
            "struct Shape {\n    #[allow(clippy::type_complexity)]\n    a: Row<{ 4 }, u8>,\n}\nfn read() -> TYPE {\n    None\n}\n",
            "enum Shape {\n    #[allow(clippy::type_complexity)]\n    Empty,\n    Full(TYPE),\n}\n",
            "#[cfg(windows)]\nfn read() -> TYPE {\n    None\n}\n",
        ] {
            assert_eq!(hits_in(&src.replace("TYPE", OVER)).len(), 1, "{src}");
            assert_eq!(hits_in(&src.replace("Mutex<TYPE>", "TYPE").replace("TYPE", AT_LIMIT)), [], "{src}");
        }
        let found = hits_in(&format!("fn read() -> {OVER} {{\n    None\n}}\n"));
        // 10 + 20 + 30 + 40 + 2 * 50 + 2 * 60 + 2 * 30
        assert_eq!(found[0].note, "the type scores 380 and Clippy accepts 250");
    }

    #[test]
    fn a_type_that_clippy_does_not_read_is_not_reported() {
        for src in [
            "type Shape = TYPE;\n",
            "impl Reads for Shape {\n    const NONE: TYPE = None;\n    fn read(a: TYPE) -> TYPE {\n        a\n    }\n}\n",
            "impl<T: for<'a> Fn(&'a str)> Reads for Builder<T> {\n    fn read(a: TYPE) -> TYPE { a }\n}\n",
            "#[allow(clippy::type_complexity)]\nfn read() -> TYPE {\n    None\n}\n",
            "#![allow(clippy::type_complexity)]\nfn read() -> TYPE {\n    None\n}\n",
            "impl Reads for [u8; 4] {\n    fn read(a: TYPE) {}\n}\n",
            "impl Reads<[u8; 4]> for Shape {\n    fn read(a: TYPE) {}\n}\n",
            "fn first() {}\nimpl<const N: usize> Reads for Row<{ 4 }, N> {\n    fn first() {}\n    fn read(a: TYPE) {}\n}\n",
            "impl Reads for fn(u8) {\n    fn read(a: TYPE) {}\n}\n",
            "#[allow(clippy::type_complexity)]\nstruct Shape<const N: usize = { 4 }> {\n    a: TYPE,\n}\n",
            "#[allow(clippy::type_complexity)]\npub(crate) struct Shape<T, U> where T: Row<{ 4 }>, U: Copy {\n    a: TYPE,\n}\n",
            "struct Shape {\n    #[allow(clippy::type_complexity)]\n    #[serde(default)]\n    pub a: TYPE,\n}\n",
            "fn outer() {\n    #[allow(clippy::type_complexity)]\n    let a: TYPE = None;\n}\n",
            "// fn read() -> TYPE {}\nconst TEXT: &str = \"fn read() -> TYPE {}\";\n",
            "fn read(a: impl FnOnce(TYPE)) {}\n",
            "#[cfg(any())]\nfn read() -> TYPE {\n    None\n}\n",
        ] {
            assert_eq!(hits_in(&src.replace("TYPE", OVER)), [], "{src}");
        }
        // A `let` in a method of a trait's `impl` is read.
        let inside = format!("impl Reads for Shape {{\n    fn read() {{\n        let a: {OVER} = None;\n    }}\n}}\n");
        assert_eq!(hits_in(&inside).iter().map(|h| h.line).collect::<Vec<_>>(), [3]);
    }

    #[test]
    fn the_hit_covers_the_lines_of_the_type_and_takes_a_reason() {
        let src = "fn read() -> Option<(\n    Vec<(Vec<PathSeg>, Vec<f64>)>,\n    f64,\n    f64,\n)>\n{\n    None\n}\n";
        let found = hits_in(src);
        assert_eq!(found.iter().map(|h| (h.first, h.last)).collect::<Vec<_>>(), [(1, 5)]);
        assert!(touches(&found[0], Some(&[2].into())) && !touches(&found[0], Some(&[7].into())));
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("complex-type: give a part of the type a name"), "{failed}");
        assert_eq!(hits_in(&format!("// test-lint: allow complex-type a macro writes it\n{src}")), []);
    }
}
