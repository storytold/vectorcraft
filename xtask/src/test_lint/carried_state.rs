//! The `carried-state` check: state of one thread that the thread with the larger stack does not get.
//!
//! The export of a deep document runs on a thread of its own (`with_deep_stack`). A `thread_local!` has its
//! first value there. A scope or a limit that the caller set is not in effect, and what the export counts does
//! not reach the caller. The functions of [`CARRIERS`] copy such state to that thread and back.
//!
//! [`check`] reads every `static` in a `thread_local!` that ships in the crates an export runs through
//! ([`CRATES`]). It reports another crate with such a `static` until [`WITHOUT_EXPORTS`] names it. Each static
//! is carried, or a comment says why it stays on its thread:
//!
//! - It is carried when a function of [`CARRIERS`] that reads the state and one that sets it both name it,
//!   also through the functions they call. Half of that is not enough.
//! - The comment is `// Not carried: <reason>`, directly above the `static`, or directly above the
//!   `thread_local!` for all of its statics. A comment that no static needs is reported too.
//!
//! The check follows the whole path of a call to functions in files that have a `thread_local!`, through at most
//! [`STEPS`] calls in a row from the carrier. It does not look
//! up imports: where the module that the path leads to has no function with that name, every function of the file
//! or the crate with the name counts, and after a path those in modules with its last name come first. It does
//! not follow methods, so a carrier whose setter is a method has a row with that method. It does not know whether
//! the reason of a comment is true, and a static that is added to a `thread_local!` with a comment of its own
//! gets that reason too.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use super::counted_rows::{file_modules, impl_head, leads_to};
use super::flow::{Callable, Span, callables, path_start, type_path};
use super::loops::shipped;
use super::{
    File, MAX_FILE, Overrides, blank, calls_at, cfg_expr_value, cfg_spans_of, crate_of, discover_path_overrides, enclosing_open, inline_modules,
    is_ident, is_test_file, matching, module_cfgs, parallel, read_small, skip_ws, with_root_routes, words,
};

/// The file with [`CARRIERS`].
const LIST: &str = "xtask/src/test_lint/carried_state.rs";

/// The crates that an export runs through.
const CRATES: &[&str] = &[
    "addons",
    "brush",
    "cad",
    "color",
    "doc",
    "effects",
    "engine",
    "engine-art",
    "engine-base",
    "eps",
    "eps-read",
    "flatten",
    "format",
    "graph",
    "js",
    "pdf",
    "plugins",
    "render",
    "svg",
    "text",
    "three-d",
    "trace",
];

/// The other crates with state of a thread: those that only read files, run scripts, or hold the tools and the
/// interface. Each crate with a `thread_local!` is in one of the two lists.
const WITHOUT_EXPORTS: &[&str] = &["freehand", "import", "script", "text-import", "tools", "ui-dialogs", "ui-egui"];

/// The start of the comment that gives the reason for state that is not carried.
const NOTE: &str = "// Not carried:";

/// How many calls a carrier is followed through.
const STEPS: usize = 4;

/// Functions that hand state to another thread.
struct Carrier {
    file: &'static str,
    /// The function that reads the state of a thread. A method is written with its type.
    reads: &'static str,
    /// The function that puts it on a thread.
    sets: &'static str,
}

const CARRIERS: &[Carrier] = &[
    Carrier { file: "crates/brush/src/lib.rs", reads: "carried", sets: "Carried::set" },
    Carrier { file: "crates/doc/src/cancel.rs", reads: "carried", sets: "run_carried" },
    Carrier { file: "crates/doc/src/depth.rs", reads: "Carried::here", sets: "Carried::set" },
    Carrier { file: "crates/doc/src/placed_document.rs", reads: "capture_scope", sets: "run_captured" },
    Carrier { file: "crates/doc/src/source_icc.rs", reads: "Handed::over", sets: "Handed::run" },
    Carrier { file: "crates/effects/src/carry.rs", reads: "carried", sets: "Carried::set" },
    // The engine gives both to `placed_document::set_scope_capture`.
    Carrier { file: "crates/engine-base/src/file_access.rs", reads: "ScopeHandle::capture", sets: "ScopeHandle::run" },
    Carrier { file: "crates/engine/src/cmd/rasterfx.rs", reads: "Carried::here", sets: "Carried::set" },
    Carrier { file: "crates/render/src/carry.rs", reads: "carried", sets: "Carried::set" },
    Carrier { file: "crates/text/src/fontdb/composite.rs", reads: "with_deep_stack", sets: "LentCompositeFonts::again" },
    Carrier { file: "crates/text/src/fontdb/wait.rs", reads: "FontWait::current", sets: "FontWait::enter" },
];

/// Fails when a static of a thread is neither carried nor has a reason. `files` are the files of the
/// repository. The carriers are those of the repository that has the list, so the check passes in one without
/// it, such as the repository of a test.
pub(super) fn check(root: &Path, files: &[String]) -> Result<(), String> {
    if !files.iter().any(|path| path == LIST) {
        return Ok(());
    }
    let read = |path: &str| read_small(root, path);
    let mut texts = vec![];
    for path in files.iter().filter(|path| is_read(path)) {
        let text = read(path).ok_or_else(|| format!("{path}: cannot be read, or has more than {MAX_FILE} bytes"))?;
        if text.contains("thread_local") || CARRIERS.iter().any(|carrier| carrier.file == path) {
            texts.push((path.clone(), text));
        }
    }
    let overrides = with_root_routes(discover_path_overrides(root, None, &read)?, files);
    drop_test_files(&mut texts, &read, &overrides);
    let mut found = unlisted(files, &read, &overrides);
    found.extend(problems(&texts, CARRIERS));
    if found.is_empty() { Ok(()) } else { Err(found.join("\n")) }
}

