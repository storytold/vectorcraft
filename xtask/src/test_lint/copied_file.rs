//! The `copied-file` rule: a function that gets bytes as a `&[u8]` and copies all of them to share them.
//!
//! `fn offer(app: &mut App, bytes: &[u8]) { app.file = Arc::new(bytes.to_vec()); }` keeps a second copy
//! of the file while the caller still holds the first one, so a file of 500 MB takes 1 GB. A function
//! that gets an `&Arc<Vec<u8>>` shares the file of its caller with `Arc::clone`.
//!
//! In code that ships, the rule reports an `Arc::new` or a `DialogFile::new` whose only argument is a copy
//! of all the bytes, and an `.into()` of such a copy, which gives it to a type that shares it, such as the
//! data of a PDF image. The copy is `bytes.to_vec()`, `bytes.to_owned()` or `Vec::from(bytes)`, and `bytes`
//! is one of:
//! - a `&[u8]` parameter;
//! - a field with the name `bytes`, such as `blob.bytes` of an image, whose `Arc` can be shared;
//! - a local that borrows such a field: `let bytes = blob.bytes.as_slice();`.
//!
//! It does not report a part of the bytes (`bytes[..n].to_vec()`), another local, a parameter of another
//! type, or a `mut` name, which can hold only the rest of the bytes after a read. A copy that a `let` names
//! before it is shared is not found, and neither is `bytes.into()`, whose type can be another one, or
//! `Arc::from(bytes)`, which makes an `Arc<[u8]>`.

use super::flow::{Callable, Source, Span, arguments, binding, callables, receiver};
use super::loops::shipped;
use super::{File, Hit, Rule, blank, calls_at, contains, enclosing_open, matching, name_byte, norm, skip_ws, stringify_args, words};

/// The types whose `new` keeps the bytes it gets.
const KEEPERS: &[&str] = &["Arc", "DialogFile"];

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    let has = |text: &[u8]| contains(&file.m, text);
    let has_copy = has(b"to_vec") || has(b"to_owned") || (has(b"Vec") && has(b"from"));
    let has_bytes = has(b"u8") || has(b"bytes");
    if !has_copy || !has_bytes {
        return vec![];
    }
    let Some(mut m) = shipped(file, module_cfgs) else { return vec![] };
    // `r#bytes` is the same name as `bytes`. Spaces in place of the `r#` keep every offset.
    for at in words(&m, b"r", 0, m.len()) {
        if m[at + 1..].starts_with(b"#") && m.get(at + 2).is_some_and(|&c| name_byte(c)) {
            blank(&mut m, at, at + 2);
        }
    }
    let texts = stringify_args(&m, 0, m.len());
    let runs = |at: usize| !texts.iter().any(|&(open, close)| open < at && at < close);
    let copies: Vec<_> = calls_at(&m, 0, m.len())
        .into_iter()
        .filter(|(at, ..)| runs(*at))
        .filter_map(|(at, name, method)| {
            let (keeper, value) = match name.as_str() {
                "new" if !method => {
                    let [value] = arguments(&m, at)[..] else { return None };
                    (format!("{}::new", keeper(&m, at)?), value)
                }
                "into" if method => (".into()".to_owned(), receiver(&m, at)),
                _ => return None,
            };
            Some((at, keeper, copied(&m, value)?))
        })
        .collect();
    if copies.is_empty() {
        return vec![];
    }
    let all = callables(&m);
    copies
        .into_iter()
        .filter_map(|(at, keeper, copy)| {
            let note = format!("`{keeper}` gets a copy of all of {}", held(&m, &all, &copy)?);
            // The copy can be on a line below the `new` or above the `into`, and an allow comment can be
            // above either.
            let (first, line) = (at.min(copy.at), at.max(copy.at));
            let last = file.lines.of(at.max(copy.end));
            Some(Hit { first: file.lines.of(first), last, column: file.lines.column(line), ..file.hit(line, Rule::CopiedFile, "", note) })
        })
        .collect()
}

