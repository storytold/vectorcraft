//! The `shared-state` rule: a test that changes a setting of the whole process while the tests
//! beside it can read it.
//!
//! The pull request gate runs each test in a process of its own. The Windows and FreeBSD runs use
//! `cargo test`, where the tests of one binary are threads of one process and run side by side, so
//! these tests fail only there. The rule reads the calls of [`SETTERS`] in a test, those of a
//! `Drop` it declares included, the [`PREFERENCES`] given to `set_pref` or `prefs.set`, and, in an
//! integration test, `i18n::set_current` with another language than English. The app's unit tests
//! each have a language of their own.
//!
//! In a unit test of an engine crate or of the interface ([`SESSION_CRATES`]) it also reads the changes
//! of the fonts and the Language packs: the calls of [`RAISERS`] and [`USE_FONTS`], the commands of
//! [`FONT_COMMANDS`], the `fontsFolder` and `loadDocumentFonts` preferences, and an open with
//! `loadDocumentFonts` or with `LoadOptions { load_document_fonts: true, … }`. `loadDocumentFonts` set
//! to `false` loads no font and passes. After another of these changes, the documents of every session
//! in the process are laid out again and get a new revision. The tests that compare revisions take no
//! lock. Only a process of its own keeps the change from them.
//!
//! These are not reported:
//!
//! - A test that holds a lock or a guard at the change of another setting than the fonts and the
//!   Language packs in those crates: a local with what a call with the word `steady`, `serial`,
//!   `lock` or `turn` in its name gives, or a local that starts with `_` with what another function
//!   gives (`let _adding = adding_fonts();`). A function in the file has to give a `…Guard` or
//!   lock and give a type of its own. A function from another file must not be named after a folder
//!   or file, or read one of the settings. The local has to hold the guard itself.
//!   `let old = *LOCK.lock().unwrap();` keeps a copy and unlocks. For a change in a `Drop`,
//!   the guard is declared before the value that is dropped, so that it goes away after it, and for
//!   one in a closure that a local holds, it is there where the test uses the closure.
//! - A test that runs in a process of its own (`in_own_process` with the name of that test), as
//!   `shared-color` reads it, an ignored one, and the only test of a file in the `tests` folder itself.
//! - A call that sets the value in use again, such as
//!   `set_hyphenation_exceptions(&hyphenation_exceptions())`. In those crates,
//!   `packs::set_backend` counts a change also then.
//! - A call that the test never runs: in a function or closure that it does not call, a `Drop` of a
//!   type that it does not make, or `stringify!`.
//! - A change made through a function outside the test. `shared-color` reports the color settings.

use super::document_date::Span;
use super::shared_process::{anywhere_in, borrowed, copied, expected_to_fail, idle_hit, ignored, runs_alone, starts_another};
use super::{
    File, Hit, Rule, TestFn, calls_at, contains, enclosing_open, find_all, in_stringify, is_allowed, is_ident, item_at, matching, norm, skip_ws,
    split_args, statement_end, statement_start, words,
};

/// How many functions that a test declares a change is followed through.
const FUEL: usize = 4;

/// The functions that replace a setting of the whole process, and the function that reads it.
const SETTERS: &[(&str, &str)] = &[
    ("set_hyphenation_exceptions", "hyphenation_exceptions"),
    ("set_trim_inner_lobes", "trims_inner_lobes"),
    ("set_rich_black_on_screen_by", "rich_black_on_screen"),
    ("set_user_font_dirs", "user_font_dirs"),
    ("proof::set_view", "view"),
    ("packs::set_backend", "backend"),
    ("safe_mode::set_active", "active"),
    ("safe_mode::set_disabled", "disabled"),
];

const LANGUAGE: &str = "i18n::set_current";

/// The preferences that a session passes on to one of these settings, and the value each setting
/// starts with, both written with their quotes.
const PREFERENCES: &[(&[u8], &str)] = &[(b"\"hyphenationExceptions\"", "\"\""), (b"\"blackOnScreen\"", "\"rich\"")];

/// How the paths of the crates start whose unit tests open documents in sessions: the engine's crates
/// and the interface's.
const SESSION_CRATES: &[&str] = &["crates/engine", "crates/ui-egui"];

/// The functions of the engine and of the text crate that count a change of the fonts or the Language packs. The documents
/// of every session in the process are laid out again after it.
const RAISERS: &[&str] = &["fonts_changed", "packs_changed", "packs::set_backend", "change_language_packs"];

/// The method of the font database that adds fonts for a document. The engine counts a change when
/// that document lets go of them.
const USE_FONTS: &[u8] = b"use_document_fonts";

/// The commands that count one, as `refreshes_fonts` in the engine lists them.
const FONT_COMMANDS: &[&[u8]] = &[
    b"\"text.rescanFonts\"",
    b"\"text.addFontFiles\"",
    b"\"text.useDocumentFonts\"",
    b"\"document.installFont\"",
    b"\"document.removeInstalledFont\"",
    b"\"proof.installPack\"",
    b"\"proof.removePack\"",
];

/// The Additional Fonts Folder preference. A change of it scans the fonts again.
const FONTS_FOLDER: &[u8] = b"\"fontsFolder\"";

/// The preference, and the parameter of an open, that loads the fonts beside a document.
const LOAD_FONTS: &[u8] = b"\"loadDocumentFonts\"";

/// The field of the preferences, and of the options of an open, that holds it.
const LOAD_FIELD: &[u8] = b"load_document_fonts";

pub(super) fn hits(file: &File, allows: &[(usize, Rule)]) -> Vec<Hit> {
    let last = |path: &str| contains(&file.m, path.rsplit("::").next().unwrap_or(path).as_bytes());
    let unit = file.path.contains("/src/");
    let sessions = unit
        && SESSION_CRATES.iter().any(|krate| file.path.starts_with(krate))
        && (RAISERS.iter().any(|path| last(path))
            || [USE_FONTS, LOAD_FIELD].iter().any(|name| contains(&file.m, name))
            || FONT_COMMANDS.iter().any(|command| contains(file.src, command))
            || [FONTS_FOLDER, LOAD_FONTS].iter().any(|key| contains(file.src, key)));
    let sets = || SETTERS.iter().any(|(setter, _)| last(setter)) || PREFERENCES.iter().any(|(key, _)| contains(file.src, key));
    if !sessions && !last(LANGUAGE) && !sets() {
        return vec![];
    }
    // A file in the `tests` folder itself is a program of its own, unless it has modules in other files.
    let inline = |at: usize| file.m[at..].iter().find(|c| matches!(c, b'{' | b';')) == Some(&b'{');
    let program = file.path.split_once("/tests/").is_some_and(|(_, name)| !name.contains('/'))
        && words(&file.m, b"mod", 0, file.m.len()).into_iter().all(inline);
    if !unit && program && file.tests.len() < 2 {
        return vec![];
    }
    let mut hits = vec![];
    for t in file.tests.iter().filter(|t| !ignored(file, t)) {
        let changes = SETTERS.iter().flat_map(|&(setter, reader)| changes(file, t, setter, reader));
        let languages = changes_of_language(file, t).into_iter().filter(|_| !unit);
        let passed_on = PREFERENCES.iter().flat_map(|&(key, start)| preferences(file, t, key, Some(start)));
        let changes = changes.chain(languages).chain(passed_on);
        // A lock does not help a test that starts another one: it does not come to the change.
        let idle = |at: usize| runs(file, t, at, false, false, FUEL).iter().any(|place| starts_another(file, t, place.0));
        let shared = |at: usize, locks: bool| {
            let line = file.lines.of(at);
            let open = |&place: &Span| !runs_alone(file, t, t, place.0) && !(locks && guarded(file, t, t.open, place));
            !is_allowed(allows, Rule::SharedState, line, line)
                && !runs_alone(file, t, t, at)
                && (idle(at) || runs(file, t, at, false, locks, FUEL).iter().any(open))
        };
        let fonts = if sessions { font_changes(file, t) } else { vec![] };
        let (at, note) = if let Some(at) = fonts.into_iter().filter(|&at| shared(at, false)).min() {
            (at, "changes the fonts or Language packs of the whole process, which gives the documents of the tests beside it a new revision")
        } else if let Some(at) = changes.filter(|&at| shared(at, true)).min() {
            (at, "changes a setting of the whole process that the tests beside it read")
        } else {
            continue;
        };
        hits.push(if idle(at) {
            idle_hit(file, t, at, Rule::SharedState)
        } else {
            anywhere_in(file, t, file.hit(at, Rule::SharedState, &t.name, note.to_owned()))
        });
    }
    hits
}

