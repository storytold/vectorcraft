//! The check of `cargo xtask ui-commands` that the code of an interface command reads each key that its
//! description names.
//!
//! `{id?: a set, path?}` promises that `id` chooses the set. When the code reads `name`, a call with an `id` saves
//! the current set and answers that all went well.
//!
//! The code of a command is in a function that gets its id as `id` and its params as `p` or `params`: the arm of a
//! `match` on the id whose pattern names the command, as text or by a constant, with the code before and after that
//! `match`, or the whole function when it compares the id (`id == SAVE`, `matches!(id, …)`). The check follows the
//! params as an argument (`p` or `&p`) into the functions of the interface, through the modules and the imports, and
//! into the methods of `app` and `self`. Before and after the `match` it skips a call that gets the id too: such a
//! function handles commands by itself. A key counts as read when its text stands anywhere in that code, also in a
//! constant that the code names.
//!
//! The check leaves out a command when its params go where it cannot follow them: into the engine, into a copy
//! (`p.clone()`) or another value, into a closure as its argument, or into a function that can be one of several. It
//! does so too when the key of a read is a constant that the interface does not have, and when the code names a list
//! that has the text of another constant or of a macro (`[ID, "path"]`). It also leaves out a description
//! that takes the keys of another command (`…options as document.export`), and a command that no arm names or that
//! only gives an error.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use super::command_params::accepted;
use super::flow::{Callable, Span, arguments, callables, is_method, path_start, receiver, type_name, unborrowed};
use super::ignored_type::{function_at, literals, returns_err};
use super::loops::shipped;
use super::random_source::visible_import;
use super::shared_process::{enclosing_brace, type_head};
use super::short_limit::arms;
use super::thread_spawn::{Import, imports};
use super::unknown_command::rows;
use super::unread_params::NO_TABLE;
use super::{File, enclosing_open, is_ident, mask, matching, norm, read_all, skip_ws, split_args, statement_end, words};
use crate::ui_commands::{PANELS, SOURCE};

/// The crates of the interface: the folder with the code of each, and its name in a path.
const INTERFACE: [(&str, &str); 2] = [("crates/ui-dialogs/src", "vectorcraft_ui_dialogs"), ("crates/ui-egui/src", "vectorcraft_ui_egui")];

/// The name of the parameter that has the id of the command.
const ID: &[u8] = b"id";

/// The names of the params of a command, also of one that does not use them.
const PARAMS: [&str; 4] = ["_p", "_params", "p", "params"];

/// The methods that read a key of the params or ask what they are.
const READS: [&str; 3] = ["get", "is_null", "is_object"];

/// The most names in a path that the check follows. An import that leads to itself makes its path longer at each step.
const LONGEST: usize = 16;

/// Checks the descriptions of the app's commands against the code of the interface: `listed`, the `(id, text)` of
/// [`SOURCE`], and the rows of [`PANELS`].
pub fn check<'a>(root: &Path, listed: impl Iterator<Item = (&'a str, &'a str)>) -> Result<(), String> {
    let of_interface = |path: &str| path.ends_with(".rs") && INTERFACE.iter().any(|(folder, _)| path.starts_with(folder));
    let files: Vec<String> = crate::repo_files(root)?.into_iter().filter(|path| of_interface(path) && path != SOURCE && path != PANELS).collect();
    let table = std::fs::read_to_string(root.join(PANELS)).map_err(|e| format!("{PANELS}: {e}"))?;
    let rows = rows(PANELS, &table, &mask(&table)).ok_or_else(|| format!("{PANELS}: {NO_TABLE}"))?;
    let mut commands: Vec<(&str, &str)> = listed.collect();
    commands.extend(rows.iter().filter_map(|row| match &row.fields[..] {
        [Some(id), Some(text)] => Some((id.as_str(), text.as_str())),
        _ => None,
    }));
    let (followed, unread) = unread(read_all(root, &files)?, commands.into_iter());
    if followed == 0 {
        return Err(format!("no command of the app found whose params the code under {} reads", INTERFACE.map(|(folder, _)| folder).join(" and ")));
    }
    if unread.is_empty() {
        return Ok(());
    }
    Err(format!("the params texts of these commands in {SOURCE} or {PANELS} name a key that their code never reads:\n  {}", unread.join("\n  ")))
}

/// How many of the commands the check follows, and the keys that their code does not read, as ``ui.save: `id` ``.
fn unread<'a>(files: Vec<(String, String)>, commands: impl Iterator<Item = (&'a str, &'a str)>) -> (usize, Vec<String>) {
    let interface = Interface::of(files);
    let (mut followed, mut found) = (0, vec![]);
    for (id, text) in commands {
        let Some(keys) = accepted(&HashMap::new(), text, 0).filter(|keys| !keys.is_empty()) else { continue };
        let Some(read) = interface.read_by(id) else { continue };
        followed += 1;
        found.extend(keys.iter().filter(|key| !read.contains(*key)).map(|key| format!("{id}: `{key}`")));
    }
    (followed, found)
}

/// A file of the interface.
struct Source {
    /// The path of the file without its ending, and for `lib.rs` and `mod.rs` the path of their folder.
    module: String,
    src: String,
    /// The code that ships, without its comments and the text of its literals.
    m: Vec<u8>,
    all: Vec<Callable>,
    imports: Vec<Import>,
    /// The structs and the enums that the file declares.
    types: HashSet<String>,
    /// The constants that the file declares, by their names.
    constants: HashMap<String, Vec<Constant>>,
}

struct Constant {
    /// The brace of the function or the `impl` that declares it, or `None` at the top of the file.
    scope: Option<usize>,
    /// The type whose `impl` declares it.
    owner: Option<String>,
    /// The string literals in its value.
    texts: Vec<String>,
    /// Whether it also has text that `texts` lacks: the text of another constant or what a macro such as `concat!` gives.
    is_partial: bool,
    /// Whether it is a list, whose items the code can take one by one.
    is_list: bool,
}

