//! Code that ships and reads or writes files without the functions that check the path.
//!
//! `vectorcraft_engine::file_access` holds the folders that automation may read and write. A path goes
//! through `check_read` or `check_write` before the file system is asked about it, or through a helper
//! that does so, such as `fileio::read_file` and `fileio::write_file`. The app's own folders, which no
//! command names, can be read inside `unconfined`. A write there needs a check for writing as well:
//! `unconfined` lifts the automation roots and the script read gate, and the script write gate and the
//! write guard still apply. The automation roots still apply inside `app_folder_read`, which bypasses only
//! the script read gate.
//!
//! [`check`] reads the code of [`CRATES`] that ships, and looks for calls of the functions of `std::fs`,
//! for `File::open`, `File::create`, `File::create_new` and `File::options`, for `OpenOptions::new`, and
//! for the methods of a path in [`METHODS`]. It finds one of [`WRITES`] also where it is passed on as a
//! value. [`FORMAT_WRITES`], the writers of `vectorcraft_format`, count as writes under any path: another
//! crate exports one of them again, and a `use` can bring each in. A call is fine when its function calls
//! one of [`CHECKS`] before it. One that is no write is also fine inside an argument to `unconfined`. Every
//! other call is in [`DIRECT`], or in [`DIRECT_WRITES`] when it is a write, with the reason why it needs no
//! check, or in a file of [`OWN_FILES`]. The lists only get shorter: [`check`] fails for a call that is not
//! on them, and for a row that allows more calls than its function has.
//!
//! The rule reads the names in the code. It does not compare the path that a function checks with the
//! one it opens, or see whether a refusal stops the function. A file opened with `OpenOptions` may be
//! written after a check for reading. The rule does not follow `use std::fs::read;` or
//! `use std::fs::write;`. A local or a parameter with the name of one of [`FORMAT_WRITES`] counts as a
//! write where it is used, so give it another name. The rule leaves out `metadata()`, `is_file()` and
//! `is_dir()`, which open files and directory entries have too.

use std::collections::BTreeMap;
use std::path::Path;

use super::{
    File, MAX_FILE, Target, build_targets, cfg_requires_test, cfg_value_in_build, cfgs_at, in_regions, is_ident, is_scanned, item_at, matching,
    name_at, parallel, read_small, skip_turbofish, skip_ws, statement_end, words,
};

/// What a problem asks for.
const ADVICE: &str = "read and write through `fileio::read_file`, `fileio::write_file` and the like, or call `file_access::check_read` or \
                      `file_access::check_write` on the path first";

/// What a problem with a write asks for.
const WRITE_ADVICE: &str = "write through `fileio::write_file`, `fileio::create_dir` and the like, or call `file_access::check_write` on the \
                            path first. The app's own folders need this too, inside `unconfined`";

/// The file with [`DIRECT`] and [`DIRECT_WRITES`].
const LIST: &str = "xtask/src/test_lint/direct_files.rs";

/// The code that the check reads.
const CRATES: &[&str] = &["crates/engine/src/", "crates/text/src/", "crates/ui-dialogs/src/", "crates/ui-egui/src/"];

/// The functions that check a path, and whether for writing. A call after one of them in the same function
/// is fine, except a write after a check for reading.
const CHECKS: &[(&str, bool)] = &[
    ("check_read", false),
    ("check_read_real", false),
    ("check_write", true),
    ("check_write_real", true),
    ("check_write_unguarded", true),
    ("check_write_unrecorded", true),
    ("may_reach", false),
    ("may_read", false),
    ("may_write", true),
    ("may_write_file", true),
    ("open_target", false),
    ("writable_profile", true),
];

/// The functions of `std::fs` and `File` that change what is on the disk.
const WRITES: &[&str] = &[
    "copy",
    "create",
    "create_dir",
    "create_dir_all",
    "create_new",
    "hard_link",
    "remove_dir",
    "remove_dir_all",
    "remove_file",
    "rename",
    "set_permissions",
    "write",
];

/// The functions of `vectorcraft_format` that write a file without a check of its path.
const FORMAT_WRITES: &[&str] = &[
    "write_atomic",
    "write_atomic_checked",
    "write_atomic_checked_with",
    "write_atomic_with",
    "write_atomic_with_check",
    "write_new_checked",
    "write_new_with",
];

/// The functions of `File` and `OpenOptions` that lead to an open file.
const OPENERS: &[(&str, &[&str])] = &[("File", &["create", "create_new", "open", "options"]), ("OpenOptions", &["new"])];

/// The methods of `Path` that ask the file system, without those that a `File`, a `Metadata` or a
/// `DirEntry` has too.
const METHODS: &[&str] = &["canonicalize", "exists", "read_dir", "read_link", "symlink_metadata", "try_exists"];

/// Calls that need no check: a file, its functions with the number of calls of each, and why.
type Direct<'a> = (&'a str, &'a [(&'a str, usize)], &'a str);