/// The calls of the function `path` in `t`, each with its arguments.
fn calls(file: &File, t: &TestFn, path: &str) -> Vec<(usize, Span)> {
    let m = &file.m;
    let (module, name) = path.rsplit_once("::").unwrap_or(("", path));
    words(m, name.as_bytes(), t.open, t.close)
        .into_iter()
        .filter_map(|at| {
            let open = skip_ws(m, at + name.len());
            let close = matching(m, open).filter(|_| m[open] == b'(')?;
            let head = m[..at].trim_ascii_end();
            // A method and a function that the test declares are others, and `stringify!` calls none.
            let other = head.ends_with(b".") || head.ends_with(b"fn") || !module.is_empty() && !norm_end(head).ends_with(&format!("{module}::"));
            let other = other || in_stringify(m, t.open, t.close, at);
            (!other).then_some((at, (open + 1, close)))
        })
        .collect()
}

/// The path in front of a name, `head` being all the code before it.
fn norm_end(head: &[u8]) -> String {
    let len = head.iter().rev().take_while(|&&c| is_ident(c) || c == b':').count();
    norm(&head[head.len() - len..])
}

/// The calls of `setter` in `t` that do not set what `reader` reads.
fn changes(file: &File, t: &TestFn, setter: &str, reader: &str) -> Vec<usize> {
    let read = format!("{reader}()");
    calls(file, t, setter)
        .into_iter()
        .filter_map(|(at, (from, to))| {
            let same = split_args(&file.m, from, to).first().is_some_and(|&arg| after_path(&file.src_norm(arg), &read) == Some(""));
            (!same).then_some(at)
        })
        .collect()
}

/// What follows `last` in the argument `value`, when that starts with `last`, whatever module its
/// path names, or with a reference to it: not `!last`, or `last` in a part of the value.
fn after_path<'v>(value: &'v str, last: &str) -> Option<&'v str> {
    let value = value.trim_end_matches(',').trim_start_matches('&');
    let (path, rest) = value.split_once(last)?;
    ((path.is_empty() || path.ends_with("::")) && path.bytes().all(|c| is_ident(c) || c == b':')).then_some(rest)
}

/// The calls in `t` that make the interface another language than English. A value without a
/// language in it, such as a local, can be the language in use before.
fn changes_of_language(file: &File, t: &TestFn) -> Vec<usize> {
    let english = |value: &str| {
        let code = after_path(value, "from_code(\"en\")");
        after_path(value, "Lang::EN") == Some("") || code.is_some_and(|rest| rest == ".unwrap()" || rest.starts_with(".expect("))
    };
    calls(file, t, LANGUAGE)
        .into_iter()
        .filter_map(|(at, args)| {
            let value = file.src_norm(args);
            (value.contains("Lang::") && !english(&value)).then_some(at)
        })
        .collect()
}

/// The places of the string `text`, written with its quotes, in the code of `t`.
fn strings(file: &File, t: &TestFn, text: &[u8]) -> Vec<usize> {
    let found = find_all(&file.src[t.open..t.close], text).map(|p| t.open + p);
    found.filter(|&at| file.m[at] == b'"' && !in_stringify(&file.m, t.open, t.close, at)).collect()
}

/// The brackets of the innermost call in `t` with `at` in its arguments. A macro is not a call: the
/// one around `json!({"key": …})` is.
fn call_around(m: &[u8], t: &TestFn, at: usize) -> Option<Span> {
    let mut open = enclosing_open(m, at).filter(|&open| open > t.open)?;
    while m[open] != b'(' || m[..open].trim_ascii_end().ends_with(b"!") {
        open = enclosing_open(m, open).filter(|&open| open > t.open)?;
    }
    Some((open, matching(m, open)?))
}

/// Whether the bracket at `open` holds the arguments of a call that runs a command.
fn runs_command(m: &[u8], open: usize) -> bool {
    let head = m[..open].trim_ascii_end();
    [&b"execute"[..], b"run", b"replay"].iter().any(|run| head.ends_with(run))
}

/// Whether the call runs the command `id`, written with its quotes, as its first argument or after
/// the session.
fn command_is(file: &File, (open, close): Span, id: &str) -> bool {
    runs_command(&file.m, open) && split_args(&file.m, open + 1, close).into_iter().take(2).any(|arg| file.src_norm(arg) == id)
}

/// Whether the test expects the command that `call` runs to fail, and so to change nothing. A
/// `batch` can fail after one of its steps made the change.
fn fails(m: &[u8], call: Span, batch: bool) -> bool {
    !batch && expected_to_fail(m, call)
}

/// Whether the preference key at `at` is in a step that runs `prefs.set`, of the batch whose
/// arguments start at `batch`.
fn batch_sets_pref(file: &File, batch: usize, at: usize) -> bool {
    let m = &file.m;
    let Some(object) = enclosing_open(m, at).filter(|&open| m[open] == b'{') else { return false };
    let values = enclosing_open(m, object).filter(|&open| m[open] == b'{' && file.src_norm((open + 1, object)).ends_with("\"values\":"));
    step_runs(file, batch, values.unwrap_or(object), "\"prefs.set\"")
}

/// The object whose `params` are the object at `at`, which can have a `json!` of its own.
fn with_params(file: &File, at: usize) -> Option<usize> {
    let m = &file.m;
    let outer = enclosing_open(m, at)?;
    let own = m[outer] == b'(' && m[..outer].trim_ascii_end().ends_with(b"json!");
    let step = if own { enclosing_open(m, outer)? } else { outer };
    let head = file.src_norm((step + 1, at));
    let head = if own { head.strip_suffix("json!(")?.trim_end_matches("serde_json::") } else { &head };
    Some(step).filter(|&step| m[step] == b'{' && head.ends_with("\"params\":"))
}

/// Whether the object at `object` is a step of the batch whose arguments start at `batch`, not a
/// value anywhere in the parameters of a step, which the step only stores. Batches cannot nest.
fn is_step(file: &File, batch: usize, object: usize) -> bool {
    let mut around = Some(object);
    while let Some(at) = around.filter(|&at| at > batch) {
        if with_params(file, at).is_some() {
            return false;
        }
        around = enclosing_open(&file.m, at);
    }
    true
}

/// Whether the object at `params` holds the parameters of a step that runs the command `id`,
/// written with its quotes, of the batch whose arguments start at `batch`.
fn step_runs(file: &File, batch: usize, params: usize, id: &str) -> bool {
    let step = with_params(file, params).filter(|&step| is_step(file, batch, step));
    step.and_then(|step| Some((step + 1, matching(&file.m, step)?))).is_some_and(|(from, to)| {
        split_args(&file.m, from, to).into_iter().any(|field| file.src_norm(field).strip_prefix("\"command\":") == Some(id))
    })
}

/// The places in `t` that give the preference `key`, written with its quotes, another value than
/// `off`, or any value without one: `set_pref` with the key, and `prefs.set`.
fn preferences(file: &File, t: &TestFn, key: &[u8], off: Option<&str>) -> Vec<usize> {
    let m = &file.m;
    let sets = |&at: &usize| {
        let Some((open, close)) = call_around(m, t, at) else { return false };
        let batch = command_is(file, (open, close), "\"command.batch\"");
        let command = if batch { batch_sets_pref(file, open, at) } else { command_is(file, (open, close), "\"prefs.set\"") };
        // The `value` beside the `key` of an object, in any order, or what follows the key.
        let object = enclosing_open(m, at).filter(|&open| m[open] == b'{').and_then(|open| Some(file.src_norm((open + 1, matching(m, open)?))));
        let named = object.as_ref().and_then(|object| object.split_once("\"value\":")).map(|(_, value)| value.to_owned());
        let value = named.unwrap_or_else(|| file.src_norm((at + key.len(), close)).trim_start_matches([',', ':']).to_owned());
        (command || m[..open].trim_ascii_end().ends_with(b"set_pref"))
            && !fails(m, (open, close), batch)
            && off.is_none_or(|off| !starts_with_literal(value.strip_prefix("json!(").unwrap_or(&value), off))
    };
    strings(file, t, key).into_iter().filter(sets).collect()
}

