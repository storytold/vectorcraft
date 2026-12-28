//! Files that are read whole although the shared source can hand their reader the parts it needs.
//!
//! Every file format names its reader in the `reader` field of its row in [`FORMATS`]. A new format
//! takes the shared source, `Reader::Source` or, for a raster image, `Reader::Image`. It takes
//! `Reader::Excerpt` when its decoder only reads a buffer and a read can need less than the whole file.
//! `Reader::WholeFile` is for the formats of [`WHOLE`], which were there before the source was. The list
//! only gets shorter: [`check`] fails for a format that is not
//! on it, and for one on it that no longer reads its file whole. It also fails for a row that takes its
//! reader from another one (`Format { id: "…", ..TEXT_FILE }`).
//!
//! The code that opens and places files takes them from the source too. [`READS`] counts the calls of
//! `fs::read` and `read_to_end` that this code has, and [`check`] fails when a file has another number of
//! them. Test code is left out.
//!
//! The rule reads the names in the code. It does not follow `use std::fs::read;`, or a helper elsewhere
//! that reads a file.

use std::path::Path;

use super::thread_spawn::ends_with_word;
use super::{File, MAX_FILE, cfg_requires_test, cfgs_at, in_regions, is_scanned, matching, read_small, skip_turbofish, skip_ws, words};

/// What a problem asks for.
const ADVICE: &str = "read this format through the shared source";

/// This file: the lists below are of the repository that has it.
const LISTS: &str = "xtask/src/test_lint/whole_file.rs";

/// The file with the rows of the formats.
const FORMATS: &str = "crates/engine/src/cmd/fileio/formats.rs";

/// The file that declares `Reader::WholeFile`.
const READER: &str = "crates/engine/src/cmd/fileio/reader.rs";

/// The variant for a format that is handed its whole file.
const VARIANT: &str = "WholeFile";

/// The formats that may be handed their whole file. Take a format off when its reader takes the shared
/// source; add none.
const WHOLE: &[&str] = &["affinity", "cdr", "cdt", "cgm", "cmx", "dwg", "dwt", "dxf", "emf", "pcraft", "pict", "wmf"];

/// The code that opens and places files: its files, and those whose paths start so.
const READING: &[&str] = &[
    "crates/engine/src/cmd/fileio.rs",
    "crates/engine/src/cmd/fileio/",
    "crates/engine/src/cmd/links",
    "crates/engine/src/cmd/place",
    "crates/import/src/",
    "crates/text-import/src/",
    "crates/ui-egui/src/io",
    "crates/ui-egui/src/opening",
    "crates/ui-egui/src/plac",
    "apps/vectorcraft/src/host_services.rs",
];

/// The files of that code that call `fs::read` or `read_to_end`, with the number of calls. Lower a number
/// when a call goes; raise none.
const READS: &[(&str, usize)] = &[
    ("apps/vectorcraft/src/host_services.rs", 2),
    ("crates/engine/src/cmd/fileio/access.rs", 7),
    ("crates/engine/src/cmd/fileio/action_batch.rs", 1),
    ("crates/engine/src/cmd/fileio/export_names.rs", 1),
    ("crates/engine/src/cmd/fileio/save.rs", 1),
    ("crates/engine/src/cmd/links.rs", 1),
    ("crates/text-import/src/doc/pictures.rs", 1),
    ("crates/text-import/src/docx/pictures.rs", 2),
    ("crates/ui-egui/src/io/open.rs", 1),
    ("crates/ui-egui/src/placing.rs", 1),
];

/// Fails when a format or the code that opens files reads a whole file that the lists don't allow.
/// `files` are the files of the repository; one without [`LISTS`] has nothing to check.
pub(super) fn check(root: &Path, files: &[String]) -> Result<(), String> {
    if !files.iter().any(|path| path == LISTS) {
        return Ok(());
    }
    let mut texts = vec![];
    for path in files.iter().filter(|path| is_scanned(path) && (is_reading(path) || path.starts_with("crates/engine/src/"))) {
        let text = read_small(root, path).ok_or_else(|| format!("{path}: cannot be read, or has more than {MAX_FILE} bytes"))?;
        texts.push((path.as_str(), text));
    }
    let problems = problems(&texts, WHOLE, READS);
    if problems.is_empty() { Ok(()) } else { Err(problems.join("\n")) }
}