/// The writes that need no check for writing before them. That a file is in the app's own folder is not
/// enough for a row: a script that may not write there could still run the command. Lower a number when a
/// call goes, and take a function off when its last call does.
const DIRECT_WRITES: &[Direct<'_>] = &[
    (
        "crates/engine/src/cmd/fileio/access.rs",
        &[("create_checked", 2), ("write_checked", 1)],
        "the callers check the path, and the open folder is checked again",
    ),
    ("crates/engine/src/cmd/fileio/own_file.rs", &[("write_atomic", 1)], "the apps' own writers, which check the path first"),
    ("crates/engine/src/cmd/links.rs", &[("remove_copies", 1), ("unembed_to_folder", 1)], "removes files that the same call wrote"),
    ("crates/engine/src/cmd/swatchlib.rs", &[("copy_to_user", 1)], "removes the file that the same call wrote"),
    ("crates/ui-egui/src/dialogs/proof_setup.rs", &[("list_saved", 1)], "removes an empty folder that the dialog made"),
];

/// The other calls that need no check. Lower a number when a call goes, and take a function off when its
/// last call does.
const DIRECT: &[Direct<'_>] = &[
    ("crates/engine/src/cmd/arrowheads.rs", &[("read", 1), ("same_file", 1)], "the arrowheads file in the app's own folder"),
    (
        "crates/engine/src/cmd/fileinfo.rs",
        &[("save_template", 1), ("template_bytes", 2), ("template_files", 1)],
        "the metadata templates in the app's own folder",
    ),
    (
        "crates/engine/src/cmd/fileio/access.rs",
        &[("copy_new", 1)],
        "`may_look` authorizes the lookup. Callers check writes or use the app's own Fonts folder.",
    ),
    ("crates/engine/src/cmd/fileio/access.rs", &[("hash_file_from_metadata", 1)], "the caller has the metadata from `file_metadata`, which checks"),
    ("crates/engine/src/cmd/fileio/access.rs", &[("metadata_of_written", 1)], "the file was just written"),
    ("crates/engine/src/cmd/fileio/action_batch.rs", &[("create", 1), ("check_unchanged", 2)], "the caller checks the path of the error log"),
    (
        "crates/engine/src/cmd/fileio/own_file.rs",
        &[("write_atomic", 2)],
        "the apps' own writers check the path first, and the other path is the document's own file",
    ),
    (
        "crates/engine/src/cmd/fileio/action_batch.rs",
        &[
            ("check", 3),
            ("file_identity", 2),
            ("listed_name", 2),
            ("name_in_folder", 2),
            ("named_entry", 1),
            ("of", 1),
            ("open_font_source", 1),
            ("same_entry", 1),
            ("same_file", 6),
            ("same_folder", 1),
        ],
        "compares files so that a batch replaces none of its sources",
    ),
    ("crates/engine/src/cmd/fileio/dxfimport.rs", &[("existing_file_identity", 2)], "compares the files of external references"),
    ("crates/engine/src/cmd/fileio/export_names.rs", &[("dangling_target", 2)], "compares destinations; each write checks its path"),
    (
        "crates/engine/src/cmd/fileio/load.rs",
        &[("identity", 3), ("links_in", 1), ("real_file", 3)],
        "compares a destination with the files the document was read from",
    ),
    (
        "crates/engine/src/cmd/fileio/losses.rs",
        &[("is_one_entry", 1), ("lost_in", 1)],
        "compares a destination with the files the document was read from",
    ),
    ("crates/engine/src/cmd/fileio/new_names.rs", &[("expect_new", 2)], "notes that a name is free; the write checks its path"),
    ("crates/engine/src/cmd/fileio/save.rs", &[("read_small", 2)], "the system's list of the user's folders"),
    ("crates/engine/src/cmd/findfiles/rules.rs", &[("folder_siblings", 1), ("system", 1)], "looks which folders are the system's"),
    ("crates/engine/src/cmd/findfiles/walk.rs", &[("list", 1), ("prepare", 1)], "`start_in` checks the folder, and the walk follows no links"),
    ("crates/engine/src/cmd/fontfiles.rs", &[("copy_one", 1)], "the caller checks each file"),
    ("crates/engine/src/cmd/fontfiles.rs", &[("same_file", 2)], "a copy in the app's own Fonts folder"),
    ("crates/engine/src/cmd/fontfiles.rs", &[("worth_reading", 1)], "a file that a search found in a folder it checked"),
    (
        "crates/engine/src/cmd/library.rs",
        &[("file_exists", 1), ("library_entries", 1), ("library_paths", 1), ("links_to", 2)],
        "the libraries in the app's own folder",
    ),
    ("crates/engine/src/cmd/linkfiles.rs", &[("items_until", 2)], "a file that a search found in a folder it checked"),
    (
        "crates/engine/src/cmd/materials.rs",
        &[("library_list", 1), ("library_load", 1), ("library_remove", 1)],
        "the materials in the app's own folder",
    ),
    (
        "crates/engine/src/cmd/materials.rs",
        &[("relative", 2)],
        "finds a texture in a folder that `import_path` checks; `read_bounded` checks it again",
    ),
    ("crates/engine/src/cmd/newdoc.rs", &[("profile_file", 1)], "the new document profiles in the app's own folder"),
    ("crates/engine/src/cmd/openfont.rs", &[("open_tagged", 1), ("resource_fork", 1)], "`open_checked` checks the open file by its real path"),
    ("crates/engine/src/cmd/plugin_files.rs", &[("open", 2)], "checks the open file by its real path, before it is read"),
    ("crates/engine/src/cmd/plugin_files.rs", &[("identity", 1), ("refuse_own", 1)], "looks for the open file in the app's own folders"),
    ("crates/engine/src/cmd/scripts.rs", &[("of", 1)], "the folder of a script that the caller has read; `load` checks each file in it"),
    ("crates/engine/src/cmd/scripts.rs", &[("startup_text", 1)], "the Startup Scripts folder of the app"),
    ("crates/engine/src/cmd/spelling.rs", &[("dictionary_file_readable", 2)], "the custom dictionary in the app's own folder"),
    ("crates/engine/src/cmd/swatchlib.rs", &[("library_files", 1)], "the libraries in the app's own folder"),
    ("crates/engine/src/cmd/webexport/output.rs", &[("keep_background", 2)], "compares the background image with the files the export writes"),
    (
        "crates/engine/src/script/dom/raster_capture.rs",
        &[
            ("capture_target_check", 1),
            ("casefolded", 1),
            ("finds_same", 3),
            ("has_other_links", 1),
            ("ignores_case", 2),
            ("ignores_normalization", 1),
            ("placed", 2),
            ("same_folder", 2),
            ("same_identity", 2),
        ],
        "compares the file a capture writes with the documents' files; `source_place` leaves out those outside the folders",
    ),
    ("crates/engine/src/session/closed.rs", &[("file_state", 1)], "the file of a document that a person closed"),
    ("crates/text/src/font_folder.rs", &[("candidates", 1), ("id_warning", 2), ("map", 2)], "the app's own font folder"),
    ("crates/text/src/fontdb/added.rs", &[("recently_added", 1)], "a file of the font catalog"),
    (
        "crates/text/src/fontdb/dirs.rs",
        &[("linked_confined_real", 1), ("real_place", 1)],
        "finds the real path of a font folder, which the scan keeps to",
    ),
    ("crates/text/src/fontdb/face.rs", &[("file_stamp", 1)], "a file of the font catalog"),
    ("crates/text/src/fontdb/installed.rs", &[("file_len", 1)], "a file of the font catalog"),
    ("crates/text/src/fontdb/lookup.rs", &[("search_installed", 1)], "a file of the font catalog"),
    ("crates/text/src/fontdb/scan.rs", &[("file_face_names_counted", 1)], "a file that the caller found in a font folder"),
    ("crates/text/src/fontdb/type1.rs", &[("installed_type1_fonts", 4), ("read_font", 2)], "the font folders, each compared with its real path"),
    ("crates/text/src/suitcase.rs", &[("fork_len", 1), ("is_suitcase", 1), ("read_fork_within", 1)], "a file that the caller found in a font folder"),
    ("crates/ui-egui/src/agents/setup.rs", &[("of", 1)], "the app's own program"),
    ("crates/ui-egui/src/closed_docs.rs", &[("reopen", 1), ("show_open", 1)], "`of_command` offers only documents whose file may be read"),
    ("crates/ui-egui/src/dialogs/file_info.rs", &[("save_template", 1)], "the answer of a save dialog; the write checks its path"),
    ("crates/ui-egui/src/dialogs/missing_links.rs", &[("real", 1)], "compares the files that warnings name"),
    ("crates/ui-egui/src/io/open.rs", &[("being_opened", 1)], "compares a path with the files that are being read"),
    ("crates/ui-egui/src/io/open.rs", &[("check_import_size", 2)], "the callers check the file first"),
    ("crates/ui-egui/src/io/save.rs", &[("same_file", 2)], "compares the files of open documents"),
    ("crates/ui-egui/src/panels/links.rs", &[("openable_original", 1)], "the file of a link; the command is refused to automation"),
    ("crates/ui-egui/src/shortcut_editor.rs", &[("ask_text_file", 1)], "the answer of a save dialog; the write checks its path"),
];

