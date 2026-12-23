//! The `cache-key` rule: two tests of a file that put a placed file in the cache of placed
//! documents under one key.
//!
//! `placed_document::prime` keeps what a placed file reads as in a cache of the whole process, by the
//! key of the placement. `cargo test` runs the tests of a crate side by side in one process, so with
//! one key each test can draw the file of the other, or none. The pull request gate runs each test in
//! a process of its own and passes. Give each test a key of its own.
//!
//! The rule follows the key from `prime` back to a string literal: through the `PlacedDocument`,
//! locals, and the parameters of functions and closures of the file. A key that it cannot follow,
//! such as one from `format!` or an `if`, is not reported, and neither is a key that another file of
//! the crate uses. A test that runs in a process of its own (`in_own_process`) and an ignored one are
//! left out, and so are two tests that hold one lock. A guard is a local whose value comes from a
//! call with `lock` or `serial` as a word of its name; a read guard (`fonts_steady()`) keeps no test
//! back.

use std::collections::{BTreeMap, BTreeSet};

use super::flow::{Callable, Source, Span, arguments, callables, calls_of, holder, source};
use super::shared_process::{ignored, isolated};
use super::{
    File, Hit, Rule, block_close, calls_at, contains, enclosing_open, in_regions, is_ident, let_pattern_end, literals_in, matching, skip_ws,
    split_args, statement_start, words,
};

/// How many locals and calls a key is followed through.
const STEPS: usize = 8;

/// Calls that keep the text of a key.
const SAME_TEXT: &[&[u8]] = &[b".into()", b".to_owned()", b".to_string()", b".clone()", b".as_str()"];

/// Tests by their index, each with the locks that it holds where it uses a key.
type Tests = BTreeMap<usize, BTreeSet<String>>;

/// A literal key that a test puts in the cache.
struct Key {
    text: String,
    at: usize,
    tests: Tests,
    /// The functions between the tests and the cache.
    through: Vec<Span>,
}

struct Search<'a> {
    file: &'a File<'a>,
    all: Vec<Callable>,
}

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    if !contains(m, b"prime") || !contains(m, b"PlacedDocument") {
        return vec![];
    }
    let search = Search { file, all: callables(m) };
    let mut keys: BTreeMap<String, Vec<Key>> = BTreeMap::new();
    for (at, name, method) in calls_at(m, 0, m.len()) {
        if name != "prime" || method || m[..at].trim_ascii_end().ends_with(b"fn") || !in_regions(&file.regions, at) {
            continue;
        }
        let Some(&placed) = arguments(m, at).first() else { continue };
        for key in search.placed(placed, at, 0) {
            keys.entry(key.text.clone()).or_default().push(key);
        }
    }
    let mut hits = vec![];
    for (text, uses) in keys {
        let mut held = Tests::new();
        for key in &uses {
            add(&mut held, key.tests.clone());
        }
        // Each test that another one runs beside.
        let beside = |test: usize, locks: &BTreeSet<String>| held.iter().any(|(&other, own)| other != test && own.is_disjoint(locks));
        let tests: BTreeSet<usize> = held.iter().filter(|(test, locks)| beside(**test, locks)).map(|(&test, _)| test).collect();
        let Some(at) = uses.iter().map(|key| key.at).max().filter(|_| tests.len() > 1) else { continue };
        let names: Vec<String> = tests.iter().map(|&t| format!("`{}`", file.tests[t].name)).collect();
        let note = format!("{} put a placed file in the cache of the process under the key \"{text}\"", names.join(" and "));
        let mut hit = file.hit(at, Rule::CacheKey, file.test_at(at), note);
        hit.gates.extend(uses.iter().map(|key| file.lines.of(key.at)));
        let tests = tests.iter().map(|&t| (file.tests[t].attr, file.tests[t].close));
        for (from, to) in tests.chain(uses.iter().flat_map(|key| key.through.iter().copied())) {
            hit.gates.extend(file.lines.of(from)..=file.lines.of(to));
        }
        hits.push(hit);
    }
    hits
}