/// Whether the value, with the code after it, is the literal `off`: `false}` is `false`, and
/// `false_by_default` and `false || on` are not. A quote is the start of any string.
fn starts_with_literal(value: &str, off: &str) -> bool {
    value.strip_prefix(off).is_some_and(|rest| off.ends_with('"') || rest.is_empty() || rest.starts_with([',', ')', '}']))
}

/// The places in `t`, a unit test of one of [`SESSION_CRATES`], that change the fonts or the Language packs
/// which every document of the process is laid out in: a call of [`RAISERS`], a run of a command of
/// [`FONT_COMMANDS`], also in a batch, the Additional Fonts Folder, and a document opened with the
/// fonts beside it.
fn font_changes(file: &File, t: &TestFn) -> Vec<usize> {
    let m = &file.m;
    let functions = RAISERS.iter().flat_map(|path| calls(file, t, path)).map(|(at, _)| at);
    let uses = words(m, USE_FONTS, t.open, t.close).into_iter().filter(|&at| {
        m[..at].trim_ascii_end().ends_with(b".") && m.get(skip_ws(m, at + USE_FONTS.len())) == Some(&b'(') && !in_stringify(m, t.open, t.close, at)
    });
    let commands = FONT_COMMANDS.iter().flat_map(|command| strings(file, t, command)).filter(|&at| {
        call_around(m, t, at).is_some_and(|(open, close)| {
            let direct = runs_command(m, open) && enclosing_open(m, at) == Some(open) && !expected_to_fail(m, (open, close));
            // An earlier batch step can run before a later one fails. A `command` in the parameters of
            // a step is a value that the step stores.
            let step =
                || file.src_norm((open + 1, at)).ends_with("\"command\":") && enclosing_open(m, at).is_some_and(|object| is_step(file, open, object));
            direct || (command_is(file, (open, close), "\"command.batch\"") && step())
        })
    });
    let opens = strings(file, t, LOAD_FONTS).into_iter().filter(|&at| {
        let Some((open, close)) = call_around(m, t, at) else { return false };
        let head = m[..open].trim_ascii_end();
        let name = &head[head.len() - head.iter().rev().take_while(|&&c| is_ident(c)).count()..];
        // Another step of a batch can store the parameter without opening anything.
        let id = "\"document.open\"";
        let step =
            || command_is(file, (open, close), "\"command.batch\"") && enclosing_open(m, at).is_some_and(|params| step_runs(file, open, params, id));
        let command = command_is(file, (open, close), id) || step();
        let value = file.src_norm((at + LOAD_FONTS.len(), close));
        // `null` leaves the choice to the preference, whose change is found itself, and a string is
        // refused. An open that fails later can have loaded the fonts.
        (command || contains(name, b"open"))
            && value.strip_prefix(':').is_some_and(|value| !["false", "null", "\""].iter().any(|off| starts_with_literal(value, off)))
    });
    let set = words(m, LOAD_FIELD, t.open, t.close).into_iter().filter(|&at| {
        let value = norm(&m[at + LOAD_FIELD.len()..statement_end(m, at)]);
        let assigned = m[..at].trim_ascii_end().ends_with(b".").then(|| value.strip_prefix('=')).flatten();
        // The options of an open: `LoadOptions { load_document_fonts: true, ..Default::default() }`.
        // With `..` and nothing after it, the braces are a pattern, which only reads.
        let options = || {
            enclosing_open(m, at).is_some_and(|open| {
                let pattern = matching(m, open).is_some_and(|close| m[..close].trim_ascii_end().ends_with(b".."));
                let before = m[..open].trim_ascii_end().strip_suffix(b"LoadOptions");
                before.is_some_and(|before| !before.last().is_some_and(|&c| is_ident(c))) && !pattern
            })
        };
        assigned.or_else(|| value.strip_prefix(':').filter(|_| options())).is_some_and(|on| !on.starts_with('=') && !starts_with_literal(on, "false"))
    });
    let folder = preferences(file, t, FONTS_FOLDER, None);
    let load = preferences(file, t, LOAD_FONTS, Some("false"));
    functions.chain(uses).chain(commands).chain(opens).chain(set).chain(folder).chain(load).collect()
}

/// Where `t` runs the code at `at`: from where on a guard has to be there, and until where. Code
/// that `t` never runs has no place, such as the one in a function that it declares and does not
/// call. A `Drop` that it declares runs where a value of its type goes away, which is where the
/// value at `at` does when it is `kept`. Another trait's method can run until the end of `t`. With
/// `locks`, a closure that takes a lock of its own has no place either.
fn runs(file: &File, t: &TestFn, at: usize, kept: bool, locks: bool, fuel: usize) -> Vec<Span> {
    let (m, exec) = (&file.m, &file.exec);
    if exec[at] == m[at] {
        let (start, end) = (skip_ws(exec, statement_start(exec, t.open + 1, at)), statement_end(exec, at));
        // A closure (`let make = || Clear;`) makes the value, or the change, where the test calls it.
        if let Some((name, let_at, value)) = closure_around(exec, t.open + 1, at).filter(|&(_, let_at, _)| !kept || let_at == start) {
            // It can take a lock of its own.
            if locks && !kept && guarded(file, t, value, (at, at)) {
                return vec![];
            }
            let Some(fuel) = fuel.checked_sub(1) else { return vec![] };
            let end = statement_end(exec, let_at);
            let uses = words(exec, name.as_bytes(), end, dropped_at(exec, &name, end, t.close));
            // `s.set()`, `other::set()` and the field in `Frame { set: 1 }` are not the closure `set`.
            let named = |at: usize| {
                !matches!(exec[at - 1], b'.' | b':')
                    && exec.get(skip_ws(exec, at + name.len())) != Some(&b':')
                    && !in_stringify(exec, end, t.close, at)
            };
            let mut uses = uses.into_iter().filter(|&at| named(at)).peekable();
            if kept || uses.peek().is_some() {
                return uses.flat_map(|at| runs(file, t, at, kept, locks, fuel)).collect();
            }
        }
        // A guard can be a part of the value: its `drop` runs before that part goes away.
        return match kept_in(exec, start) {
            Some(name) if kept && name != "_" => vec![(end, dropped_at(exec, &name, end, t.close).max(end))],
            // Something else can hold the value until the end: `resets.push(Clear)`.
            None if kept => vec![(at, t.close)],
            _ => vec![(at, at)],
        };
    }
    let Some(fuel) = fuel.checked_sub(1) else { return vec![] };
    let items = words(m, b"fn", t.open, at).into_iter().chain(words(m, b"macro_rules", t.open, at));
    let items = items.filter_map(|start| item_at(m, start).map(|(name, _, open, close)| (start, name, open, close)));
    let Some((start, name, open, close)) = items.filter(|&(_, _, open, close)| open < at && at < close).max() else { return vec![] };
    let head = enclosing_open(m, start).filter(|&open| open > t.open).map_or(&[][..], |open| &m[statement_start(m, t.open + 1, open)..open]);
    let type_after = |word: &[u8]| {
        let at = words(head, word, 0, head.len()).pop()?;
        let name = head[at + word.len()..].trim_ascii_start();
        Some(&name[..name.iter().take_while(|&&c| is_ident(c)).count()]).filter(|name| !name.is_empty())
    };
    let Some(of) = type_after(b"for") else {
        let own = type_after(b"impl");
        let uses = words(m, name, t.open, t.close).into_iter().filter(|&at| {
            // `Session::new()` runs no `new` of another type.
            let owner = norm_end(&m[..at]);
            let owner = owner.strip_suffix("::").map(|path| path.rsplit("::").next().unwrap_or(path).as_bytes());
            !(start..close).contains(&at) && owner.is_none_or(|owner| owner == b"Self" || own.is_none_or(|own| own == owner))
        });
        // The caller keeps what a function gives it.
        let kept = kept && contains(&m[start..open], b"->");
        return uses.flat_map(|at| runs(file, t, at, kept, locks, fuel)).collect();
    };
    let mut made = words(m, of, t.open, t.close).into_iter().filter(|&at| !declares(m, t.open + 1, at));
    if name != b"drop" || words(head, b"Drop", 0, head.len()).is_empty() {
        return made.next().map(|_| (t.close, t.close)).into_iter().collect();
    }
    made.flat_map(|at| runs(file, t, at, true, locks, fuel)).collect()
}