/// Files whose code reads and writes only the app's own folders, and why each is one. Their calls are not
/// counted.
const OWN_FILES: &[(&str, &str)] = &[
    ("crates/engine/src/cmd/recovery.rs", "the Data Recovery folder"),
    ("crates/engine/src/cmd/recovery/ownership.rs", "the Data Recovery folder"),
    ("crates/engine/src/font_install.rs", "the shared font store"),
    ("crates/engine/src/store.rs", "the preferences folder; the callers of `open_plain` and `open_no_link` check the open file"),
    ("crates/engine/src/store/grant_keys.rs", "the preferences folder"),
    ("crates/ui-dialogs/src/preview_folders.rs", "the folders of browser previews"),
];

/// The lines of the calls without a check, by the name of the function around them. The name is empty for
/// a call outside of functions.
type Found = BTreeMap<String, Vec<usize>>;

/// The calls of a file without a check.
#[derive(Default)]
struct Unchecked {
    /// Those that change what is on the disk ([`is_write`]).
    writes: Found,
    others: Found,
}

/// A list of calls that need no check, and how its problems name them.
struct List<'a> {
    name: &'a str,
    rows: &'a [Direct<'a>],
    /// What one of its calls is.
    call: &'a str,
    /// The check that the call lacks.
    check: &'a str,
    advice: &'a str,
}