/// Takes the files out of `texts` that only test builds have, as the `cfg` on a `mod` above each of them says.
fn drop_test_files(texts: &mut Vec<(String, String)>, read: &dyn Fn(&str) -> Option<String>, overrides: &Overrides) {
    let paths: Vec<String> = texts.iter().map(|(path, _)| path.clone()).collect();
    let cfgs = module_cfgs(&paths, read, overrides);
    texts.retain(|(path, _)| !cfgs.get(path).is_some_and(|preds| preds.iter().any(|pred| for_tests(pred))));
}

/// The name of the crate in `crates` that has the file, when it is Rust source and no test file.
fn crate_name(path: &str) -> Option<&str> {
    let (name, _) = path.strip_prefix("crates/")?.split_once("/src/")?;
    (path.ends_with(".rs") && !is_test_file(path)).then_some(name)
}

/// Whether the file is Rust source of one of [`CRATES`] and no test file.
fn is_read(path: &str) -> bool {
    crate_name(path).is_some_and(|name| CRATES.contains(&name))
}

/// A line for each crate that has a static in a `thread_local!` that ships and is in neither list.
fn unlisted(files: &[String], read: &dyn Fn(&str) -> Option<String>, overrides: &Overrides) -> Vec<String> {
    let is_unlisted = |path: &&String| crate_name(path).is_some_and(|name| !CRATES.contains(&name) && !WITHOUT_EXPORTS.contains(&name));
    let with_text = |path: &String| Some((path.clone(), read(path).filter(|text| text.contains("thread_local"))?));
    let mut texts: Vec<(String, String)> = files.iter().filter(is_unlisted).filter_map(with_text).collect();
    drop_test_files(&mut texts, read, overrides);
    let mut found = BTreeMap::new();
    for (path, text) in &texts {
        let Some(name) = crate_name(path).filter(|name| !found.contains_key(name)) else { continue };
        if !Source::of(path, text).statics.is_empty() {
            found.insert(name, path);
        }
    }
    let line = |(name, path): (&str, &String)| {
        format!(
            "{path}: [carried-state] crates/{name} has state of a thread and is in no list: add it to `CRATES` in {LIST} when an export runs \
             through it, and to `WITHOUT_EXPORTS` otherwise"
        )
    };
    found.into_iter().map(line).collect()
}

/// Whether only test builds have the code under the `cfg` predicate `pred`: those with `test`, or with the
/// feature that stands beside it in `any(test, feature = "work-count")`.
fn for_tests(pred: &str) -> bool {
    let is_feature = |atom: &str| atom.starts_with("feature");
    let without = |features: bool| cfg_expr_value(pred, &|atom| (atom == "test" || features && is_feature(atom)).then_some(false)) == Some(false);
    let names_test = !words(pred.as_bytes(), b"test", 0, pred.len()).is_empty();
    without(false) || names_test && without(true)
}

/// A file with its functions and its statics.
struct Source<'a> {
    path: &'a str,
    /// The masked code without what only test builds have.
    m: Vec<u8>,
    functions: Vec<Function>,
    /// The closures and the functions inside other functions: the name of each, and the code that can call it.
    /// Their bodies are read with the function that they are in.
    locals: Vec<(String, Span)>,
    statics: Vec<Static>,
    /// The lines of the comments with a reason.
    notes: BTreeSet<usize>,
    /// The lines of the comments without one.
    empty_notes: BTreeSet<usize>,
}

struct Function {
    /// Its name, after the type of its `impl`: `Carried::set`.
    name: String,
    body: Span,
    /// The module or the `impl` that it is declared in, or the whole file.
    scope: Span,
    /// The modules that it is in, from the root of its crate.
    modules: Vec<String>,
}

struct Static {
    name: String,
    line: usize,
    /// The line of the comment that says why it is not carried.
    note: Option<usize>,
    /// The module or the function that it is declared in, or the whole file.
    scope: Span,
    /// Where a path with modules names it: `inner::FLAGS`.
    by_path: Vec<usize>,
}

/// A function or a static: the index of its file and its index there.
type Place = (usize, usize);

/// Whether the code `inner` is in the code `outer`.
fn holds(outer: Span, inner: Span) -> bool {
    outer.0 <= inner.0 && inner.1 <= outer.1
}

/// The innermost block around the code at `at`, or the whole file.
fn scope_at(m: &[u8], at: usize) -> Span {
    enclosing_open(m, at).and_then(|open| Some((open, matching(m, open)?))).unwrap_or((0, m.len()))
}