/// Whether the name at `at` is in the declaration of a type, or in the head of an `impl`.
fn declares(m: &[u8], from: usize, at: usize) -> bool {
    let head = |at: usize| {
        let start = skip_ws(m, statement_start(m, from, at));
        let words = m[start..at].split(|c| !is_ident(*c));
        words.into_iter().any(|word| [&b"struct"[..], b"enum", b"type", b"impl"].contains(&word))
    };
    let block = enclosing_open(m, at).filter(|&open| open > from && m[open] == b'{');
    let fields = block.is_some_and(|open| {
        let start = skip_ws(m, statement_start(m, from, open));
        [&b"struct"[..], b"enum"].iter().any(|word| !words(m, word, start, open).is_empty())
    });
    head(at) || fields
}

/// The local that holds the innermost closure with `at` in it, after `from`, with where its `let` and
/// its value start. A closure given to a call is not one: `let done = run(|| …);`.
fn closure_around(m: &[u8], from: usize, at: usize) -> Option<(String, usize, usize)> {
    let mut inner = at;
    loop {
        let start = skip_ws(m, statement_start(m, from, inner));
        if let Some(name) = kept_in(m, start).filter(|name| !name.is_empty() && name != "_")
            && let Some(equals) = m[start..inner].iter().position(|&c| c == b'=')
        {
            let value = skip_ws(m, start + equals + 1);
            let given = &m[value..inner.max(value)];
            if given.strip_prefix(b"move").map_or(given, <[u8]>::trim_ascii_start).starts_with(b"|") {
                return Some((name, start, value));
            }
        }
        inner = enclosing_open(m, inner).filter(|&open| open >= from)?;
    }
}

/// The `{` of the innermost braces around `at`.
fn enclosing_brace(m: &[u8], at: usize) -> Option<usize> {
    let mut open = enclosing_open(m, at)?;
    while m[open] != b'{' {
        open = enclosing_open(m, open)?;
    }
    Some(open)
}

/// The statement after `from` with `at` in it. The statement with a struct literal is the one of its
/// fields too (`let _reset = Reset { _lock: LOCK.lock().unwrap() };`), and an `if`, `for`, `while` or
/// `match` ends with its last block.
fn statement(m: &[u8], from: usize, at: usize) -> Span {
    let mut inner = at;
    let start = loop {
        let start = skip_ws(m, statement_start(m, from, inner));
        // A field in front of `inner`: a name with one `:`.
        let text = m[start..inner].trim_ascii_start();
        let text = text.strip_prefix(b",").map_or(text, <[u8]>::trim_ascii_start);
        let name = text.iter().take_while(|&&c| is_ident(c)).count();
        let after = text[name..].trim_ascii_start();
        let field = name > 0 && after.starts_with(b":") && !after.starts_with(b"::");
        match enclosing_brace(m, inner).filter(|&open| field && open >= from) {
            Some(open) => inner = open,
            None => break start,
        }
    };
    let block = enclosing_brace(m, start).and_then(|open| matching(m, open)).unwrap_or(m.len());
    let mut end = statement_end(m, start).min(block);
    let word = &m[start..start + m[start..].iter().take_while(|&&c| is_ident(c)).count()];
    if [&b"if"[..], b"for", b"while", b"match"].contains(&word) {
        let mut at = start;
        while at < end {
            let Some(close) = matching(m, at) else {
                at += 1;
                continue;
            };
            let next = m[close + 1..end.max(close + 1)].trim_ascii_start();
            // `if let Fake { lock } = …` has braces in its pattern, and `if unsafe { … } && … {` in its
            // condition.
            let goes_on = [&b"else"[..], b"in ", b"&&"].iter().any(|word| next.starts_with(word))
                || next.first().is_some_and(|c| matches!(c, b'=' | b'|' | b'.' | b'{'));
            if m[at] == b'{' && !goes_on {
                end = close + 1;
            }
            at = close + 1;
        }
    }
    (start, end)
}

/// The local that the statement at `from` declares.
fn kept_in(m: &[u8], from: usize) -> Option<String> {
    let name = m[from..].strip_prefix(b"let ").map(|rest| rest.strip_prefix(b"mut ").unwrap_or(rest))?;
    Some(String::from_utf8_lossy(&name[..name.iter().take_while(|&&c| is_ident(c)).count()]).into_owned())
}

/// Where the local `name`, declared in the statement that ends at `end`, goes away: at its `drop`,
/// or at the end of its block.
fn dropped_at(m: &[u8], name: &str, end: usize, to: usize) -> usize {
    let block = enclosing_open(m, end).and_then(|open| matching(m, open)).unwrap_or(to);
    let drops = words(m, b"drop", end, block).into_iter().filter(|&at| {
        let open = skip_ws(m, at + "drop".len());
        matching(m, open).is_some_and(|close| norm(&m[open + 1..close]) == name) && !in_stringify(m, end, block, at)
    });
    drops.min().unwrap_or(block)
}

/// Whether the call of the name at `at`, in the statement `from..end`, gives the local of that
/// statement what it returns: not a part or a copy of it, which leaves the guard to the statement.
fn whole(m: &[u8], at: usize, (from, end): Span) -> bool {
    let name = |at: usize| at + m[at..].iter().take_while(|&&c| is_ident(c)).count();
    let Some(mut after) = matching(m, skip_ws(m, name(at))).map(|close| skip_ws(m, close + 1)) else { return true };
    // `.unwrap()`, `?` and `.await` hand on the guard.
    while after < end {
        let method = skip_ws(m, after + 1);
        let called = &m[method..name(method)];
        after = match m[after] {
            b'?' => skip_ws(m, after + 1),
            b'.' if called == b"await" => skip_ws(m, name(method)),
            b'.' if [&b"unwrap"[..], b"expect", b"unwrap_or_else", b"ok", b"map_err"].contains(&called) => {
                let Some(close) = matching(m, skip_ws(m, name(method))) else { return false };
                skip_ws(m, close + 1)
            }
            b'.' | b'[' => return false,
            _ => break,
        };
    }
    // The start of the expression: `crate::LOCK.get_or_init(…)` in front of `.lock()`.
    let mut start = at;
    loop {
        let before = m[from..start].trim_ascii_end();
        start = match before.last() {
            Some(b'.') => from + before[..before.len() - 1].trim_ascii_end().len(),
            Some(b')') => match enclosing_open(m, from + before.len() - 1).filter(|&open| open > from) {
                Some(open) => open,
                None => break,
            },
            Some(&c) if before.len() == start - from && (is_ident(c) || c == b':') => start - 1,
            _ => break,
        };
    }
    let before = &m[from..start];
    // `count(&LOCK.lock().unwrap())` lends the guard to the call.
    let lent = borrowed(before) && enclosing_open(m, start).is_some_and(|open| open > from);
    !copied(before) && !lent
}

