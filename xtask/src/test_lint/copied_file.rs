//! The `copied-file` rule: a function that gets bytes as a `&[u8]` and copies all of them to share them.
//!
//! `fn offer(app: &mut App, bytes: &[u8]) { app.file = Arc::new(bytes.to_vec()); }` keeps a second copy
//! of the file while the caller still holds the first one, so a file of 500 MB takes 1 GB. A function
//! that gets an `&Arc<Vec<u8>>` shares the file of its caller with `Arc::clone`.
//!
//! In code that ships, the rule reports an `Arc::new` or a `DialogFile::new` whose only argument copies a
//! whole `&[u8]` parameter: `bytes.to_vec()`, `bytes.to_owned()` or `Vec::from(bytes)`. It does not report
//! a part of the parameter (`bytes[..n].to_vec()`), a local, a parameter of another type, or a `mut`
//! one, which can hold only the rest of the bytes after a read. A copy that a `let` names before it is
//! shared is not found, and neither is `bytes.into()`, whose type can be another one, or
//! `Arc::from(bytes)`, which makes an `Arc<[u8]>`.

use super::flow::{Callable, Source, arguments, callables, source};
use super::loops::shipped;
use super::{File, Hit, Rule, blank, calls_at, contains, enclosing_open, is_ident, matching, norm, skip_ws, stringify_args, words};

/// The types whose `new` keeps the bytes it gets.
const KEEPERS: &[&str] = &["Arc", "DialogFile"];

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !KEEPERS.iter().any(|keeper| contains(&file.m, keeper.as_bytes())) || !contains(&file.m, b"u8") {
        return vec![];
    }
    let Some(mut m) = shipped(file, module_cfgs) else { return vec![] };
    // `r#bytes` is the same name as `bytes`. Spaces in place of the `r#` keep every offset.
    for at in words(&m, b"r", 0, m.len()) {
        if m[at + 1..].starts_with(b"#") && m.get(at + 2).is_some_and(|&c| is_ident(c) || c >= 0x80) {
            blank(&mut m, at, at + 2);
        }
    }
    let texts = stringify_args(&m, 0, m.len());
    let runs = |at: usize| !texts.iter().any(|&(open, close)| open < at && at < close);
    let copies: Vec<_> = calls_at(&m, 0, m.len())
        .into_iter()
        .filter(|(at, name, method)| !method && name == "new" && runs(*at))
        .filter_map(|(at, ..)| Some((at, keeper(&m, at)?, copied(&m, at)?)))
        .collect();
    if copies.is_empty() {
        return vec![];
    }
    let all = callables(&m);
    let is_bytes = |name: &str, at: usize| match source(&m, &all, name, at) {
        Some(Source::Param(of, _)) => takes_bytes(&m, name, &all[of]),
        _ => false,
    };
    copies
        .into_iter()
        .filter(|(_, _, (name, copy))| is_bytes(name, *copy))
        .map(|(at, keeper, (name, copy))| {
            let note = format!("`{keeper}::new` gets a copy of all of `{name}`, which the caller still holds");
            // The copy can be on a line below the `new`, and an allow comment can be above either.
            Hit { first: file.lines.of(at), column: file.lines.column(copy), ..file.hit(copy, Rule::CopiedFile, "", note) }
        })
        .collect()
}

/// The type of [`KEEPERS`] whose `new` is at `at`: `Arc` in `std::sync::Arc::new(…)` and in
/// `Arc::<Vec<u8>>::new(…)`.
fn keeper(m: &[u8], at: usize) -> Option<&'static str> {
    let mut head = m[..at].trim_ascii_end().strip_suffix(b"::")?.trim_ascii_end();
    if head.ends_with(b">") {
        let mut depth = 0i32;
        let open = head.iter().rposition(|&c| {
            depth += i32::from(c == b'>') - i32::from(c == b'<');
            depth == 0
        })?;
        head = head[..open].trim_ascii_end().strip_suffix(b"::")?.trim_ascii_end();
    }
    let name = head.iter().rev().take_while(|&&c| is_ident(c)).count();
    KEEPERS.iter().copied().find(|keeper| keeper.as_bytes() == &head[head.len() - name..])
}

/// The name whose whole value the only argument of the call at `at` copies, and where the argument starts.
fn copied(m: &[u8], at: usize) -> Option<(String, usize)> {
    let [(from, to)] = arguments(m, at)[..] else { return None };
    let value = norm(&m[from..to]);
    let method = [".to_vec()", ".to_owned()"].iter().find_map(|copy| value.strip_suffix(copy));
    // A call over several lines has a comma after its argument.
    let name = method.or_else(|| Some(value.strip_prefix("Vec::from(")?.strip_suffix(')')?.trim_end_matches(',')))?;
    // A name can have letters outside ASCII.
    (!name.is_empty() && name.bytes().all(|c| is_ident(c) || c >= 0x80)).then(|| (name.to_owned(), skip_ws(m, from)))
}