fn is_reading(path: &str) -> bool {
    READING.iter().any(|start| path.starts_with(start))
}

fn problems(texts: &[(&str, String)], whole: &[&str], reads: &[(&str, usize)]) -> Vec<String> {
    let mut problems = vec![];
    let mut used = vec![];
    for (path, text) in texts.iter().filter(|(path, text)| *path != READER && text.contains(VARIANT)) {
        let file = File::new(path, text);
        let rows = if *path == FORMATS { rows(&file) } else { vec![] };
        for at in shipped(&file, words(&file.m, VARIANT.as_bytes(), 0, file.m.len())) {
            let line = file.lines.of(at);
            // The innermost row around it.
            let row = rows.iter().filter(|row| row.from < at && at < row.to).min_by_key(|row| row.to - row.from);
            match row.map(|row| row.id) {
                Some(Some(id)) if whole.contains(&id) => used.push(id.to_owned()),
                Some(Some(id)) => problems.push(format!("{path}:{line}: the format `{id}` is handed its whole file: {ADVICE}")),
                Some(None) => problems.push(format!("{path}:{line}: the format has no id written out as text in its row: {ADVICE}")),
                None => problems.push(format!("{path}:{line}: names `{VARIANT}` outside the rows of {FORMATS}: {ADVICE}")),
            }
        }
    }
    for (path, text) in texts.iter().filter(|(path, text)| *path != READER && text.contains("Format")) {
        let file = File::new(path, text);
        let rows = if *path == FORMATS { rows(&file) } else { written(&file).collect() };
        let inherited: Vec<_> = rows.iter().filter(|row| !row.names_reader).filter_map(|row| Some((row.from, row.id?))).collect();
        for at in shipped(&file, inherited.iter().map(|&(from, _)| from).collect()) {
            let id = inherited.iter().find(|(from, _)| *from == at).map_or("", |(_, id)| id);
            let line = file.lines.of(at);
            problems.push(format!(
                "{path}:{line}: the row of the format `{id}` does not name its reader (`Reader::Source(…)` or `Reader::Image(…)` for raster images): {ADVICE}"
            ));
        }
    }
    for id in whole.iter().filter(|id| !used.iter().any(|used| used == *id)) {
        problems.push(format!("{FORMATS}: no row for `{id}` names `{VARIANT}`: take `{id}` off `WHOLE` in xtask/src/test_lint/whole_file.rs"));
    }
    for (path, text) in texts.iter().filter(|(path, _)| is_reading(path)) {
        let allowed = reads.iter().find(|(listed, _)| listed == path).map_or(0, |&(_, count)| count);
        let found = if text.contains("read") { calls(&File::new(path, text)) } else { vec![] };
        if found.len() > allowed {
            let lines = found.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ");
            problems.push(format!(
                "{path}: {} calls of `fs::read` or `read_to_end`, {allowed} allowed (lines {lines}): {ADVICE}, a `vectorcraft_doc::source::Source`",
                found.len()
            ));
        } else if found.len() < allowed {
            let left = found.len();
            problems.push(format!(
                "{path}: {left} calls of `fs::read` or `read_to_end`: lower {allowed} to {left} in `READS` in xtask/src/test_lint/whole_file.rs"
            ));
        }
    }
    for (path, _) in reads.iter().filter(|(listed, _)| !texts.iter().any(|(path, _)| path == listed)) {
        problems.push(format!("{path}: not in the repository: take it off `READS` in xtask/src/test_lint/whole_file.rs"));
    }
    problems
}

/// Those of the places `found` that are in code that ships.
fn shipped<'a>(file: &'a File, found: Vec<usize>) -> impl Iterator<Item = usize> + 'a {
    let tests = |at| in_regions(&file.regions, at) || cfgs_at(&file.cfgs, at).iter().any(|(pred, _, _)| cfg_requires_test(pred.as_bytes()));
    found.into_iter().filter(move |&at| !tests(at))
}