/// Whether `t` can hold back the tests beside it from `from` to `to`: after `since`, it holds what
/// something that locks gives it, or what a function gives it in a local that starts with `_`.
fn guarded(file: &File, t: &TestFn, since: usize, (from, to): Span) -> bool {
    let m = &file.exec;
    let named = |name: &str, parts: &[&str]| name.to_ascii_lowercase().trim_end_matches('!').split('_').any(|part| parts.contains(&part));
    let locking = |from: usize, to: usize| {
        calls_at(m, from, to).into_iter().filter(|(_, name, _)| named(name, &["lock", "locked", "steady", "serial", "turn"]))
    };
    // Whether the statement with `at` in it is still there at `to`, such as the call in
    // `locked(|| …)`.
    let around = |at: usize| {
        let (start, end) = statement(m, t.open + 1, at);
        (start..end).contains(&to)
    };
    // Whether that statement keeps what the call at `at` gives in a local until `to`.
    let kept = |at: usize| {
        let (start, end) = statement(m, t.open + 1, at);
        // `Reset { _lock: LOCK.lock().unwrap() }.old` leaves the guard to the statement.
        let literal = enclosing_brace(m, at).filter(|&open| open > start).and_then(|open| matching(m, open));
        let used_up = literal.is_some_and(|close| m.get(skip_ws(m, close + 1)) == Some(&b'.'));
        kept_in(m, start).filter(|name| name != "_" && !used_up && dropped_at(m, name, end, t.close) >= to && whole(m, at, (start, end)))
    };
    let head = |open: usize| norm(&m[statement_start(m, 0, open)..open]);
    let takes_self = |name: &str, open: usize| {
        let head = head(open);
        let params = head.split_once(&format!("fn{name}")).and_then(|(_, rest)| rest.split_once('('));
        params.and_then(|(_, params)| params.split([',', ')', ':']).next()).is_some_and(|first| first.ends_with("self"))
    };
    // Whether a function (or `method`) of the file with this name gives a guard, or a type that can
    // hold a lock. When its name does not say so, it has to take the lock too.
    let own = |name: &str, method: bool, says_so: bool| {
        let own = words(m, b"fn", 0, m.len()).into_iter().filter_map(|at| item_at(m, at));
        let mut own = own.filter(|&(own, _, open, _)| own == name.as_bytes() && takes_self(name, open) == method).peekable();
        own.peek()?;
        Some(own.any(|(_, _, open, close)| {
            let head = head(open);
            let given = head.rsplit_once("->").map_or("", |(_, given)| given).trim_start_matches('(');
            let last = given.split('<').next().and_then(|path| path.rsplit("::").next()).unwrap_or_default();
            let holds = given.starts_with("impl") || last.starts_with(|c: char| c.is_ascii_uppercase()) && last != "String";
            given.contains("Guard") || holds && (says_so || locking(open, close).next().is_some())
        }))
    };
    // One of another file can.
    let guards = |name: &str| own(name, false, false).unwrap_or_else(|| !["dir", "folder", "temp", "file"].iter().any(|part| name.contains(part)));
    // `let was = s.guides_locked();` keeps a value, not a guard.
    let gives = |name: &str, method: bool, local: &str| {
        let guard = || !method || local.starts_with('_') || !named(name, &["locked"]);
        method && name == "lock" || own(name, method, true).unwrap_or_else(guard)
    };
    locking(since, from).any(|(at, name, method)| around(at) || kept(at).is_some_and(|local| gives(&name, method, &local)))
        || words(m, b"let", since, from).into_iter().any(|at| {
            let start = skip_ws(m, at + "let".len());
            let start = if m[start..].starts_with(b"mut ") { skip_ws(m, start + "mut ".len()) } else { start };
            let name = start + m[start..].iter().take_while(|&&c| is_ident(c)).count();
            let equals = skip_ws(m, name);
            // What it gives has to be there before the change.
            if m[start] != b'_' || m.get(equals) != Some(&b'=') || statement_end(m, equals) >= from {
                return false;
            }
            // A call of a function (`fonts_steady()`, `Guard::new()`), not a value of a type that
            // the test makes itself (`Clear`, `Reset(before)`).
            let value = skip_ws(m, equals + 1);
            let open = value + m[value..].iter().take_while(|&&c| is_ident(c) || c == b':').count();
            let callee = String::from_utf8_lossy(&m[value..open]);
            let name = callee.rsplit("::").next().filter(|_| m.get(open) == Some(&b'(')).unwrap_or_default();
            // `Session::new()` holds nothing back, and neither does the value in use before.
            let made = ["new", "default"].contains(&name) && !["Guard", "Lock"].iter().any(|part| callee.contains(part));
            let read = name == "current" || SETTERS.iter().any(|&(_, reader)| reader == name);
            name.starts_with(|c: char| c.is_ascii_lowercase())
                && !made
                && !read
                && !callee.contains("Dir::")
                && guards(name)
                && kept(open - name.len()).is_some()
        })
}

#[cfg(test)]
mod tests {
    use super::super::shared_process::STARTS_ANOTHER;
    use super::super::{Ctx, finish, lint_file, touches};

    fn found(path: &str, src: &str) -> Vec<(usize, String)> {
        let hits = lint_file(path, src, &Ctx::default());
        hits.into_iter().filter(|h| h.rule.id() == "shared-state").map(|h| (h.line, h.test)).collect()
    }

    /// The lines of the hits in a unit test with `body`.
    fn unit(body: &str) -> Vec<usize> {
        found("crates/x/src/tests.rs", &format!("#[test]\nfn t() {{\n{body}\n}}\n")).into_iter().map(|(line, _)| line).collect()
    }

    const CLEAR: &str = "struct Clear;\nimpl Drop for Clear {\nfn drop(&mut self) {\nvectorcraft_text::set_hyphenation_exceptions(\"\");\n}\n}\n\
         let _clear = Clear;\n";

    /// [`CLEAR`] with a function that makes the value, which nothing calls yet.
    const MAKE: &str = "struct Clear;\nimpl Drop for Clear {\nfn drop(&mut self) {\nvectorcraft_text::set_hyphenation_exceptions(\"\");\n}\n}\n\
         fn make() -> Clear {\nClear\n}\n";