/// Whether the parameter `name` of the function or named closure `of` is a `&[u8]` bound without `mut`.
fn takes_bytes(m: &[u8], name: &str, of: &Callable) -> bool {
    let (from, to) = (of.span.0, of.body.0);
    let around = enclosing_open(m, from);
    // The bracket around the parameters: the `(` of a function, or the one that a closure is in.
    // `read` in `fn keep(read: fn(bytes: &[u8]))` has a parameter list of its own.
    let own = |at: usize| {
        let open = enclosing_open(m, at);
        if of.scope.is_some() { open == around } else { open.is_some_and(|open| enclosing_open(m, open) == around) }
    };
    let param = words(m, name.as_bytes(), from, to).into_iter().find(|&at| m[..at].last() != Some(&b'\'') && own(at));
    param.is_some_and(|at| {
        let advances = m[from..at].trim_ascii_end().ends_with(b"mut");
        let colon = skip_ws(m, at + name.len());
        let borrow = skip_ws(m, colon + 1);
        if advances || m.get(colon) != Some(&b':') || m.get(borrow) != Some(&b'&') {
            return false;
        }
        let mut open = skip_ws(m, borrow + 1);
        if m.get(open) == Some(&b'\'') {
            let lifetime = m[open + 1..].iter().take_while(|&&c| is_ident(c)).count();
            open = skip_ws(m, open + 1 + lifetime);
        }
        m.get(open) == Some(&b'[') && matching(m, open).is_some_and(|close| norm(&m[open..=close]) == "[u8]")
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "copied-file").collect()
    }

    fn lines(src: &str) -> Vec<usize> {
        hits_in("crates/x/src/open.rs", src).iter().map(|h| h.line).collect()
    }

    const PLAIN: &str = "fn offer(app: &mut App, bytes: &[u8]) {\n    app.file = Arc::new(bytes.to_vec());\n}\n";

    #[test]
    fn a_parameter_copied_whole_to_be_shared_is_reported() {
        for src in [
            PLAIN,
            "fn open<'a>(name: &str, file: &'a [u8]) -> Kept {\n    Kept { file: std::sync::Arc::new(file.to_owned()) }\n}\n",
            "fn open<'bytes>(tag: &'bytes str, bytes: &'bytes [u8]) {\n    Arc::new(bytes.to_vec());\n}\n",
            "fn ask(\n    bytes: &[u8]) {\n    show(DialogFile::new(bytes.to_vec()));\n}\n",
            "impl Page {\n    fn read(&self, bytes: &[u8]) {\n        self.keep(Arc::new(Vec::from(bytes)));\n    }\n}\n",
            "fn read<R: Into<Kept>>(\n    bytes: &[u8]) {\n    keep(Arc::new(Vec::from(\n        bytes,\n    )));\n}\n",
            "fn read(app: &mut App) {\n    let keep = |bytes: &[u8]| app.file = Arc::new(bytes.to_vec());\n    keep(&app.icon);\n}\n",
            "fn read(bytes: &[u8]) -> Arc<Vec<u8>> {\n\n    Arc::<Vec<u8>>::new(bytes.to_vec())\n}\n",
            "fn read(bytes: &[u8]) -> Arc<Vec<u8>> {\n    Arc::new(\n        bytes.to_vec(),\n    )\n}\n",
            "fn read(r#type: &[u8]) -> Arc<Vec<u8>> {\n    Arc::new(r#type.to_vec())\n}\n",
            "fn read(r#bytes: &[u8]) -> Arc<Vec<u8>> {\n    Arc::new(bytes.to_vec())\n}\n",
            "fn read(größe: &[u8]) -> Arc<Vec<u8>> {\n    Arc::new(Vec::from(größe))\n}\n",
        ] {
            let found = lines(src);
            let copy = src.lines().position(|l| [".to_vec()", ".to_owned()", "Vec::from("].iter().any(|copy| l.contains(copy))).unwrap() + 1;
            assert_eq!(found, [copy], "{src}");
        }
        // The copy is the value of a `let` with the name of the parameter, inside a closure.
        let hidden = "fn place(kept: Option<Arc<Vec<u8>>>, bytes: &[u8]) {\n    let bytes = kept.unwrap_or_else(|| Arc::new(bytes.to_vec()));\n    use_it(bytes);\n}\n";
        assert_eq!(lines(hidden), [2]);
    }

    #[test]
    fn bytes_that_the_caller_does_not_hold_whole_are_not_reported() {
        for src in [
            // The caller shares its file, or gives it away.
            "fn offer(app: &mut App, bytes: &Arc<Vec<u8>>) {\n    app.file = Arc::clone(bytes);\n}\n",
            "fn offer(app: &mut App, bytes: Vec<u8>) {\n    app.file = Arc::new(bytes);\n}\n",
            "fn offer(app: &mut App, file: FileBytes<'_>, kind: u8) {\n   app.file = Arc::new(file.to_vec());\n}\n",
            // A part of the file, and a list of something else.
            "fn read(bytes: &[u8]) {\n    keep(Arc::new(bytes[8..].to_vec()));\n}\n",
            "fn read(rows: &[u16], kind: u8) {\n    keep(Arc::new(rows.to_vec()));\n}\n",
            "fn keep(bytes: &str, read: fn(bytes: &[u8])) {\n    keep(Arc::new(bytes.to_owned()));\n}\n",
            "fn make(bytes: &str) -> fn(bytes: &[u8]) {\n    keep(Arc::new(bytes.to_owned()));\n}\n",
            // Another value of the name.
            "fn read(bytes: &[u8]) {\n    let bytes = unpacked(bytes);\n    keep(Arc::new(bytes.to_vec()));\n}\n",
            "fn read(mut bytes: &[u8]) {\n    bytes = &bytes[4..];\n    keep(Arc::new(bytes.to_vec()));\n}\n",
            "fn read(mut \n    bytes: &[u8]) {\n    bytes.read_exact(&mut [0; 4]).unwrap();\n    keep(Arc::new(bytes.to_vec()));\n}\n",
            "fn read(bytes: &[u8], icc: Option<&[u8]>) {\n    keep(icc.map(|bytes| Arc::new(bytes.to_vec())));\n}\n",
            "fn read(bytes: &[u8]) {\n    if let Some(bytes) = icon(bytes) {\n        keep(Arc::new(bytes.to_vec()));\n    }\n}\n",
            "impl Bytes<'_> {\n    fn shared(self, bytes: &[u8]) -> Arc<Vec<u8>> {\n        match self {\n            Self::Borrowed(bytes) => Arc::new(bytes.to_vec()),\n        }\n    }\n}\n",
            "fn read(r#type: &[u8]) {\n    let r#type = unpacked(r#type);\n    keep(Arc::new(r#type.to_vec()));\n}\n",
            "fn read(r#bytes: &[u8]) -> Arc<Vec<u8>> {\n    let bytes = &r#bytes[4..];\n    Arc::new(r#bytes.to_vec())\n}\n",
            // The text of a call, which copies nothing.
            "fn describe(bytes: &[u8]) -> &'static str {\n    stringify!(Arc::new(bytes.to_vec()))\n}\n",
            // Not shared, and more than the bytes.
            "fn read(bytes: &[u8]) {\n    keep(Box::new(bytes.to_vec()));\n}\n",
            "fn read(bytes: &[u8]) {\n    keep(Arc::new(parsed(bytes)));\n}\n",
            // The parameter of `new` can have another type.
            "fn read(bytes: &[u8]) -> Arc<Header> {\n    Arc::new(bytes.into())\n}\n",
            "fn read(bytes: &[u8]) -> Arc<[u8]> {\n    Arc::from(bytes)\n}\n",
        ] {
            assert_eq!(lines(src), [0; 0], "{src}");
        }
    }

    #[test]
    fn only_code_that_ships_is_read() {
        assert_eq!(hits_in("apps/x/src/main.rs", PLAIN).len(), 1);
        for path in ["xtask/src/main.rs", "crates/x/src/tests.rs", "crates/x/examples/bench.rs"] {
            assert!(hits_in(path, PLAIN).is_empty(), "{path}");
        }
        assert_eq!(lines(&format!("#[cfg(test)]\nmod tests {{\n{PLAIN}}}\n")), [0; 0]);
        let path = "crates/x/src/support.rs";
        for (pred, hits) in [("test", 0), ("unix", 1)] {
            let ctx = Ctx { module_cfgs: [(path.to_owned(), vec![pred.to_owned()])].into(), ..Ctx::default() };
            let found = lint_file(path, PLAIN, &ctx).into_iter().filter(|h| h.rule.id() == "copied-file").count();
            assert_eq!(found, hits, "{pred}");
        }
    }

    #[test]
    fn the_hit_names_the_parameter_and_takes_a_reason() {
        let found = hits_in("crates/x/src/open.rs", PLAIN);
        let shown: Vec<_> = found.iter().map(|h| (h.line, h.note.as_str())).collect();
        assert_eq!(shown, [(2, "`Arc::new` gets a copy of all of `bytes`, which the caller still holds")]);
        assert!(touches(&found[0], Some(&[2].into())));
        assert!(!touches(&found[0], Some(&[1].into())), "a change to the head of the function");
        // The copy is on the line below the `new`: a change to either counts, and a reason can be above either.
        let split = "fn offer(app: &mut App, bytes: &[u8]) {\n    app.file = Arc::new(\n        bytes.to_vec(),\n    );\n}\n";
        let below = hits_in("crates/x/src/open.rs", split);
        assert!([2, 3].into_iter().all(|line| touches(&below[0], Some(&[line].into()))));
        for line in ["    app.file", "        bytes"] {
            let allowed = split.replace(line, &format!("    // test-lint: allow copied-file a preview is small\n{line}"));
            assert_ne!(split, allowed);
            assert_eq!(lines(&allowed), [0; 0], "{allowed}");
        }
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("copied-file") && failed.contains("Arc::clone"), "{failed}");
        let allowed = PLAIN.replace("    app.file", "    // test-lint: allow copied-file a preview has at most 64 KB\n    app.file");
        assert_ne!(PLAIN, allowed);
        assert_eq!(lines(&allowed), [0; 0]);
    }
}