impl<'a> Source<'a> {
    fn of(path: &'a str, text: &str) -> Source<'a> {
        let file = File::new(path, text);
        let mut m = shipped(&file, &[]).unwrap_or_default();
        for cfg in cfg_spans_of(&file.m, file.src, true).into_iter().filter(|cfg| for_tests(&cfg.pred)) {
            let end = (cfg.span.1 + 1).min(m.len());
            blank(&mut m, cfg.span.0.min(end), end);
        }
        let lines: Vec<&str> = text.lines().map(str::trim).collect();
        let noted = |reason: bool| {
            let notes = lines.iter().enumerate().filter_map(|(at, line)| Some((at + 1, line.strip_prefix(NOTE)?)));
            notes.filter(|(_, text)| text.trim().is_empty() != reason).map(|(line, _)| line).collect::<BTreeSet<_>>()
        };
        let notes = noted(true);
        let callables = callables(&m);
        let is_inside = |at: usize| callables.iter().any(|own| own.body.0 < at && at < own.body.1);
        let (locals, functions): (Vec<&Callable>, Vec<&Callable>) = callables.iter().partition(|own| own.scope.is_some() || is_inside(own.span.0));
        let locals = locals.into_iter().map(|own| (own.name.clone(), own.scope.unwrap_or_else(|| scope_at(&m, own.span.0)))).collect();
        let functions = functions.into_iter().map(|own| {
            let of_type = impl_head(&m, own.span.0).map(|head| format!("{}::", type_path(&m, head)));
            let modules = file_modules(path, &inline_modules(&m, own.span.0));
            Function { name: of_type.unwrap_or_default() + &own.name, body: own.body, scope: scope_at(&m, own.span.0), modules }
        });
        let functions = functions.collect();
        let mut statics = vec![];
        for (block, open, close) in blocks(&m) {
            let above_block = note_above(&lines, &notes, file.lines.of(block));
            let scope = scope_at(&m, block);
            for at in words(&m, b"static", open, close).into_iter().filter(|&at| m[at - 1] != b'\'') {
                let from = skip_ws(&m, at + "static".len());
                let name = m[from..close].iter().take_while(|&&c| is_ident(c)).count();
                let line = file.lines.of(at);
                let note = note_above(&lines, &notes, line).or(above_block);
                let name = String::from_utf8_lossy(&m[from..from + name]).into_owned();
                let by_path = words(&m, name.as_bytes(), 0, m.len()).into_iter().filter(|&at| {
                    let path = String::from_utf8_lossy(&m[path_start(&m, at)..at]);
                    path.strip_suffix("::").is_some_and(|path| leads_to(&file, path, block, at))
                });
                let by_path = by_path.collect();
                statics.push(Static { name, line, note, scope, by_path });
            }
        }
        Source { path, functions, locals, statics, empty_notes: noted(false), notes, m }
    }

    /// The statics that the function with the body `body` names. A path such as `inner::FLAGS` names the one of
    /// the module `inner`. A name without a module is the static that is declared nearest to the function.
    fn named_in(&self, body: Span) -> impl Iterator<Item = usize> + '_ {
        let sees = move |own: &Static| holds(own.scope, body) || holds(body, own.scope);
        let nearer = move |other: &Static, own: &Static| other.name == own.name && other.scope != own.scope && holds(own.scope, other.scope);
        let nearest = move |own: &Static| sees(own) && !self.statics.iter().any(|other| sees(other) && nearer(other, own));
        let alone = move |own: &Static| {
            let mut uses = words(&self.m, own.name.as_bytes(), body.0, body.1).into_iter();
            uses.any(|at| !self.m[..at].ends_with(b"::")) && nearest(own)
        };
        let named = move |own: &Static| own.by_path.iter().any(|&at| body.0 <= at && at < body.1) || alone(own);
        self.statics.iter().enumerate().filter(move |(_, own)| named(own)).map(|(at, _)| at)
    }

    /// Whether `name` at `at` is the name of a closure or of a function inside another one.
    fn is_local(&self, name: &str, at: usize) -> bool {
        self.locals.iter().any(|(own, scope)| own == name && holds(*scope, (at, at)))
    }

    /// Whether the file has a function in a module with the name `name`, or in one below it.
    fn is_in(&self, name: &str) -> bool {
        self.functions.iter().any(|own| own.modules.iter().any(|module| module == name))
    }
}

/// Each `thread_local!` of `m`: where it starts and its brackets.
fn blocks(m: &[u8]) -> Vec<(usize, usize, usize)> {
    let macros = words(m, b"thread_local", 0, m.len()).into_iter().filter_map(|at| {
        let bang = skip_ws(m, at + "thread_local".len());
        let open = (m.get(bang) == Some(&b'!')).then(|| skip_ws(m, bang + 1))?;
        Some((at, open, matching(m, open)?))
    });
    macros.collect()
}

/// The line of `notes` among the comments and attributes directly above the line `line`.
fn note_above(lines: &[&str], notes: &BTreeSet<usize>, line: usize) -> Option<usize> {
    let starts = |line: &usize| lines.get(line - 1).is_some_and(|text| text.starts_with("#["));
    let mut at = line;
    while at > 1 {
        at -= 1;
        if notes.contains(&at) {
            return Some(at);
        }
        let text = lines.get(at - 1)?;
        if starts(&at) || text.starts_with("//") {
            continue;
        }
        // The last line of an attribute that has several.
        if !text.ends_with(']') {
            return None;
        }
        let first = (1..at).rev().find(starts)?;
        let attribute = lines.get(first - 1..at)?.concat();
        if matching(attribute.as_bytes(), 1) != Some(attribute.len() - 1) {
            return None;
        }
        at = first;
    }
    None
}

/// The functions of `sources` by their names.
fn by_name<'a>(sources: &'a [Source]) -> HashMap<&'a str, Vec<Place>> {
    let mut all: HashMap<&'a str, Vec<Place>> = HashMap::new();
    for (file, source) in sources.iter().enumerate() {
        for (at, own) in source.functions.iter().enumerate() {
            all.entry(own.name.as_str()).or_default().push((file, at));
        }
    }
    all
}