impl Search<'_> {
    /// The keys of the placed document that the expression gives. `at` is the use whose tests count.
    fn placed(&self, span: Span, at: usize, steps: usize) -> Vec<Key> {
        let m = &self.file.m;
        let (from, to) = unborrowed(m, span);
        if steps > STEPS {
            return vec![];
        }
        if let Some((field, base)) = self.key_field((from, to)) {
            return match (field, base) {
                (Some(key), _) => self.keys(key, at, steps + 1),
                (None, Some(base)) => self.placed(base, at, steps + 1),
                (None, None) => vec![],
            };
        }
        let end = from + m[from..to].iter().take_while(|&&c| is_ident(c)).count();
        let Ok(name) = std::str::from_utf8(&m[from..end]) else { return vec![] };
        if end == to || m[end..to].trim_ascii() == b".clone()" {
            // Another key given to the local is not followed.
            let changed = |value: usize| {
                words(m, name.as_bytes(), value, at).into_iter().any(|p| {
                    let rest = m[p + name.len()..].trim_ascii_start();
                    rest.strip_prefix(b".key").is_some_and(|rest| rest.trim_ascii_start().starts_with(b"="))
                })
            };
            return match source(m, &self.all, name, from) {
                Some(Source::Let(value)) if !changed(value.1) => self.placed(value, at, steps + 1),
                Some(Source::Param(callee, index)) => self.arguments(callee, index, |span, call| self.placed(span, call, steps + 1)),
                _ => vec![],
            };
        }
        // A function or a closure of the file that makes the placed document.
        let Some(callee) = self.all.iter().filter(|c| c.name == name).max_by_key(|c| (c.span.0 < from, c.span.0)) else { return vec![] };
        let Some((Some(key), _)) = self.key_field(callee.body) else { return vec![] };
        let index = self.all.iter().position(|c| c.span == callee.span);
        let key = unborrowed(m, without_conversions(m, key));
        match std::str::from_utf8(&m[key.0..key.1]).ok().and_then(|name| source(m, &self.all, name, key.0)) {
            Some(Source::Param(owner, param)) if Some(owner) == index => {
                arguments(m, from).get(param).map_or(vec![], |&given| self.keys(given, at, steps + 1))
            }
            _ => self.keys(key, at, steps + 1),
        }
    }

    /// The value of `key` in the `PlacedDocument { … }` that the expression holds, or the `..base` of
    /// one without it.
    fn key_field(&self, (from, to): Span) -> Option<(Option<Span>, Option<Span>)> {
        let m = &self.file.m;
        let (open, close) = words(m, b"PlacedDocument", from, to).into_iter().find_map(|at| {
            let open = skip_ws(m, at + "PlacedDocument".len());
            // Not the return type of a closure or a function.
            let returned = m[..at].trim_ascii_end().ends_with(b"->");
            (m.get(open) == Some(&b'{') && !returned).then(|| matching(m, open).map(|close| (open, close))).flatten()
        })?;
        let (mut key, mut base) = (None, None);
        for (a, b) in split_args(m, open + 1, close) {
            let start = skip_ws(m, a);
            let field = &m[start..b];
            if let Some(rest) = field.strip_prefix(b"key") {
                let after = skip_ws(m, start + "key".len());
                if rest.trim_ascii().is_empty() {
                    key = Some((start, b));
                } else if m[after] == b':' {
                    key = Some((after + 1, b));
                }
            } else if field.starts_with(b"..") {
                base = Some((start + 2, b));
            }
        }
        Some((key, base))
    }

    /// The literals that the expression of a key can be.
    fn keys(&self, span: Span, at: usize, steps: usize) -> Vec<Key> {
        let m = &self.file.m;
        let (from, to) = unborrowed(m, without_conversions(m, span));
        if steps > STEPS || from >= to {
            return vec![];
        }
        if m[from] == b'"' && m[from + 1..to].iter().position(|&c| c == b'"') == Some(to - from - 2) {
            let text = literals_in(self.file.src, m, from, to).first().map(|text| String::from_utf8_lossy(text).into_owned());
            let mut through = vec![];
            let tests = self.tests(at, &BTreeSet::new(), &mut through, 0);
            return text.map(|text| Key { text, at: from, tests, through }).into_iter().collect();
        }
        let Some(name) = std::str::from_utf8(&m[from..to]).ok().filter(|name| name.bytes().all(is_ident)) else { return vec![] };
        match source(m, &self.all, name, from) {
            Some(Source::Let(value)) => self.keys(value, at, steps + 1),
            Some(Source::Param(callee, index)) => self.arguments(callee, index, |span, call| self.keys(span, call, steps + 1)),
            None => {
                let constants = words(m, b"const", 0, m.len()).into_iter().filter_map(|c| {
                    let equals = let_pattern_end(m, c + "const".len());
                    let own = m[c + "const".len()..equals].trim_ascii_start().strip_prefix(name.as_bytes())?;
                    let end = equals + m[equals..].iter().position(|&c| c == b';')?;
                    let block = enclosing_open(m, c);
                    let seen = block.is_none_or(|open| open < from && from < block_close(m, c));
                    (own.trim_ascii_start().starts_with(b":") && seen).then_some((block, (equals + 1, end)))
                });
                // The one of the innermost block: each test can have a constant of this name.
                constants.max_by_key(|&(block, _)| block).map_or(vec![], |(_, value)| self.keys(value, at, steps + 1))
            }
        }
    }

    /// What `follow` finds in the argument that each call of `callee` gives its parameter `index`.
    fn arguments(&self, callee: usize, index: usize, follow: impl Fn(Span, usize) -> Vec<Key>) -> Vec<Key> {
        let callee = &self.all[callee];
        let given = calls_of(&self.file.m, callee).into_iter().filter_map(|(call, args)| Some((call, *args.get(index)?)));
        given
            .flat_map(|(call, span)| follow(span, call))
            .map(|mut key| {
                key.through.push(callee.span);
                key
            })
            .collect()
    }

    /// The tests that come to `at` with the locks `held`, and the functions they come through.
    fn tests(&self, at: usize, held: &BTreeSet<String>, through: &mut Vec<Span>, steps: usize) -> Tests {
        let file = self.file;
        if let Some(index) = file.tests.iter().position(|t| t.open < at && at < t.close) {
            let t = &file.tests[index];
            let alone = ignored(file, t) || isolated(file, t, at);
            return if alone { Tests::new() } else { Tests::from([(index, held | &guards(&file.exec, (t.open, at)))]) };
        }
        let Some(own) = holder(&self.all, at).map(|i| &self.all[i]).filter(|own| steps < STEPS && !through.contains(&own.span)) else {
            return Tests::new();
        };
        through.push(own.span);
        let held = held | &guards(&file.m, (own.body.0, at));
        let mut found = Tests::new();
        for (call, _) in calls_of(&file.m, own) {
            add(&mut found, self.tests(call, &held, through, steps + 1));
        }
        found
    }
}