    #[test]
    fn a_changed_setting_without_a_guard_is_found() {
        for (body, line) in [
            (format!("{CLEAR}set_pref(&mut s, \"hyphenationExceptions\", json!(\"a-b\"));"), 6),
            ("vectorcraft_render::proof::set_view(cmyk());\nassert_eq!(drawn(), 1);".to_owned(), 3),
            ("let _ = made();\nlet _reset = Reset(1);\nsafe_mode::set_active(Some(Source::Flag));".to_owned(), 5),
            ("packs::set_backend(Some(fake.clone()));\nassert!(offered());".to_owned(), 3),
            ("set_pref(&mut s, \"hyphenationExceptions\", json!(\"\"));\nset_pref(&mut s, \"hyphenationExceptions\", json!(\"a-b\"));".to_owned(), 4),
            ("s.execute(\"prefs.set\", &json!({\"key\": \"hyphenationExceptions\", \"value\": \"a-b\"})).unwrap();".to_owned(), 3),
            ("vectorcraft_render::set_rich_black_on_screen_by(false, Setter::unique());".to_owned(), 3),
            (
                "app.run(\"prefs.set\", json!({\"key\": \"blackOnScreen\", \"value\": \"rich\"})).unwrap();\n\
                 app.run(\"prefs.set\", json!({\"key\": \"blackOnScreen\", \"value\": \"accurate\"})).unwrap();"
                    .to_owned(),
                4,
            ),
            ("s.execute(\"prefs.set\", &json!({\"values\": {\"blackOnScreen\": other}})).unwrap();".to_owned(), 3),
            ("let _dir = tempfile::tempdir().unwrap();\nproof::set_view(cmyk());".to_owned(), 4),
            ("let _session = Session::new();\nproof::set_view(cmyk());".to_owned(), 4),
            ("proof::set_view(cmyk());\nlet _serial = serial();".to_owned(), 3),
            ("drop(LOCK.lock().unwrap());\nproof::set_view(cmyk());".to_owned(), 4),
            ("let _ = LOCK.lock().unwrap();\nproof::set_view(cmyk());".to_owned(), 4),
            ("let one = LOCK.lock().unwrap();\ndrop(one);\nproof::set_view(cmyk());".to_owned(), 5),
            ("{\nlet _one = serial();\n}\nproof::set_view(cmyk());".to_owned(), 6),
            ("{\nlet _one = serial();\nproof::set_view(cmyk());\n}\nproof::set_view(rgb());".to_owned(), 7),
            (format!("let one = LOCK.lock().unwrap();\n{CLEAR}drop(one);"), 7),
            (format!("let one = LOCK.lock().unwrap();\n{CLEAR}let _text = stringify!(drop(_clear));\ndrop(one);"), 7),
            // The guard, declared after the value that is dropped, goes away before it.
            (format!("{CLEAR}let fonts = steady_fonts(db);"), 6),
            (format!("{CLEAR}let _serial = LOCK.lock().unwrap();"), 6),
            // The local holds a copy or a part of what is locked, not the guard.
            ("let old = *LOCK.lock().unwrap();\nproof::set_view(cmyk());".to_owned(), 4),
            ("let old = LOCK.lock().unwrap().clone();\nproof::set_view(cmyk());".to_owned(), 4),
            ("let old = count(&LOCK.lock().unwrap());\nproof::set_view(cmyk());".to_owned(), 4),
            ("let _previous = hyphenation_exceptions();\nset_hyphenation_exceptions(\"a-b\");".to_owned(), 4),
            ("let time = clock();\nproof::set_view(cmyk());".to_owned(), 4),
            // Not the value in use, but another one made from it.
            ("set_trim_inner_lobes(!trims_inner_lobes());".to_owned(), 3),
            ("fn set() {\nproof::set_view(cmyk());\n}\nset();".to_owned(), 4),
            ("let _ = catch_unwind(|| {\nproof::set_view(cmyk());\n});".to_owned(), 4),
            ("let _done = set_pref(&mut s, \"hyphenationExceptions\", json!(\"a-b\"));".to_owned(), 3),
            (CLEAR.replace("let _clear = Clear;", "let make = || Clear;\nlet _clear = make();\nlet _serial = LOCK.lock().unwrap();"), 6),
            // The value that a function of the test makes goes away after the guard.
            (format!("{MAKE}let serial = LOCK.lock().unwrap();\nlet _clear = make();\ndrop(serial);"), 6),
            (format!("{MAKE}let serial = LOCK.lock().unwrap();\nlet mut resets = vec![];\nresets.push(Clear);\ndrop(serial);"), 6),
            ("let was = s.guides_locked();\nproof::set_view(cmyk());".to_owned(), 4),
            ("let old = Reset { old: 1, _lock: LOCK.lock().unwrap() }.old;\nproof::set_view(cmyk());".to_owned(), 4),
            // The guard goes away with the block of the `if`.
            ("if let Ok(mut seen) = SEEN.lock() {\nseen.push(1);\n}\nproof::set_view(cmyk());".to_owned(), 6),
            // The closure runs after the guard is gone.
            ("let serial = LOCK.lock().unwrap();\nlet set = || proof::set_view(cmyk());\ndrop(serial);\nset();".to_owned(), 4),
            ("impl Plugin for Fake {\nfn run(&self) {\nproof::set_view(cmyk());\n}\n}\ns.add(Fake);".to_owned(), 5),
        ] {
            assert_eq!(unit(&body), [line], "{body}");
        }
        let language = "#[test]\nfn a() {\ni18n::set_current(Lang::from_code(\"de\").unwrap());\nassert_eq!(tr(\"Open\"), \"X\");\n}\n";
        let other = "#[test]\nfn b() {\nassert_eq!(tr(\"Open\"), \"Open\");\n}\n";
        assert_eq!(found("crates/x/tests/menu.rs", &format!("{language}{other}")), [(3, "a".to_owned())]);
        assert_eq!(found("crates/x/tests/menu.rs", language), [], "the only test of its process");
        assert_eq!(found("crates/x/tests/it/menu.rs", language), [(3, "a".to_owned())], "a module of a program with other tests");
        assert_eq!(found("crates/x/tests/menu.rs", &format!("mod other;\n{language}")), [(4, "a".to_owned())], "a program with modules");
        let helpers = format!("mod helpers {{\npub fn one() {{}}\n}}\n{language}");
        assert_eq!(found("crates/x/tests/menu.rs", &helpers), [], "the only test of a file with a module in it");
        let file = |guard: &str| format!("{guard}#[test]\nfn t() {{\nlet _turn = one();\nproof::set_view(cmyk());\n}}\n");
        let own = "fn one() -> RwLockWriteGuard<'static, ()> {\nFONTS.write().unwrap()\n}\n";
        assert_eq!(found("crates/x/src/tests.rs", &file(own)), [], "a function that locks");
        let value = file("fn one() -> u8 {\n*LOCK.lock().unwrap()\n}\n");
        assert_eq!(found("crates/x/src/tests.rs", &value), [(7, "t".to_owned())], "one that keeps no lock");
        let named =
            |given: &str| format!("fn turn() -> {given} {{\none()\n}}\n#[test]\nfn t() {{\nlet one = turn();\nproof::set_view(cmyk());\n}}\n");
        assert_eq!(found("crates/x/src/tests.rs", &named("f64")), [(7, "t".to_owned())], "a number with the name of a guard");
        assert_eq!(found("crates/x/src/tests.rs", &named("crate::testing::Turn")), [], "a type that can hold a lock");
        let method = format!("impl History {{\nfn turn(&self) -> u64 {{\n1\n}}\n}}\n{}", named("(Turn, FontDb)"));
        assert_eq!(found("crates/x/src/tests.rs", &method), [], "a method is another function");
        assert_eq!(found("crates/x/src/tests.rs", &format!("{language}{other}")), [], "a unit test has a language of its own");
    }

    #[test]
    fn a_guarded_change_and_the_value_in_use_pass() {
        for body in [
            format!("let _adding = adding_fonts();\n{CLEAR}"),
            format!("let _serial = LOCK.lock().unwrap();\n{CLEAR}"),
            "let mut one = LOCK.lock().unwrap();\nproof::set_view(cmyk());\ndrop(one);".to_owned(),
            "with_lock(|| {\nproof::set_view(cmyk());\n});".to_owned(),
            format!("let _guard = crate::testutil::Inputs::changing();\n{CLEAR}"),
            format!("let fonts = steady_fonts(db);\n{CLEAR}"),
            format!("let one = LOCK.lock().unwrap();\n{CLEAR}drop(_clear);\ndrop(one);"),
            "let one = &mut *LOCK.lock().unwrap();\nproof::set_view(cmyk());".to_owned(),
            "let one = LOCK.lock().unwrap_or_else(PoisonError::into_inner);\nproof::set_view(cmyk());".to_owned(),
            "let _one = serial!();\nproof::set_view(cmyk());".to_owned(),
            "if let Ok(_one) = LOCK.lock() {\nproof::set_view(cmyk());\n}".to_owned(),
            "let _reset = Reset { old: 1, _lock: LOCK.lock().unwrap() };\nproof::set_view(cmyk());".to_owned(),
            "for Case { view, name } in CASES.lock().unwrap().iter() {\nproof::set_view(view);\n}".to_owned(),
            "let turn = GATE.turn();\nproof::set_view(cmyk());\ndrop(turn);".to_owned(),
            "let serial = serial();\nlet view = || proof::set_view(cmyk());\nview();\ndrop(serial);\nassert_eq!(frame, Frame { view: 1 });".to_owned(),
            "let set = || proof::set_view(cmyk());\nlet _serial = serial();\nset();".to_owned(),
            "let set = || {\nlet _one = serial();\nproof::set_view(cmyk());\n};\nset();".to_owned(),
            CLEAR.replace("let _clear = Clear;", "let _clear = Clear(LOCK.lock().unwrap());"),
            format!("{MAKE}let serial = LOCK.lock().unwrap();\nlet clear = make();\ndrop(clear);\ndrop(serial);"),
            CLEAR.replace("let _clear = Clear;", "let make = || Clear;\nlet _serial = LOCK.lock().unwrap();\nlet _clear = make();"),
            "impl Fake {\nfn new() -> Fake {\nproof::set_view(cmyk());\nFake\n}\n}\nlet s = Session::new();\nlet _one = serial();\nlet fake = Fake::new();"
                .to_owned(),
            // The test runs none of these.
            "let text = stringify!(proof::set_view(cmyk()));".to_owned(),
            "let text = stringify!(set_pref(&mut s, \"hyphenationExceptions\", json!(\"a-b\")));".to_owned(),
            "fn set() {\nproof::set_view(cmyk());\n}".to_owned(),
            "let _set = || proof::set_view(cmyk());".to_owned(),
            CLEAR.replace("let _clear = Clear;", "let clear = 1;"),
            format!("if !crate::tests::in_own_process(\"t\") {{\nreturn;\n}}\n{CLEAR}"),
            "vectorcraft_text::set_hyphenation_exceptions(&vectorcraft_text::hyphenation_exceptions());".to_owned(),
            "vectorcraft_render::set_rich_black_on_screen_by(vectorcraft_render::rich_black_on_screen(), Setter::unique());".to_owned(),
            "view.set_active(None);\nregistry::set_active(None);\nset_view(1);".to_owned(),
            "s.execute(\"prefs.get\", &json!({\"key\": \"hyphenationExceptions\"})).unwrap();".to_owned(),
            "s.execute(\"prefs.set\", &json!({\"key\": \"hyphenationExceptions\", \"value\": 1})).unwrap_err();".to_owned(),
            "s.execute(\"prefs.set\", &json!({\"key\": \"blackOnScreen\", \"value\": \"rich\"})).unwrap();".to_owned(),
            "s.execute(\"prefs.set\", &json!({\"values\": {\"blackOnScreen\": \"rich\", \"blackOutput\": \"accurate\"}})).unwrap();".to_owned(),
        ] {
            assert!(unit(&body).is_empty(), "{body}");
        }
        let english = "#[test]\nfn a() {\ni18n::set_current(i18n::Lang::EN);\n}\n#[test]\nfn b() {\ni18n::set_current(i18n::Lang::EN);\n}\n";
        assert_eq!(found("crates/x/tests/menu.rs", english), []);
        let restored = english.replace("i18n::Lang::EN", "before");
        assert_eq!(found("crates/x/tests/menu.rs", &restored), [], "the language in use before");
        let code = english.replace("i18n::Lang::EN", "Lang::from_code(\"en\").unwrap()");
        assert_eq!(found("crates/x/tests/menu.rs", &code), [], "English by its code");
        let ignored = format!("#[test]\n#[ignore = \"slow\"]\nfn t() {{\n{CLEAR}}}\n");
        assert_eq!(found("crates/x/src/tests.rs", &ignored), []);
    }