/// The row of a format: `Format { id: "…", … }` or `reader("…", …)`.
struct Row<'a> {
    from: usize,
    to: usize,
    /// `None` when it is not a text in the row.
    id: Option<&'a str>,
    /// Whether the row says how its files are read, rather than another row that it takes fields from.
    names_reader: bool,
}

/// The rows of the formats in [`FORMATS`].
fn rows<'a>(file: &'a File<'a>) -> Vec<Row<'a>> {
    let m = &file.m;
    let called = words(m, b"reader", 0, m.len()).into_iter().filter_map(|from| {
        let open = skip_ws(m, from + "reader".len());
        if m.get(open) != Some(&b'(') {
            return None;
        }
        let to = matching(m, open)?;
        Some(Row { from, to, id: text_at(file, skip_ws(m, open + 1)), names_reader: names_variant(m, open, to) })
    });
    written(file).chain(called).collect()
}

/// The rows written as `Format { … }`.
fn written<'a>(file: &'a File<'a>) -> impl Iterator<Item = Row<'a>> {
    let m = &file.m;
    words(m, b"Format", 0, m.len()).into_iter().filter_map(move |from| {
        let open = skip_ws(m, from + "Format".len());
        // The body of a function that gives a format follows its name too.
        if m.get(open) != Some(&b'{') || m[..from].trim_ascii_end().ends_with(b"->") {
            return None;
        }
        let to = matching(m, open)?;
        let id = field(m, open, to, b"id").and_then(|at| text_at(file, at));
        // A format described for a crate that reads no files has `reader: ()`.
        let none = field(m, open, to, b"reader").is_some_and(|at| m[at..].starts_with(b"("));
        Some(Row { from, to, id, names_reader: none || names_variant(m, open, to) })
    })
}

/// Whether the code from `from` to `to` names a variant of `Reader`.
fn names_variant(m: &[u8], from: usize, to: usize) -> bool {
    words(m, b"Reader", from, to).into_iter().any(|at| m[skip_ws(m, at + "Reader".len())..].starts_with(b"::"))
}

/// Where the value of the field `name` starts in the literal between the braces `open` and `close`. `None`
/// when the literal has no such field, or has its name alone.
fn field(m: &[u8], open: usize, close: usize, name: &[u8]) -> Option<usize> {
    let mut at = skip_ws(m, open + 1);
    let mut starts = true;
    while at < close {
        if starts && m[at..].starts_with(name) {
            let colon = skip_ws(m, at + name.len());
            if m.get(colon) == Some(&b':') && m.get(colon + 1) != Some(&b':') {
                return Some(skip_ws(m, colon + 1));
            }
        }
        starts = match m[at] {
            b',' => true,
            // An attribute stands before the name of its field.
            b'#' => starts,
            b'(' | b'[' | b'{' => {
                let attribute = m[..at].trim_ascii_end().ends_with(b"#");
                at = matching(m, at)?;
                starts && attribute
            }
            _ => false,
        };
        at = skip_ws(m, at + 1);
    }
    None
}

/// The text literal that starts at `at`.
fn text_at<'a>(file: &File<'a>, at: usize) -> Option<&'a str> {
    let text = file.src.get(at..)?.strip_prefix(b"\"")?;
    let end = text.iter().position(|&c| c == b'"')?;
    std::str::from_utf8(&text[..end]).ok()
}