/// The code that runs a command.
struct Code<'a> {
    /// The file in [`Interface::sources`].
    file: usize,
    /// The arm of the `match` on the id, or the body of the function that compares it.
    span: Span,
    /// The name of the params there.
    params: &'a str,
    /// What the function does for all its commands, before and after that `match`.
    around: Vec<Span>,
}

/// A function: its file in [`Interface::sources`] and its place in [`Source::all`].
type Function = (usize, usize);

/// The code of the interface.
struct Interface {
    sources: Vec<Source>,
    /// The file of each [`Source::module`].
    modules: HashMap<String, usize>,
    /// The functions of each name.
    functions: HashMap<String, Vec<Function>>,
    /// Where the functions that get an id write each text, or name a constant that holds only this text: the file, the
    /// offset, and the length of the literal or the name.
    places: HashMap<String, Vec<(usize, usize, usize)>>,
}

impl Interface {
    fn of(files: Vec<(String, String)>) -> Interface {
        let sources: Vec<Source> = files.into_iter().filter_map(|(path, src)| Source::of(&path, src)).collect();
        let modules = sources.iter().enumerate().map(|(file, source)| (source.module.clone(), file)).collect();
        let mut interface = Interface { sources, modules, functions: HashMap::new(), places: HashMap::new() };
        for (file, source) in interface.sources.iter().enumerate() {
            for (at, callable) in source.all.iter().enumerate().filter(|(_, callable)| callable.scope.is_none()) {
                interface.functions.entry(callable.name.clone()).or_default().push((file, at));
            }
        }
        let mut places: HashMap<String, Vec<_>> = HashMap::new();
        for (file, source) in interface.sources.iter().enumerate() {
            for body in source.all.iter().filter(|callable| callable.scope.is_none() && gets_id(callable)).map(|function| function.body) {
                for (at, text) in source.texts(body) {
                    let len = text.len() + 2;
                    places.entry(text).or_default().push((file, at, len));
                }
                for (at, name) in capitals(&source.m, body) {
                    let constant = interface.constant(file, at, name).filter(|constant| !constant.is_partial);
                    if let Some([text]) = constant.map(|constant| &constant.texts[..]) {
                        places.entry(text.clone()).or_default().push((file, at, name.len()));
                    }
                }
            }
        }
        interface.places = places;
        interface
    }

    /// The texts in the code of the command, or `None` when the check does not follow it.
    fn read_by(&self, id: &str) -> Option<BTreeSet<String>> {
        let places = self.places.get(id)?;
        let code: Vec<Code> = places.iter().filter_map(|&(file, at, len)| self.sources[file].code_of(file, at, len)).collect();
        let mut walk = Walk { interface: self, seen: HashSet::new(), read: BTreeSet::new() };
        let followed = code.iter().all(|code| {
            code.around.iter().all(|&span| walk.follow(code.file, span, code.params, true)) && walk.follow(code.file, code.span, code.params, false)
        });
        (followed && !code.is_empty()).then_some(walk.read)
    }

    /// The function that the call of `name` at `at` runs, or `None` when it can be one of several or is not in the
    /// interface. `method` tells whether the call is on a value (`app.save(p)`).
    fn function(&self, file: usize, at: usize, name: &str, method: bool) -> Option<Function> {
        let source = &self.sources[file];
        let found: BTreeSet<Function> = if method {
            // Another value, such as `app.session`, can have a method of the engine.
            let (from, to) = receiver(&source.m, at);
            let of_app = matches!(&source.m[from..to], b"app" | b"self");
            self.named(name, |_, callable| of_app && is_method(callable)).collect()
        } else {
            let (path, imported) = source.called(at, name)?;
            let own = |file: usize, path: &[String]| match path {
                [name] => self.named(name, |at, callable| at == file && enclosing_brace(&self.sources[file].m, callable.span.0).is_none()).collect(),
                [owner, name] if self.sources[file].types.contains(owner) => {
                    self.named(name, |at, callable| self.sources[at].type_around(callable.span.0).as_ref() == Some(owner)).collect()
                }
                _ => vec![],
            };
            self.find(&source.module, &path, imported, &mut HashSet::new(), &own).into_iter().collect()
        };
        let mut found = found.into_iter();
        found.next().filter(|_| found.next().is_none())
    }

    /// The functions of the name that `holds`, which gets the file of each.
    fn named(&self, name: &str, holds: impl Fn(usize, &Callable) -> bool) -> impl Iterator<Item = Function> {
        let of_name = self.functions.get(name).into_iter().flatten().copied();
        of_name.filter(move |&(file, place)| holds(file, &self.sources[file].all[place]))
    }

    /// The constant that the name at `at` stands for, or `None` when it can be one of several or is not in the interface.
    fn constant(&self, file: usize, at: usize, name: &str) -> Option<&Constant> {
        let source = &self.sources[file];
        let (path, imported) = source.path(at, name)?;
        let of_name = |file: usize, name: &str| self.sources[file].constants.get(name).into_iter().flatten();
        if path.len() == 1 && !imported {
            // The innermost one that the function around the name declares.
            let is_around = |open: usize| open < at && matching(&source.m, open).is_some_and(|close| at < close);
            let local = of_name(file, name).filter(|c| c.owner.is_none() && c.scope.is_some_and(is_around)).max_by_key(|c| c.scope);
            if local.is_some() {
                return local;
            }
        }
        let own = |file: usize, path: &[String]| match path {
            [name] => of_name(file, name).filter(|c| c.scope.is_none()).collect(),
            [owner, name] => of_name(file, name).filter(|c| c.owner.as_ref() == Some(owner)).collect(),
            _ => vec![],
        };
        let found: Vec<&Constant> = self.find(&source.module, &path, imported, &mut HashSet::new(), &own);
        let [constant] = found[..] else { return None };
        Some(constant)
    }