/// The functions with the name `name` in the module that the modules `path` lead to from the function `from`: from the
/// root of the crate that `path` starts with, or from the module of `from`. Imports are not looked up.
fn in_module(sources: &[Source], named: &HashMap<&str, Vec<Place>>, from: Place, path: &[&str], name: &str) -> Vec<Place> {
    let own = &sources[from.0];
    let here = &own.functions[from.1].modules;
    let leads = |part: &&&str| matches!(**part, "crate" | "self" | "super") || part.starts_with("vectorcraft_");
    let (start, below) = path.split_at(path.iter().take_while(leads).count());
    let other = start.iter().find_map(|part| part.strip_prefix("vectorcraft_")).map(|other| format!("crates/{}", other.replace('_', "-")));
    let kept = if other.is_some() || start.first() == Some(&"crate") {
        0
    } else {
        here.len().saturating_sub(start.iter().filter(|part| **part == "super").count())
    };
    let module: Vec<&str> = here[..kept].iter().map(String::as_str).chain(below.iter().copied()).collect();
    let of_crate = other.unwrap_or_else(|| crate_of(own.path));
    let is_there = |&(file, at): &Place| crate_of(sources[file].path) == of_crate && sources[file].functions[at].modules == module;
    named.get(name).into_iter().flatten().copied().filter(is_there).collect()
}

/// The functions that a call with the path `path` in the function `from` can name: the one in the module that
/// the whole path leads to. An import can bring a function from elsewhere, so without such a one the same file
/// comes before the other files of its crate, and those before the other crates. Among these it is the function
/// declared nearest around a call without a path, and each one in a module with the last name of a path, or each
/// of them without one.
fn called(sources: &[Source], named: &HashMap<&str, Vec<Place>>, from: Place, path: &str) -> Vec<Place> {
    let (owner, name) = path.rsplit_once("::").unwrap_or(("", path));
    let parts: Vec<&str> = owner.split("::").filter(|part| !part.is_empty()).collect();
    let own = &sources[from.0];
    let caller = &own.functions[from.1];
    let function = |&(file, at): &Place| &sources[file].functions[at];
    let first = |found: Vec<Place>, is: &dyn Fn(&Function) -> bool| {
        let those: Vec<Place> = found.iter().copied().filter(|place| is(function(place))).collect();
        if those.is_empty() { found } else { those }
    };
    let in_files = |is: &dyn Fn(&Source) -> bool, name: &str| -> Vec<Place> {
        named.get(name).into_iter().flatten().copied().filter(|&(file, _)| is(&sources[file])).collect()
    };
    let same = |source: &Source| crate_of(source.path) == crate_of(own.path);
    let nearest = |is: &dyn Fn(&Source) -> bool, name: &str| {
        let near = in_files(&|source| same(source) && is(source), name);
        if near.is_empty() { in_files(&|source| !same(source) && is(source), name) } else { near }
    };
    let (owner, modules) = parts.split_last().map_or(("", &[][..]), |(owner, modules)| (*owner, modules));
    let is_type = owner.starts_with(|c: char| c.is_ascii_uppercase());
    let of_type = format!("{owner}::{name}");
    if !matches!(owner, "" | "Self") {
        let (modules, name) = if is_type { (modules, of_type.as_str()) } else { (parts.as_slice(), name) };
        let there = in_module(sources, named, from, modules, name);
        if !there.is_empty() {
            return there;
        }
    }
    match owner {
        "" => {
            let here = in_files(&|source| source.path == own.path, name);
            let around = here.iter().map(|place| function(place).scope).filter(|&scope| holds(scope, caller.body)).max_by_key(|scope| scope.0);
            if here.is_empty() { in_files(&same, name) } else { first(here, &|other| Some(other.scope) == around) }
        }
        "Self" => {
            let of_type = caller.name.rsplit_once("::").map_or("", |(of_type, _)| of_type);
            in_files(&|source| source.path == own.path, &format!("{of_type}::{name}"))
        }
        "self" | "super" | "crate" => in_files(&same, name),
        _ if is_type => nearest(&|_| true, &of_type),
        _ => match owner.strip_prefix("vectorcraft_") {
            Some(other) => in_files(&|source| crate_of(source.path) == format!("crates/{}", other.replace('_', "-")), name),
            None => first(nearest(&|source| source.is_in(owner), name), &|other| other.modules.last().is_some_and(|last| last == owner)),
        },
    }
}

/// The statics that the functions `start` name, also through [`STEPS`] calls that do not go to a function of
/// `without`: the index of the file and the index there.
fn reached(sources: &[Source], named: &HashMap<&str, Vec<Place>>, start: &[Place], without: &[Place]) -> HashSet<Place> {
    let mut found = HashSet::new();
    let mut seen: HashSet<Place> = without.iter().copied().collect();
    let mut level = start.to_vec();
    for _ in 0..=STEPS {
        level.retain(|place| seen.insert(*place));
        let mut next = vec![];
        for &(file, function) in &level {
            let source = &sources[file];
            let (from, to) = source.functions[function].body;
            found.extend(source.named_in((from, to)).map(|own| (file, own)));
            for (at, name, _) in calls_at(&source.m, from, to).into_iter().filter(|(_, _, method)| !method) {
                let path = String::from_utf8_lossy(&source.m[path_start(&source.m, at)..at]).into_owned() + &name;
                if !source.is_local(&path, at) {
                    next.extend(called(sources, named, (file, function), &path));
                }
            }
        }
        level = next;
    }
    found
}