/// The bytes that are copied, and who holds them as well. `None` for a value that this rule does not know
/// to be all the bytes of something that stays.
fn held(m: &[u8], all: &[Callable], copy: &WholeCopy) -> Option<String> {
    let name = copy.place.as_str();
    if is_bytes_field(name) {
        return (!copy.needs_slice).then(|| format!("`{name}`, which stays in memory as well"));
    }
    let (bound, source) = binding(m, all, name, copy.at)?;
    match source? {
        Source::Param(of, _) => takes_bytes(m, name, &all[of]).then(|| format!("`{name}`, which the caller still holds")),
        Source::Let((from, to)) => {
            let value = norm(&m[from..to]);
            let borrowed = value.trim_start_matches('&');
            let place = whole(borrowed);
            let pattern = m[bound..from].strip_prefix(b"let")?.trim_ascii_start();
            let is_slice = match &borrowed[place.len()..] {
                ".as_slice()" => value == borrowed,
                "[..]" => value.strip_prefix('&') == Some(borrowed),
                _ => false,
            };
            let typed_slice = norm(pattern)
                .split_once(":&")
                .and_then(|(_, ty)| ty.strip_suffix("[u8]="))
                .is_some_and(|lifetime| lifetime.is_empty() || lifetime.strip_prefix('\'').is_some_and(is_name));
            // Without a borrow, the `let` can take the bytes out of the field.
            let borrows = if copy.needs_slice { is_slice || typed_slice } else { place != value };
            let views = is_bytes_field(place) && borrows && !pattern.starts_with(b"mut ");
            views.then(|| format!("`{name}`, which borrows `{place}`"))
        }
    }
}

/// Whether the place is a field with the name `bytes`: `blob.bytes`, `doc.images[&key].bytes`. The field
/// of what a call returns is not one.
fn is_bytes_field(place: &str) -> bool {
    let mut depth = 0i32;
    let is_place = place.bytes().all(|c| {
        depth += i32::from(c == b'[') - i32::from(c == b']');
        depth > 0 || matches!(c, b']' | b'.') || name_byte(c)
    });
    is_place && !place.starts_with('.') && place.ends_with(".bytes")
}

/// Whether the text is one name, which can have letters outside ASCII.
fn is_name(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(name_byte)
}

/// The place whose bytes the value borrows whole: `blob.bytes` in `blob.bytes.as_slice()` and `blob.bytes[..]`.
fn whole(value: &str) -> &str {
    [".as_slice()", "[..]"].iter().find_map(|all| value.strip_suffix(all)).unwrap_or(value)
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
    let name = head.iter().rev().take_while(|&&c| name_byte(c)).count();
    KEEPERS.iter().copied().find(|keeper| keeper.as_bytes() == &head[head.len() - name..])
}

/// A copy of the whole value of a name or a field.
struct WholeCopy {
    /// The name or the field.
    place: String,
    /// Where the expression starts.
    at: usize,
    /// Its last character.
    end: usize,
    /// Whether it copies only when the place is a slice: a `to_owned` of an `Arc` shares the bytes, and a
    /// `Vec::from` of a `Vec` moves them.
    needs_slice: bool,
}