    /// What the path can lead to from the module, through the modules and the imports of the interface. `own` gives what
    /// a file declares for the rest of the path. `imported` tells whether an import has the path: its first name then
    /// does not come from a `*` import. `seen` has the searches before this one, since two modules can import from each
    /// other.
    fn find<T>(
        &self,
        module: &str,
        path: &[String],
        imported: bool,
        seen: &mut HashSet<(String, Vec<String>, bool)>,
        own: &dyn Fn(usize, &[String]) -> Vec<T>,
    ) -> Vec<T> {
        let is_new = path.len() <= LONGEST && seen.insert((module.to_owned(), path.to_vec(), imported));
        let Some((first, rest)) = path.split_first().filter(|_| is_new) else { return vec![] };
        let around = match first.as_str() {
            "crate" => INTERFACE.iter().map(|&(folder, _)| folder).find(|folder| module.starts_with(folder)),
            "self" => Some(module),
            "super" => module.rsplit_once('/').map(|(around, _)| around),
            name => INTERFACE.iter().find(|&&(_, of)| of == name).map(|&(folder, _)| folder),
        };
        if let Some(around) = around {
            return self.find(around, rest, false, seen, own);
        }
        let Some(&file) = self.modules.get(module) else { return vec![] };
        let source = &self.sources[file];
        let found = own(file, path);
        if !found.is_empty() {
            return found;
        }
        let inner = format!("{module}/{first}");
        if !rest.is_empty() && self.modules.contains_key(&inner) {
            return self.find(&inner, rest, false, seen, own);
        }
        let of_name = |name: &str| source.imports.iter().filter(|import| import.block.is_none() && import.name == name).collect::<Vec<_>>();
        let named = of_name(first);
        let (imports, rest) = if named.is_empty() && !imported { (of_name("*"), path) } else { (named, rest) };
        imports.into_iter().flat_map(|import| self.find(module, &[&import.path[..], rest].concat(), true, seen, own)).collect()
    }
}

impl Source {
    /// The code of the file that ships, or `None` for a file of tests.
    fn of(path: &str, src: String) -> Option<Source> {
        let m = shipped(&File::new(path, &src), &[])?;
        let module = path.trim_end_matches(".rs").trim_end_matches("/lib").trim_end_matches("/mod").to_owned();
        let mut source = Source { module, src, types: HashSet::new(), imports: imports(&m), all: callables(&m), m, constants: HashMap::new() };
        source.types = [&b"struct"[..], b"enum"].into_iter().flat_map(|keyword| source.declared(keyword)).map(|(_, name)| name).collect();
        for (at, name) in [&b"const"[..], b"static"].into_iter().flat_map(|keyword| source.declared(keyword)).collect::<Vec<_>>() {
            let (scope, owner) = (enclosing_brace(&source.m, at), source.type_around(at));
            // No path that the check reads leads into an inline module.
            if scope.is_none() || owner.is_some() || function_at(&source.all, at).is_some() {
                let end = statement_end(&source.m, at);
                let texts = source.texts((at, end)).into_iter().map(|(_, text)| text).collect();
                let value = (at..end).find(|&i| source.m[i] == b'=').unwrap_or(end);
                let is_text = !words(&source.m, b"str", at, value).is_empty();
                let is_partial = is_text && (source.m[value..end].contains(&b'!') || !capitals(&source.m, (value, end)).is_empty());
                let is_list = source.m[at..value].contains(&b'[');
                source.constants.entry(name).or_default().push(Constant { scope, owner, texts, is_partial, is_list });
            }
        }
        Some(source)
    }

    /// The names that stand after the keyword, such as `const`, with the offsets of the keyword.
    fn declared(&self, keyword: &[u8]) -> Vec<(usize, String)> {
        let name_after = |at: usize| {
            let from = skip_ws(&self.m, at);
            let name = self.m[from..].iter().take_while(|&&c| is_ident(c)).count();
            String::from_utf8_lossy(&self.m[from..from + name]).into_owned()
        };
        words(&self.m, keyword, 0, self.m.len()).into_iter().map(|at| (at, name_after(at + keyword.len()))).collect()
    }

    /// The type whose `impl` is around `at`.
    fn type_around(&self, at: usize) -> Option<String> {
        type_head(&self.m, at).map(|head| type_name(&self.m, head))
    }

    /// The [`Source::path`] of the function `name` that the code calls at `at`, or `None` for a closure and for a
    /// parameter.
    fn called(&self, at: usize, name: &str) -> Option<(Vec<String>, bool)> {
        let function = function_at(&self.all, at)?;
        let is_closure = |c: &Callable| c.name == name && c.scope.is_some_and(|(from, to)| from <= at && at < to);
        let is_local = self.all.iter().any(is_closure) || function.params.iter().any(|param| param == name);
        if is_local && path_start(&self.m, at) == at { None } else { self.path(at, name) }
    }

    /// The path that leads from the module of the file to `name` at `at`, and whether it is the one of an import.
    fn path(&self, at: usize, name: &str) -> Option<(Vec<String>, bool)> {
        let way = norm(&self.m[path_start(&self.m, at)..at]);
        let mut path: Vec<String> = way.split("::").filter(|part| !part.is_empty()).map(str::to_owned).collect();
        path.push(name.to_owned());
        if path[0] == "Self" {
            path[0] = self.type_around(function_at(&self.all, at)?.span.0)?;
        }
        Some(match visible_import(&self.m, &self.imports, at, &path[0]) {
            Some(import) => ([&import.path[..], &path[1..]].concat(), true),
            None => (path, false),
        })
    }

    /// The text of each string literal in the span, with its offset.
    fn texts(&self, span: Span) -> Vec<(usize, String)> {
        literals(&self.m, span).into_iter().map(|(from, to)| (from, self.src[from + 1..to - 1].to_owned())).collect()
    }