/// A line for each static that is neither carried nor has a reason, for each comment that no static needs or
/// that gives no reason, and for each carrier that is gone. `texts` are the files with their source.
fn problems(texts: &[(String, String)], carriers: &[Carrier]) -> Vec<String> {
    let sources: Vec<Source> = parallel::map(texts, |(path, text)| Source::of(path, text));
    let named = by_name(&sources);
    let mut problems = vec![];
    let mut side = |function: fn(&Carrier) -> &'static str| {
        let mut start = vec![];
        for carrier in carriers {
            let file = sources.iter().position(|source| source.path == carrier.file);
            let at = file.and_then(|file| Some((file, sources[file].functions.iter().position(|own| own.name == function(carrier))?)));
            match at {
                Some(at) => start.push(at),
                None => problems.push(format!("{LIST}: [carried-state] {} has no `{}`: correct its row", carrier.file, function(carrier))),
            }
        }
        start
    };
    let (readers, setters) = (side(|carrier| carrier.reads), side(|carrier| carrier.sets));
    // A reader can hand the work to its setter, which does not show that the state was read.
    let (read, set) = (reached(&sources, &named, &readers, &setters), reached(&sources, &named, &setters, &[]));
    let mut open = false;
    for (file, source) in sources.iter().enumerate() {
        let path = source.path;
        // The lines of the comments, each with whether a static needs it.
        let mut notes: BTreeMap<usize, bool> = source.notes.iter().map(|&line| (line, false)).collect();
        for (at, own) in source.statics.iter().enumerate() {
            let place = (file, at);
            let what = match (read.contains(&place), set.contains(&place)) {
                (true, true) => continue,
                (true, false) => "is read for another thread and not set there",
                (false, true) => "is set on another thread and not read for it",
                (false, false) => "stays behind when an export moves to the thread with the larger stack",
            };
            if let Some(needed) = own.note.and_then(|line| notes.get_mut(&line)) {
                *needed = true;
                continue;
            }
            open = true;
            problems.push(format!("{path}:{}: [carried-state] `{}` {what}", own.line, own.name));
        }
        problems.extend(source.empty_notes.iter().map(|line| format!("{path}:{line}: [carried-state] `{NOTE}` needs a reason")));
        let unneeded = notes.into_iter().filter(|(_, needed)| !needed);
        problems.extend(unneeded.map(|(line, _)| format!("{path}:{line}: [carried-state] no static needs this comment: remove it")));
    }
    if open {
        let files = carriers.iter().map(|carrier| carrier.file).collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>().join(", ");
        problems.push(format!(
            "carried-state: read and set the value where its crate hands state to another thread ({files}), or write `{NOTE} <reason>` above \
             the static when it is a cache, when one call sets and reads it, or when no export uses it"
        ));
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::{CARRIERS, CRATES, Carrier, Overrides, WITHOUT_EXPORTS, check, for_tests, is_read, problems, unlisted};

    const HANDS: &[Carrier] = &[Carrier { file: "crates/doc/src/depth.rs", reads: "Carried::here", sets: "Carried::set" }];

    /// The carrier of the tests, which goes through the functions of other files.
    const DEPTH: &str = "impl Carried {\n    fn here() -> Self {\n        Self { lost: crate::lost::counted(), flags: vectorcraft_color::cms::flags() }\n    }\n    \
                         fn set(&self) {\n        crate::lost::set_counted(self.lost);\n        vectorcraft_color::cms::set_flags(self.flags);\n    }\n}\n";

    const LOST: &str = "thread_local! {\n    static LOST: Cell<u64> = const { Cell::new(0) };\n}\nfn counted() -> u64 {\n    LOST.get()\n}\n\
                        fn set_counted(n: u64) {\n    put(n);\n}\nfn put(n: u64) {\n    LOST.set(n);\n}\n";

    const CMS: &str = "std::thread_local! {\n    static FLAGS: Cell<u8> = const { Cell::new(0) };\n}\npub fn flags() -> u8 { FLAGS.get() }\n\
                       pub fn set_flags(n: u8) { FLAGS.set(n) }\n";

    /// What the check says of the carrier's files with `more`, each line up to its `:` after the rule.
    fn found(more: &[(&str, &str)]) -> Vec<String> {
        let own = [("crates/doc/src/depth.rs", DEPTH), ("crates/doc/src/lost.rs", LOST), ("crates/color/src/cms.rs", CMS)];
        let kept = own.iter().filter(|(path, _)| !more.iter().any(|(other, _)| other == path));
        let texts: Vec<(String, String)> = kept.chain(more).map(|(path, text)| ((*path).to_owned(), (*text).to_owned())).collect();
        problems(&texts, HANDS)
    }

    /// The problems of one more file with `text`, without the line of advice.
    fn in_file(text: &str) -> Vec<String> {
        let all = found(&[("crates/doc/src/more.rs", text)]);
        all.into_iter().filter(|line| !line.starts_with("carried-state: ")).collect()
    }

    #[test]
    fn state_that_goes_through_getters_and_setters_is_carried() {
        assert_eq!(found(&[]), Vec::<String>::new());
    }

    #[test]
    fn a_static_that_nothing_carries_is_reported_with_the_files_that_carry() {
        let all =
            found(&[("crates/doc/src/more.rs", "thread_local! {\n    /// A limit.\n    static LIMIT: Cell<usize> = const { Cell::new(4) };\n}\n")]);
        let [hit, advice] = all.as_slice() else { panic!("{all:?}") };
        assert_eq!(hit, "crates/doc/src/more.rs:3: [carried-state] `LIMIT` stays behind when an export moves to the thread with the larger stack");
        assert!(advice.contains("crates/doc/src/depth.rs") && advice.contains("// Not carried: <reason>"), "{advice}");
    }

    #[test]
    fn half_of_a_hand_over_is_reported() {
        for (from, to, what) in [
            ("    put(n);", "    drop(n);", "is read for another thread and not set there"),
            ("    LOST.get()", "    0", "is set on another thread and not read for it"),
        ] {
            let lost = LOST.replace(from, to);
            assert_ne!(lost, LOST);
            let all = found(&[("crates/doc/src/lost.rs", &lost)]);
            assert_eq!(all.first().map(String::as_str), Some(format!("crates/doc/src/lost.rs:2: [carried-state] `LOST` {what}").as_str()));
        }
    }

    /// A function that reads state and starts the work on the other thread calls the one that sets it there.
    #[test]
    fn a_reader_that_calls_the_setter_has_to_read_the_state_itself() {
        let starts = DEPTH.replace("fn here() -> Self {\n", "fn here() -> Self {\n        start(|| Carried::set(&kept));\n");
        assert_eq!(found(&[("crates/doc/src/depth.rs", &starts)]), Vec::<String>::new());
        let all = found(&[("crates/doc/src/depth.rs", &starts.replace("crate::lost::counted()", "0"))]);
        assert!(all[0].contains("`LOST` is set on another thread and not read for it"), "{all:?}");
    }

    #[test]
    fn a_carrier_reaches_a_getter_through_four_calls() {
        // `here` calls `step1`, and each step the next one: `LOST` is read after `steps` more calls.
        let through = |steps: usize| {
            let chain: String = (1..steps).map(|n| format!("fn step{n}() -> u64 {{ step{}() }}\n", n + 1)).collect();
            let lost = format!("{LOST}{chain}fn step{steps}() -> u64 {{ LOST.get() }}\n");
            found(&[("crates/doc/src/depth.rs", &DEPTH.replace("lost::counted", "lost::step1")), ("crates/doc/src/lost.rs", &lost)])
        };
        assert_eq!(through(4), Vec::<String>::new());
        assert!(through(5)[0].contains("`LOST` is set on another thread and not read for it"), "{:?}", through(5));
    }

    #[test]
    fn a_call_names_the_function_of_its_own_module() {
        for path in ["super::lost", "self::lost", "lost"] {
            assert_eq!(found(&[("crates/doc/src/depth.rs", &DEPTH.replace("crate::lost", path))]), Vec::<String>::new(), "{path}");
        }
        // The same names in another file of the crate, and in another crate.
        for path in ["crates/doc/src/more.rs", "crates/render/src/lost.rs"] {
            let all = found(&[(path, LOST)]);
            assert!(all[0].starts_with(&format!("{path}:2: [carried-state] `LOST` stays behind")), "{all:?}");
        }
    }

    /// Two sets of helpers have the same names. The carrier calls one of them, and the state of the other stays
    /// behind.
    #[test]
    fn a_call_goes_to_the_function_that_it_names() {
        const FILE: &str = "crates/doc/src/depth.rs";
        let state = |flag: &str| format!("thread_local!(static {flag}: Cell<u8> = const {{ Cell::new(0) }});\n");
        let helpers = |flag: &str| state(flag) + &format!("fn read() -> u8 {{ {flag}.get() }}\nfn write(n: u8) {{ {flag}.set(n) }}\n");
        let (kept, missed) = (helpers("KEPT"), helpers("MISSED"));
        let module = |name: &str, text: &str| format!("mod {name} {{\n{text}}}\n");
        let calls = |read: &str, write: &str| {
            let here = DEPTH.replace("fn here() -> Self {\n", &format!("fn here() -> Self {{\n        {read}read();\n"));
            here.replace("fn set(&self) {\n", &format!("fn set(&self) {{\n        {write}write(1);\n"))
        };
        let other = module("other", &missed);
        // Modules, and types, with one name in two modules.
        let inner = module("left", &module("inner", &kept)) + &module("right", &module("inner", &missed));
        let kit = |flag: &str| helpers(flag).replace("fn read", "impl Kit {\nfn read") + "}\n";
        let kits = module("left", &kit("KEPT")) + &module("right", &kit("MISSED"));
        let cases = [
            vec![(FILE, calls("crate::depth::left::inner::", "left::inner::") + &inner)],
            vec![(FILE, calls("self::left::inner::", "super::depth::left::inner::") + &inner)],
            vec![(FILE, calls("crate::depth::left::Kit::", "left::Kit::") + &kits)],
            vec![
                (FILE, calls("vectorcraft_color::inner::", "vectorcraft_color::inner::")),
                ("crates/color/src/inner.rs", kept.clone()),
                ("crates/doc/src/inner.rs", missed.clone()),
            ],
            vec![(FILE, calls("", "") + &kept + &other)],
            vec![(FILE, calls("self::", "crate::depth::") + &kept + &other)],
            vec![(FILE, module("inner", &calls("super::", "super::")) + &kept + &other)],
            vec![(FILE, module("inner", &module("deep", &calls("super::super::", "super::super::"))) + &kept + &other)],
            vec![(FILE, calls("inner::", "self::inner::") + &module("inner", &kept) + &other)],
            vec![(FILE, calls("fn read() -> u8 { KEPT.get() } ", "fn write(n: u8) { KEPT.set(n) } ") + &state("KEPT") + &missed)],
            vec![(FILE, calls("let read = || KEPT.get(); ", "let write = |n: u8| KEPT.set(n); ") + &state("KEPT") + &missed)],
            vec![(FILE, calls("self::", "self::") + &kept + &format!("fn other() {{\n{missed}}}\n"))],
            vec![(FILE, calls("crate::", "crate::")), ("crates/doc/src/lib.rs", kept.clone()), ("crates/doc/src/other.rs", missed.clone())],
            vec![
                (FILE, calls("vectorcraft_color::", "vectorcraft_color::")),
                ("crates/color/src/lib.rs", kept.clone()),
                ("crates/color/src/other.rs", missed.clone()),
            ],
        ];
        for files in cases {
            let files: Vec<(&str, &str)> = files.iter().map(|(path, text)| (*path, text.as_str())).collect();
            let all = found(&files);
            assert_eq!(all.len(), 2, "{all:?}\n{}", files[0].1);
            assert!(all[0].contains("`MISSED` stays behind"), "{all:?}\n{}", files[0].1);
        }
    }

    /// An import brings the helpers of another module, which the check does not look up: it follows each
    /// function with the name.
    #[test]
    fn a_call_to_an_imported_function_is_followed() {
        let here = DEPTH.replace("fn here() -> Self {\n", "fn here() -> Self {\n        read();\n");
        let depth = here.replace("fn set(&self) {\n", "fn set(&self) {\n        write(1);\n");
        let inner = "mod inner {\n    thread_local!(static KEPT: Cell<u8> = const { Cell::new(0) });\n    pub fn read() -> u8 { KEPT.get() }\n    \
                     pub fn write(n: u8) { KEPT.set(n) }\n}\n";
        assert_eq!(found(&[("crates/doc/src/depth.rs", &format!("use inner::{{read, write}};\n{depth}{inner}"))]), Vec::<String>::new());
    }

    /// A static in a module of the file has the name of the one that is carried.
    #[test]
    fn a_static_of_another_module_in_the_file_is_reported() {
        let inner = "mod inner {\n    thread_local! {\n        static LOST: Cell<u64> = const { Cell::new(0) };\n    }\n    fn add() {\n        LOST.set(1);\n    }\n}\n";
        let all = found(&[("crates/doc/src/lost.rs", &format!("{LOST}{inner}"))]);
        let line = LOST.lines().count() + 3;
        assert_eq!(all.len(), 2, "{all:?}");
        assert!(all[0].starts_with(&format!("crates/doc/src/lost.rs:{line}: [carried-state] `LOST` stays behind")), "{all:?}");
    }

    /// The path of a static names the module that it is declared in.
    #[test]
    fn a_path_names_the_static_of_its_module() {
        let inner = "mod inner {\n    thread_local! {\n        pub static DEEP: Cell<u8> = const { Cell::new(0) };\n    }\n}\n";
        let here = DEPTH.replace("fn here() -> Self {\n", "fn here() -> Self {\n        inner::DEEP.get();\n");
        let depth = here.replace("fn set(&self) {\n", "fn set(&self) {\n        self::inner::DEEP.set(1);\n");
        assert_eq!(found(&[("crates/doc/src/depth.rs", &format!("{depth}{inner}"))]), Vec::<String>::new());
        // A static of the file with that name is another one.
        let own = "thread_local!(static DEEP: Cell<u8> = const { Cell::new(0) });\n";
        let all = found(&[("crates/doc/src/depth.rs", &format!("{own}{depth}{inner}"))]);
        assert_eq!(all.len(), 2, "{all:?}");
        assert!(all[0].starts_with("crates/doc/src/depth.rs:1: [carried-state] `DEEP` stays behind"), "{all:?}");
        // So is one in a module of that name in another module.
        let left = depth.replace("inner::DEEP", "left::inner::DEEP").replace("self::left", "left");
        let all = found(&[("crates/doc/src/depth.rs", &format!("{left}mod left {{\n{inner}}}\nmod right {{\n{inner}}}\n"))]);
        assert_eq!(all.len(), 2, "{all:?}");
        let line = left.lines().count() + 1 + inner.lines().count() + 2 + 3;
        assert!(all[0].starts_with(&format!("crates/doc/src/depth.rs:{line}: [carried-state] `DEEP` stays behind")), "{all:?}");
    }

    #[test]
    fn the_reason_of_a_static_comes_before_the_one_of_its_block() {
        let text = "// Not carried: a cache.\nthread_local! {\n    // Not carried: a count.\n    static A: Cell<u8> = const { Cell::new(0) };\n}\n";
        assert_eq!(in_file(text), ["crates/doc/src/more.rs:1: [carried-state] no static needs this comment: remove it"]);
    }

    #[test]
    fn a_reason_covers_its_static_or_its_whole_block() {
        for text in [
            "// Not carried: a cache.\nthread_local! {\n    static A: Cell<u8> = const { Cell::new(0) };\n    static B: Cell<u8> = const { Cell::new(0) };\n}\n",
            "thread_local! {\n    /// The last one.\n    // Not carried: a cache.\n    static A: Cell<Option<&'static str>> = const { Cell::new(None) };\n}\n",
            "// Not carried: a cache.\n#[rustfmt::skip]\nthread_local!(static A: Cell<u8> = const { Cell::new(0) });\n",
            "// Not carried: a cache.\n#[cfg(any(\n    unix,\n    windows,\n))]\n// The last one.\nthread_local! {\n    static A: Cell<u8> = const { Cell::new(0) };\n}\n",
        ] {
            assert_eq!(in_file(text), Vec::<String>::new(), "{text}");
        }
        let apart = "// Not carried: a cache.\n#[cfg(unix)]\n\nthread_local!(static A: Cell<u8> = const { Cell::new(0) });\n";
        assert_eq!(in_file(apart).len(), 2, "a blank line ends the lines above the static");
        let second = "thread_local! {\n    // Not carried: a cache.\n    static A: Cell<u8> = const { Cell::new(0) };\n    static B: Cell<u8> = const { Cell::new(0) };\n}\n";
        let hits = in_file(second);
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert!(hits[0].starts_with("crates/doc/src/more.rs:4: [carried-state] `B` "), "{hits:?}");
    }

    #[test]
    fn a_comment_without_a_reason_or_without_a_need_is_reported() {
        let empty = in_file("// Not carried:\nthread_local! {\n    static A: Cell<u8> = const { Cell::new(0) };\n}\n");
        assert_eq!(empty.len(), 2, "{empty:?}");
        assert!(empty[1].starts_with("crates/doc/src/more.rs:1: ") && empty[1].ends_with("needs a reason"), "{empty:?}");
        let all = found(&[("crates/doc/src/lost.rs", &format!("// Not carried: a cache.\n{LOST}"))]);
        assert_eq!(all, ["crates/doc/src/lost.rs:1: [carried-state] no static needs this comment: remove it"]);
    }

    #[test]
    fn state_of_test_builds_is_left_out() {
        for gate in ["#[cfg(test)]", "#[cfg(any(test, feature = \"work-count\"))]"] {
            let text = format!("{gate}\nthread_local! {{\n    static A: Cell<u8> = const {{ Cell::new(0) }};\n}}\n");
            assert_eq!(in_file(&text), Vec::<String>::new(), "{gate}");
            let inside = format!("thread_local! {{\n    {gate}\n    static A: Cell<u8> = const {{ Cell::new(0) }};\n}}\n");
            assert_eq!(in_file(&inside), Vec::<String>::new(), "{gate}");
        }
        for (pred, only_tests) in [
            ("test", true),
            ("any(test,feature=\"a\")", true),
            ("feature=\"a\"", false),
            ("not(test)", false),
            ("windows", false),
            ("any(test,windows)", false),
        ] {
            assert_eq!(for_tests(pred), only_tests, "{pred}");
        }
    }

    #[test]
    fn a_carrier_that_is_gone_is_reported() {
        let depth = DEPTH.replace("fn here", "fn now");
        let all = found(&[("crates/doc/src/depth.rs", &depth)]);
        assert!(all[0].contains("crates/doc/src/depth.rs has no `Carried::here`"), "{all:?}");
    }

    #[test]
    fn the_crates_of_an_export_are_read() {
        for name in CRATES {
            assert!(is_read(&format!("crates/{name}/src/a/b.rs")), "{name}");
        }
        for path in ["crates/ui-egui/src/app.rs", "crates/doc/tests/a.rs", "crates/doc/src/tests.rs", "crates/doc/build.rs", "xtask/src/main.rs"] {
            assert!(!is_read(path), "{path}");
        }
        assert!(!is_read("crates/color/src/cms/wide.icc"), "a file that the source includes");
        for carrier in CARRIERS {
            assert!(is_read(carrier.file), "{}", carrier.file);
        }
    }

    #[test]
    fn a_crate_with_state_of_a_thread_is_in_a_list() {
        let files = [
            ("crates/doc/src/lost.rs", LOST),
            ("crates/tools/src/lost.rs", LOST),
            ("crates/fresh/src/plain.rs", "// thread_local! { static LOST: u8 = 0; }\nfn plain() {}\n"),
            ("crates/fresh/src/lost.rs", LOST),
            ("crates/fresh/src/more.rs", LOST),
            ("crates/checked/src/tests.rs", LOST),
            ("crates/counted/src/lib.rs", "#[cfg(test)]\nthread_local!(static CALLS: Cell<u8> = const { Cell::new(0) });\n"),
            ("apps/vectorcraft/src/main.rs", LOST),
            // Only test builds have the files of the first module, and only Windows has the second one.
            ("crates/gated/src/lib.rs", "#[cfg(test)]\nmod fixture;\n"),
            ("crates/gated/src/fixture.rs", LOST),
            ("crates/gated/src/fixture/deep.rs", LOST),
            ("crates/partly/src/lib.rs", "#[cfg(test)]\nmod fixture;\n#[cfg(windows)]\nmod lost;\n"),
            ("crates/partly/src/fixture.rs", LOST),
            ("crates/partly/src/lost.rs", LOST),
        ];
        let read = |path: &str| {
            let text = files.iter().find(|(own, _)| *own == path).map(|(_, text)| (*text).to_owned())?;
            Some(if path == "crates/gated/src/fixture.rs" { format!("mod deep;\n{text}") } else { text })
        };
        let paths: Vec<String> = files.iter().map(|(path, _)| (*path).to_owned()).collect();
        let found = unlisted(&paths, &read, &Overrides::new());
        let [fresh, partly] = found.as_slice() else { panic!("{found:?}") };
        assert!(fresh.starts_with("crates/fresh/src/lost.rs: [carried-state] crates/fresh has state of a thread"), "{fresh}");
        assert!(partly.starts_with("crates/partly/src/lost.rs: [carried-state] crates/partly has state of a thread"), "{partly}");
        assert!(WITHOUT_EXPORTS.iter().all(|name| !CRATES.contains(name)), "a crate is in both lists");
    }

    #[test]
    fn a_repository_without_the_list_passes() {
        assert_eq!(check(std::path::Path::new("no such folder"), &["crates/doc/src/lost.rs".to_owned()]), Ok(()));
    }
}