/// Fails when shipped code reads or writes a file directly in a way that [`DIRECT`] and
/// [`DIRECT_WRITES`] do not allow. `files` are the files of the repository. The lists are about the
/// repository that has them, so the check passes in one without them, such as the repository of a test.
pub(super) fn check(root: &Path, files: &[String]) -> Result<(), String> {
    if !files.iter().any(|path| path == LIST) {
        return Ok(());
    }
    let mut texts = vec![];
    for path in files.iter().filter(|path| is_scanned(path) && CRATES.iter().any(|start| path.starts_with(start))) {
        let text = read_small(root, path).ok_or_else(|| format!("{path}: cannot be read, or has more than {MAX_FILE} bytes"))?;
        texts.push((path.as_str(), text));
    }
    let problems = problems(&texts, DIRECT, DIRECT_WRITES, OWN_FILES);
    if problems.is_empty() { Ok(()) } else { Err(problems.join("\n")) }
}

fn problems(texts: &[(&str, String)], direct: &[Direct<'_>], direct_writes: &[Direct<'_>], own_files: &[(&str, &str)]) -> Vec<String> {
    let calls = parallel::map(texts, |(path, text)| if may_call(text) { unchecked(&File::new(path, text)) } else { Unchecked::default() });
    let mut found: BTreeMap<&str, Unchecked> = texts.iter().map(|&(path, _)| path).zip(calls).collect();
    let mut problems = vec![];
    for (path, _) in own_files {
        if found.remove(path).is_none_or(|calls| calls.writes.is_empty() && calls.others.is_empty()) {
            problems.push(format!("{path}: has no direct file call without a check: take it off `OWN_FILES` in {LIST}"));
        }
    }
    let others = List { name: "DIRECT", rows: direct, call: "file call", check: "a check", advice: ADVICE };
    let writes = List { name: "DIRECT_WRITES", rows: direct_writes, call: "write", check: "a check for writing", advice: WRITE_ADVICE };
    problems.extend(differences(&found.iter().map(|(path, calls)| (*path, &calls.others)).collect(), &others));
    problems.extend(differences(&found.iter().map(|(path, calls)| (*path, &calls.writes)).collect(), &writes));
    problems
}

/// Where the calls `found` in each file and the rows of `list` differ.
fn differences(found: &BTreeMap<&str, &Found>, list: &List<'_>) -> Vec<String> {
    let List { name, rows, call, check, advice } = list;
    let mut problems = vec![];
    let mut allowed = BTreeMap::<(&str, &str), usize>::new();
    for &(path, functions, _) in *rows {
        for &(function, count) in functions {
            *allowed.entry((path, function)).or_default() += count;
        }
    }
    for (path, functions) in found {
        for (function, lines) in *functions {
            let allowed = allowed.get(&(*path, function.as_str())).copied().unwrap_or(0);
            if lines.len() > allowed {
                let at = lines.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ");
                problems.push(format!(
                    "{path}: direct {call}s in `{function}` without {check} before them: {}, {allowed} allowed (lines {at}): {advice}",
                    lines.len()
                ));
            }
        }
    }
    for ((path, function), allowed) in allowed {
        let left = found.get(path).and_then(|functions| functions.get(function)).map_or(0, Vec::len);
        if left == 0 {
            problems.push(format!("{path}: `{function}` has no direct {call} without {check}: take it off `{name}` in {LIST}"));
        } else if left < allowed {
            problems.push(format!("{path}: direct {call}s in `{function}`: lower {allowed} to {left} in `{name}` in {LIST}"));
        }
    }
    problems
}

/// Whether the text has a name that [`calls`] looks for. Reading the code of a file takes much longer.
fn may_call(text: &str) -> bool {
    let has_opener = OPENERS.iter().any(|(owner, _)| text.contains(owner));
    text.contains("fs") || has_opener || METHODS.iter().chain(FORMAT_WRITES).any(|name| text.contains(name))
}

/// The direct calls without a check.
fn unchecked(file: &File) -> Unchecked {
    let m = &file.m;
    let functions: Vec<_> = words(m, b"fn", 0, m.len()).into_iter().filter_map(|at| item_at(m, at)).collect();
    // The innermost function around a place: its name and where its body opens.
    let around = |at: usize| {
        let function = functions.iter().filter(|&&(_, _, open, close)| open < at && at < close).min_by_key(|&&(_, _, open, close)| close - open);
        function.map_or((&b""[..], 0), |&(name, _, open, _)| (name, open))
    };
    // Each check: where it is, where its arguments end, and whether it is for writing. What an argument
    // asks the file system comes before the check.
    let checks: Vec<(usize, usize, bool)> =
        CHECKS.iter().flat_map(|&(name, writes)| called(m, name).filter_map(move |(at, open)| Some((at, matching(m, open)?, writes)))).collect();
    // The checks before the call must cover every build that has it, and allow the kind of access it makes.
    let covered = |at: usize, body: usize, writes: bool| {
        let cfgs = cfgs_at(&file.cfgs, at);
        let earlier: Vec<_> = checks
            .iter()
            .filter(|&&(check, end, for_writing)| end < at && around(check).1 == body && (for_writing || !writes))
            .map(|&(check, _, _)| cfgs_at(&file.cfgs, check))
            .collect();
        let checked_in = |target: Option<&Target>| {
            let holds = |pred: &str| target.is_some_and(|target| cfg_value_in_build(pred, target, false) == Some(true));
            earlier.iter().any(|check| check.iter().all(|(pred, _, _)| cfgs.iter().any(|cfg| cfg.0 == *pred) || holds(pred)))
        };
        let builds_call = |target: &&Target| cfgs.iter().all(|(call, _, _)| cfg_value_in_build(call, target, false) != Some(false));
        let mut targets = build_targets().filter(builds_call).peekable();
        // A call that none of the targets builds needs a check without a `cfg` or with the same ones.
        if targets.peek().is_none() { checked_in(None) } else { targets.all(|target| checked_in(Some(target))) }
    };
    let own: Vec<(usize, usize)> = called(m, "unconfined").filter_map(|(_, open)| Some((open, matching(m, open)?))).collect();
    let mut found = Unchecked::default();
    for at in calls(m).into_iter().filter(|&at| ships(file, at)) {
        let (name, open) = around(at);
        let writes = is_write(m, name_at(m, at));
        if (writes || !in_regions(&own, at)) && !covered(at, open, writes) {
            let list = if writes { &mut found.writes } else { &mut found.others };
            list.entry(String::from_utf8_lossy(name).into_owned()).or_default().push(file.lines.of(at));
        }
    }
    found
}