    /// The code for the command whose id is at `at` in this file, the one at `file`: the arm of a `match` with the id in
    /// its pattern, or the function that compares the id.
    fn code_of(&self, file: usize, at: usize, len: usize) -> Option<Code<'_>> {
        let m = self.m.as_slice();
        let function = function_at(&self.all, at).filter(|function| gets_id(function))?;
        let params = function.params.iter().find(|name| PARAMS.contains(&name.as_str()))?;
        let mut open = enclosing_open(m, at)?;
        let asked = m[skip_ws(m, open + 1)..].strip_prefix(ID).filter(|_| m[..open].ends_with(b"matches!"));
        // The id can be one of a tuple: `("ui.open", true) =>`.
        while m[open] != b'{' {
            open = enclosing_open(m, open)?;
        }
        if let Some((pattern, body)) = arms(m, open).into_iter().find(|&(pattern, _)| pattern.0 <= at && at < pattern.1) {
            let value = *words(m, b"match", function.body.0, open).last()?;
            // `step.id` is another id.
            let of_id = words(m, ID, value, open).iter().any(|&at| !m[..at].ends_with(b"."));
            let around = vec![(function.body.0, open), (matching(m, open)?, function.body.1)];
            // The span of a block ends at its closing brace, the one of an expression before the comma.
            let whole = &m[body.0..body.1 + usize::from(m[body.0] == b'{')];
            return (of_id && !only_fails(whole)).then_some(Code { file, span: (pattern.0, body.1), params, around });
        }
        let compared = is_id_compared(m[..path_start(m, at)].trim_ascii_end(), &m[skip_ws(m, at + len)..]);
        let runs = compared || asked.is_some_and(|rest| rest.trim_ascii_start().starts_with(b","));
        runs.then_some(Code { file, span: function.body, params, around: vec![] })
    }
}

/// Whether the body of a `match` arm is only an error, also in a block: `Err(…)`, `{ Err(…) }` or `{ return Err(…); }`.
fn only_fails(body: &[u8]) -> bool {
    let mut body = body.trim_ascii();
    while body.starts_with(b"{") && matching(body, 0) == Some(body.len() - 1) {
        body = body[1..body.len() - 1].trim_ascii();
    }
    returns_err(body)
}

/// Whether the function gets the id of a command.
fn gets_id(function: &Callable) -> bool {
    function.params.iter().any(|name| name.as_bytes() == ID)
}

/// Whether the code around a value compares it with the id of the command: `id ==` before it, or `== id` after it.
fn is_id_compared(before: &[u8], after: &[u8]) -> bool {
    [&b"=="[..], b"!="].iter().any(|equals| {
        let left = before.strip_suffix(*equals).and_then(|left| left.trim_ascii_end().strip_suffix(ID));
        let right = after.strip_prefix(*equals).and_then(|right| right.trim_ascii_start().strip_prefix(ID));
        left.is_some_and(|left| !left.last().is_some_and(|&c| is_ident(c) || c == b'.'))
            || right.is_some_and(|right| !right.first().is_some_and(|&c| is_ident(c)))
    })
}

/// What the check knows of the code of one command.
struct Walk<'a> {
    interface: &'a Interface,
    seen: HashSet<(usize, Span, String)>,
    /// The texts in the code.
    read: BTreeSet<String>,
}

impl Walk<'_> {
    /// Adds the texts in the span, also those in the constants that it names. Returns false when it names a list with text
    /// that the check does not know: the code can read the params by each item (`KEYS.iter().map(|key| p.get(key))`).
    fn note(&mut self, file: usize, span: Span) -> bool {
        let source = &self.interface.sources[file];
        self.read.extend(source.texts(span).into_iter().map(|(_, text)| text));
        let mut is_known = true;
        for constant in capitals(&source.m, span).into_iter().filter_map(|(at, name)| self.interface.constant(file, at, name)) {
            self.read.extend(constant.texts.iter().cloned());
            is_known &= !(constant.is_list && constant.is_partial);
        }
        is_known
    }

    /// Reads the code of `span`, where the params have the name `params`. Returns false when they go where the check
    /// cannot follow them, and when they are read by a constant whose text the check does not know. `shared` tells that the
    /// function runs the code for each of its commands: a call there that gets the id too is skipped, as its function
    /// handles commands by itself.
    fn follow(&mut self, file: usize, span: Span, params: &str, shared: bool) -> bool {
        if !self.seen.insert((file, span, params.to_owned())) {
            return true;
        }
        if !self.note(file, span) {
            return false;
        }
        let m = &self.interface.sources[file].m;
        words(m, params.as_bytes(), span.0, span.1).into_iter().all(|at| self.follow_use(file, at, params, shared))
    }

    /// Follows the params from their name at `at`.
    fn follow_use(&mut self, file: usize, at: usize, params: &str, shared: bool) -> bool {
        let m = self.interface.sources[file].m.as_slice();
        let (before, next) = (m[..at].trim_ascii_end(), skip_ws(m, at + params.len()));
        let is_field = before.ends_with(b".") && !before.ends_with(b"..");
        let is_label = m.get(next) == Some(&b':') && m.get(next + 1) != Some(&b':');
        if is_field || is_label {
            return true;
        }
        if m.get(next) == Some(&b'[') {
            return matching(m, next).is_some_and(|close| self.knows_key(file, (next + 1, close)));
        }
        if m.get(next) == Some(&b'.') {
            let method = skip_ws(m, next + 1);
            let reads = READS.iter().any(|read| words(m, read.as_bytes(), method, method + read.len()) == [method]);
            return reads && arguments(m, method).first().is_none_or(|&key| self.knows_key(file, key));
        }
        let Some((callee, place, method)) = argument(m, at, params.len()) else { return false };
        let is_id = |&arg: &Span| {
            let (from, to) = unborrowed(m, arg);
            &m[from..to] == ID
        };
        if shared && arguments(m, callee.0).iter().any(is_id) {
            return true;
        }
        // The function can read the params by a key that it gets beside them.
        if arguments(m, callee.0).iter().any(|&arg| self.named_constant(file, arg).flatten().is_some_and(|constant| constant.is_partial)) {
            return false;
        }
        let name = String::from_utf8_lossy(&m[callee.0..callee.1]).into_owned();
        let Some((file, function)) = self.interface.function(file, callee.0, &name, method) else { return false };
        let function = &self.interface.sources[file].all[function];
        let Some(params) = function.params.get(place + usize::from(method)) else { return false };
        params.bytes().all(is_ident) && self.follow(file, function.body, params, false)
    }

    /// Whether the check knows the key of a read: when it is a constant, the interface has to have that one with all its text.
    fn knows_key(&self, file: usize, key: Span) -> bool {
        self.named_constant(file, key).is_none_or(|constant| constant.is_some_and(|constant| !constant.is_partial))
    }

    /// The constant whose name is the whole argument: `Some(None)` for one that [`Interface::constant`] does not find, and
    /// `None` for any other argument.
    fn named_constant(&self, file: usize, arg: Span) -> Option<Option<&Constant>> {
        let m = &self.interface.sources[file].m;
        let (from, to) = unborrowed(m, arg);
        let (at, name) = capitals(m, (from, to)).pop().filter(|&(at, name)| at + name.len() == to && path_start(m, at) == from)?;
        Some(self.interface.constant(file, at, name))
    }
}