/// The copy that the expression is.
fn copied(m: &[u8], (from, to): Span) -> Option<WholeCopy> {
    let value = norm(&m[from..to]);
    let method = [".to_vec()", ".to_owned()"].iter().find_map(|copy| value.strip_suffix(copy));
    // A call over several lines has a comma after its argument.
    let argument = || Some(value.strip_prefix("Vec::from(")?.strip_suffix(')')?.trim_end_matches(',').trim_start_matches('&'));
    let bytes = method.or_else(argument)?;
    let place = whole(bytes);
    let needs_slice = !value.ends_with(".to_vec()") && place == bytes;
    let end = from + m[from..to].trim_ascii_end().len() - 1;
    (is_name(place) || is_bytes_field(place)).then(|| WholeCopy { place: place.to_owned(), at: skip_ws(m, from), end, needs_slice })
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
    // The name with a type after it. A lifetime and a module in the type of another parameter
    // (`bytes::Header`) can have the same name.
    let typed = |at: &usize| {
        let colon = skip_ws(m, at + name.len());
        m[..*at].last() != Some(&b'\'') && m.get(colon) == Some(&b':') && m.get(colon + 1) != Some(&b':')
    };
    let param = words(m, name.as_bytes(), from, to).into_iter().find(|at| typed(at) && own(*at));
    param.is_some_and(|at| {
        let advances = m[from..at].trim_ascii_end().ends_with(b"mut");
        let borrow = skip_ws(m, skip_ws(m, at + name.len()) + 1);
        if advances || m.get(borrow) != Some(&b'&') {
            return false;
        }
        let mut open = skip_ws(m, borrow + 1);
        if m.get(open) == Some(&b'\'') {
            let lifetime = m[open + 1..].iter().take_while(|&&c| name_byte(c)).count();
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
            "fn open<'é>(app: &mut App<'é>, bytes: &'é [u8]) {\n    app.file = Arc::new(bytes.to_vec());\n}\n",
            "fn read(_: bytes::Header, r#bytes: &[u8]) -> Arc<Vec<u8>> {\n    Arc::new(r#bytes.to_vec())\n}\n",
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
    fn a_copy_that_into_shares_is_reported() {
        let note = "`.into()` gets a copy of all of `native`, which the caller still holds";
        for copy in ["native.to_vec()", "native.to_owned()", "native[..].to_vec()", "Vec::from(native)"] {
            let src = format!("fn file(native: &[u8]) -> EmbeddedFile {{\n    EmbeddedFile {{ data: {copy}.into() }}\n}}\n");
            let found = hits_in("crates/x/src/open.rs", &src);
            assert_eq!(found.iter().map(|h| (h.line, h.note.as_str())).collect::<Vec<_>>(), [(2, note)], "{src}");
        }
        let compact = "fn file(native: &[u8]) -> EmbeddedFile {\n    EmbeddedFile { data:native.to_vec().into() }\n}\n";
        assert_eq!(lines(compact), [2]);
        for name in ["r#type", "größe"] {
            assert_eq!(lines(&format!("fn file({name}: &[u8]) -> Data {{\n    {name}.to_vec().into()\n}}\n")), [2], "{name}");
        }
        // Each line of the chain is a line of the copy, and a reason can be above its start.
        let chain = "fn file(native: &[u8]) -> Data {\n    native\n        .to_vec()\n        .into()\n}\n";
        let found = hits_in("crates/x/src/open.rs", chain);
        assert_eq!(found.len(), 1);
        for (line, touched) in [(1, false), (2, true), (3, true), (4, true), (5, false)] {
            assert_eq!(touches(&found[0], Some(&[line].into())), touched, "line {line}");
        }
        let allowed = chain.replace("    native\n", "    // test-lint: allow copied-file a header has 16 bytes\n    native\n");
        assert_ne!(chain, allowed);
        assert_eq!(lines(&allowed), [0; 0]);
    }

    #[test]
    fn a_copy_of_the_bytes_field_of_another_value_is_reported() {
        for (body, line) in [
            ("let bytes = blob.bytes.as_slice();\n    if whole { Image::from_jpeg(bytes.to_vec().into()) } else { decode(bytes) }", 3),
            ("let bytes: &[u8] = &blob.bytes;\n    keep(Arc::new(bytes.to_vec()))", 3),
            ("let bytes: &[u8] = &blob.bytes;\n    keep(bytes.to_owned().into())", 3),
            ("let bytes: &'a [u8] = &blob.bytes;\n    keep(bytes.to_owned().into())", 3),
            ("let bytes = &blob.bytes[..];\n    keep(bytes.to_owned().into())", 3),
            ("let bytes = &blob.bytes.as_slice();\n    keep(Arc::new(bytes.to_vec()))", 3),
            ("keep(blob.bytes.to_vec().into())", 2),
            ("keep(Arc::new(Vec::from(blob.bytes.as_slice())))", 2),
            ("keep(Arc::new(Vec::from(&blob.bytes[..])))", 2),
            ("keep(blob.bytes.as_slice().to_owned().into())", 2),
        ] {
            let src = format!("fn embed(blob: &ImageBlob, whole: bool) -> Image {{\n    {body}\n}}\n");
            let found = hits_in("crates/x/src/open.rs", &src);
            assert_eq!(found.iter().map(|h| h.line).collect::<Vec<_>>(), [line], "{src}");
            let what = if line == 3 { "`bytes`, which borrows `blob.bytes`" } else { "`blob.bytes`, which stays in memory as well" };
            assert!(found[0].note.ends_with(&format!("a copy of all of {what}")), "{}", found[0].note);
        }
        // The local that borrows the field has a raw name or one with letters outside ASCII.
        for name in ["r#type", "größe"] {
            for pattern in [name.to_owned(), format!("{name}: &'é [u8]")] {
                let src =
                    format!("fn embed(blob: &ImageBlob) -> Data {{\n    let {pattern} = blob.bytes.as_slice();\n    {name}.to_vec().into()\n}}\n");
                assert_eq!(lines(&src), [3], "{src}");
            }
        }
        // A change to the line of the `to_vec` changes the copy.
        let chain = "fn embed(blob: &ImageBlob) {\n    keep(Arc::new(\n        blob.bytes\n            .to_vec(),\n    ))\n}\n";
        let found = hits_in("crates/x/src/open.rs", chain);
        assert_eq!(found.iter().map(|h| (h.first, h.line, h.last)).collect::<Vec<_>>(), [(2, 3, 4)]);
        let entry = "fn embed(d: &Document, of: &Item) -> Data {\n    d.images[&of.key()].bytes.to_vec().into()\n}\n";
        assert_eq!(lines(entry), [2]);
        for body in [
            // The document's `Arc` is shared.
            "keep(blob.bytes.clone().into())",
            "keep(blob.bytes.to_owned().into())",
            "let bytes = &blob.bytes;\n    keep(bytes.to_owned().into())",
            "let bytes = &blob.bytes.as_slice();\n    keep(Arc::new(bytes.to_owned()))",
            "let bytes = &&blob.bytes[..];\n    keep(Arc::new(bytes.to_owned()))",
            // Not shared, a part of the bytes, and a field with another name.
            "keep(blob.bytes.to_vec())",
            "keep(blob.bytes[4..].to_vec().into())",
            "let bytes = &blob.bytes[4..];\n    keep(bytes.to_vec().into())",
            "keep(blob.mime.to_owned().into())",
            // A `mut` slice can have been read from, and the `let` can take the bytes.
            "let mut bytes = blob.bytes.as_slice();\n    read(&mut bytes);\n    keep(bytes.to_vec().into())",
            "let bytes = blob.bytes;\n    keep(bytes.to_vec().into())",
            "keep(Arc::new(Vec::from(blob.bytes)))",
            // The field of what a call returns, which can go away after the copy.
            "keep(decoded(blob).bytes.to_vec().into())",
            "keep({ make_blob() }.bytes.to_vec().into())",
            "stringify!(blob.bytes.to_vec().into())",
        ] {
            // The first line has a copy that nothing shares, so the rule reads each of these.
            let src = format!("fn embed(blob: &ImageBlob, icc: &[u8]) -> Image {{\n    let icc = icc.to_vec();\n    {body}\n}}\n");
            assert_eq!(lines(&src), [0; 0], "{src}");
        }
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
            "fn read(bytes: &[u8]) {\n    keep(ÉArc::new(bytes.to_vec()));\n}\n",
            // The parameter of `new` can have another type.
            "fn read(bytes: &[u8]) -> Arc<Header> {\n    Arc::new(bytes.into())\n}\n",
            "fn read(bytes: &[u8]) -> Arc<[u8]> {\n    Arc::from(bytes)\n}\n",
            // Text, a list of something else, a part of the file and the profile of a closure.
            "fn row(label: &str) -> Label {\n    label.to_owned().into()\n}\n",
            "fn styles(chars: &[StyleDef], kind: u8) -> Shared<Vec<StyleDef>> {\n    chars.to_vec().into()\n}\n",
            "fn read(bytes: &[u8]) -> Data {\n    bytes[8..].to_vec().into()\n}\n",
            "fn read(bytes: &[u8], icc: Option<&[u8]>) {\n    keep(icc.map(|bytes| bytes.to_vec().into()));\n}\n",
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