/// Whether the name is one of [`WRITES`] or [`FORMAT_WRITES`].
fn is_write(m: &[u8], (from, to): (usize, usize)) -> bool {
    WRITES.iter().chain(FORMAT_WRITES).any(|name| name.as_bytes() == &m[from..to])
}

/// Whether the place is in code that ships.
fn ships(file: &File, at: usize) -> bool {
    !in_regions(&file.regions, at) && !cfgs_at(&file.cfgs, at).iter().any(|(pred, _, _)| cfg_requires_test(pred.as_bytes()))
}

/// The places of the direct file calls, in order, and of the writes that are passed on as values.
fn calls(m: &[u8]) -> Vec<usize> {
    let functions = words(m, b"fs", 0, m.len()).into_iter().filter(|&at| is_std(m, at)).filter_map(|at| member(m, at + "fs".len()));
    let openers = OPENERS.iter().flat_map(|&(owner, names)| {
        let owners = words(m, owner.as_bytes(), 0, m.len()).into_iter().filter_map(move |at| member(m, at + owner.len()));
        owners.filter(move |&(from, to)| names.iter().any(|name| name.as_bytes() == &m[from..to]))
    });
    // The `use<'a>` of a return type is no import.
    let imports = words(m, b"use", 0, m.len()).into_iter().filter(|&at| m.get(skip_ws(m, at + "use".len())) != Some(&b'<'));
    let imports: Vec<_> = imports.map(|at| (at, statement_end(m, at))).collect();
    let is_value = |name: (usize, usize)| is_write(m, name) && !in_regions(&imports, name.0);
    let named = functions.chain(openers).filter(|&(from, to)| opens_call(m, to).is_some() || is_value((from, to))).map(|(at, _)| at);
    let methods = METHODS.iter().flat_map(|name| called(m, name)).map(|(at, _)| at).filter(|&at| m[..at].trim_ascii_end().ends_with(b"."));
    let writers = FORMAT_WRITES.iter().flat_map(|name| words(m, name.as_bytes(), 0, m.len()));
    // A field or a parameter with the name is no use of the function.
    let is_typed = |at: usize| {
        let end = at + m[at..].iter().take_while(|&&c| is_ident(c)).count();
        let after = &m[skip_ws(m, end)..];
        after.starts_with(b":") && !after.starts_with(b"::")
    };
    let writers = writers.filter(|&at| !in_regions(&imports, at) && !is_declared(m, at) && !is_typed(at));
    let mut places: Vec<usize> = named.chain(methods).chain(writers).collect();
    places.sort_unstable();
    places
}

/// Whether the `fs` at `at` is `std::fs`, or an `fs` without a path before it.
fn is_std(m: &[u8], at: usize) -> bool {
    m[..at].trim_ascii_end().strip_suffix(b"::").is_none_or(|before| {
        let end = before.trim_ascii_end().len();
        !words(m, b"std", end.saturating_sub("std".len()), end).is_empty()
    })
}

/// The name after the `::` that follows `from`.
fn member(m: &[u8], from: usize) -> Option<(usize, usize)> {
    let colons = skip_ws(m, from);
    m[colons..].starts_with(b"::").then(|| name_at(m, skip_ws(m, colons + "::".len())))
}

/// The places where a function or a method is called by `name`, each with the opening parenthesis.
fn called<'a>(m: &'a [u8], name: &'a str) -> impl Iterator<Item = (usize, usize)> + 'a {
    let names = words(m, name.as_bytes(), 0, m.len()).into_iter().filter(move |&at| !is_declared(m, at));
    names.filter_map(move |at| Some((at, opens_call(m, at + name.len())?)))
}

/// Whether the name at `at` is the one that a `fn` declares.
fn is_declared(m: &[u8], at: usize) -> bool {
    // `fn r#check_read` declares `check_read` too.
    let before = m[..at].strip_suffix(b"r#").unwrap_or(&m[..at]);
    let end = before.trim_ascii_end().len();
    !words(m, b"fn", end.saturating_sub("fn".len()), end).is_empty()
}