/// The name of the function that the name at `at` is a whole argument of, its place among the arguments, and whether the
/// function is a method.
fn argument(m: &[u8], at: usize, len: usize) -> Option<(Span, usize, bool)> {
    let open = enclosing_open(m, at).filter(|&open| m[open] == b'(')?;
    let args = split_args(m, open + 1, matching(m, open)?);
    let place = args.iter().position(|&arg| unborrowed(m, arg) == (at, at + len))?;
    let end = m[..open].trim_ascii_end().len();
    let from = end - m[..end].iter().rev().take_while(|&&c| is_ident(c)).count();
    (from < end).then(|| ((from, end), place, m[..from].trim_ascii_end().ends_with(b".")))
}

/// The names in capitals in the span, such as of a constant, with their offsets.
fn capitals(m: &[u8], (from, to): Span) -> Vec<(usize, &str)> {
    let mut found = vec![];
    let mut at = from;
    while at < to {
        let end = at + m[at..to].iter().take_while(|&&c| is_ident(c)).count();
        let name = &m[at..end];
        if name.first().is_some_and(u8::is_ascii_uppercase) && !name.iter().any(u8::is_ascii_lowercase) {
            found.extend(std::str::from_utf8(name).ok().map(|name| (at, name)));
        }
        at = end.max(at + 1);
    }
    found
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    const RUN: &str = "crates/ui-egui/src/menus/run.rs";

    /// How many of the commands the check follows, and the keys it reports. The modules around the files are empty
    /// unless `files` has them.
    fn unread(rows: &[(&str, &str)], files: &[(&str, &str)]) -> (usize, Vec<String>) {
        let mut all: BTreeMap<String, String> = super::INTERFACE.iter().map(|(folder, _)| (format!("{folder}/lib.rs"), String::new())).collect();
        for (path, _) in files {
            let folders = path.match_indices('/').map(|(at, _)| &path[..at]).filter(|folder| folder.contains("/src/"));
            all.extend(folders.map(|folder| (format!("{folder}.rs"), String::new())));
        }
        all.extend(files.iter().map(|&(path, src)| (path.to_owned(), src.to_owned())));
        super::unread(all.into_iter().collect(), rows.iter().copied())
    }

    /// A function that runs commands by their ids.
    fn handler(body: &str) -> String {
        format!("fn run(app: &mut App, id: &str, p: &Value) -> Option<Result<Value, String>> {{\n{body}\n}}\n")
    }

    /// The code of `ui.set.save`, whose description names `id` and `path`.
    fn saved(files: &[(&str, &str)]) -> (usize, Vec<String>) {
        unread(&[("ui.set.save", "{id?: a set (default: the current one), path?} write the set")], files)
    }

    /// What [`saved`] gives for code that reads only `path`.
    fn reported() -> (usize, Vec<String>) {
        (1, vec!["ui.set.save: `id`".to_owned()])
    }

    /// Reads `name` and `path`.
    const SAVE: &str = "pub fn save(app: &mut App, p: &Value) -> Result<Value, String> {\n    app.save(opt_text(p, \"name\")?, p.get(\"path\"))\n}\n\
                        fn opt_text<'a>(p: &'a Value, key: &str) -> Result<Option<&'a str>, String> {\n    text_of(p.get(key))\n}\n";

    /// Reads `id` and `path`.
    const SAVE_ID: &str =
        "pub fn save(app: &mut App, params: &Value) -> Result<Value, String> {\n    app.keep(params.get(\"id\"), params.get(\"path\"))\n}\n";

    /// Two modules beside each other.
    const FILES: &str = "crates/ui-egui/src/panels/sets/files.rs";
    const EDITS: &str = "crates/ui-egui/src/panels/sets/edits.rs";

    /// The file that runs `ui.set.save` with `call`, after `import`.
    fn runs(import: &str, call: &str) -> String {
        format!("{import}\n{}", handler(&format!("    match id {{\n        \"ui.set.save\" => Some({call}),\n        _ => None,\n    }}")))
    }

    #[test]
    fn a_key_that_the_code_never_reads_is_reported() {
        let arm = handler("    Some(match id {\n        \"ui.set.save\" => save(app, p),\n        _ => return None,\n    })");
        let several = handler(
            "    match id {\n        \"ui.set.open\" | \"ui.set.save\" if p.get(\"path\").is_some() => Some(app.save(&p[\"name\"])),\n        _ => None,\n    }",
        );
        let constant = format!(
            "const SAVE_SET: &str = \"ui.set.save\";\n{}",
            handler("    match id {\n        SAVE_SET => Some(save(app, &p)),\n        _ => None,\n    }")
        );
        let compared = handler("    if id != \"ui.set.save\" {\n        return None;\n    }\n    Some(save(app, p))");
        let asked = handler("    matches!(id, \"ui.set.open\" | \"ui.set.save\").then(|| save(app, p))");
        for code in [&arm, &constant, &compared, &asked] {
            assert_eq!(saved(&[(RUN, &format!("{code}{SAVE}"))]), reported(), "{code}");
        }
        assert_eq!(saved(&[(RUN, &several)]), reported());
    }

    #[test]
    fn the_params_are_followed_into_the_functions_of_other_files() {
        let with_type = |save: &str, name: &str, key: &str| {
            format!(
                "{save}pub struct {name};\nimpl {name} {{\n    pub fn write(p: &Value) -> Value {{\n        kept(p.get(\"path\"), p.get(\"{key}\"))\n    }}\n}}\n"
            )
        };
        let files = with_type(SAVE, "Kept", "name");
        let edits = with_type(SAVE_ID, "Edited", "id");
        for (import, of_files, of_edits) in [
            ("", "crate::panels::sets::files::save(app, p)", "crate::panels::sets::edits::save(app, p)"),
            ("", "super::super::panels::sets::files::save(app, p)", "super::super::panels::sets::edits::save(app, p)"),
            ("use crate::panels::sets::{edits, files as store};", "store::save(app, p)", "edits::save(app, p)"),
            ("use crate::panels::sets::files::save;\nuse crate::panels::sets::edits::save as keep;", "save(app, p)", "keep(app, p)"),
            ("use crate::panels::sets::files::*;", "save(app, p)", "crate::panels::sets::edits::save(app, p)"),
            ("use crate::panels::sets::{edits::Edited, files::Kept};", "Kept::write(p)", "Edited::write(p)"),
        ] {
            for (call, unread) in [(of_files, reported()), (of_edits, (1, vec![]))] {
                assert_eq!(saved(&[(RUN, &runs(import, call)), (FILES, &files), (EDITS, &edits)]), unread, "{import} {call}");
            }
        }
        // A method has `self` before its other parameters.
        let method =
            "impl App {\n    fn save(&mut self, given: &Value) -> Result<Value, String> {\n        self.write(given.get(\"path\"))\n    }\n}\n";
        assert_eq!(saved(&[(RUN, &runs("", "app.save(p)")), (FILES, method)]), reported());
        // Each place that handles the command counts.
        let first = handler("    (id == \"ui.set.save\" && p.get(\"id\").is_some()).then(|| app.save_one())");
        let run = runs("use crate::panels::sets::files::save;", "save(app, p)");
        assert_eq!(saved(&[(RUN, &run), (FILES, SAVE), ("crates/ui-dialogs/src/sets.rs", &first)]), (1, vec![]));
    }

    /// The two crates can have a function at the same path, and a module can give a function of another module, also by
    /// another name.
    #[test]
    fn a_path_leads_through_the_crates_and_what_a_module_imports() {
        const SETS: &str = "crates/ui-egui/src/panels/sets.rs";
        const SHARED: &str = "crates/ui-dialogs/src/panels/sets/files.rs";
        for (sets, call, found) in [
            ("", "crate::panels::sets::files::save(app, p)", (1, vec![])),
            ("", "vectorcraft_ui_dialogs::panels::sets::files::save(app, p)", reported()),
            ("mod files;\npub use files::*;", "crate::panels::sets::save(app, p)", (1, vec![])),
            ("mod files;\npub use files::save as write;", "crate::panels::sets::write(app, p)", (1, vec![])),
            ("pub use vectorcraft_ui_dialogs::panels::sets::files::save;", "crate::panels::sets::save(app, p)", reported()),
            ("pub use vectorcraft_ui_dialogs::panels::sets::files as shared;", "crate::panels::sets::shared::save(app, p)", reported()),
            // A module that does not have the function, one that imports from other crates, one that imports from itself,
            // and an import that leads to itself.
            ("", "crate::panels::sets::save(app, p)", (0, vec![])),
            ("use craft::ui::*;\nuse egui::*;\nuse serde_json::*;", "crate::panels::sets::save(app, p)", (0, vec![])),
            ("pub use super::sets::*;", "crate::panels::sets::save(app, p)", (0, vec![])),
            ("pub use save::save;", "crate::panels::sets::save(app, p)", (0, vec![])),
        ] {
            let run = runs("", call);
            assert_eq!(saved(&[(RUN, &run), (SETS, sets), (FILES, SAVE_ID), (SHARED, SAVE)]), found, "{sets} {call}");
        }
    }

    /// The code before and after the `match` counts for each arm. Calls that also take the command id handle
    /// their own commands.
    #[test]
    fn what_the_function_reads_for_the_arm_counts() {
        let arm = |save: &str| format!("match id {{\n        \"ui.set.save\" => Some({save}),\n        _ => None,\n    }}");
        let with_set = arm("app.save(set, p.get(\"path\"))");
        let without_set = arm("app.save(p.get(\"path\"))");
        for (body, found) in [
            (format!("    let set = p.get(\"id\");\n    {with_set}"), (1, vec![])),
            (format!("    let set = chosen(p);\n    {with_set}"), (1, vec![])),
            (format!("    let (set, _) = (chosen(p), 1);\n    {with_set}"), (1, vec![])),
            (format!("    let mut set = None;\n    if app.many() {{\n        set = chosen(p);\n    }}\n    {with_set}"), (1, vec![])),
            (with_set.replacen("match id {", "match (id, p.get(\"id\")) {", 1).replacen("\"ui.set.save\" =>", "(\"ui.set.save\", set) =>", 1), (1, vec![])),
            (format!("    let saved = {};\n    note(p.get(\"id\"));\n    saved", arm("app.save(p.get(\"path\"))")), (1, vec![])),
            (format!("    let other = chosen(p);\n    {without_set}"), (1, vec![])),
            (format!("    validate(p)?;\n    {without_set}"), (1, vec![])),
            (format!("    let saved = {without_set};\n    validate(p)?;\n    saved"), (1, vec![])),
            (format!("    check_ui_texts(id, p)?;\n    {without_set}"), reported()),
            (with_set.replacen("\"ui.set.save\" =>", "\"ui.set.open\" => {\n            let set = p.get(\"id\");\n            Some(app.open(set))\n        }\n        \"ui.set.save\" =>", 1), reported()),
            // The engine reads what the arm uses.
            (format!("    let set = app.session.chosen(p);\n    {with_set}"), (0, vec![])),
            (format!("    let saved = {without_set};\n    external::validate(p)?;\n    saved"), (0, vec![])),
        ] {
            let helpers = "fn chosen(p: &Value) -> Option<u64> {\n    p.get(\"id\").and_then(Value::as_u64)\n}\n\
                           fn validate(p: &Value) -> Result<(), String> {\n    check(p.get(\"id\"))\n}\n\
                           fn check_ui_texts(id: &str, p: &Value) -> Result<(), String> {\n    check(p.get(\"id\"))\n}\n";
            assert_eq!(saved(&[(RUN, &format!("{}{helpers}", handler(&body)))]), found, "{body}");
        }
    }

    #[test]
    fn command_ids_and_keys_resolve_in_the_scope_that_uses_them() {
        const SHARED: &str = "crates/ui-dialogs/src/sets.rs";
        const SETS: &str = "crates/ui-egui/src/panels/sets.rs";
        let files = "pub const KEY: &str = \"name\";\npub const COMMAND: &str = \"ui.set.save\";\n";
        let shared = "pub const KEY: &str = \"id\";\npub const COMMAND: &str = \"ui.set.open\";\n";
        let reexports = "pub use files::*;\npub use vectorcraft_ui_dialogs::sets::KEY as ID_KEY;";
        for (import, id, key, found) in [
            ("use crate::panels::sets::files::{COMMAND, KEY};", "COMMAND", "KEY", reported()),
            ("use crate::panels::sets::*;", "COMMAND", "KEY", reported()),
            ("use crate::panels::sets::{COMMAND as SAVE, ID_KEY as KEY};", "SAVE", "KEY", (1, vec![])),
            ("", "crate::panels::sets::COMMAND", "vectorcraft_ui_dialogs::sets::KEY", (1, vec![])),
            ("use vectorcraft_ui_dialogs::sets::COMMAND;", "COMMAND", "vectorcraft_ui_dialogs::sets::KEY", (0, vec![])),
            ("use external::KEY;", "\"ui.set.save\"", "KEY", (0, vec![])),
            ("", "\"ui.set.save\"", "external::KEY", (0, vec![])),
        ] {
            for read in [format!("p.get({key})"), format!("&p[{key}]")] {
                let run = format!(
                    "{import}\n{}",
                    handler(&format!("    match id {{\n        {id} => Some(app.save({read}, p.get(\"path\"))),\n        _ => None,\n    }}"))
                );
                assert_eq!(saved(&[(RUN, &run), (SETS, reexports), (FILES, files), (SHARED, shared)]), found, "{import} {id} {read}");
            }
        }
        let run = "struct Kit;\nimpl Kit {\n    const KEY: &str = \"id\";\n    const COMMAND: &str = \"ui.set.save\";\n";
        for key in ["Self::KEY", "Kit::KEY"] {
            let arm = handler(&format!(
                "    match id {{\n        Self::COMMAND => Some(app.save(p.get({key}), p.get(\"path\"))),\n        _ => None,\n    }}"
            ));
            assert_eq!(saved(&[(RUN, &format!("{run}{arm}}}\n")), (FILES, files), (SHARED, shared)]), (1, vec![]), "{key}");
        }
    }

    /// A value that is compared with the id of a command, and is not the id that the function gets, runs nothing.
    #[test]
    fn only_a_comparison_with_the_id_that_the_function_gets_counts() {
        for asked in [
            "p[\"target\"] == \"ui.set.save\" && p.get(\"id\").is_some()",
            "\"ui.set.save\" == target && p.get(\"id\").is_some()",
            "step.id == \"ui.set.save\" && p.get(\"id\").is_some()",
            "matches!(target, \"ui.set.save\") && p.get(\"id\").is_some()",
            "match p[\"target\"].as_str() {\n        Some(\"ui.set.save\") => p.get(\"id\").is_some(),\n        _ => false,\n    }",
            "match step.id {\n        \"ui.set.save\" => p.get(\"id\").is_some(),\n        _ => false,\n    }",
        ] {
            let asks = format!("fn shows(step: &Step, id: &str, p: &Value) -> bool {{\n    let target = step.target();\n    {asked}\n}}\n");
            let code = format!("{}{SAVE}{asks}", runs("", "save(app, p)"));
            assert_eq!(saved(&[(RUN, &code)]), reported(), "{asked}");
        }
    }

    #[test]
    fn a_key_that_the_code_reads_in_any_form_is_not_reported() {
        for (before, call) in [
            ("", "app.save(&p[\"id\"], p.get(\"path\"))"),
            ("    let given = |key: &str| p.get(key);\n    let set = || given(\"id\");\n", "app.save(set(), given(\"path\"))"),
            ("", "app.save(p.get(ID), p.get(\"path\"))"),
            ("", "KEYS.iter().try_for_each(|key| app.set(key, p.get(key)))"),
        ] {
            let arm = format!("{before}    match id {{\n        \"ui.set.save\" => Some({call}),\n        _ => None,\n    }}");
            let src = format!("const ID: &str = \"id\";\nstatic KEYS: [&str; 2] = [\"id\", \"path\"];\n{}", handler(&arm));
            assert_eq!(saved(&[(RUN, &src)]), (1, vec![]), "{call}");
        }
    }

    /// A constant can take its text from another constant or from a macro. The check leaves out a command whose code reads
    /// the params by one, and does not take one for the id of a command.
    #[test]
    fn a_constant_with_text_from_elsewhere_leaves_its_command_out() {
        for (value, found) in [
            ("KEY: &str = \"id\"", (1, vec![])),
            ("KEY: &str = \"name\"", reported()),
            ("KEY: &str = ID", (0, vec![])),
            ("KEY: &str = concat!(\"i\", \"d\")", (0, vec![])),
            ("KEY: [&str; 2] = [ID, \"name\"]", (0, vec![])),
            // A number is no key.
            ("KEY: &str = \"name\";\nconst SIZE: usize = ID.len()", reported()),
        ] {
            for call in ["app.save(p.get(KEY), p.get(\"path\"), SIZE)", "app.save(text_of(KEY, p), p.get(\"path\"), SIZE)"] {
                let helper = "fn text_of(key: &str, p: &Value) -> Option<String> {\n    p.get(key).map(Value::to_string)\n}\n";
                let src = format!("const ID: &str = \"id\";\nconst {value};\n{helper}{}", runs("", call));
                assert_eq!(saved(&[(RUN, &src)]), found, "{value} {call}");
            }
        }
        let arm = handler("    match id {\n        SAVE_SET => Some(app.save(p.get(\"path\"))),\n        _ => None,\n    }");
        for (value, found) in [("\"ui.set.save\"", reported()), ("concat!(\"ui.set.save\", SUFFIX)", (0, vec![]))] {
            assert_eq!(saved(&[(RUN, &format!("const SAVE_SET: &str = {value};\n{arm}"))]), found, "{value}");
        }
    }

    /// The code can read the params by each item of a list, itself or in a function that gets the item. The check leaves the
    /// command out when an item has its text from another constant or from a macro.
    #[test]
    fn a_list_of_keys_with_text_from_elsewhere_leaves_its_command_out() {
        let helper = "fn text_of(key: &str, p: &Value) -> Option<String> {\n    p.get(key).map(Value::to_string)\n}\n";
        for (keys, found) in [
            ("[&str; 2] = [\"id\", \"path\"]", (1, vec![])),
            ("[&str; 2] = [\"name\", \"path\"]", reported()),
            ("[&str; 2] = [ID, \"path\"]", (0, vec![])),
            ("&[&str] = &[concat!(\"i\", \"d\"), \"path\"]", (0, vec![])),
        ] {
            for read in ["p.get(key)", "text_of(key, p)"] {
                let call = format!("KEYS.iter().for_each(|key| app.set(key, {read}))");
                let src = format!("const ID: &str = \"id\";\nconst KEYS: {keys};\n{helper}{}", runs("", &call));
                assert_eq!(saved(&[(RUN, &src)]), found, "{keys} {read}");
            }
        }
    }

    #[test]
    fn a_command_that_the_check_cannot_follow_is_left_out() {
        let method = "impl App {\n    fn save(&mut self, p: &Value) {}\n}\n";
        for (import, call) in [
            // Into the engine, also where the interface has a function or a method of the same name.
            ("", "app.session.execute(id, p)"),
            ("", "app.session.save(p)"),
            ("", "vectorcraft_engine::panels::sets::files::save(app, p)"),
            ("use vectorcraft_engine::panels::sets::files;", "files::save(app, p)"),
            ("use vectorcraft_engine::save;", "save(app, p)"),
            // A function that the file does not say where it comes from.
            ("", "save(app, p)"),
            ("", "files::save(app, p)"),
            // Into a copy and another value.
            ("", "app.save(p.clone())"),
            ("", "app.save(json!({ \"given\": p }))"),
            ("", "{\n            let given = p;\n            app.save(given)\n        }"),
            // Into one of two functions, and into a closure that gets the params.
            ("use crate::panels::sets::{edits::*, files::*};", "save(app, p)"),
            ("", "{\n            let save = |given: &Value| app.keep(given);\n            save(p)\n        }"),
            // A command that only gives an error.
            ("", "Err(format!(\"{id} acts while its key is held\"))"),
        ] {
            let run = runs(import, call);
            assert_eq!(saved(&[(RUN, &run), (FILES, SAVE), (EDITS, SAVE), ("crates/ui-egui/src/app.rs", method)]), (0, vec![]), "{import} {call}");
        }
        // A block that is only an error, and one that reads the params or can do something else before its error.
        for (body, found) in [
            ("{\n            Some(Err(\"unsupported\".into()))\n        }", (0, vec![])),
            ("{\n            // Not here.\n            return Some(Err(\"unsupported\".into()));\n        }", (0, vec![])),
            ("{ { Some(Err(\"unsupported\".into())) } }", (0, vec![])),
            ("{\n            app.note(p.get(\"path\"));\n            Some(Err(\"unsupported\".into()))\n        }", reported()),
            (
                "{\n            if app.is_busy() {\n                return Some(Err(\"busy\".into()));\n            }\n            Some(app.keep(p.get(\"path\")))\n        }",
                reported(),
            ),
        ] {
            let run = handler(&format!("    match id {{\n        \"ui.set.save\" => {body}\n        _ => None,\n    }}"));
            assert_eq!(saved(&[(RUN, &run)]), found, "{body}");
        }
        // A list, a call and a test name the id, and no code runs it.
        let named = "const IDS: [&str; 1] = [\"ui.set.save\"];\nfn open(app: &mut App, p: &Value) {\n    app.run(\"ui.set.save\", p);\n}\n";
        let test = "#[cfg(test)]\nmod tests {\n    fn run(id: &str, p: &Value) -> bool {\n        id == \"ui.set.save\"\n    }\n}\n";
        assert_eq!(saved(&[(RUN, &format!("{named}{test}"))]), (0, vec![]));
        // The description names no key, or those of another command too.
        let code = format!("{}{SAVE}", runs("", "save(app, p)"));
        for text in ["{}", "{id?, …options as document.export}"] {
            assert_eq!(unread(&[("ui.set.save", text)], &[(RUN, &code)]), (0, vec![]), "{text}");
        }
    }
}