/// The lines with a call of `fs::read` or `read_to_end` in code that ships.
fn calls(file: &File) -> Vec<usize> {
    let m = &file.m;
    let called = |at: usize| m.get(skip_ws(m, skip_turbofish(m, skip_ws(m, at)))) == Some(&b'(');
    // Comments are blank here, so only white space can stand between the parts of a path.
    let of_fs = |at: usize| m[..at].trim_ascii_end().strip_suffix(b"::").is_some_and(|path| ends_with_word(path.trim_ascii_end(), "fs"));
    let declared = |at: usize| ends_with_word(m[..at].trim_ascii_end(), "fn");
    let whole = words(m, b"read_to_end", 0, m.len()).into_iter().filter(|&at| called(at + "read_to_end".len()) && !declared(at));
    let read = words(m, b"read", 0, m.len()).into_iter().filter(|&at| called(at + "read".len()) && of_fs(at));
    let mut lines: Vec<usize> = shipped(file, whole.chain(read).collect()).map(|at| file.lines.of(at)).collect();
    lines.sort_unstable();
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROWS: &str = "\
static DOC: Format = Format { id: \"doc\", ..doc::FORMAT.with_reader(Reader::WholeFile) };
pub static FORMATS: &[Format] = &[
    Format {
        id: \"own\",
        reader: Reader::Source(native::read),
    },
    Format {
        id: \"svg\",
        reader: Reader::WholeFile,
    },
    reader(\"psb\", \"PSB\", &[\"psb\"], \"image/x-psb\", true, Reader::WholeFile),
];
";

    fn in_formats(rows: &str, whole: &[&str]) -> Vec<String> {
        problems(&[(FORMATS, rows.to_owned())], whole, &[])
    }

    #[test]
    fn the_lists_apply_only_to_the_repository_that_has_them() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        assert!(root.join(LISTS).is_file(), "the check does nothing when {LISTS} is another file");
        assert_eq!(check(&root, &[]), Ok(()));
        let found = check(&root, &[LISTS.to_owned()]);
        let told = found.unwrap_err();
        let unseen: Vec<_> = WHOLE.iter().filter(|id| !told.contains(&format!("no row for `{id}`"))).collect();
        assert_eq!(unseen, [&""; 0], "the rows of the formats are not among the files");
    }

    #[test]
    fn the_formats_on_the_list_may_be_handed_their_whole_file() {
        assert_eq!(in_formats(ROWS, &["doc", "psb", "svg"]), [""; 0]);
    }

    #[test]
    fn another_format_has_to_take_the_shared_source() {
        let line = |line: usize, id: &str| format!("{FORMATS}:{line}: the format `{id}` is handed its whole file: {ADVICE}");
        assert_eq!(in_formats(ROWS, &["psb"]), [line(1, "doc"), line(9, "svg")]);
        assert_eq!(in_formats(ROWS, &["doc", "svg"]), [line(11, "psb")]);
        let unnamed = "static NEW: Format = Format { id: ID, reader: Reader::WholeFile };\n";
        assert_eq!(in_formats(unnamed, &[]), [format!("{FORMATS}:1: the format has no id written out as text in its row: {ADVICE}")]);
    }

    #[test]
    fn a_row_is_read_whatever_the_order_of_its_fields() {
        let rows = "\
static A: Format = Format { options: &[Opt { id: \"inner\" }], reader: Reader::WholeFile, #[doc(hidden)] id: \"svg\" };
static B: Format = reader
    (\"psb\", Reader::WholeFile);
";
        assert_eq!(in_formats(rows, &["psb", "svg"]), [""; 0]);
    }

    #[test]
    fn a_row_names_its_reader() {
        let check_message = |message: &str, path: &str, line: usize, id: &str| {
            assert!(message.contains(&format!("{path}:{line}:")));
            assert!(message.contains(&format!("the row of the format `{id}` does not name its reader")));
            assert!(message.contains("`Reader::Source(…)` or `Reader::Image(…)` for raster images"));
            assert!(message.contains(ADVICE));
        };
        let rows = "\
static A: Format = Format { id: \"markdown\", ..TEXT_FILE };
static B: Format = Format { id: \"log\", reader: TEXT_FILE.reader, ..TEXT_FILE };
static C: Format = Format { id: \"own\", ..text::FORMAT.with_reader(Reader::Source(read)) };
const fn reader(id: &'static str, reader: Reader) -> Format {
    Format { id, reader, ..TEXT_FILE }
}
#[cfg(test)]
mod tests {
    const T: Format = Format { id: \"test\", ..TEXT_FILE };
}
";
        let found = in_formats(rows, &[]);
        assert_eq!(found.len(), 2);
        check_message(&found[0], FORMATS, 1, "markdown");
        check_message(&found[1], FORMATS, 2, "log");
        let elsewhere = "crates/engine/src/cmd/new.rs";
        let src = "pub const NEW: Format = Format { id: \"new\", ..TEXT_FILE };\npub const FORMAT: Format = Format { id: \"txt\", reader: () };\nfn named(f: &Format) -> Format {\n    Format { label: \"old\", ..*f }\n}\n";
        let found = problems(&[(elsewhere, src.to_owned())], &[], &[]);
        assert_eq!(found.len(), 1);
        check_message(&found[0], elsewhere, 1, "new");
    }

    #[test]
    fn a_format_that_takes_the_shared_source_leaves_the_list() {
        let left = format!("{FORMATS}: no row for `own` names `WholeFile`: take `own` off `WHOLE` in xtask/src/test_lint/whole_file.rs");
        assert_eq!(in_formats(ROWS, &["doc", "own", "psb", "svg"]), [left]);
    }

    #[test]
    fn a_format_outside_the_rows_is_reported() {
        let elsewhere = "crates/engine/src/cmd/new.rs";
        let src =
            "static NEW: Format = OLD.with_reader(Reader::WholeFile);\n#[cfg(test)]\nmod tests {\n    const T: Reader = Reader::WholeFile;\n}\n";
        let found = problems(&[(elsewhere, src.to_owned()), (READER, "enum Reader { WholeFile }".to_owned())], &[], &[]);
        assert_eq!(found, [format!("{elsewhere}:1: names `WholeFile` outside the rows of {FORMATS}: {ADVICE}")]);
    }

    #[test]
    fn the_whole_reads_of_open_and_place_only_get_fewer() {
        let path = "crates/engine/src/cmd/place.rs";
        let src = "fn f(p: &Path) {\n    let a = std::fs::read(p);\n    file.read_to_end(&mut out);\n    out.read(p);\n}\n// fs::read(p)\n#[test]\nfn t() {\n    fs::read(p).unwrap();\n}\n";
        let found = |allowed: &[(&str, usize)]| problems(&[(path, src.to_owned())], &[], allowed);
        assert_eq!(found(&[(path, 2)]), [""; 0]);
        let more = "2 calls of `fs::read` or `read_to_end`";
        let new = |allowed: usize| format!("{path}: {more}, {allowed} allowed (lines 2, 3): {ADVICE}, a `vectorcraft_doc::source::Source`");
        assert_eq!(found(&[]), [new(0)]);
        assert_eq!(found(&[(path, 1)]), [new(1)]);
        assert_eq!(found(&[(path, 3)]), [format!("{path}: {more}: lower 3 to 2 in `READS` in xtask/src/test_lint/whole_file.rs")]);
        let gone = "crates/engine/src/cmd/fileio/gone.rs";
        assert_eq!(
            found(&[(path, 2), (gone, 1)]),
            [format!("{gone}: not in the repository: take it off `READS` in xtask/src/test_lint/whole_file.rs")]
        );
        for call in [
            "std::fs::read::<_>(p)",
            "std::fs:: /* all of it */ read(p)",
            "fs ::\n        read :: <&Path> (p)",
            "file.read_to_end /* all */ (&mut out)",
        ] {
            let src = format!("fn f(p: &Path) {{\n    {call};\n}}\n");
            assert_eq!(calls(&File::new(path, &src)).len(), 1, "{call}");
        }
        assert_eq!(calls(&File::new(path, "fn f() {\n    fs::read;\n    buffer::read(p);\n    fs::read_dir(p);\n    memfs::read(p);\n}\n")), [0; 0]);
        let declares =
            "impl Read for Part {\n    fn read_to_end(&mut self, out: &mut Vec<u8>) -> Result<usize> {\n        self.0.read_to_end(out)\n    }\n}\n";
        assert_eq!(calls(&File::new(path, declares)), [3], "a declaration is not a call");
        let other = [("crates/engine/src/cmd/export.rs", src.to_owned())];
        assert_eq!(problems(&other, &[], &[]), [""; 0], "code that opens no file");
    }
}