/// Adds `more` to `tests`. A test that is in both holds the locks that it holds at each use.
fn add(tests: &mut Tests, more: Tests) {
    for (test, locks) in more {
        tests.entry(test).and_modify(|held| *held = &*held & &locks).or_insert(locks);
    }
}

/// The locks whose guards the code keeps: the name of the function that gives the guard
/// (`cache_lock()`), or of the mutex (`TURN.lock()`).
fn guards(m: &[u8], (from, to): Span) -> BTreeSet<String> {
    let kept = calls_at(m, from, to)
        .into_iter()
        .filter(|(call, name, _)| name.split('_').any(|part| matches!(part, "lock" | "serial")) && keeps(m, statement_start(m, from, *call)));
    kept.map(|(call, name, method)| {
        let mutex = m[from..call].trim_ascii_end().strip_suffix(b".").filter(|_| method).map(<[u8]>::trim_ascii_end);
        mutex.map_or(name, |path| {
            let start = path.iter().rposition(|&c| !is_ident(c)).map_or(0, |p| p + 1);
            String::from_utf8_lossy(&path[start..]).into_owned()
        })
    })
    .collect()
}

/// Whether the statement at `start` binds its value to a name, so that a guard lives on after it.
fn keeps(m: &[u8], start: usize) -> bool {
    let at = skip_ws(m, start);
    m[at..].starts_with(b"let ") && {
        let pattern = m[at + "let ".len()..].trim_ascii_start();
        !pattern.starts_with(b"_") || pattern.get(1).is_some_and(|&c| is_ident(c))
    }
}