    /// The lines of the hits in a unit test of an engine crate with `body`.
    fn engine(body: &str) -> Vec<usize> {
        let src = format!("#[test]\nfn t() {{\n{body}\n}}\n");
        found("crates/engine-tests-files/src/tests/fontlist.rs", &src).into_iter().map(|(line, _)| line).collect()
    }

    #[test]
    fn a_change_of_the_fonts_in_an_engine_crate_needs_its_own_process() {
        for (body, line) in [
            ("let _steady = steady_fonts(db);\ns.execute(\"text.rescanFonts\", &json!({})).unwrap();", 4),
            ("let _turn = packs_lock();\npacks::set_backend(Some(fake));", 4),
            ("let _turn = packs_lock();\npacks::set_backend(packs::backend());", 4),
            ("let changing = std::thread::spawn(|| vectorcraft_text::hyphen::change_language_packs(|| ()));", 3),
            ("use vectorcraft_text::hyphen::change_language_packs;\nchange_language_packs(|| ());", 4),
            ("let loaded = run(&mut s, \"text.useDocumentFonts\", json!({}));", 3),
            ("s.execute(\"command.batch\", &json!({\"commands\": [{\"command\": \"text.rescanFonts\"}]})).unwrap();", 3),
            ("s.execute(\"prefs.set\", &json!({\"key\": \"fontsFolder\", \"value\": dir})).unwrap();", 3),
            // The preferences the session starts with can name a folder.
            ("s.execute(\"prefs.set\", &json!({\"key\": \"fontsFolder\", \"value\": \"\"})).unwrap();", 3),
            // The batch can fail after the fonts are read again.
            ("s.execute(\"command.batch\", &json!({\"commands\": [{\"command\": \"text.rescanFonts\"}, {\"command\": \"no\"}]})).unwrap_err();", 3),
            (
                "s.execute(\"command.batch\", &json!({\"commands\": [
{\"command\": \"prefs.set\", \"params\": {\"key\": \"fontsFolder\", \"value\": dir}},
{\"command\": \"no\"}
]})).unwrap_err();",
                4,
            ),
            (
                "s.execute(\"command.batch\", &json!({\"commands\": [
{\"command\": \"prefs.set\", \"params\": {\"values\": {\"fontsFolder\": dir}}}
]})).unwrap();",
                4,
            ),
            (
                "s.execute(\"command.batch\", &json!({\"commands\": [
{\"command\": \"prefs.get\", \"params\": {\"key\": \"fontsFolder\"}},
{\"params\": {\"key\": \"fontsFolder\", \"value\": dir}, \"command\": \"prefs.set\"}
]})).unwrap();",
                5,
            ),
            ("s.execute(\"proof.removePack\", &json!({\"locale\": \"sv\"})).unwrap();", 3),
            ("let mut used = |on: bool| {\ns.prefs.load_document_fonts = on;\nreopen(&mut s, 0)\n};\nused(true);", 4),
            ("run(&mut s, \"prefs.set\", json!({\"key\": \"loadDocumentFonts\", \"value\": true}));", 3),
            ("run(&mut s, \"prefs.set\", json!({\"value\": true, \"key\": \"loadDocumentFonts\"}));", 3),
            ("set_pref(&mut s, \"loadDocumentFonts\", json!(true));", 3),
            ("set_pref(&mut s, \"loadDocumentFonts\", json!(false_by_default));", 3),
            ("s.execute(\"document.open\", &json!({\"path\": path, \"loadDocumentFonts\": false_by_default})).unwrap();", 3),
            ("s.execute(\"document.open\", &json!({\"path\": path, \"loadDocumentFonts\": null_or_on})).unwrap();", 3),
            ("let opts = LoadOptions { load_document_fonts: true, ..Default::default() };\nload_with(\"a.svg\", &bytes, &opts).unwrap();", 3),
            ("load_with(\"a.svg\", &bytes, &LoadOptions { native: true, load_document_fonts: on }).unwrap();", 3),
            ("let read = |on| read_for_open(\"a.svg\", &json!({\"loadDocumentFonts\": on})).unwrap();\nread(true);", 3),
            ("s.execute(\"document.open\", &json!({\"path\": path, \"loadDocumentFonts\": true})).unwrap();", 3),
            // An open that is canceled can have loaded the fonts.
            ("s.execute(\"document.open\", &json!({\"path\": path, \"loadDocumentFonts\": true})).unwrap_err();", 3),
            (
                "s.execute(\"command.batch\", &json!({\"commands\": [
{\"command\": \"document.open\", \"params\": {\"path\": path, \"loadDocumentFonts\": true}},
{\"command\": \"no\"}
]})).unwrap_err();",
                4,
            ),
            (
                "s.execute(\"command.batch\", &json!({\"commands\": [
{\"command\": \"document.open\", \"params\": json!({\"path\": path, \"loadDocumentFonts\": true})}
]})).unwrap();",
                4,
            ),
            // The first step only stores its commands. The second one runs.
            (
                "s.execute(\"command.batch\", &json!({\"commands\": [
{\"command\": \"actionStudio.setParams\", \"params\": {\"commands\": [{\"command\": \"text.rescanFonts\"}]}},
json!({\"command\": \"text.rescanFonts\"})
]})).unwrap();",
                5,
            ),
            ("s.replay(\"text.rescanFonts\", &json!({})).unwrap();", 3),
            ("assert!(db.use_document_fonts(user, faces));", 3),
            ("lay_out(&mut doc, |_| {\ncrate::cmd::fonts::fonts_changed();\n});", 4),
            ("let _turn = packs_lock();\nlet set = || {\nlet _one = serial();\nfonts_changed();\n};\nset();", 6),
            // The change is before the test starts its process.
            ("fonts_changed();\nif !super::in_own_process(\"t\") {\nreturn;\n}", 3),
            // The lock is enough for the first change only.
            ("let _serial = serial();\nset_hyphenation_exceptions(\"a-b\");\nfonts_changed();", 5),
        ] {
            assert_eq!(engine(body), [line], "{body}");
        }
    }

    /// `t` starts the test it names and returns, so nothing after the guard runs for `t`.
    #[test]
    fn a_guard_for_another_test_does_not_count() {
        let told = |path: &str, name: &str, body: &str| -> Vec<(usize, String)> {
            let src = format!("#[test]\nfn t() {{\nif !super::in_own_process(\"{name}\") {{\nreturn;\n}}\n{body}\n}}\n");
            let hits = lint_file(path, &src, &Ctx::default());
            hits.into_iter().filter(|hit| hit.rule.id() == "shared-state").map(|hit| (hit.line, hit.note)).collect()
        };
        for (path, body, line) in [
            ("crates/x/src/tests.rs", "proof::set_view(cmyk());", 6),
            ("crates/x/src/tests.rs", "let _serial = serial();\nproof::set_view(cmyk());", 7),
            ("crates/x/src/tests.rs", "let set = || proof::set_view(cmyk());\nset();", 6),
            ("crates/x/src/tests.rs", "let set = || {\nlet _one = serial();\nproof::set_view(cmyk());\n};\nset();", 8),
            ("crates/engine-tests-files/src/tests/fontlist.rs", "s.execute(\"text.rescanFonts\", &json!({})).unwrap();", 6),
        ] {
            let found = told(path, "tests::other", body);
            assert_eq!(found.len(), 1, "{body}: {found:?}");
            assert!(found[0].0 == line && found[0].1.starts_with(STARTS_ANOTHER), "{body}: {found:?}");
            let name = if path.ends_with("/fontlist.rs") { "tests::fontlist::t" } else { "tests::t" };
            assert_eq!(told(path, name, body), [], "its own name: {body}");
        }
    }

    #[test]
    fn unchanged_fonts_and_a_process_of_its_own_pass() {
        for body in [
            "if !super::in_own_process(\"t\") {\nreturn;\n}\npacks::set_backend(Some(fake));\ns.execute(\"text.rescanFonts\", &json!({})).unwrap();",
            "assert!(s.execute(\"text.useDocumentFonts\", &json!({})).is_err_and(|e| e.to_string().contains(\"no Fonts folder\")));",
            "s.execute(\"text.useDocumentFonts\", &json!({})).unwrap_err();",
            "s.execute(\"document.open\", &json!({\"path\": path, \"loadDocumentFonts\": false})).unwrap();",
            "s.execute(\"document.open\", &json!({\"path\": path, \"loadDocumentFonts\": null})).unwrap();",
            "s.execute(\"document.open\", &json!({\"path\": path, \"loadDocumentFonts\": \"yes\"})).unwrap_err();",
            "s.execute(\"prefs.set\", &json!({\"key\": \"loadDocumentFonts\", \"value\": false})).unwrap();",
            "s.execute(\"prefs.set\", &json!({\"value\": false, \"key\": \"loadDocumentFonts\"})).unwrap();",
            "set_pref(&mut s, \"loadDocumentFonts\", json!(false));",
            "let opts = LoadOptions { load_document_fonts: false, ..Default::default() };",
            "load_with(\"a.svg\", &bytes, &LoadOptions { native: true, load_document_fonts: false }).unwrap();",
            "assert!(matches!(opts, LoadOptions { load_document_fonts: true, .. }));",
            "let kept = Kept { load_document_fonts: true };",
            "let shown = PreviewLoadOptions { load_document_fonts: true };",
            "s.execute(\"prefs.get\", &json!({\"key\": \"fontsFolder\"})).unwrap();",
            "assert_eq!(steps(&s), [json!({\"command\": \"text.rescanFonts\"})]);",
            "s.execute(\"command.describe\", &json!({\"id\": \"text.rescanFonts\"})).unwrap();",
            "s.execute(\"actionStudio.setParams\", &json!({\"command\": \"text.rescanFonts\"})).unwrap();",
            "s.execute(\"actionStudio.setParams\", &json!({\"loadDocumentFonts\": true})).unwrap();",
            // A batch step that stores the parameters of an open, or a command, runs neither.
            "s.execute(\"command.batch\", &json!({\"commands\": [
{\"command\": \"actionStudio.setParams\", \"params\": {\"id\": 1, \"params\": {\"loadDocumentFonts\": true}}},
{\"command\": \"document.open\", \"params\": {\"path\": path}}
]})).unwrap();",
            "s.execute(\"command.batch\", &json!({\"commands\": [
{\"command\": \"actionStudio.setParams\", \"params\": {\"id\": 1, \"params\": {\"command\": \"text.rescanFonts\"}}}
]})).unwrap();",
            "s.execute(\"command.batch\", &json!({\"commands\": [
{\"command\": \"actionStudio.setParams\", \"params\": {\"id\": 1, \"nested\": {\"command\": \"text.rescanFonts\"}}}
]})).unwrap();",
            "s.execute(\"command.batch\", &json!({\"commands\": [
{\"command\": \"actionStudio.setParams\", \"params\": {\"commands\": [{\"command\": \"text.rescanFonts\"}]}}
]})).unwrap();",
            "s.execute(\"command.batch\", &json!({\"commands\": [
{\"command\": \"actionStudio.setParams\", \"params\": json!({\"commands\": [
{\"command\": \"document.open\", \"params\": {\"path\": path, \"loadDocumentFonts\": true}},
{\"command\": \"prefs.set\", \"params\": {\"key\": \"fontsFolder\", \"value\": dir}}
]})}
]})).unwrap();",
            "assert!(db.installed_fonts_changed());",
            "s.prefs.load_document_fonts = false;\nassert!(!s.prefs.load_document_fonts);\nlet on = s.prefs.load_document_fonts == true;",
            "let _serial = serial();\nset_hyphenation_exceptions(\"a-b\");",
        ] {
            assert!(engine(body).is_empty(), "{body}");
        }
        let rescan = "#[test]\nfn t() {\ns.execute(\"text.rescanFonts\", &json!({})).unwrap();\n}\n";
        for path in ["crates/engine/src/tests.rs", "crates/ui-egui/src/tests.rs", "crates/ui-egui-tests-panels/src/fonts.rs"] {
            assert_eq!(found(path, rescan), [(3, "t".to_owned())], "{path}");
        }
        assert_eq!(found("crates/render/src/tests.rs", rescan), [], "a crate without sessions");
        assert_eq!(found("crates/engine/tests/it/fonts.rs", rescan), [], "an integration test");
    }

    #[test]
    fn a_font_scan_in_a_test_of_the_interface_needs_its_own_process() {
        const PATH: &str = "crates/ui-egui/src/tests/autosave.rs";
        let guard = "if !crate::testing::in_own_process(\"tests::autosave::t\") {\nreturn;\n}";
        for (body, line) in [
            ("app.session.begin_interaction(\"Typing\").unwrap();\nSession::new().execute(\"text.rescanFonts\", &json!({})).unwrap();", 4),
            ("round_waits_for(\"typing\", |_| {\nSession::new().execute(\"text.rescanFonts\", &json!({})).unwrap();\n}, |app| cancel(app));", 4),
            ("let scanned = |panel: &Panel| {\npanel.app().run(\"text.rescanFonts\", json!({})).unwrap();\n};\nscanned(&panel);", 4),
        ] {
            let test = |body: &str| format!("#[test]\nfn t() {{\n{body}\n}}\n");
            assert_eq!(found(PATH, &test(body)), [(line, "t".to_owned())], "{body}");
            assert_eq!(found(PATH, &test(&format!("{guard}\n{body}"))), [], "{body}");
        }
        let params = "#[test]\nfn t() {\nlet params = json!({\"commands\": [{\"command\": \"text.rescanFonts\"}]});\napp.report(\"command.batch\", &params);\n}\n";
        assert_eq!(found(PATH, params), [], "a command that does not run");
    }

    #[test]
    fn a_reason_allows_the_change_and_a_bare_hit_fails_the_run() {
        let src = format!("fn other() {{}}\n#[test]\nfn t() {{\n{CLEAR}set(1);\n}}\n");
        let hits = lint_file("crates/x/src/tests.rs", &src, &Ctx::default());
        let hit = hits.iter().find(|h| h.rule.id() == "shared-state").unwrap();
        assert!(touches(hit, Some(&[11].into())), "the line that sets it");
        assert!(!touches(hit, Some(&[1].into())), "another function");
        let failed = finish(&hits, 0, 1, "main").unwrap_err();
        assert!(failed.contains("shared-state") && failed.contains("in_own_process"), "{failed}");
        let allowed = src.replace("vectorcraft_text::set", "// test-lint: allow shared-state no other test reads it\nvectorcraft_text::set");
        assert_eq!(found("crates/x/src/tests.rs", &allowed), []);
    }

    #[test]
    fn an_allowed_change_leaves_the_next_change_reported() {
        let changes = "set_hyphenation_exceptions(\"a-b\");\nset_hyphenation_exceptions(\"c-d\");";
        let allow = "// test-lint: allow shared-state the first change is safe";
        assert_eq!(unit(changes), [3]);
        assert_eq!(unit(&format!("{allow}\n{changes}")), [5]);
        assert_eq!(engine(&format!("{allow}\nfonts_changed();\npacks_changed();")), [5]);
        assert_eq!(engine(&format!("{allow}\nfonts_changed();\n{changes}")), [5]);
    }
}