/// The parenthesis that opens the arguments of the name ending at `to`.
fn opens_call(m: &[u8], to: usize) -> Option<usize> {
    let open = skip_ws(m, skip_turbofish(m, skip_ws(m, to)));
    (m.get(open) == Some(&b'(')).then_some(open)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATH: &str = "crates/engine/src/cmd/new.rs";

    /// The lines of the calls without a check in `src`, by function.
    fn found(src: &str) -> Vec<(String, Vec<usize>)> {
        let Unchecked { writes, others: mut all } = unchecked(&File::new(PATH, src));
        for (function, lines) in writes {
            all.entry(function).or_default().extend(lines);
        }
        all.into_iter().collect()
    }

    fn in_function(body: &str) -> usize {
        found(&format!("fn f(p: &Path) {{\n{body}\n}}\n")).iter().map(|(_, lines)| lines.len()).sum()
    }

    #[test]
    fn the_lists_apply_only_to_the_repository_that_has_them() {
        let root = crate::root();
        assert!(root.join(LIST).is_file(), "the check does nothing when {LIST} is another file");
        assert_eq!(check(&root, &[]), Ok(()));
        assert!(check(&root, &[LIST.to_owned()]).is_err_and(|told| told.contains("`OWN_FILES`")), "no listed file is among the files");
    }

    #[test]
    fn a_missing_scanned_file_is_named_in_the_error() {
        let root = tempfile::tempdir().unwrap();
        for prefix in CRATES {
            let path = format!("{prefix}missing.rs");
            let error = check(root.path(), &[LIST.to_owned(), path.clone()]).unwrap_err();
            assert!(error.starts_with(&format!("{path}: cannot be read")), "{error}");
        }
    }

    #[test]
    fn a_direct_call_is_found_however_it_is_written() {
        for body in [
            "std::fs::read(p);",
            "fs::metadata(p);",
            "std :: fs /* the folder */ :: create_dir_all(p);",
            "std::fs::write::<_, &[u8]>(p, bytes);",
            "std::fs::File::open(p);",
            "File::create_new(p);",
            "OpenOptions::new().read(true).open(p);",
            "std::fs::OpenOptions::new().open(p);",
            "p.exists();",
            "p.join(name)\n    .canonicalize();",
            "p.parent().map(std::fs::create_dir_all);",
            "paths.iter().try_for_each(fs::remove_file);",
            "use std::fs;\np.parent().map(fs::create_dir_all);",
            "fn g(p: &Path) -> impl Sized + use<'_> {\n    p.parent().map(fs::create_dir_all)\n}",
        ] {
            assert_eq!(in_function(body), 1, "{body}");
        }
        for body in [
            "rustix::fs::open(p);",
            "my_std::fs::read(p);",
            "let m: std::fs::Metadata = file.metadata();",
            "read.map(fs::read);",
            "use std::fs::write;",
            "use std::{fs::remove_file, path::Path};",
            "exists(p);",
            "// std::fs::read(p)",
            "let text = \"fs::read(p)\";",
        ] {
            assert_eq!(in_function(body), 0, "{body}");
        }
    }

    #[test]
    fn a_check_counts_only_before_the_call_in_the_same_function() {
        assert_eq!(in_function("check_read(p)?;\nfs::read(p);"), 0);
        assert_eq!(in_function("super::may_write(p)?;\nlet make = || fs::write(p, b);"), 0);
        assert_eq!(in_function("fs::metadata(p);\ncheck_read(p)?;\nfs::read(p);"), 1);
        assert_eq!(in_function("check_read(&fs::canonicalize(p)?)?;\nfs::read(p);"), 1, "an argument runs before the check");
        assert_eq!(in_function("check_read(p).and_then(|()| fs::read(p));"), 0);
        let split =
            "fn f(p: &Path) {\n    check_read(p)?;\n    fn g(p: &Path) {\n        fs::read(p);\n    }\n}\nfn h(p: &Path) {\n    fs::read(p);\n}\n";
        assert_eq!(found(split), [("g".to_owned(), vec![4]), ("h".to_owned(), vec![8])]);
        assert_eq!(found("fn check_read(p: &Path) {\n    fs::read(p);\n}\n"), [("check_read".to_owned(), vec![2])], "a definition is no check");
        assert_eq!(in_function("r#check_read(p)?;\nfs::read(p);"), 0, "a call by the raw name");
        for space in [" ", "   ", "\n", " /* the name */ ", " r#"] {
            assert_eq!(in_function(&format!("fn{space}check_read(_: &Path) {{}}\nfs::read(p);")), 1, "a definition inside, after {space:?}");
        }
        let inner = "fn f(p: &Path) {\n    fn g(p: &Path) {\n        check_read(p);\n    }\n    fs::read(p);\n}\n";
        assert_eq!(found(inner), [("f".to_owned(), vec![5])], "the check of another function");
        assert_eq!(in_function("#[cfg(test)]\ncheck_read(p)?;\nfs::read(p);"), 1, "a check that only tests build");
        assert_eq!(in_function("#[cfg(unix)]\ncheck_read(p)?;\nfs::read(p);"), 1, "a check that some systems lack");
        assert_eq!(in_function("#[cfg(unix)]\n{\ncheck_read(p)?;\nfs::read(p);\n}"), 0);
        assert_eq!(in_function("#[cfg(unix)]\ncheck_read(p)?;\n#[cfg(unix)]\nfs::read(p);"), 0);
    }

    #[test]
    fn a_write_needs_a_check_for_writing() {
        assert_eq!(in_function("check_read(p)?;\nfs::write(p, b);\nFile::create(p);"), 2);
        assert_eq!(in_function("check_write(p)?;\nfs::write(p, b);\nfs::metadata(p);"), 0);
    }

    #[test]
    fn a_writer_of_the_format_crate_is_a_direct_write() {
        for body in [
            "vectorcraft_format::write_new_with(p, |f| f.write_all(b));",
            "vectorcraft_format::write_new_checked(p, fill, |opened| check_write(opened));",
            "vectorcraft_format :: write_atomic_checked(p, fill, check);",
            "vectorcraft_format::write_atomic_checked_with(p, fill, |opened| check_write(opened), replacing);",
            "vectorcraft_format::write_atomic_with_check(p, fill, replacing);",
            "fileio::write_atomic(p, b);",
            "use vectorcraft_format::write_atomic_with;\nwrite_atomic_with(p, fill);",
            "services.write = Some(Box::new(vectorcraft_format::write_atomic));",
        ] {
            assert_eq!(in_function(body), 1, "{body}");
            assert_eq!(in_function(&format!("check_read(p)?;\n{body}")), 1, "after a check for reading: {body}");
            assert_eq!(in_function(&format!("unconfined(|| {{ {body} }});")), 1, "in the app's own folder: {body}");
            assert_eq!(in_function(&format!("check_write(p)?;\n{body}")), 0, "after a check for writing: {body}");
        }
        for body in [
            "write_atomically(p, b);",
            "fn write_atomic(p: &Path) {}",
            "use vectorcraft_format::{sync_file, write_atomic};",
            "struct Calls { write_atomic: bool }",
        ] {
            assert_eq!(in_function(body), 0, "{body}");
        }
        let calls = "fn f(p: &Path) {\n    write_new_with(p, fill);\n}\n";
        let found = problems(&[(PATH, calls.to_owned())], &[], &[], &[]);
        assert_eq!(
            found,
            [format!("{PATH}: direct writes in `f` without a check for writing before them: 1, 0 allowed (lines 2): {WRITE_ADVICE}")],
            "a text without `fs` and `File` is read too"
        );
    }

    /// A call of a writer that is missing from the list would pass without a check.
    #[test]
    fn every_writer_that_the_format_crate_exports_is_on_the_list() {
        // test-lint: allow reads-source the list names the functions that the crate exports
        let src = std::fs::read_to_string(crate::root().join("crates/format/src/lib.rs")).unwrap();
        let exports = src.split("pub use atomic::").skip(1).filter_map(|rest| rest.split_once(';'));
        let names = exports.flat_map(|(names, _)| names.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')));
        let mut writers: Vec<&str> = names.filter(|name| name.starts_with("write_")).collect();
        writers.sort_unstable();
        assert_eq!(writers, FORMAT_WRITES);
    }

    #[test]
    fn a_check_can_cover_a_call_with_a_different_cfg_predicate() {
        let unix = "#[cfg(unix)]";
        let macos = r#"#[cfg(target_os = "macos")]"#;
        let wasm = r#"#[cfg(target_arch = "wasm32")]"#;
        let unchecked = |check, call| in_function(&format!("{check}\ncheck_read(p)?;\n{call}\nfs::read(p);"));
        assert_eq!(unchecked(unix, macos), 0);
        assert_eq!(unchecked(macos, unix), 1);
        assert_eq!(unchecked(unix, wasm), 1);
        let desktop = r#"#[cfg(not(target_arch = "wasm32"))]"#;
        assert_eq!(unchecked(desktop, ""), 1, "the web build has the call without the check");
        assert_eq!(unchecked(desktop, unix), 0);
        assert_eq!(unchecked(desktop, r#"#[cfg(target_pointer_width = "64")]"#), 0, "the web build has 32-bit pointers");
        assert_eq!(unchecked(desktop, r#"#[cfg(target_pointer_width = "32")]"#), 1);
        let linux = r#"#[cfg(target_os = "linux")]"#;
        assert_eq!(unchecked(r#"#[cfg(target_arch = "x86_64")]"#, linux), 1, "Linux on ARM has the call without the check");
        assert_eq!(unchecked(linux, linux), 0);
        assert_eq!(unchecked(wasm, wasm), 0);
        assert_eq!(unchecked("", wasm), 0);
        let haiku = r#"#[cfg(target_os = "haiku")]"#;
        assert_eq!(unchecked(unix, haiku), 1, "no target has the call");
        assert_eq!(unchecked(haiku, haiku), 0);
        // A check for each build, and one that leaves a build out.
        let both = |other| in_function(&format!("{unix}\ncheck_read(p)?;\n{other}\nmay_read(p)?;\nfs::read(p);"));
        assert_eq!(both("#[cfg(not(unix))]"), 0);
        assert_eq!(both("#[cfg(windows)]"), 1, "the web build has neither check");
    }

    #[test]
    fn the_folders_of_the_app_are_exempt_only_inside_the_call() {
        assert_eq!(in_function("unconfined(|| fs::read(p));"), 0);
        assert_eq!(in_function("unconfined(|| fs::read(p));\nfs::read(p);"), 1);
    }

    #[test]
    fn a_write_in_the_folders_of_the_app_needs_a_check_for_writing() {
        assert_eq!(in_function("unconfined(|| fs::remove_file(p));"), 1);
        assert_eq!(in_function("unconfined(|| p.parent().map(fs::create_dir_all));"), 1);
        assert_eq!(in_function("unconfined(|| check_read(p).and_then(|()| fs::remove_file(p)));"), 1);
        assert_eq!(in_function("unconfined(|| check_write_unrecorded(p).and_then(|()| fs::remove_file(p)));"), 0);
        assert_eq!(in_function("unconfined(|| fileio::create_dir(p));"), 0, "the helper checks");
    }

    #[test]
    fn a_row_for_other_calls_allows_no_write() {
        let src = "fn f(p: &Path) {\n    fs::metadata(p);\n    fs::create_dir_all(p);\n}\n";
        let told = |direct: &[Direct<'_>], writes: &[Direct<'_>]| problems(&[(PATH, src.to_owned())], direct, writes, &[]);
        assert_eq!(told(&[(PATH, &[("f", 1)], "why")], &[(PATH, &[("f", 1)], "why")]), [""; 0]);
        let write = format!("{PATH}: direct writes in `f` without a check for writing before them: 1, 0 allowed (lines 3): {WRITE_ADVICE}");
        let lower = format!("{PATH}: direct file calls in `f`: lower 2 to 1 in `DIRECT` in {LIST}");
        assert_eq!(told(&[(PATH, &[("f", 2)], "why")], &[]), [lower, write]);
        let gone = format!("{PATH}: `g` has no direct write without a check for writing: take it off `DIRECT_WRITES` in {LIST}");
        assert_eq!(told(&[(PATH, &[("f", 1)], "why")], &[(PATH, &[("f", 1), ("g", 1)], "why")]), [gone]);
    }

    #[test]
    fn app_folder_read_still_needs_a_check() {
        assert_eq!(in_function("app_folder_read(|| fs::read(p));"), 1);
        assert_eq!(in_function("app_folder_read(|| { check_read(p)?; fs::read(p) });"), 0);
    }

    #[test]
    fn test_code_reads_files_as_it_likes() {
        let tests = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {\n        fs::read(p).unwrap();\n    }\n}\n#[cfg(test)]\nfn helper() {\n    fs::read(p);\n}\n";
        assert_eq!(found(tests), []);
        assert_eq!(found(&tests.replace("cfg(test)", "cfg(any(test, windows))")), [("helper".to_owned(), vec![10])]);
    }

    #[test]
    fn the_calls_on_the_list_only_get_fewer() {
        let src = "fn f(p: &Path) {\n    fs::metadata(p);\n    fs::read(p);\n}\n";
        let told = |direct: &[Direct<'_>], own: &[(&str, &str)]| problems(&[(PATH, src.to_owned())], direct, &[], own);
        assert_eq!(told(&[(PATH, &[("f", 2)], "why")], &[]), [""; 0]);
        let more =
            |allowed: usize| format!("{PATH}: direct file calls in `f` without a check before them: 2, {allowed} allowed (lines 2, 3): {ADVICE}");
        assert_eq!(told(&[], &[]), [more(0)]);
        assert_eq!(told(&[(PATH, &[("f", 1)], "why")], &[]), [more(1)]);
        assert_eq!(told(&[(PATH, &[("f", 3)], "why")], &[]), [format!("{PATH}: direct file calls in `f`: lower 3 to 2 in `DIRECT` in {LIST}")]);
        let gone = format!("{PATH}: `gone` has no direct file call without a check: take it off `DIRECT` in {LIST}");
        assert_eq!(told(&[(PATH, &[("f", 2), ("gone", 1)], "why")], &[]), [gone]);
    }

    #[test]
    fn a_file_of_the_apps_own_folders_is_not_counted_and_leaves_the_list_with_its_last_call() {
        let told = |src: &str| problems(&[(PATH, src.to_owned())], &[], &[], &[(PATH, "why")]);
        assert_eq!(told("fn f(p: &Path) {\n    fs::read(p);\n}\n"), [""; 0]);
        assert_eq!(told("fn f(p: &Path) {\n    fs::remove_file(p);\n}\n"), [""; 0]);
        assert_eq!(told("fn f() {}\n"), [format!("{PATH}: has no direct file call without a check: take it off `OWN_FILES` in {LIST}")]);
    }

    #[test]
    fn a_function_has_one_row() {
        for list in [DIRECT, DIRECT_WRITES] {
            let mut rows: Vec<_> = list.iter().flat_map(|(path, functions, _)| functions.iter().map(move |(function, _)| (path, function))).collect();
            let all = rows.len();
            rows.sort_unstable();
            rows.dedup();
            assert_eq!(rows.len(), all, "two rows of a function would add their numbers");
        }
    }
}