/// The expression without the space around it and the `&` in front of it.
fn unborrowed(m: &[u8], (from, to): Span) -> Span {
    let mut from = skip_ws(m, from).min(to);
    while from < to && m[from] == b'&' {
        from = skip_ws(m, from + 1).min(to);
        if m[from..to].starts_with(b"mut ") {
            from += "mut ".len();
        }
    }
    (from, from + m[from..to].trim_ascii_end().len())
}

/// The expression without the calls at its end that keep its text.
fn without_conversions(m: &[u8], (from, to): Span) -> Span {
    let mut end = from + m[from..to].trim_ascii_end().len();
    while let Some(call) = SAME_TEXT.iter().find(|call| m[from..end].ends_with(call)) {
        end -= call.len();
        end = from + m[from..end].trim_ascii_end().len();
    }
    (from, end)
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use std::collections::BTreeSet;

    /// Two tests that share a function with a key of its own, and the function that caches the file.
    const SHARED: &str = "fn place_brush_file(doc: &mut Document, key: &str, source: Read) -> Node {\n    \
         let placed = PlacedDocument {\n        name: \"brush\".into(),\n        key: key.into(),\n        width: 100.0,\n    };\n    \
         let blob = ImageBlob::new(\"application/json\", vec![]);\n    prime(&placed, blob.bytes.clone(), source);\n    \
         doc.images.insert(key.into(), blob);\n    Node::new(placed)\n}\n\
         fn assert_placed_scatter_mask(repeated: bool) {\n    let mut doc = Document::new(100.0, 100.0);\n    \
         let art = place_brush_file(&mut doc, \"translated-scatter-mask\", art(repeated));\n    assert!(kept(&doc, &art));\n}\n\
         #[test]\nfn once() {\n    assert_placed_scatter_mask(false);\n}\n#[test]\nfn repeated() {\n    assert_placed_scatter_mask(true);\n}\n";

    fn hits(src: &str) -> Vec<super::Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "cache-key").collect()
    }

    /// How many hits two tests have, one with each of these bodies.
    fn pair(helpers: &str, a: &str, b: &str) -> usize {
        hits(&format!("{helpers}#[test]\nfn a() {{\n{a}\n}}\n#[test]\nfn b() {{\n{b}\n}}\n")).len()
    }

    #[test]
    fn two_tests_that_share_a_function_with_one_key_are_found_and_a_key_of_each_test_passes() {
        let found = hits(SHARED);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].note, "`once` and `repeated` put a placed file in the cache of the process under the key \"translated-scatter-mask\"");
        assert_eq!(found[0].line, 14);
        let own = SHARED
            .replace(
                "    let art = ",
                "    let key = if repeated { \"repeated-scatter-mask\" } else { \"translated-scatter-mask\" };\n    let art = ",
            )
            .replace("&mut doc, \"translated-scatter-mask\"", "&mut doc, key");
        assert_ne!(own, SHARED);
        assert!(hits(&own).is_empty());
    }

    #[test]
    fn every_way_to_give_the_key_is_followed() {
        let file = "fn file(key: &str) -> PlacedDocument {\n    PlacedDocument { key: key.to_owned(), width: 1.0 }\n}\n";
        let two = |body: &str| pair(file, body, &body.replace("prime(", "other();\nplaced_document::prime("));
        for body in [
            "let p = PlacedDocument { key: \"k\".into(), width: 1.0 };\nprime(&p, bytes, read);",
            "prime(&PlacedDocument { key: \"k\".to_string(), width: 1.0 }, bytes, read);",
            "let key = \"k\";\nlet p = PlacedDocument { width: 1.0, key: key.into() };\nprime(&p, bytes, read);",
            "let p = file(\"k\");\nprime(&p, bytes, read);",
            "let base = file(\"k\");\nlet p = PlacedDocument { width: 2.0, ..base.clone() };\nprime(&p, bytes, read);",
            "let page = |key: &str| {\nlet p = PlacedDocument { key: key.into(), width: 1.0 };\nprime(&p, bytes, read);\np\n};\npage(\"k\");",
            "let make = |key: &str| PlacedDocument { key: key.into(), width: 1.0 };\nlet p = make(\"k\");\nprime(&p, bytes, read);",
        ] {
            assert_eq!(two(body), 1, "{body}");
        }
        let constant = format!("const KEY: &str = \"k\";\n{file}");
        assert_eq!(pair(&constant, "prime(&file(KEY), bytes, read);", "let p = file(KEY);\nprime(&p, bytes, read);"), 1);
    }

    #[test]
    fn keys_of_one_test_and_keys_that_differ_pass() {
        let file = "fn file(key: &str) -> PlacedDocument {\n    PlacedDocument { key: key.to_owned(), width: 1.0 }\n}\n";
        let k = "prime(&file(\"k\"), bytes, read);";
        assert_eq!(pair(file, k, k), 1, "CONTROL: the same key");
        for other in [
            "prime(&file(\"other\"), bytes, read);",
            "let p = file(\"k\");\nassert_eq!(p.key, \"k\");",
            "let key = format!(\"k\");\nprime(&file(&key), bytes, read);",
            "let mut p = file(\"k\");\np.key = \"own\".into();\nprime(&p, bytes, read);",
            "for key in [\"k\"] {\nprime(&file(key), bytes, read);\n}",
            "let key = \"k\";\n[\"b1\"].iter().for_each(|key| prime(&file(key), bytes, read));\nassert_eq!(key.len(), 1);",
            "if !in_own_process(\"tests::b\") {\nreturn;\n}\nprime(&file(\"k\"), bytes, read);",
        ] {
            assert_eq!(pair(file, k, other), 0, "{other}");
        }
        let turn = format!("let _turn = TURN.lock().unwrap();\n{k}");
        let path = format!("let _turn = crate::tests::TURN.lock().unwrap();\n{k}");
        let guard = format!("let _turn = cache_lock();\n{k}");
        assert_eq!([pair(file, &turn, &path), pair(file, &guard, &guard)], [0, 0], "one lock");
        assert_eq!([pair(file, k, &turn), pair(file, &turn, &guard)], [1, 1], "a lock of one test alone, and two locks");
        let own = |key: &str| format!("const KEY: &str = \"{key}\";\nprime(&file(KEY), bytes, read);");
        assert_eq!([pair(file, &own("a"), &own("b")), pair(file, &own("a"), &own("a"))], [0, 1], "a constant of each test");
        for other in
            ["let _steady = fonts_steady();", "let text = serialize(&doc);", "let read = block_on(load());", "let _ = cache_lock();", "cache_lock();"]
        {
            assert_eq!(pair(file, k, &format!("{other}\n{k}")), 1, "holds no other test back: {other}");
        }
        // A test that caches a new version of its own file.
        assert_eq!(pair(file, &format!("{k}\n{k}"), "other();"), 0);
    }

    #[test]
    fn a_change_of_either_test_or_of_the_function_between_them_counts() {
        let hit = hits(SHARED).remove(0);
        for (line, changed) in [(8, true), (14, true), (18, true), (22, true), (30, false)] {
            assert_eq!(touches(&hit, Some(&BTreeSet::from([line]))), changed, "line {line}");
        }
    }

    #[test]
    fn a_hit_fails_the_check_and_an_allow_with_a_reason_exempts_it() {
        assert!(finish(&hits(SHARED), 0, 1, "main").is_err());
        let line = "    let art = place";
        let allowed = SHARED.replace(line, &format!("    // test-lint: allow cache-key both tests cache one shared read\n{line}"));
        assert!(hits(&allowed).is_empty());
    }
}
