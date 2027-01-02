//! The `command-params` step: the params texts of the engine's commands against the code that runs them
//! and the tests that call them.
//!
//! `Session::execute` refuses a parameter that the command's params text does not list. When the code
//! of a command reads such a parameter, every use of it fails, and for a command in `UNCHECKED` the text
//! hides it. The step reads the whole tree, because an edit of a text breaks tests that the change does
//! not touch. It reports five things:
//!
//! - A key that the code of a command reads and its text does not list ([`unlisted_reads`]).
//! - A key that a test gives a command and its text does not list: every hit of the `unlisted-param` rule
//!   ([`command_params`]), not only those in changed lines.
//! - An id that a test runs and no command has: every hit of the `unknown-command` rule
//!   ([`super::unknown_command`]). A renamed command breaks tests of other files too.
//! - A params text that cannot be read: every hit of the `unread-params` rule ([`unread_params`]). The
//!   first two checks leave out the command of such a text.
//! - A parameter that a command needs and a test leaves out: every hit of the `missing-param` rule
//!   ([`super::missing_param`]).
//!
//! A read is `p.get("key")`, `p.contains_key("key")` or `p["key"]`, with a literal or a constant, where
//! `p` is the second parameter of what runs the command. The parameters are followed as an argument (`p`
//! or `&p`) into the functions of the engine that take them, also where such a function takes the key
//! (`bool_or(p, "key", false)`). The crates split from the engine ([`SPLIT`]) count as a part of it. A
//! call that can lead to another crate (`serde_json::to_value(p)`) is not followed, and a name that the
//! code has given another value is not read as the parameter. After `use super::size::set as put;` the call
//! `put(p)` leads to `set`, and so does `helpers::put(p)` when the module `helpers` has the import. An
//! import in a block comes before a function or an import outside of the block.
//!
//! Several commands can reach one read, and a function can ask for a key that only some of them take. The
//! step reports a read only when none of the commands that reach it lists the key or leaves its keys open,
//! and when it can tell that nothing else reaches it: each place that names one of the functions on the
//! way, also by a name that an import gives it, is a call that it followed. An import alone is no use of a
//! function of the engine. The step leaves out a read that code leaves to saved steps ([`SAVED`]): saved
//! steps are not checked and can hold keys of their own.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;

use super::command_params::Known;
use super::command_specs::{self, Code, Spec, text_of};
use super::flow::{Callable, Span, arguments, callables, path_start, plain_let, type_name, unborrowed};
use super::name_scopes::binders;
use super::reach::param_spans;
use super::shared_process::type_head;
use super::{
    File, Hit, Lines, Rule, allows, angle_end, blank, bound_at, cached_read, calls_at, cfg_requires_test, closure_param_patterns, closure_params_end,
    command_params, contains, discover_path_overrides, enclosing_block, find, in_regions, is_assignment, is_ident, is_scanned, is_test_file, mask,
    matching, module_cfgs, parallel, read_all, read_small, shadows_helper, skip_ws, split_args, statement_start, test_regions, tests_in,
    unknown_command, unread_params, with_root_routes, words,
};

const ENGINE: &str = "crates/engine/src/";

/// The crates below the engine that have a part of the code of its commands: the name in an import, and the folder.
const SPLIT: &[(&str, &str)] = &[("vectorcraft_addons", "crates/addons/src/"), ("vectorcraft_engine_base", "crates/engine-base/src/")];

/// The folder of the crate that has the file, when that is the engine or a crate split from it.
fn crate_folder(path: &str) -> Option<&'static str> {
    SPLIT.iter().map(|&(_, folder)| folder).chain([ENGINE]).find(|folder| path.starts_with(folder))
}

/// Whether the file is one of the engine or of a crate split from it.
fn is_engine_file(path: &str) -> bool {
    crate_folder(path).is_some()
}

/// Whether `root` is the name of a crate split from the engine.
fn is_split(root: &str) -> bool {
    SPLIT.iter().any(|(name, _)| *name == root)
}

/// What code calls to know that a saved step runs.
const SAVED: &[&[u8]] = &[b"replaying", b"restoring_selection"];

/// How many names, each given to the next, the answer to that is followed through.
const NAMES: usize = 4;

/// A function of the engine that is not a method.
struct Function {
    /// The index of its [`Code`].
    code: usize,
    name: String,
    /// The type of the `impl` it is in.
    of_type: Option<String>,
    params: Vec<String>,
    /// Whether each parameter is a JSON value or a map of them.
    values: Vec<bool>,
    span: Span,
    body: Span,
}

/// A place in the engine's code, and the function around it.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Site {
    code: usize,
    at: usize,
    function: Option<usize>,
}

/// The key that a read asks for, or that a call gives to a function.
#[derive(Clone)]
enum Key {
    Written(String, Site),
    /// The parameter of the function that holds it.
    Param(usize),
    Unknown,
}

/// What a function, or what runs a command, does with its parameters.
#[derive(Default)]
struct Uses {
    /// The key of each read, and whether only a saved step gets there.
    reads: Vec<(Key, bool)>,
    calls: Vec<Call>,
}

struct Call {
    callee: usize,
    /// The parameter of the callee that gets the command's parameters.
    param: usize,
    keys: Vec<Key>,
    /// Whether only a saved step gets there.
    saved: bool,
}

/// The keys that a call gives, one for each parameter of the function.
type Given = Vec<Option<(String, Site)>>;

/// A function to read next: its index, the parameter that gets the command's parameters, the keys given,
/// and whether only a saved step gets there.
type Next = (usize, usize, Given, bool);

/// The reads of a command: where each key is written, the key, and whether only a saved step reads it.
type Reads = HashSet<(Site, String, bool)>;

/// What an import names. Each item of `use {serde_json::Value, super::b};` has a path of its own and counts
/// as an import of its own.
#[derive(Clone, Copy)]
struct Import {
    /// Its path, without the `use`.
    path: Span,
    /// The block that gets its names, or the whole file.
    scope: Span,
    /// Whether it has no `cfg`, and so is in every build.
    always: bool,
}

impl Import {
    /// Whether the code at `at` gets its names. `None` is a place that is not known, which can get them.
    fn reaches(&self, at: Option<usize>) -> bool {
        at.is_none_or(|at| self.scope.0 <= at && at <= self.scope.1)
    }
}

/// The imports of a file outside its test code.
struct Imports {
    /// From the engine.
    own: Vec<Import>,
    /// From elsewhere.
    others: Vec<Import>,
}

impl Imports {
    /// Whether one import of the file `m` gives the name `name`, and no other one does.
    fn give_once(&self, m: &[u8], name: &str) -> bool {
        self.own.iter().chain(&self.others).filter(|import| gives_name(m, import.path, name)).count() == 1
    }
}

/// What an import names, for one of the names in [`Engine::renamed`]: `super::size::set` in
/// `use super::size::set as put;`.
struct Renamed {
    path: String,
    /// The code with the import, and where the path, or its item of a list, is there.
    code: usize,
    at: usize,
    import: Import,
}

impl Renamed {
    /// Whether the import gives the `name` that its path ends with: `use super::helpers::put;`.
    fn passes_on(&self, name: &str) -> bool {
        self.path.rsplit("::").next() == Some(name)
    }
}

struct Engine {
    codes: Vec<Code>,
    /// [`Code::m`] without test code, imports and macros that [`command_specs`] writes out.
    shipped: Vec<Vec<u8>>,
    functions: Vec<Function>,
    by_name: HashMap<String, Vec<usize>>,
    /// The names of the engine's modules.
    modules: HashSet<String>,
    /// The names that imports from the engine give with `as`.
    aliases: HashSet<String>,
    /// The imports of each file.
    imports: Vec<Imports>,
    /// The imports of each file from other crates.
    foreign: Vec<Vec<Span>>,
    /// The names that each file imports from the crates of [`SPLIT`], with their paths and scopes.
    split: Vec<HashMap<String, (String, Span)>>,
    /// The names that imports give with `as`, or in a block of a file that has a function of the name, each with the
    /// imports of all files that give it.
    renamed: HashMap<String, Vec<Renamed>>,
    /// The names of the constants of each file.
    declared: Vec<HashSet<String>>,
    /// The string constants of each file, and those of all files that have the same text wherever they are.
    consts: Vec<HashMap<String, String>>,
    common: HashMap<String, String>,
    /// The names of the functions followed, by where they are.
    followed: HashSet<(usize, usize)>,
    /// The functions whose code calls each function followed.
    callers: HashMap<usize, HashSet<Option<usize>>>,
    uses: HashMap<(usize, usize), Rc<Uses>>,
}

/// A read of a key that no command which reaches it lists.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Unlisted {
    pub(super) path: String,
    pub(super) line: usize,
    pub(super) key: String,
    /// The ids of the commands.
    pub(super) commands: Vec<String>,
}

impl Unlisted {
    fn show(&self) -> String {
        let ids: Vec<String> = self.commands.iter().take(5).map(|id| format!("`{id}`")).collect();
        let more = self.commands.len().saturating_sub(ids.len());
        let more = if more == 0 { String::new() } else { format!(" and {more} more") };
        format!("{}:{}: reads `{}`, which the params text of {}{more} does not list", self.path, self.line, self.key, ids.join(", "))
    }
}

/// The `command-params` step.
pub fn run(root: &Path) -> Result<(), String> {
    let files: Vec<String> = crate::repo_files(root)?.into_iter().filter(|p| is_scanned(p)).collect();
    let sources = read_all(root, &files)?;
    let Checked { commands, reads, only_theirs, unlisted } = unlisted_reads(&sources);
    if commands == 0 || only_theirs == 0 {
        return Err(format!("command-params: {commands} commands found under {ENGINE}, with {only_theirs} reads to check"));
    }
    let known = Known::of(&sources, &sources, &|path| source_of(&sources, path));
    let effects = known.effects();
    if effects == 0 {
        return Err("command-params: no effects found under crates/effects/src/".to_owned());
    }
    if !known.has_app_ids() {
        return Err(format!("command-params: no commands of the app found in {}", crate::ui_commands::MIRROR));
    }
    let cfgs = inherited_cfgs(root, &files, &sources)?;
    let (unread, found): (Vec<Hit>, Vec<Hit>) = in_files(&sources, &known, &cfgs).into_iter().partition(|hit| hit.rule == Rule::UnreadParams);
    let (given, runs): (Vec<Hit>, Vec<Hit>) = found.into_iter().partition(|hit| hit.rule == Rule::UnlistedParam);
    let (missing, unknown): (Vec<Hit>, Vec<Hit>) = runs.into_iter().partition(|hit| hit.rule == Rule::MissingParam);
    if unlisted.is_empty() && given.is_empty() && missing.is_empty() && unknown.is_empty() && unread.is_empty() {
        println!(
            "command-params: the params texts of {commands} commands list what the tests give them and what their code reads ({only_theirs} of {reads} reads checked), and the tests give {effects} effects parameters that they take"
        );
        return Ok(());
    }
    let mut failed = vec![];
    let shown: Vec<String> = unlisted.iter().map(Unlisted::show).chain(given.iter().map(Hit::show)).collect();
    if !shown.is_empty() {
        failed.push(format!(
            "command-params: {} parameter(s) missing from a params text:\n{}\nList the key in the `{{…}}` the text starts with (a key named only in the prose after it is refused), or take it out of the test.",
            shown.len(),
            shown.join("\n")
        ));
    }
    if !missing.is_empty() {
        let shown: Vec<String> = missing.iter().map(Hit::show).collect();
        failed.push(format!("command-params: {} run(s) of a command without a parameter that it needs:\n{}", shown.len(), shown.join("\n")));
    }
    if !unknown.is_empty() {
        let shown: Vec<String> = unknown.iter().map(Hit::show).collect();
        failed.push(format!("command-params: {} run(s) of a command that does not exist:\n{}", shown.len(), shown.join("\n")));
    }
    if !unread.is_empty() {
        let shown: Vec<String> = unread.iter().map(Hit::show).collect();
        let advice = Rule::UnreadParams.advice();
        failed.push(format!("command-params: {} params text(s) that cannot be read:\n{}\nFix: {advice}", shown.len(), shown.join("\n")));
    }
    Err(failed.join("\n"))
}

/// The text of the file `path` of `sources`.
pub(super) fn source_of(sources: &[(String, String)], path: &str) -> Option<String> {
    sources.iter().find(|(own, _)| own == path).map(|(_, src)| src.clone())
}

/// The `cfg` predicates that the modules of the app's code in `sources` inherit, by their files. `files` are the
/// scanned files of the tree at `root`.
fn inherited_cfgs(root: &Path, files: &[String], sources: &[(String, String)]) -> Result<HashMap<String, Vec<String>>, String> {
    let of_app = sources.iter().filter(|(path, src)| unknown_command::concerns(path, src.as_bytes()) && !is_test_file(path));
    let paths: Vec<String> = of_app.map(|(path, _)| path.clone()).collect();
    let read = cached_read(|path| read_small(root, path));
    Ok(module_cfgs(&paths, &read, &with_root_routes(discover_path_overrides(root, None, &read)?, files)))
}

/// The hits of `unlisted-param`, `missing-param`, `unknown-command` and `unread-params` in all of `sources`. `cfgs` are
/// the `cfg` predicates that the module of a file inherits, by its path.
fn in_files(sources: &[(String, String)], known: &Known, cfgs: &HashMap<String, Vec<String>>) -> Vec<Hit> {
    let hits = parallel::map(sources, |(path, src)| {
        let (runs, declares) = (known.concerns(path, src), unread_params::concerns(path, src));
        if !runs && !declares {
            return vec![];
        }
        let file = File::new(path, src);
        let inherited = cfgs.get(path).map(Vec::as_slice).unwrap_or_default();
        let mut hits = if runs { command_params::hits(&file, inherited, known) } else { vec![] };
        hits.extend(unread_params::hits(&file));
        if !hits.is_empty() {
            let allows = allows(src, &file.m);
            hits.retain(|h| !allows.iter().any(|&(line, rule)| rule == h.rule && line + 1 >= h.first && line <= h.line));
        }
        hits
    });
    hits.into_iter().flatten().collect()
}

/// What [`unlisted_reads`] checked.
struct Checked {
    commands: usize,
    /// How many reads the commands reach.
    reads: usize,
    /// How many of them nothing else reaches.
    only_theirs: usize,
    unlisted: Vec<Unlisted>,
}

/// The keys that the code of the commands of `sources` reads and their texts do not list.
fn unlisted_reads(sources: &[(String, String)]) -> Checked {
    let (declaring, specs) = command_specs::specs(sources);
    let params = command_params::keys_of(&specs);
    let mut engine = Engine::new(sources, declaring);
    let mut reached: BTreeMap<(Site, String), Vec<(usize, bool)>> = BTreeMap::new();
    for (i, spec) in specs.iter().enumerate() {
        for (site, key, saved) in engine.reads_of(spec) {
            reached.entry((site, key)).or_default().push((i, saved));
        }
    }
    let open = engine.open(sources);
    let mut found = vec![];
    let (reads, mut only_theirs) = (reached.len(), 0);
    for ((site, key), commands) in reached {
        if commands.iter().all(|&(_, saved)| saved) || site.function.is_some_and(|f| open.contains(&f)) {
            continue;
        }
        only_theirs += 1;
        let listed = |id: &str| params.get(id).is_none_or(|keys| keys.contains(&key));
        if commands.iter().any(|&(i, _)| listed(&specs[i].id)) {
            continue;
        }
        let code = &engine.codes[site.code];
        let line = code.used_at.unwrap_or_else(|| Lines::new(&code.src).of(site.at));
        let mut commands: Vec<String> = commands.into_iter().filter(|&(_, saved)| !saved).map(|(i, _)| specs[i].id.clone()).collect();
        commands.sort();
        commands.dedup();
        found.push(Unlisted { path: code.path.clone(), line, key, commands });
    }
    found.sort();
    found.dedup();
    Checked { commands: specs.len(), reads, only_theirs, unlisted: found }
}

impl Engine {
    /// `declaring`: the code of the commands, whose indexes the commands hold.
    fn new(sources: &[(String, String)], declaring: Vec<Code>) -> Engine {
        let read: HashSet<String> = declaring.iter().filter(|code| code.used_at.is_none()).map(|code| code.path.clone()).collect();
        let more = sources.iter().filter(|(path, _)| is_engine_file(path) && !is_test_file(path) && !read.contains(path));
        let mut codes = declaring;
        codes.extend(more.map(|(path, src)| Code { path: path.clone(), used_at: None, src: src.clone(), m: mask(src) }));
        let read = |code: &Code| {
            let tests = test_code(code);
            let all: Vec<Import> = import_paths(&code.m).into_iter().filter(|import| !in_regions(&tests, import.path.0)).collect();
            (shipped(code, &tests, imports(&code.m)), all)
        };
        let (shipped, imported): (Vec<Vec<u8>>, Vec<Vec<Import>>) = parallel::map(&codes, read).into_iter().unzip();
        let own = codes.iter().flat_map(|code| modules(&code.m).into_iter().chain([module_name(&code.path).to_owned()]));
        let modules: HashSet<String> = own.chain(SPLIT.iter().map(|(name, _)| (*name).to_owned())).collect();
        let split = |(code, all): (&Code, &Vec<Import>)| {
            let (own, others): (Vec<usize>, Vec<usize>) = (0..all.len()).partition(|&i| starts_in_engine(&code.m, all, i, &modules, &mut vec![]));
            let pick = |of: Vec<usize>| -> Vec<Import> { of.into_iter().map(|i| all[i]).collect() };
            Imports { own: pick(own), others: pick(others) }
        };
        let imports_of: Vec<Imports> = codes.iter().zip(&imported).map(split).collect();
        let mut aliases = HashSet::<String>::new();
        for (code, imports) in codes.iter().zip(&imports_of) {
            aliases.extend(imports.own.iter().flat_map(|import| new_names(&code.m, import.path)));
        }
        let functions: Vec<Function> = (0..codes.len()).filter(|&i| codes[i].used_at.is_none()).flat_map(|i| functions(i, &shipped[i])).collect();
        let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, function) in functions.iter().enumerate() {
            by_name.entry(function.name.clone()).or_default().push(i);
        }
        let has = |code: usize, name: &str| {
            by_name.get(name).is_some_and(|all| all.iter().any(|&i| functions[i].code == code && functions[i].of_type.is_none()))
        };
        let renamed = renames(&codes, &imports_of, has);
        let consts: Vec<HashMap<String, String>> = codes.iter().map(|code| command_specs::constants(&code.src, &code.m)).collect();
        let mut common: HashMap<String, Option<String>> = HashMap::new();
        let declared: Vec<HashSet<String>> = codes.iter().map(|code| command_specs::constant_names(&code.src, &code.m)).collect();
        for (names, consts) in declared.iter().zip(&consts) {
            for name in names {
                let text = consts.get(name);
                common.entry(name.clone()).and_modify(|seen| *seen = seen.take().filter(|seen| Some(seen) == text)).or_insert_with(|| text.cloned());
            }
        }
        let common = common.into_iter().filter_map(|(name, text)| Some((name, text?))).collect();
        let (followed, callers, uses) = (HashSet::new(), HashMap::new(), HashMap::new());
        let is_foreign = |m: &[u8], span: Span| {
            let root = import_root(m, span);
            !matches!(&*root, "super" | "crate" | "self") && !is_split(&root)
        };
        let foreign_of = |code: &Code| -> Vec<Span> {
            import_paths(&code.m).into_iter().map(|import| import.path).filter(|&span| is_foreign(&code.m, span)).collect()
        };
        let foreign = codes.iter().map(foreign_of).collect();
        let split = codes.iter().zip(&imports_of).map(|(code, imports)| split_names(&code.m, imports)).collect();
        Engine {
            codes,
            shipped,
            functions,
            by_name,
            modules,
            aliases,
            imports: imports_of,
            foreign,
            split,
            renamed,
            declared,
            consts,
            common,
            followed,
            callers,
            uses,
        }
    }

    /// The functions that the path `path` in `code` can name.
    fn named(&self, path: &str, code: Option<usize>) -> Vec<usize> {
        let mut parts = path.rsplit("::");
        let of_name = self.by_name.get(parts.next().unwrap_or_default()).map_or(&[][..], Vec::as_slice);
        let kind = parts.next().filter(|part| part.starts_with(char::is_uppercase));
        let is_of_kind = |f: &Function| match (kind, f.of_type.as_deref()) {
            (Some(kind), Some(of_type)) => of_type == kind || kind == "Self",
            (kind, of_type) => kind.is_none() && of_type.is_none(),
        };
        let all: Vec<usize> = of_name.iter().copied().filter(|&i| is_of_kind(&self.functions[i])).collect();
        let nearer: Vec<usize> = all.iter().copied().filter(|&i| self.is_near(path, code, self.functions[i].code)).collect();
        if nearer.is_empty() { all } else { nearer }
    }

    /// Whether the last name of `path` in `code` is one that the file of the code `its_code` declares, when it declares it:
    /// the file of the module in the path, or for a name alone the file of `code`. What a file declares comes before what
    /// it imports. The code a macro stands for is in its file.
    fn is_near(&self, path: &str, code: Option<usize>, its_code: usize) -> bool {
        let file = |code: usize| self.codes[code].path.as_str();
        // The module of `size::Size::read` is before the type.
        let before = path.rsplit("::").skip(1).find(|part| !part.starts_with(char::is_uppercase));
        match before.filter(|part| !matches!(*part, "super" | "self" | "crate")) {
            Some(module) => module_name(file(its_code)) == module,
            None => !path.starts_with("super::") && !path.starts_with("crate::") && code.is_some_and(|code| file(code) == file(its_code)),
        }
    }

    /// The function of a crate of [`SPLIT`] that `path` at `at` in `code` names by its full path or by an
    /// import, whatever name the import gives it.
    fn imported(&self, path: &str, code: usize, at: usize) -> Option<usize> {
        let (root, rest) = path.split_once("::").map_or((path, None), |(root, rest)| (root, Some(rest)));
        let import = self.split[code].get(root).filter(|(_, (from, to))| (*from..=*to).contains(&at));
        let full = import.map_or_else(|| path.to_owned(), |(head, _)| rest.map_or_else(|| head.clone(), |rest| format!("{head}::{rest}")));
        let file = declaring_file(&full)?;
        self.named(&full, None).into_iter().find(|&i| self.codes[self.functions[i].code].path == file)
    }

    /// The file of a crate of [`SPLIT`] with the function that the module of `path` exports, when it is only one.
    fn exported_from(&self, path: &str) -> Option<String> {
        let (modules, name) = path.rsplit_once("::")?;
        let module = modules.rsplit("::").next();
        let of_module = self.codes.iter().zip(&self.split).filter(|(code, _)| code.used_at.is_none() && Some(module_name(&code.path)) == module);
        let exported = of_module.filter_map(|(_, names)| names.get(name)).filter(|(_, scope)| scope.0 == 0);
        let mut files: Vec<String> = exported.filter_map(|(path, _)| declaring_file(path)).collect();
        files.dedup();
        files.pop().filter(|_| files.is_empty())
    }

    /// The function that the path `path` at `at` in `code` names. `None` when it can name several, or
    /// something that is not a function of the engine.
    fn only(&self, path: &str, code: usize, at: usize) -> Option<usize> {
        let (mut path, mut code, mut at) = (path, code, at);
        let mut seen = HashSet::new();
        // After `use super::size::set as put;` the name `put` stands for the path of the import, which can end with the
        // new name of another one.
        loop {
            match self.renaming(path, code, at)[..] {
                [] => break,
                [new] if new.import.always && seen.insert((new.code, new.at)) => (path, code, at) = (new.path.as_str(), new.code, new.at),
                // Which function it is depends on the build.
                _ => return None,
            }
        }
        if let Some(function) = self.imported(path, code, at) {
            return Some(function);
        }
        let mut named = self.named(path, Some(code));
        if named.len() > 1
            && let Some(file) = self.exported_from(path)
        {
            named.retain(|&i| self.codes[self.functions[i].code].path == file);
        }
        let [function] = named[..] else { return None };
        // `use super::helpers::*;` can give the name that an import of `helpers` gives another function.
        let name = path.rsplit("::").next().unwrap_or_default();
        let gives_another = |new: &Renamed| !new.passes_on(name) && self.can_lead(path, (new.code, new.at), (code, at));
        let its_code = self.functions[function].code;
        let is_there = || self.is_module_of(path, code, its_code) || self.is_imported_from(path, (code, at), its_code);
        if self.renames_of(path).iter().any(gives_another) && !is_there() {
            return None;
        }
        self.is_of_engine(path, self.start_of(function), (code, at)).then_some(function)
    }

    /// The [`Engine::renamed`] of the last name of `path`. None gives the name of a function of a type (`Size::put`).
    fn renames_of(&self, path: &str) -> &[Renamed] {
        let mut parts = path.rsplit("::");
        let name = parts.next().unwrap_or_default();
        let of_type = parts.next().is_some_and(|part| part.starts_with(char::is_uppercase));
        self.renamed.get(name).filter(|_| !of_type).map_or(&[], Vec::as_slice)
    }

    /// The imports of [`Engine::renamed`] that give `path` at `at` in `code` its last name: those around a name alone, or
    /// those of the module in the path. A function of that name that is visible there comes before an import outside of
    /// its block, and an import in a block comes before what is outside of the block.
    fn renaming(&self, path: &str, code: usize, at: usize) -> Vec<&Renamed> {
        let alone = !path.contains("::");
        let place = self.place(code, at);
        let gives = |new: &&Renamed| {
            let reaches = if alone {
                self.codes[new.code].path == self.codes[code].path && new.import.reaches(place)
            } else {
                // An import in a block gives nothing to a path from outside of it.
                new.import.scope.0 == 0 && self.is_module_of(path, code, new.code)
            };
            let own = || {
                self.functions_of(path).any(|i| {
                    let (its_code, its_start) = self.start_of(i);
                    let in_scope = new.import.reaches(place.map(|_| its_start));
                    its_code == new.code && in_scope && self.is_visible(i, alone.then_some((code, at)))
                })
            };
            // `use super::size as put; put::set(p);` gives no function. A function can have the name of a module next to it.
            let names_one = || self.functions_of(&new.path).any(|i| self.is_module_of(&new.path, new.code, self.functions[i].code));
            let is_function = || !alone || gives_first(&self.codes[new.code].m, &new.import, path) || names_one();
            reaches && !own() && self.is_of_engine(path, (new.code, new.at), (code, at)) && is_function()
        };
        let mut found: Vec<&Renamed> = self.renames_of(path).iter().filter(gives).collect();
        let blocks = found.iter().filter(|new| new.import.always).map(|new| new.import.scope.0);
        let nearest = blocks.max().filter(|_| alone && place.is_some());
        found.retain(|new| nearest.is_none_or(|nearest| new.import.scope.0 >= nearest));
        found
    }

    /// The folder of the crate that `path` in `code` starts at: the one of the file for `crate::put`, or the one of a crate
    /// of [`SPLIT`] after its name.
    fn root_of(&self, path: &str, code: usize) -> Option<&'static str> {
        match path.split_once("::")?.0 {
            "crate" => crate_folder(&self.codes[code].path),
            root => SPLIT.iter().find(|(name, _)| *name == root).map(|&(_, folder)| folder),
        }
    }

    /// Whether the file of `its_code` is the one of the module that `path` in `code` names before its last name: the
    /// parent of the file for `super::put`, and the `lib.rs` of the crate for `crate::put`. A module without a file where
    /// the path leads is known by its name only: it can be in another file, or come from an import.
    fn is_module_of(&self, path: &str, code: usize, its_code: usize) -> bool {
        let folder = |code: usize| module_folder(&self.codes[code].path);
        let (mut of_module, mut rest) = match self.root_of(path, code) {
            Some(root) => (root.strip_suffix('/'), path.split_once("::").map_or(path, |(_, rest)| rest)),
            None => (Some(folder(code)), path.strip_prefix("self::").unwrap_or(path)),
        };
        while let Some(next) = rest.strip_prefix("super::") {
            (of_module, rest) = (of_module.and_then(|folder| Some(folder.rsplit_once('/')?.0)), next);
        }
        let Some((modules, _)) = rest.rsplit_once("::") else { return of_module == Some(folder(its_code)) };
        let named = of_module.map(|of_module| format!("{of_module}/{}", modules.replace("::", "/")));
        let is_named = |code: usize| named.as_deref() == Some(folder(code));
        if (0..self.codes.len()).any(is_named) { is_named(its_code) } else { self.is_near(path, Some(code), its_code) }
    }

    /// Whether the import that `path` at `at` in `code` gets its first name from leads to the file of `its_code`: to
    /// `size.rs` for `fit` after `use super::size::*;`, and for `dims::fit` after `use super::size as dims;`. An import in
    /// a block comes before those around it, and one that gives the name before one of all items. One of all items counts
    /// when its module has the function, or imports another one with the name.
    fn is_imported_from(&self, path: &str, (code, at): (usize, usize), its_code: usize) -> bool {
        let Some((m, imports)) = self.imports_of(code) else { return false };
        let place = self.place(code, at);
        let root = path.split("::").next().unwrap_or_default();
        let mut found: Vec<((usize, bool), String)> = vec![];
        for import in imports.own.iter().filter(|import| import.reaches(place)) {
            let block = place.map_or(0, |_| import.scope.0);
            for (given, name, _) in leaves(m, import.path, "") {
                if let Some(module) = given.strip_suffix('*') {
                    found.push(((block, false), format!("{module}{path}")));
                } else if name == root {
                    found.push(((block, true), format!("{given}{}", &path[root.len()..])));
                }
            }
        }
        found.sort_by_key(|(rank, _)| std::cmp::Reverse(*rank));
        for level in found.chunk_by(|one, next| one.0 == next.0) {
            let leading = |its_code: usize| level.iter().filter(|(_, full)| self.is_module_of(full, code, its_code)).count();
            let ((_, gives_name), _) = level[0];
            if gives_name {
                // Two imports can give the name in different builds.
                return leading(its_code) == level.len();
            }
            if leading(its_code) > 0 {
                return true;
            }
            if self.renames_of(path).iter().any(|new| new.import.scope.0 == 0 && leading(new.code) > 0) {
                return false;
            }
        }
        false
    }

    /// The functions with the last name of `path`.
    fn functions_of(&self, path: &str) -> impl Iterator<Item = usize> {
        self.by_name.get(path.rsplit("::").next().unwrap_or_default()).into_iter().flatten().copied()
    }

    /// Whether the function `function` is of no type, and in no block or in one that is around the code at `from`.
    fn is_visible(&self, function: usize, from: Option<(usize, usize)>) -> bool {
        let Function { code: its_code, span: (its_start, _), ref of_type, .. } = self.functions[function];
        let m = &self.codes[its_code].m;
        let block = enclosing_block(m, its_start).and_then(|(open, _)| Some((open, matching(m, open)?)));
        let around = |(open, close): Span| from.is_some_and(|(code, at)| code == its_code && open < at && at < close);
        of_type.is_none() && block.is_none_or(around)
    }

    /// The code of the function `function`, and where it starts there.
    fn start_of(&self, function: usize) -> (usize, usize) {
        let Function { code, span: (start, _), .. } = self.functions[function];
        (code, start)
    }

    /// Whether the first name of `path` at `at` in `code` is one of the engine, so that the path can lead
    /// to the function or the import at `its_start` in `its_code`: `serde_json::to_value` is not the engine's `to_value`.
    fn is_of_engine(&self, path: &str, (its_code, its_start): (usize, usize), (code, at): (usize, usize)) -> bool {
        let root = path.split("::").next().unwrap_or_default();
        if matches!(root, "crate" | "super" | "self" | "Self") {
            return true;
        }
        let Some((m, imports)) = self.imports_of(code) else { return false };
        // `::serde_json::to_value` starts at another crate.
        if root.is_empty() {
            return false;
        }
        let at = self.place(code, at);
        let is_module = root != path && !root.starts_with(char::is_uppercase);
        // `use serde_json::to_value;` in a function comes before the `to_value` of the file around it.
        let hides =
            |import: &Import| at.is_some() && import.always && import.reaches(at) && !import.reaches(Some(its_start)) && gives_first(m, import, path);
        if !is_module && self.codes[its_code].path == self.codes[code].path && !imports.others.iter().any(hides) {
            return true;
        }
        // Where the innermost block that imports the name starts. An import in a block comes before those
        // around it.
        let nearest = |of: &[Import]| {
            let giving = of.iter().filter(|import| import.reaches(at) && gives_first(m, import, path));
            giving.map(|import| at.map_or(0, |_| import.scope.0)).max()
        };
        let (own, other) = (nearest(&imports.own), nearest(&imports.others));
        if own.is_some() || other.is_some() {
            return own >= other;
        }
        if is_module { self.modules.contains(root) } else { imports.own.iter().any(|import| import.reaches(at) && gives_items(m, import.path)) }
    }

    /// The masked source of the file of `code`, and its imports. The code a macro stands for has those of
    /// its file.
    fn imports_of(&self, code: usize) -> Option<(&[u8], &Imports)> {
        let file = &self.codes[code].path;
        let of_file = self.codes.iter().position(|code| code.used_at.is_none() && code.path == *file)?;
        Some((self.codes[of_file].m.as_slice(), &self.imports[of_file]))
    }

    /// Where `at` in `code` is in its file. The code a macro stands for has no place there.
    fn place(&self, code: usize, at: usize) -> Option<usize> {
        self.codes[code].used_at.is_none().then_some(at)
    }

    /// Whether `path` at `at` in `code` can lead to the function or the import at `its_start` in `its_code`.
    fn can_lead(&self, path: &str, (its_code, its_start): (usize, usize), (code, at): (usize, usize)) -> bool {
        self.is_of_engine(path, (its_code, its_start), (code, at)) || self.can_be_of_engine(path, its_code, (code, at))
    }

    /// Whether `path` at `at` in `code` can still lead to code of `its_code` when [`Engine::is_of_engine`] does not
    /// find that it does. An import from the engine can be next to one for some builds only, or start at a
    /// name that another file gives a module: `use super::*; use helper::size;`, where the parent has
    /// `use b as helper;`.
    fn can_be_of_engine(&self, path: &str, its_code: usize, (code, at): (usize, usize)) -> bool {
        let Some((m, imports)) = self.imports_of(code) else { return false };
        let at = self.place(code, at);
        let root = path.split("::").next().unwrap_or_default();
        let own = imports.own.iter().filter(|import| import.reaches(at));
        let others = imports.others.iter().filter(|import| import.reaches(at));
        let gets_items = own.clone().any(|import| gives_items(m, import.path));
        let renamed = |import: &&Import| gets_items && self.aliases.contains(&import_root(m, import.path));
        // `use serde_json::to_value;` gives the name before a `use helper::*;` next to it can, and before
        // any import of a block around its own.
        let hidden = |block: usize, all: bool| {
            others.clone().any(|other| {
                let nearer = other.scope.0 > block || (all && other.scope.0 == block);
                nearer && other.always && (at.is_some() || other.scope.0 == 0) && gives_first(m, other, path)
            })
        };
        let here = root == path && self.codes[its_code].path == self.codes[code].path;
        if here && !hidden(0, false) {
            return true;
        }
        // The first name of a longer path is one of a module.
        let can_be_item = root == path || self.modules.contains(root) || self.aliases.contains(root);
        others.clone().filter(renamed).chain(own).any(|import| {
            let block = import.scope.0;
            (gives_first(m, import, path) && !hidden(block, false)) || (can_be_item && gives_items(m, import.path) && !hidden(block, true))
        })
    }

    /// The keys that the code of a command reads, with where each is written.
    fn reads_of(&mut self, spec: &Spec) -> Reads {
        let mut found = Reads::new();
        let mut next: Vec<Next> = vec![];
        let mut seen = HashSet::new();
        let (from, to) = unborrowed(&self.codes[spec.code].m, spec.run);
        let m = &self.codes[spec.code].m;
        if m.get(from) == Some(&b'|') {
            let Some(close) = closure_params_end(m, from, to) else { return found };
            let list = String::from_utf8_lossy(&m[from + 1..close]).into_owned();
            let Some(name) = closure_param_patterns(&list).get(1).map(|name| name.trim().to_owned()) else { return found };
            let uses = self.uses(spec.code, None, &name, &[], (close + 1, to));
            self.step(&uses, None, (&Given::new(), false), &mut found, &mut next);
        } else {
            let path = self.codes[spec.code].src[from..to].to_owned();
            let Some(run) = self.only(&path, spec.code, from).filter(|&run| self.functions[run].params.len() > 1) else { return found };
            let name = to - path.rsplit("::").next().unwrap_or_default().len();
            self.followed.insert((spec.code, name));
            self.callers.entry(run).or_default().insert(None);
            next.push((run, 1, vec![None; self.functions[run].params.len()], false));
        }
        while let Some(at) = next.pop() {
            if !seen.insert(at.clone()) {
                continue;
            }
            let (function, param, given, saved) = at;
            let uses = self.uses_of(function, param);
            self.step(&uses, Some(function), (&given, saved), &mut found, &mut next);
        }
        found
    }

    /// Adds what `uses` reads to `found` and what it calls to `next`. Its function got the keys `given`,
    /// and `saved` tells whether only a saved step gets to it.
    fn step(&mut self, uses: &Uses, function: Option<usize>, (given, saved): (&Given, bool), found: &mut Reads, next: &mut Vec<Next>) {
        let written = |key: &Key| match key {
            Key::Written(key, site) => Some((key.clone(), site.clone())),
            Key::Param(i) => given.get(*i).cloned().flatten(),
            Key::Unknown => None,
        };
        found.extend(uses.reads.iter().filter_map(|(key, here)| written(key).map(|(key, site)| (site, key, saved || *here))));
        for call in &uses.calls {
            self.callers.entry(call.callee).or_default().insert(function);
            next.push((call.callee, call.param, call.keys.iter().map(written).collect(), saved || call.saved));
        }
    }

    fn uses_of(&mut self, function: usize, param: usize) -> Rc<Uses> {
        if let Some(uses) = self.uses.get(&(function, param)) {
            return uses.clone();
        }
        let f = &self.functions[function];
        let (code, name, params, (open, close)) = (f.code, f.params[param].clone(), f.params.clone(), f.body);
        let uses = Rc::new(self.uses(code, Some(function), &name, &params, (open + 1, close)));
        self.uses.insert((function, param), uses.clone());
        uses
    }

    /// What the code `from..to` of the function `function` does with the parameters that `name` holds.
    /// `params` are the parameters that can hold a key.
    fn uses(&mut self, code: usize, function: Option<usize>, name: &str, params: &[String], (from, to): Span) -> Uses {
        let mut uses = Uses::default();
        if name.is_empty() || !name.bytes().all(is_ident) {
            return uses;
        }
        let m = &self.shipped[code];
        // A function inside this one has parameters of its own.
        let inner: Vec<Span> = self.functions.iter().filter(|f| f.code == code && from <= f.span.0 && f.span.1 <= to).map(|f| f.span).collect();
        // `let key = other(key);` and `key = other(key);` give the name another value.
        let again = |name: &str, at: usize| bound_at(&m[from..to], name.as_bytes(), at - from) || assigned_before(m, name, (from, at));
        let holds = |at: usize| !inner.iter().any(|&(from, to)| from <= at && at <= to) && !again(name, at);
        let key = |span: Span| {
            let (from, to) = unborrowed(m, span);
            let text = &self.codes[code].src[from..to];
            if let Some(i) = params.iter().position(|param| param == text) {
                return if again(text, from) { Key::Unknown } else { Key::Param(i) };
            }
            let written = text_of(&self.codes[code].src, m, span, &self.consts[code], 0).or_else(|| self.constant(text, code).cloned());
            written.map_or(Key::Unknown, |key| Key::Written(key, Site { code, at: from, function }))
        };
        for at in words(m, name.as_bytes(), from, to) {
            let end = skip_ws(m, at + name.len());
            let whole = !m[..at].trim_ascii_end().ends_with(b".") || m[..at].trim_ascii_end().ends_with(b"..");
            if !whole || !holds(at) {
                continue;
            }
            let span = if m.get(end) == Some(&b'[') {
                matching(m, end).map(|close| (end + 1, close))
            } else if m.get(end) == Some(&b'.') {
                let method = skip_ws(m, end + 1);
                let reads =
                    [&b"get"[..], b"contains_key"].iter().any(|name| words(m, name, method, method + name.len() + 1).first() == Some(&method));
                reads.then(|| arguments(m, method)).filter(|args| args.len() == 1).map(|args| args[0])
            } else {
                None
            };
            if let Some(span) = span {
                uses.reads.push((key(span), saved_only(m, (from, to), at)));
            }
        }
        let mut followed = vec![];
        for (at, callee, method) in calls_at(m, from, to) {
            let is_known = self.by_name.contains_key(&callee) || self.renamed.contains_key(&callee);
            if method || callee.ends_with('!') || !is_known {
                continue;
            }
            let args = arguments(m, at);
            let passed = args.iter().position(|&arg| {
                let (from, to) = unborrowed(m, arg);
                &m[from..to] == name.as_bytes() && holds(from)
            });
            let Some(param) = passed else { continue };
            let path = String::from_utf8_lossy(&m[path_start(m, at)..at + callee.len()]).into_owned();
            // A local or a parameter comes before a function of its name.
            if path == callee && (again(&callee, at) || params.contains(&callee)) {
                continue;
            }
            let Some(callee) = self.only(&path, code, at) else { continue };
            let f = &self.functions[callee];
            if f.params.len() != args.len() || !f.values[param] {
                continue;
            }
            followed.push((code, at));
            uses.calls.push(Call { callee, param, keys: args.into_iter().map(key).collect(), saved: saved_only(m, (from, to), at) });
        }
        self.followed.extend(followed);
        uses
    }

    /// The text of the constant that `path` names in `code`. A name that files give different texts is
    /// known only in its own file and by its module.
    fn constant(&self, path: &str, code: usize) -> Option<&String> {
        let (module, name) = path.rsplit_once("::").map_or(("self", path), |(module, name)| (module.rsplit("::").next().unwrap_or_default(), name));
        let root = path.split("::").next().unwrap_or_default();
        let foreign = |&(from, to): &Span| {
            let m = &self.codes[code].m;
            // `use vectorcraft_tools::*;` can give a name alone.
            !words(m, root.as_bytes(), from, to).is_empty() || (root == path && !self.declared[code].contains(name) && m[from..to].contains(&b'*'))
        };
        if root.is_empty() || (root.starts_with("vectorcraft_") && !is_split(root)) || self.foreign[code].iter().any(foreign) {
            return None;
        }
        match module {
            // One that the file declares twice has no text of its own, and is not the one of another file.
            "self" | "Self" if self.declared[code].contains(name) => self.consts[code].get(name),
            "self" | "Self" | "super" | "crate" => self.common.get(name),
            _ if module.starts_with(char::is_uppercase) => self.common.get(name),
            _ => {
                let of_module = self.codes.iter().zip(&self.consts).filter(|(code, _)| code.used_at.is_none() && module_name(&code.path) == module);
                let texts: Vec<&String> = of_module.filter_map(|(_, consts)| consts.get(name)).collect();
                texts.first().copied().filter(|_| texts.len() == 1)
            }
        }
    }

    /// The functions of `followed` that `path` at `at` in `code` can name. `given` tells whether the file can have
    /// the name from another one.
    fn reached(&self, followed: &HashMap<&str, Vec<usize>>, path: &str, (code, at): (usize, usize), given: bool) -> Vec<usize> {
        let Some(functions) = path.rsplit("::").next().and_then(|name| followed.get(name)) else { return vec![] };
        let named = self.named(path, Some(code));
        let here = |i: usize| self.codes[self.functions[i].code].path == self.codes[code].path;
        // The engine can give a type of another crate functions of its own, in an `impl` of a trait.
        let reaches = |i: usize| path.starts_with(char::is_uppercase) || self.can_lead(path, self.start_of(i), (code, at));
        functions.iter().copied().filter(|&i| named.contains(&i) && (given || here(i)) && reaches(i)).collect()
    }

    /// The functions of `followed` that `path` can name when an import gives its last name with `as`. `from` is the
    /// code of the engine that has the path and where it is there, and `given` tells whether the name can come from
    /// another file.
    fn reached_renamed(&self, followed: &HashMap<&str, Vec<usize>>, path: &str, from: Option<(usize, usize)>, given: bool) -> Vec<usize> {
        let file = |code: usize| self.codes[code].path.as_str();
        let mut renames: Vec<&Renamed> = vec![];
        let mut next = vec![(path, from, given)];
        while let Some((path, from, given)) = next.pop() {
            let gives = |new: &&Renamed| {
                let Some((code, at)) = from else { return given };
                // A name alone comes from an import around it, and a path can lead into a `mod` of the file.
                let here = !path.contains("::") && file(code) == file(new.code);
                let gets = if here { new.import.reaches(self.place(code, at)) } else { given };
                gets && self.can_lead(path, (new.code, new.at), (code, at))
            };
            let all: Vec<&Renamed> = self.renames_of(path).iter().filter(gives).collect();
            let is_near = |its_code: usize| self.is_near(path, from.map(|(code, _)| code), its_code);
            let nearer: Vec<&Renamed> = all.iter().copied().filter(|new| is_near(new.code)).collect();
            // `b::put` is the function of the module `b`, when it has one.
            let own = self.functions_of(path).any(|i| is_near(self.functions[i].code) && self.is_visible(i, from));
            let found = if nearer.is_empty() && !own { all } else { nearer };
            for new in found {
                if !renames.iter().any(|seen| std::ptr::eq(*seen, new)) {
                    renames.push(new);
                    // `use super::put as place;` starts at a name that another import gives.
                    next.push((&new.path, Some((new.code, new.at)), true));
                }
            }
        }
        renames.into_iter().flat_map(|new| self.reached(followed, &new.path, (new.code, new.at), true)).collect()
    }

    /// The functions followed that code can also reach another way: a call that was not followed, a use
    /// of the function as a value, or a call from such a function.
    fn open(&self, sources: &[(String, String)]) -> HashSet<usize> {
        let mut names: HashMap<&str, Vec<usize>> = HashMap::new();
        for &function in self.callers.keys() {
            names.entry(self.functions[function].name.as_str()).or_default().push(function);
        }
        let renamed = &self.renamed;
        // The path of an import leads on when it ends with one of these names or with another new name.
        let leads = |name: &str, new: &Renamed| {
            let last = new.path.rsplit("::").next().unwrap_or_default();
            last != name && (names.contains_key(last) || renamed.contains_key(last))
        };
        let is_known = |name: &str| names.contains_key(name) || renamed.get(name).is_some_and(|all| all.iter().any(|new| leads(name, new)));
        let mut open = HashSet::new();
        for (code, m) in self.shipped.iter().enumerate() {
            let Code { used_at, m: all, .. } = &self.codes[code];
            let imports = imports(all);
            let mut functions = None;
            for (at, name) in names_in(m) {
                if !is_known(name) || self.followed.contains(&(code, at)) {
                    continue;
                }
                let path = String::from_utf8_lossy(&m[path_start(m, at)..at + name.len()]).into_owned();
                if path == name && is_local(m, functions.get_or_insert_with(|| callables(m)), name, at) {
                    continue;
                }
                let given = used_at.is_some() || can_be_of_another_file(all, &imports, &path);
                open.extend(self.reached(&names, &path, (code, at), given));
                open.extend(self.reached_renamed(&names, &path, Some((code, at)), given));
            }
        }
        // Another crate can call a function of the engine with parameters of its own.
        let names_engine = |src: &str| src.contains("vectorcraft_engine") || SPLIT.iter().any(|(name, _)| src.contains(name));
        let users: Vec<&(String, String)> =
            sources.iter().filter(|(path, src)| !is_engine_file(path) && !is_test_file(path) && names_engine(src)).collect();
        let used = parallel::map(&users, |(path, src)| {
            let code = Code { path: path.clone(), used_at: None, src: String::new(), m: mask(src) };
            let imports = imports(&code.m);
            // An import that gives a function of the engine another name stays, so that the function counts as named there.
            let plain = imports.iter().copied().filter(|&(from, to)| words(&code.m, b"as", from, to).is_empty()).collect();
            let m = shipped(&code, &test_code(&code), plain);
            let mut functions = None;
            let uses = names_in(&m).into_iter().filter(|(_, name)| is_known(name));
            let paths = uses.filter_map(|(at, name)| {
                let path = String::from_utf8_lossy(&m[path_start(&m, at)..at + name.len()]).into_owned();
                (path != name || !is_local(&m, functions.get_or_insert_with(|| callables(&m)), name, at)).then_some(path)
            });
            paths.filter(|path| can_be_of_another_file(&code.m, &imports, path)).collect::<HashSet<_>>()
        });
        for path in used.into_iter().flatten() {
            open.extend(self.named(&path, None).into_iter().filter(|i| self.callers.contains_key(i)));
            open.extend(self.reached_renamed(&names, &path, None, true));
        }
        loop {
            let from_open = |callers: &HashSet<Option<usize>>| callers.iter().flatten().any(|caller| open.contains(caller));
            let more: Vec<usize> = self.callers.iter().filter(|(f, callers)| !open.contains(*f) && from_open(callers)).map(|(&f, _)| f).collect();
            if more.is_empty() {
                return open;
            }
            open.extend(more);
        }
    }
}

/// Whether the code `within` leaves the read or call at `at` to saved steps, or can: `if s.replaying() {
/// p.get("key") }` does, and the same with `!s.replaying()` does not.
fn saved_only(m: &[u8], within: Span, at: usize) -> bool {
    let to = read_end(m, at, within.1);
    let leaves = |asked: usize| {
        let from = asked - m[..asked].iter().rev().take_while(|&&c| is_ident(c) || matches!(c, b'.' | b':')).count();
        let end = m[asked..].iter().position(|&c| c == b')').map_or(asked, |i| asked + i + 1);
        leaves_to_saved(m, (within.0, to), at, (from, end), false, 0)
    };
    SAVED.iter().flat_map(|name| words(m, name, within.0, to)).any(leaves)
}

/// Whether the condition `asked`, which holds for saved steps, or for the other steps when `fresh`, can
/// leave `at` to saved steps.
fn leaves_to_saved(m: &[u8], within: Span, at: usize, asked: Span, fresh: bool, names: usize) -> bool {
    let start = statement_start(m, within.0, asked.0);
    let fresh = fresh != m[start..asked.0].trim_ascii_end().ends_with(b"!");
    if asked.0 > at {
        // `!s.replaying()` in the arguments of the call is a default for the other steps.
        let list = at + m[at..].iter().take_while(|&&c| is_ident(c)).count();
        return !fresh || m[list] != b'(' || matching(m, list).is_some_and(|close| close < asked.0);
    }
    if start == statement_start(m, within.0, at) {
        return !m[skip_ws(m, asked.1)..].starts_with(if fresh { b"&&" } else { b"||" });
    }
    let first = skip_ws(m, start);
    let given = m[first..].starts_with(b"let ").then(|| plain_let(m, first)).flatten().filter(|&(_, (_, end))| end <= at);
    if let Some((name, (value, end))) = given {
        // `let offset = if s.replaying() { 0.0 } else { 1.0 };` gives no condition.
        return names < NAMES
            && !m[value..end].contains(&b'{')
            && words(m, name.as_bytes(), end, within.1).into_iter().any(|used| {
                let used = (used, used + name.len());
                leaves_to_saved(m, within, at, used, fresh, names + 1)
            });
    }
    let block = |from: usize| {
        let open = from + m[from..].iter().position(|&c| matches!(c, b'{' | b'}' | b';')).filter(|&i| m[from + i] == b'{')?;
        Some((open, matching(m, open)?))
    };
    let Some((open, close)) = block(asked.1) else { return false };
    // `if !(s.replaying() || other) { … }`: which steps get there is not told.
    if contains(&m[start..asked.0], b"!(") {
        return true;
    }
    if at < close || !fresh {
        return at < close && !fresh;
    }
    let mut last = close;
    while let Some((_, close)) = m[skip_ws(m, last + 1)..].starts_with(b"else").then(|| block(last + 1)).flatten() {
        last = close;
    }
    at < last || [&b"return"[..], b"break", b"continue"].iter().any(|word| !words(m, word, open, close).is_empty())
}

/// The end of the statement at `at`, or of the block that holds it, before `end`.
fn read_end(m: &[u8], at: usize, end: usize) -> usize {
    let mut i = at;
    while i < end {
        match m[i] {
            b';' | b'}' => return i,
            open @ (b'(' | b'[' | b'{') => {
                i = matching(m, i).map_or(end, |close| close + 1);
                let next = skip_ws(m, i);
                if open == b'{' && m.get(next).copied().is_some_and(is_ident) && !m[next..].starts_with(b"else") {
                    return i.min(end);
                }
            }
            _ => i += 1,
        }
    }
    end
}

/// The name of the module that a file holds.
fn module_name(path: &str) -> &str {
    let path = path.strip_suffix(".rs").unwrap_or(path);
    path.strip_suffix("/mod").unwrap_or(path).rsplit('/').next().unwrap_or_default()
}

/// The folder with the modules below the one that a file holds: `src/cmd` for `src/cmd.rs` and for `src/cmd/mod.rs`.
fn module_folder(path: &str) -> &str {
    let path = path.strip_suffix(".rs").unwrap_or(path);
    path.strip_suffix("/mod").or_else(|| path.strip_suffix("/lib")).unwrap_or(path)
}

/// The names of the modules that a file declares.
fn modules(m: &[u8]) -> Vec<String> {
    let name = |at: usize| {
        let from = skip_ws(m, at + "mod".len());
        String::from_utf8_lossy(&m[from..from + m[from..].iter().take_while(|&&c| is_ident(c)).count()]).into_owned()
    };
    words(m, b"mod", 0, m.len()).into_iter().map(name).filter(|name| !name.is_empty()).collect()
}

/// Whether the code `from..at` gives `name` another value, or lends it to code that can (`&mut name`), in
/// a statement that ends before `at`.
fn assigned_before(m: &[u8], name: &str, (from, at): Span) -> bool {
    words(m, name.as_bytes(), from, at).into_iter().any(|used| {
        let head = m[from..used].trim_ascii_end();
        // `let mut key = …` declares, `row.key = …` is a field, and `log!(key = …)` names an argument.
        let other = [&b"let"[..], b"mut", b".", b"(", b","].iter().any(|end| head.ends_with(end));
        let set = !other && is_assignment(m, skip_ws(m, used + name.len()));
        (set || head.ends_with(b"&mut")) && read_end(m, used, at) < at
    })
}

/// The test code of a file, each part from the `#` of its first attribute.
fn test_code(code: &Code) -> Vec<Span> {
    let m = &code.m;
    let tests = if code.used_at.is_none() { test_regions(&code.path, m, &tests_in(m)) } else { vec![] };
    // A region that `#[cfg(test)]` starts begins at `cfg`.
    let start = |from: usize| m[..from].iter().rposition(|&c| c == b'#').filter(|_| m[from..].starts_with(b"cfg")).unwrap_or(from);
    // `#[cfg(test)] use super::draw;` has no block, and is in none of the regions.
    let import = |(from, to): Span| {
        // In `#[cfg_attr(windows, cfg(test))]` the `cfg` counts for some builds only.
        let only_test = |&(open, close): &Span| is_attribute(m, open) && cfg_requires_test(&m[open + 1..close]);
        import_cfgs(m, from).iter().any(only_test).then(|| (item_start(m, from), to))
    };
    let imports = if code.used_at.is_none() { imports(m) } else { vec![] };
    tests.into_iter().map(|(from, to)| (start(from), to)).chain(imports.into_iter().filter_map(import)).collect()
}

/// The masked source without the test code `tests`, the imports `imports` and the macros that
/// [`command_specs`] writes out.
fn shipped(code: &Code, tests: &[Span], imports: Vec<Span>) -> Vec<u8> {
    let mut m = code.m.clone();
    let gone: Vec<Span> = tests.iter().copied().chain(imports).chain(command_specs::templates(&code.m)).collect();
    // With its last bracket, so that the brackets around it still match.
    for (from, to) in gone {
        blank(&mut m, from, to + 1);
    }
    m
}

/// The imports of a file, each up to its `;`. The `use<…>` of a return type is none.
fn imports(m: &[u8]) -> Vec<Span> {
    let import = |at: usize| (m.get(skip_ws(m, at + "use".len())) != Some(&b'<')).then(|| find(m, b";", at)).flatten().map(|end| (at, end));
    words(m, b"use", 0, m.len()).into_iter().filter_map(import).collect()
}

/// What the imports of a file name. A `use super::*;` in a `mod a { … }` of the file is left out: it gives the
/// names of the file, whose imports reach the code in the module here anyway.
fn import_paths(m: &[u8]) -> Vec<Import> {
    let read = |(from, to): Span| {
        let around = enclosing_block(m, from);
        let block = around.and_then(|(open, _)| Some((open, matching(m, open)?)));
        let (scope, always) = (block.unwrap_or((0, m.len())), import_cfgs(m, from).is_empty());
        let in_module = around.is_some_and(|(open, start)| !words(m, b"mod", start, open).is_empty());
        let of_file = move |&(from, to): &Span| in_module && m[from..to].iter().filter(|c| !c.is_ascii_whitespace()).eq(b"super::*");
        let paths = items(m, (from + "use".len(), to)).into_iter().filter(move |path| !of_file(path));
        paths.map(move |path| Import { path, scope, always })
    };
    imports(m).into_iter().flat_map(read).collect()
}

/// The names that the file `m` imports from the crates of [`SPLIT`], each with its path and the
/// scope of the import. One that another import gives too, or that some builds do not have, is left out.
fn split_names(m: &[u8], imports: &Imports) -> HashMap<String, (String, Span)> {
    let always = imports.own.iter().filter(|import| import.always);
    let paths = always.flat_map(|import| leaves(m, import.path, "").into_iter().map(|(path, name, _)| (path, name, import.scope)));
    let named = paths.filter(|(path, _, _)| path.split_once("::").is_some_and(|(root, _)| is_split(root)));
    named.filter(|(_, name, _)| imports.give_once(m, name)).map(|(path, name, scope)| (name, (path, scope))).collect()
}

/// The names that the `imports` of `codes` give with `as`, or in a block of a file that `has` a function of the name, each
/// with all imports that give it. One without `as` passes the name on: `use super::helpers::put;`.
fn renames(codes: &[Code], imports: &[Imports], has: impl Fn(usize, &str) -> bool) -> HashMap<String, Vec<Renamed>> {
    let mut all = vec![];
    for (code, (Code { m, .. }, of_file)) in codes.iter().zip(imports).enumerate() {
        for &import in of_file.own.iter().chain(&of_file.others) {
            all.extend(leaves(m, import.path, "").into_iter().map(|(path, name, at)| (name, Renamed { path, code, at, import })));
        }
    }
    // `as _` gives no name.
    let is_new = |name: &str, by: &Renamed| name != "_" && (!by.passes_on(name) || by.import.scope.0 > 0 && has(by.code, name));
    let new: HashSet<String> = all.iter().filter(|(name, by)| is_new(name, by)).map(|(name, _)| name.clone()).collect();
    let mut found: HashMap<String, Vec<Renamed>> = HashMap::new();
    for (name, by) in all.into_iter().filter(|(name, _)| new.contains(name)) {
        found.entry(name).or_default().push(by);
    }
    found
}

/// The file of a crate of [`SPLIT`] that declares what `path` names, when the path starts at that crate.
fn declaring_file(path: &str) -> Option<String> {
    let (root, rest) = path.split_once("::")?;
    let (_, folder) = SPLIT.iter().find(|(name, _)| *name == root)?;
    let modules: Vec<&str> = rest.split("::").take_while(|part| !part.starts_with(char::is_uppercase)).collect();
    // The last name is that of the function, unless a type is before it.
    let modules = if modules.len() == rest.split("::").count() { &modules[..modules.len() - 1] } else { &modules[..] };
    Some(if modules.is_empty() { format!("{folder}lib.rs") } else { format!("{folder}{}.rs", modules.join("/")) })
}

/// Each path that the import `span` names, after `head`, with the name that it gets in the file and where its item is.
fn leaves(m: &[u8], (from, to): Span, head: &str) -> Vec<(String, String, usize)> {
    let text = |from: usize, to: usize| String::from_utf8_lossy(m[from..to].trim_ascii()).into_owned();
    let Some(open) = m[from..to].iter().position(|&c| c == b'{').map(|i| from + i) else {
        let item = text(from, to);
        let (path, name) = item.split_once(" as ").unwrap_or((&item, item.rsplit("::").next().unwrap_or_default()));
        if path.trim() == "self"
            && let Some(module) = head.strip_suffix("::")
        {
            let name = if name.trim() == "self" { module.rsplit("::").next().unwrap_or_default() } else { name.trim() };
            return vec![(module.to_owned(), name.to_owned(), from)];
        }
        return vec![(format!("{head}{}", path.trim()), name.trim().to_owned(), from)];
    };
    let Some(close) = matching(m, open) else { return vec![] };
    let head = format!("{head}{}", text(from, open));
    split_args(m, open + 1, close).into_iter().flat_map(|item| leaves(m, item, &head)).collect()
}

/// The items of the import `from..to` when it is a list, or the import itself.
fn items(m: &[u8], (from, to): Span) -> Vec<Span> {
    let first = skip_ws(m, from);
    let close = (m.get(first) == Some(&b'{')).then(|| matching(m, first)).flatten();
    close.map_or_else(|| vec![(first, to)], |close| split_args(m, first + 1, close).into_iter().flat_map(|item| items(m, item)).collect())
}

/// Where the item whose `use` is at `from` starts, with its attributes.
fn item_start(m: &[u8], from: usize) -> usize {
    m[..from].iter().rposition(|&c| matches!(c, b';' | b'{' | b'}')).map_or(0, |end| end + 1)
}

/// The brackets of each `cfg(…)` of the import whose `use` is at `from`, also of one in a `cfg_attr`.
fn import_cfgs(m: &[u8], from: usize) -> Vec<Span> {
    let brackets = |at: usize| {
        let open = skip_ws(m, at + "cfg".len());
        (m.get(open) == Some(&b'(')).then(|| matching(m, open)).flatten().map(|close| (open, close))
    };
    words(m, b"cfg", item_start(m, from), from).into_iter().filter_map(brackets).collect()
}

/// Whether the `cfg(…)` with its bracket at `open` is an attribute itself: `#[cfg(…)]`.
fn is_attribute(m: &[u8], open: usize) -> bool {
    let head = m[..open].trim_ascii_end().strip_suffix(b"cfg").and_then(|head| head.trim_ascii_end().strip_suffix(b"["));
    head.is_some_and(|head| head.trim_ascii_end().ends_with(b"#"))
}

/// The first name of the path of an import. Empty for `use ::serde_json::Value`.
fn import_root(m: &[u8], (from, _): Span) -> String {
    let from = skip_ws(m, from);
    String::from_utf8_lossy(&m[from..from + m[from..].iter().take_while(|&&c| is_ident(c)).count()]).into_owned()
}

/// Whether the import `at` of the imports `all` of a file starts at a module of the engine. Another import
/// can give the first name of its path: `use super::size as other; use other::read;`. `modules` are the
/// names of the engine's modules, and `seen` the imports that led here.
fn starts_in_engine(m: &[u8], all: &[Import], at: usize, modules: &HashSet<String>, seen: &mut Vec<usize>) -> bool {
    let root = import_root(m, all[at].path);
    if matches!(&*root, "crate" | "super" | "self") || modules.contains(&root) {
        return true;
    }
    seen.push(at);
    !root.is_empty() && (0..all.len()).any(|i| !seen.contains(&i) && gives_name(m, all[i].path, &root) && starts_in_engine(m, all, i, modules, seen))
}

/// Whether an import gives its file all items of a module: `use super::*;`, but not `use Kind::*;`, which
/// gives the variants of an enum.
fn gives_items(m: &[u8], (from, to): Span) -> bool {
    m[from..to].iter().enumerate().filter(|&(_, &c)| c == b'*').any(|(i, _)| {
        let head = m[from..from + i].trim_ascii_end();
        let head = head.strip_suffix(b"::").unwrap_or(head).trim_ascii_end();
        let name = head.len() - head.iter().rev().take_while(|&&c| is_ident(c)).count();
        !head[name..].first().is_some_and(u8::is_ascii_uppercase)
    })
}

/// Whether an import gives its file the name `name`: `use a::name;`, `use a::b as name;` or
/// `use a::name::{self, b};`, but not `use name::b;`.
fn gives_name(m: &[u8], (from, to): Span, name: &str) -> bool {
    let ends = |at: usize| matches!(m.get(skip_ws(m, at)), Some(b',' | b'}' | b';'));
    words(m, name.as_bytes(), from, to).into_iter().any(|at| {
        let next = skip_ws(m, at + name.len());
        let list = m[next..].starts_with(b"::").then(|| skip_ws(m, next + 2)).filter(|&open| m.get(open) == Some(&b'{'));
        let itself = list.map(|open| skip_ws(m, open + 1)).filter(|&first| words(m, b"self", first, to).first() == Some(&first));
        ends(next) || itself.is_some_and(|first| ends(first + "self".len()))
    })
}

/// Whether an import gives the first name of `path`. For a name alone it has to give a function: a module or
/// a macro can have the same name, as in `use vectorcraft_render::size; size::reset(); size(p);`.
fn gives_first(m: &[u8], import: &Import, path: &str) -> bool {
    let name = path.split("::").next().unwrap_or_default();
    let given = gives_name(m, import.path, name);
    if !given || name != path {
        return given;
    }
    let imports = imports(m);
    // `use a::{size::b, c};` has a `size::` that is not the name imported here.
    let is_part = |at: usize| {
        let around = imports.iter().find(|&&(from, to)| from <= at && at <= to);
        m[..at].trim_ascii_end().ends_with(b"::") || around.is_some_and(|&(from, _)| skip_ws(m, from + "use".len()) != at)
    };
    let is_no_function = |at: usize| {
        let next = skip_ws(m, at + name.len());
        let is_macro = m.get(next) == Some(&b'!') && m.get(next + 1) != Some(&b'=');
        // `size::<f64>(v)` calls a function.
        let is_module = m[next..].starts_with(b"::") && m.get(skip_ws(m, next + 2)) != Some(&b'<');
        (is_macro || is_module) && !is_part(at)
    };
    !words(m, name.as_bytes(), import.scope.0, import.scope.1).into_iter().any(is_no_function)
}

/// The names that an import gives with `as`.
fn new_names(m: &[u8], (from, to): Span) -> Vec<String> {
    let name = |at: usize| {
        let from = skip_ws(m, at + "as".len());
        String::from_utf8_lossy(&m[from..from + m[from..].iter().take_while(|&&c| is_ident(c)).count()]).into_owned()
    };
    words(m, b"as", from, to).into_iter().map(name).collect()
}

/// Whether `path` in the file `m` can name a function of another file. A name alone does only when one of
/// the `imports` can give it: else it is a variable, or a function of the file.
fn can_be_of_another_file(m: &[u8], imports: &[Span], path: &str) -> bool {
    path.contains("::") || imports.iter().any(|&(from, to)| m[from..to].contains(&b'*') || !words(m, path.as_bytes(), from, to).is_empty())
}

/// The functions of a file that are no methods.
fn functions(code: usize, m: &[u8]) -> Vec<Function> {
    let read = |c: super::flow::Callable| {
        let after = skip_ws(m, skip_ws(m, c.span.0 + "fn".len()) + c.name.len());
        let list = if m.get(after) == Some(&b'<') { skip_ws(m, angle_end(m, after)) } else { after };
        let parts = param_spans(m, (list + 1, matching(m, list)?));
        let values: Vec<bool> = parts.iter().map(|&(from, to)| !words(m, b"Value", from, to).is_empty()).collect();
        let method = c.params.first().is_some_and(|first| first.rsplit(['&', ' ']).next() == Some("self"));
        // The `,` after the last parameter of a list over several lines gives one more, without a name.
        let mut params = c.params;
        params.truncate(params.len() - usize::from(params.last().is_some_and(String::is_empty)));
        (values.len() == params.len() && !method).then_some(())?;
        let of_type = type_head(m, c.span.0).map(|head| type_name(m, head));
        Some(Function { code, name: c.name, of_type, params, values, span: c.span, body: c.body })
    };
    callables(m).into_iter().filter(|c| c.scope.is_none()).filter_map(read).collect()
}

/// Whether `name` at `at`, a name alone, is a parameter or a local of the innermost function around it, or is where a
/// `let` declares that local. Such a name is not the function or the import that has it outside.
fn is_local(m: &[u8], functions: &[Callable], name: &str, at: usize) -> bool {
    let around = functions.iter().filter(|c| c.scope.is_none() && c.body.0 < at && at < c.body.1).max_by_key(|c| c.body.0);
    around.is_some_and(|c| {
        let (open, close) = c.body;
        shadows_helper(m, c.span.0, open, close, name.as_bytes(), at) || binders(&m[open + 1..close]).let_declares(name.as_bytes(), at - (open + 1))
    })
}

/// The names in `m` that can be a function: not a field, a method, a label, or a name being declared.
fn names_in(m: &[u8]) -> Vec<(usize, &str)> {
    let mut found = vec![];
    let mut at = 0;
    while at < m.len() {
        if !is_ident(m[at]) {
            at += 1;
            continue;
        }
        let end = at + m[at..].iter().take_while(|&&c| is_ident(c)).count();
        let (head, next) = (m[..at].trim_ascii_end(), skip_ws(m, end));
        let member = head.ends_with(b".") && !head.ends_with(b"..");
        let declared =
            [&b"fn"[..], b"mod"].iter().any(|word| head.strip_suffix(*word).is_some_and(|head| !head.last().copied().is_some_and(is_ident)));
        let label = m.get(next) == Some(&b':') && m.get(next + 1) != Some(&b':');
        let part = m[next..].starts_with(b"::") && m.get(skip_ws(m, next + 2)) != Some(&b'<');
        if !member && !declared && !label && !part && !m[at].is_ascii_digit() {
            found.push((at, std::str::from_utf8(&m[at..end]).unwrap_or_default()));
        }
        at = end;
    }
    found
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::{Known, Unlisted, source_of, unlisted_reads};

    fn found(files: &[(&str, &str)]) -> Vec<Unlisted> {
        let files: Vec<(String, String)> = files.iter().map(|(path, src)| ((*path).to_owned(), (*src).to_owned())).collect();
        let checked = unlisted_reads(&files);
        assert!(checked.commands > 0, "the example declares a command");
        checked.unlisted
    }

    /// The keys reported in a file with the commands `specs` and the functions `code`.
    fn keys(specs: &str, code: &str) -> Vec<String> {
        let src = format!("pub fn specs() -> Vec<CommandSpec> {{\n    vec![\n{specs}\n    ]\n}}\n{code}");
        found(&[("crates/engine/src/cmd/a.rs", &src)]).into_iter().map(|read| read.key).collect()
    }

    const SET: &str = "        cmd!(\"a.set\", \"Set\", [], None, \"{width: pt} sets it; `height` too\", ok, set),";

    #[test]
    fn a_read_that_the_params_text_does_not_list_is_reported_at_its_line() {
        let src = format!(
            "pub fn specs() -> Vec<CommandSpec> {{\n    vec![\n{SET}\n    ]\n}}\nfn set(s: &mut Session, p: &Value) -> Result<Value> {{\n    let width = p.get(\"width\");\n    let height = p.get(\"height\");\n    s.set(width, height)\n}}\n"
        );
        let expected = Unlisted { path: "crates/engine/src/cmd/a.rs".into(), line: 8, key: "height".into(), commands: vec!["a.set".into()] };
        let found = found(&[("crates/engine/src/cmd/a.rs", &src)]);
        assert_eq!(found, [expected], "the prose after the object lists nothing");
        assert_eq!(found[0].show(), "crates/engine/src/cmd/a.rs:8: reads `height`, which the params text of `a.set` does not list");
    }

    #[test]
    fn each_form_of_a_read_is_followed_through_the_functions_that_take_the_parameters() {
        for code in [
            "fn set(s: &mut Session, p: &Value) { p.contains_key(\"height\"); }",
            "fn set(s: &mut Session, p: &Value) { s.put(&p[\"height\"]); }",
            "const HEIGHT: &str = \"height\";\nfn set(s: &mut Session, p: &Value) { p.get(HEIGHT); }",
            "fn set(s: &mut Session, p: &Value) { size(1, p); }\nfn size(n: usize, given: &Map<String, Value>) { given.get(\"height\"); }",
            "fn set(s: &mut Session, p: &Value) { number(p, \"height\"); number(p, \"width\"); }\nfn number(p: &Value, key: &str) { p.get(key); }",
            "fn set(s: &mut Session, p: &Value) { a(p); }\nfn a(p: &Value) { b(p); }\nfn b(p: &Value) { if p.get(\"height\").is_some() { a(p); } }",
            "fn set(s: &mut Session, p: &Value) { Size::read(p); }\nimpl Size {\n    fn read(p: &Value) -> Size { Size(p.get(\"height\")) }\n}",
            "fn set(\n    s: &mut Session,\n    p: &Value,\n) {\n    p.get(\"height\");\n}",
            "fn all(s: &Session) -> impl Fn() + use<> { let n = s.len(); move || n }\nfn set(s: &mut Session, p: &Value) { p.get(\"height\"); }",
        ] {
            assert_eq!(keys(SET, code), ["height"], "{code}");
            assert!(keys(&SET.replace("width: pt", "width: pt, height?"), code).is_empty(), "the text lists it: {code}");
            assert!(keys(&SET.replace("width: pt", "width: pt, …the rest"), code).is_empty(), "the text takes any key: {code}");
        }
        let closure = SET.replace("ok, set", "ok, |s, p| s.put(p.get(\"height\"))");
        assert_eq!(keys(&closure, ""), ["height"]);
        assert!(keys(&closure.replace("|s, p|", "|s, _|"), "").is_empty(), "the `p` of the closure is not the command's");
    }

    #[test]
    fn a_function_of_another_file_is_followed_by_its_module() {
        let src = format!("pub fn specs() -> Vec<CommandSpec> {{\n    vec![\n{}\n    ]\n}}\n", SET.replace("ok, set", "ok, super::size::set"));
        let size = "pub(super) fn set(s: &mut Session, p: &Value) { p.get(\"height\"); }\n";
        let other = "pub(super) fn set(s: &mut Session, p: &Value) { p.get(\"depth\"); }\n";
        let files =
            [("crates/engine/src/cmd/a.rs", src.as_str()), ("crates/engine/src/cmd/size.rs", size), ("crates/engine/src/cmd/color.rs", other)];
        let read: Vec<(String, String)> = found(&files).into_iter().map(|read| (read.path, read.key)).collect();
        assert_eq!(read, [("crates/engine/src/cmd/size.rs".to_owned(), "height".to_owned())]);
    }

    #[test]
    fn a_function_of_a_crate_split_from_the_engine_is_followed_by_its_import() {
        let size = "pub fn set(p: &Value) { given(p, \"height\"); }\n";
        let other = "pub fn set(p: &Value) { p.get(\"depth\"); }\n";
        let given = "pub fn given(p: &Value, key: &str) { p.get(key); }\n";
        let read = |import: &str, call: &str| {
            let src = format!("{import}\npub fn specs() -> Vec<CommandSpec> {{\n    vec![\n{SET}\n    ]\n}}\nfn run(p: &Value) {{ {call}(p); }}\n")
                .replace("ok, set", "ok, |s, p| run(p)");
            let size = format!("use vectorcraft_engine_base::params::given;\n{size}");
            let read = found(&[
                ("crates/engine/src/cmd/size.rs", other),
                ("crates/engine/src/cmd/helper.rs", &format!("{other}{}", other.replace("set", "put"))),
                ("crates/engine/src/cmd/a.rs", &src),
                ("crates/addons/src/arrange/size.rs", &size),
                ("crates/addons/src/arrange/color.rs", other),
                ("crates/engine-base/src/params.rs", given),
            ]);
            read.into_iter().map(|read| format!("{} {}", read.path, read.key)).collect::<Vec<_>>()
        };
        for (import, call) in [
            ("use vectorcraft_addons::arrange::size::set;", "set"),
            ("use vectorcraft_addons::arrange::{color::{self, Color}, size::{Size, set}};", "set"),
            ("use vectorcraft_addons::arrange::size;", "size::set"),
            ("use vectorcraft_addons::arrange::size::{self};", "size::set"),
            ("use vectorcraft_addons::arrange::size as helper;", "helper::set"),
            ("", "vectorcraft_addons::arrange::size::set"),
            ("", "use vectorcraft_addons::arrange::size::set; set"),
            ("use vectorcraft_addons::arrange::size::set;\n#[cfg(test)]\nmod tests {\n    use vectorcraft_addons::arrange::color::set;\n}", "set"),
            // A name of its own, which `helper.rs` gives another function or no file gives one.
            ("use vectorcraft_addons::arrange::size::set as put;", "put"),
            ("use vectorcraft_addons::arrange::size::set as place;", "place"),
            ("use vectorcraft_addons::arrange::{color, size::{Size, set as place}};", "place"),
            ("use vectorcraft_addons::arrange::size as helper;\nuse helper::set as place;", "place"),
            ("", "use vectorcraft_addons::arrange::size::set as place; place"),
        ] {
            assert_eq!(read(import, call), ["crates/addons/src/arrange/size.rs height"], "{import} {call}");
        }
        for (import, call) in [
            ("use super::*;", "set"),
            ("use vectorcraft_addons::arrange::size::set;", "use vectorcraft_addons::arrange::color::set; set"),
            ("#[cfg(unix)]\nuse vectorcraft_addons::arrange::size::set;\n#[cfg(windows)]\nuse vectorcraft_addons::arrange::color::set;", "set"),
            (
                "#[cfg(unix)]\nuse vectorcraft_addons::arrange::size::set as put;\n#[cfg(windows)]\nuse vectorcraft_addons::arrange::color::set as put;",
                "put",
            ),
        ] {
            assert_eq!(read(import, call), [""; 0], "any `set` can be the one called: {import} {call}");
        }
        let parent = "pub(crate) use vectorcraft_engine_base::params::given;\n";
        let src = format!(
            "pub fn specs() -> Vec<CommandSpec> {{\n    vec![\n{SET}\n    ]\n}}\nfn set(s: &mut Session, p: &Value) {{ crate::cmd::given(p, \"height\"); }}\n"
        );
        let own = "fn given(p: &Value, key: &str) { p.get(\"depth\"); }\n";
        let read = found(&[
            ("crates/engine/src/cmd.rs", parent),
            ("crates/engine/src/cmd/a.rs", &src),
            ("crates/engine/src/cmd/bounds.rs", own),
            ("crates/engine-base/src/params.rs", given),
        ]);
        assert_eq!(read.into_iter().map(|read| read.key).collect::<Vec<_>>(), ["height"], "the module exports the function of the other crate");
    }

    /// The keys reported for a command that runs `run` of `code`, with the other files `more`.
    fn keys_of_run(code: &str, more: &[(&str, &str)]) -> Vec<String> {
        let specs = SET.replace("ok, set", "ok, |s, p| run(p)");
        let src = format!("{code}\npub fn specs() -> Vec<CommandSpec> {{\n    vec![\n{specs}\n    ]\n}}\n");
        let size = "pub(super) fn set(p: &Value) { p.get(\"height\"); }\npub(super) fn fit(p: &Value) { p.get(\"height\"); }\n";
        let color = "pub(super) fn set(p: &Value) { p.get(\"depth\"); }\n";
        let engine =
            [("crates/engine/src/cmd/a.rs", src.as_str()), ("crates/engine/src/cmd/size.rs", size), ("crates/engine/src/cmd/color.rs", color)];
        found(&[&engine[..], more].concat()).into_iter().map(|read| read.key).collect()
    }

    #[test]
    fn a_function_is_followed_by_the_name_that_an_import_gives_it() {
        for code in [
            "use super::size::set as put;\nfn run(p: &Value) { put(p); }",
            "use super::{color::Color, size::{Size, set as put}};\nfn run(p: &Value) { put(p); }",
            "fn run(p: &Value) { use crate::cmd::size::set as put; put(p); }",
            // Another name in another function, and an import of the function itself next to one with `as`.
            "fn run(p: &Value) { use super::size::set as put; put(p); }\nfn draw(put: usize) { log(put); }",
            "use super::size::{fit, set as put};\nuse super::Draw as _;\nfn run(p: &Value) { fit(p); }",
            // A function in a block that is not around the call.
            "use super::size::set as put;\nfn run(p: &Value) { put(p); }\nfn draw() { fn put(p: &Value) { p.get(\"width\"); } }",
        ] {
            assert_eq!(keys_of_run(code, &[]), ["height"], "{code}");
        }
        let inner = "use super::size::set as put;\nfn run(p: &Value) { fn put(p: &Value) { p.get(\"depth\"); } put(p); }";
        assert_eq!(keys_of_run(inner, &[]), ["depth"], "the function in the block comes before the import of the file");
    }

    #[test]
    fn an_import_in_a_block_comes_before_what_is_outside_of_the_block() {
        let put = "fn put(p: &Value) { p.get(\"depth\"); }\n";
        let fit = "fn fit(p: &Value) { p.get(\"depth\"); }\n";
        for (code, read) in [
            (format!("{put}fn run(p: &Value) {{ use super::size::set as put; put(p); }}"), "height"),
            (format!("{fit}fn run(p: &Value) {{ use super::size::fit; fit(p); }}"), "height"),
            (format!("fn run(p: &Value) {{\n{put}{{ use super::size::set as put; put(p); }}\n}}"), "height"),
            ("use super::color::set as put;\nfn run(p: &Value) { use super::size::set as put; put(p); }".to_owned(), "height"),
            // The call is not in the block of the import, and the import gives a module.
            (format!("{put}fn run(p: &Value) {{ {{ use super::size::set as put; }} put(p); }}"), "depth"),
            (format!("{put}fn run(p: &Value) {{ use super::size as put; put::draw(); put(p); }}"), "depth"),
            // The import gives a function, and a module has the same name.
            ("use super::size::set as put;\nmod put { pub fn draw() {} }\nfn run(p: &Value) { put::draw(); put(p); }".to_owned(), "height"),
        ] {
            assert_eq!(keys_of_run(&code, &[]), [read], "{code}");
        }
        let builds = format!("{put}fn run(p: &Value) {{ #[cfg(unix)] use super::size::set as put; put(p); }}");
        assert_eq!(keys_of_run(&builds, &[]), [""; 0], "which of the two it is depends on the build");
    }

    #[test]
    fn a_function_is_followed_by_the_name_that_an_import_of_another_file_gives_it() {
        let helpers = "crates/engine/src/cmd/helpers.rs";
        let gives = "pub(super) use super::size::set as put;";
        // The module in the path tells which `put` it is.
        let other = ("crates/engine/src/cmd/b.rs", "pub(super) fn put(p: &Value) { p.get(\"width\"); }");
        let by_path = "fn run(p: &Value) { super::helpers::put(p); }";
        assert_eq!(keys_of_run(by_path, &[(helpers, gives), other]), ["height"]);
        let builds = "#[cfg(unix)]\npub(super) use super::size::set as put;\n#[cfg(windows)]\npub(super) use super::color::set as put;";
        assert_eq!(keys_of_run(by_path, &[(helpers, builds), other]), [""; 0], "which of the two it is depends on the build");
        let elsewhere = ("crates/engine/src/cmd/b.rs", "pub(super) use std::hint::put;");
        assert_eq!(keys_of_run("fn run(p: &Value) { super::b::put(p); }", &[(helpers, gives), elsewhere]), [""; 0], "`b` has one of its own");
        // The path of an import tells it too, and `super` is the module around the file.
        for (code, more) in [
            ("use super::helpers::put;\nfn run(p: &Value) { put(p); }", vec![(helpers, gives)]),
            ("use super::helpers::put as place;\nfn run(p: &Value) { place(p); }", vec![(helpers, gives)]),
            ("fn run(p: &Value) { super::put(p); }", vec![("crates/engine/src/cmd.rs", "use size::set as put;\nmod size;")]),
        ] {
            assert_eq!(keys_of_run(code, &more), ["height"], "{code}");
        }
        for (code, more) in [
            ("fn run(p: &Value) { serde_json::helpers::put(p); }", gives),
            ("fn run(p: &Value) { super::helpers::Size::put(p); }", gives),
            ("fn run(p: &Value) { super::put(p); }", gives),
            (by_path, "fn draw() { use super::size::set as put; }"),
            (by_path, "pub(super) use super::a::place as put;"),
        ] {
            let code = format!("{code}\nuse super::helpers::put as place;");
            assert_eq!(keys_of_run(&code, &[(helpers, more)]), [""; 0], "{code}\n{more}");
        }
    }

    #[test]
    fn a_path_from_the_root_of_a_crate_leads_to_the_modules_of_that_crate() {
        let root = ("crates/engine/src/lib.rs", "pub use crate::cmd::size::set as put;");
        let helpers = ("crates/engine/src/cmd/helpers.rs", "pub(super) use super::size::set as put;");
        let addons = ("crates/addons/src/lib.rs", "pub use crate::shape::angle::set as put;");
        let addons_helpers = ("crates/addons/src/helpers.rs", "pub use crate::shape::angle::set as put;");
        let angle = ("crates/addons/src/shape/angle.rs", "pub fn set(p: &Value) { p.get(\"angle\"); }");
        let below = ("crates/engine/src/cmd/color/b.rs", "pub(super) use crate::cmd::size::set as put;");
        // A function of the name that none of the imports gives.
        let other = ("crates/engine/src/cmd/b.rs", "pub(super) fn put(p: &Value) { p.get(\"depth\"); }");
        for (call, more, read) in [
            ("crate::put", vec![root, other], "height"),
            ("vectorcraft_addons::put", vec![addons, angle, other], "angle"),
            // Another crate, or another folder, has a module with the name of the one in the path.
            ("crate::cmd::helpers::put", vec![helpers, addons_helpers, angle, other], "height"),
            ("crate::cmd::b::put", vec![below, other], "depth"),
        ] {
            assert_eq!(keys_of_run(&format!("fn run(p: &Value) {{ {call}(p); }}"), &more), [read], "{call}");
        }
        // The module in the path has the name from an import of all items, from a `mod` of the file or under another name.
        let all = ("crates/engine/src/lib.rs", "pub use cmd::helpers::*;");
        for (code, more) in [
            ("fn run(p: &Value) { crate::put(p); }", vec![all, helpers, other]),
            ("use super::helpers::*;\nfn run(p: &Value) { put(p); }", vec![helpers, other]),
            ("use super::helpers as given;\nfn run(p: &Value) { given::put(p); }", vec![helpers, other]),
            ("mod near {\n    pub use crate::cmd::size::set as put;\n}\nfn run(p: &Value) { near::put(p); }", vec![other]),
        ] {
            assert_eq!(keys_of_run(code, &more), [""; 0], "the `put` of `b.rs` is another function: {code}");
        }
        // The module that the import names has the function, whatever another module calls `fit`.
        let elsewhere = ("crates/engine/src/cmd/b.rs", "pub(super) use super::color::set as fit;");
        for (code, read) in [
            ("use super::size::*;\nfn run(p: &Value) { fit(p); }", &["height"][..]),
            ("use super::color::*;\nuse super::size::*;\nfn run(p: &Value) { fit(p); }", &["height"]),
            ("use super::size::*;\nfn run(p: &Value) { use super::color::*; fit(p); }", &["height"]),
            ("use super::size::*;\nfn run(p: &Value) { use super::b::*; fit(p); }", &[]),
            ("use super::size as dims;\nfn run(p: &Value) { dims::fit(p); }", &["height"]),
            ("use super::b as dims;\nfn run(p: &Value) { use super::size as dims; dims::fit(p); }", &["height"]),
            ("use super::size as dims;\nfn run(p: &Value) { use super::b as dims; dims::fit(p); }", &[]),
            ("#[cfg(unix)]\nuse super::size as dims;\n#[cfg(windows)]\nuse super::b as dims;\nfn run(p: &Value) { dims::fit(p); }", &[]),
        ] {
            assert_eq!(keys_of_run(code, &[elsewhere]), read, "{code}");
        }
    }

    #[test]
    fn a_function_that_code_reaches_by_a_name_of_an_import_is_not_reported() {
        let given = "put(&json!({\"height\": 1}))";
        let private = "use super::size::set as put;\nfn run(p: &Value) { put(p); }\n";
        for code in [
            format!("{private}fn draw() {{ {given}; }}"),
            format!("{private}fn draw(all: &[Value]) {{ all.iter().for_each(put); }}"),
            format!("use super::size::{{fit, set as put}};\nfn run(p: &Value) {{ put(p); }}\nfn draw() {{ {given}; }}"),
            format!("fn run(p: &Value) {{ super::size::set(p); }}\nfn draw() {{ use super::size::{{fit, set as put}}; {given}; }}"),
            // The file has a function of the name, and the block imports another one.
            "fn fit(p: &Value) {}\nfn run(p: &Value) { super::size::fit(p); }\nfn draw() { use super::size::fit; fit(&json!({\"height\": 1})); }"
                .to_owned(),
            format!(
                "mod near {{ pub use crate::cmd::size::set as put; }}\nfn run(p: &Value) {{ super::size::set(p); }}\nfn draw() {{ near::{given}; }}"
            ),
            // Which of the two it is depends on the build.
            "#[cfg(unix)]\nuse super::size::set as put;\n#[cfg(windows)]\nuse super::color::set as put;\nfn run(p: &Value) { put(p); }".to_owned(),
            "#[cfg(unix)]\nuse super::size::set as put;\n#[cfg(windows)]\nuse super::color::*;\nfn run(p: &Value) { put(p); }".to_owned(),
            // A local and a parameter with the name.
            "use super::size::set as put;\nfn run(p: &Value) { let put: fn(&Value) = log; put(p); }".to_owned(),
            "use super::size::set as put;\nfn run(p: &Value) { each(p, log); }\nfn each(p: &Value, put: impl Fn(&Value)) { put(p); }".to_owned(),
            "use super::size::fit;\nfn run(p: &Value) { each(p, log); }\nfn each(p: &Value, fit: impl Fn(&Value)) { fit(p); }".to_owned(),
        ] {
            assert_eq!(keys_of_run(&code, &[]), [""; 0], "{code}");
        }
        // In a module below the one with the import, in another one and in another crate.
        for (visibility, path, user) in [
            ("", "crates/engine/src/cmd/a/b.rs", format!("use super::*;\nfn draw() {{ {given}; }}")),
            ("pub ", "crates/engine/src/cmd/b.rs", format!("use super::a::put;\nfn draw() {{ {given}; }}")),
            ("pub ", "crates/engine/src/cmd/b.rs", format!("use super::a::*;\nfn draw() {{ {given}; }}\nfn log() {{ fn put(n: usize) {{}} }}")),
            ("pub ", "crates/engine/src/cmd/b.rs", "use super::a::put as place;\nfn draw() { place(&json!({\"height\": 1})); }".to_owned()),
            ("pub ", "crates/ui-egui/src/b.rs", format!("use vectorcraft_engine::cmd::a::put;\nfn draw() {{ {given}; }}")),
        ] {
            assert_eq!(keys_of_run(&format!("{visibility}{private}"), &[(path, &user)]), [""; 0], "{visibility}{user}");
        }
        for (path, user) in [
            ("crates/engine/src/cmd/b.rs", "fn draw() { let put = 1; log(put); }"),
            ("crates/engine/src/cmd/b.rs", "fn draw() { Kind::put(&json!({\"height\": 1})); }"),
            ("crates/engine/src/cmd/b.rs", "fn draw() { serde_json::put(&json!({\"height\": 1})); }"),
            ("crates/ui-egui/src/b.rs", "use vectorcraft_engine::cmd::a;\nfn draw() { let put = 1; log(put); }"),
        ] {
            assert_eq!(keys_of_run(private, &[(path, user)]), ["height"], "the file does not get the name: {user}");
        }
        // A parameter or a local has the name where it is used.
        for user in [
            "fn draw(put: usize) { log(put); }",
            "fn draw() { let put = 1; log(put); }",
            "struct Size;\nimpl Size { fn draw(&self, put: usize) { log(put); } }",
            "fn draw(all: &[usize]) { all.iter().for_each(|put| log(put)); }",
        ] {
            assert_eq!(keys_of_run(&format!("{private}{user}"), &[]), ["height"], "{user}");
            let elsewhere = format!("use vectorcraft_engine::cmd::a::put;\n{user}");
            assert_eq!(keys_of_run(&format!("pub {private}"), &[("crates/ui-egui/src/b.rs", &elsewhere)]), ["height"], "{elsewhere}");
        }
        // The parameter of the function around another one does not reach into it.
        let inner = format!("{private}fn draw(put: usize) {{ fn all() {{ {given}; }} }}");
        assert_eq!(keys_of_run(&inner, &[]), [""; 0]);
        // The `put` of a module is its own function, what it imports itself, or what it exports of another one.
        let user = ("crates/engine/src/cmd/b.rs", "fn draw() { super::c::put(&json!({\"height\": 1})); }");
        let keys = |module: &str| keys_of_run(&format!("pub {private}"), &[user, ("crates/engine/src/cmd/c.rs", module)]);
        assert_eq!(keys("pub(super) fn put(p: &Value) { p.get(\"width\"); }"), ["height"]);
        assert_eq!(keys("pub(super) use super::color::set as put;"), ["height"]);
        assert_eq!(keys("pub(super) use super::a::*;"), [""; 0]);
    }

    #[test]
    fn a_function_of_a_type_is_the_one_of_the_file_before_one_of_another_file() {
        let code = |key: &str| format!("impl Size {{\n    fn of(p: &Value) -> Size {{ Size(p.get(\"{key}\")) }}\n}}\n");
        let set = "fn set(s: &mut Session, p: &Value) { Size::of(p); }\n";
        let src = format!("pub fn specs() -> Vec<CommandSpec> {{\n    vec![\n{SET}\n    ]\n}}\n{set}{}", code("height"));
        let read = found(&[("crates/engine/src/cmd/a.rs", &src), ("crates/engine/src/cmd/size.rs", &code("depth"))]);
        assert_eq!(read.into_iter().map(|read| read.key).collect::<Vec<_>>(), ["height"]);
    }

    #[test]
    fn a_call_that_can_lead_to_another_crate_is_not_followed() {
        let size =
            "pub(super) fn to_value(p: &Value) { p.get(\"height\"); }\nimpl Size {\n    pub(super) fn read(p: &Value) { p.get(\"height\"); }\n}\n";
        let read = |imports: &str, call: &str| {
            let src = format!(
                "{imports}\npub fn specs() -> Vec<CommandSpec> {{\n    vec![\n{SET}\n    ]\n}}\nfn set(s: &mut Session, p: &Value) {{ {call}; }}\n"
            );
            let found = found(&[("crates/engine/src/cmd/a.rs", &src), ("crates/engine/src/cmd/size.rs", size)]);
            found.into_iter().map(|read| read.key).collect::<Vec<_>>()
        };
        for (imports, call) in [
            ("", "serde_json::to_value(p)"),
            ("use super::*;", "serde_json::to_value(p)"),
            ("", "::serde_json::to_value(p)"),
            ("use serde_json::to_value;", "to_value(p)"),
            ("use super::*;\nuse serde_json::{Value, to_value};", "to_value(p)"),
            ("use vectorcraft_doc::size;", "size::to_value(p)"),
            ("use vectorcraft_doc::Size;", "Size::read(p)"),
            // Whether the module has the function is not told.
            ("use serde_json::to_value;", "use super::color::*; to_value(p)"),
            // A closure, and an import of the test code only.
            ("", "let to_value = |p: &Value| s.put(p); to_value(p)"),
            ("#[cfg(test)]\nmod tests {\n    use super::*;\n}", "let to_value = |p: &Value| s.put(p); to_value(p)"),
        ] {
            assert!(read(imports, call).is_empty(), "{imports} {call}");
        }
        let both = read("", "super::size::to_value(p); serde_json::to_value(p)");
        assert_eq!(both, ["height"], "a call into another crate is no other way to the function of the engine");
        for (imports, call) in [
            ("", "super::size::to_value(p)"),
            ("use super::size;", "size::to_value(p)"),
            ("use super::size as other;", "other::to_value(p)"),
            ("use super::size::to_value;", "to_value(p)"),
            ("mod size;\nuse size::to_value;", "to_value(p)"),
            ("use super::*;", "to_value(p)"),
            ("use super::size::Size;", "Size::read(p)"),
            // An import from a module gives other names than the one of the module.
            ("use super::size;", "use vectorcraft_doc::size::Kind; size::to_value(p)"),
        ] {
            assert_eq!(read(imports, call), ["height"], "{imports} {call}");
        }
        let own = "fn set(s: &mut Session, p: &Value) { serde_json::to_value(p); }\nfn to_value(p: &Value) { p.get(\"height\"); }";
        assert!(keys(SET, own).is_empty(), "the function of the file is not the one of the crate");
        let own = "fn set(s: &mut Session, p: &Value) { use serde_json::to_value; to_value(p); }\nfn to_value(p: &Value) { p.get(\"height\"); }";
        assert!(keys(SET, own).is_empty(), "the import in the function comes before the function of the file");
        let own = "fn set(s: &mut Session, p: &Value) { to_value(p); }\nfn to_value(p: &Value) { p.get(\"height\"); }\nfn other() { use serde_json::to_value; }";
        assert_eq!(keys(SET, own), ["height"], "the import is in another function");
        let own = |call: &str| {
            format!(
                "fn set(s: &mut Session, p: &Value) {{ size(p); }}\nfn size(p: &Value) {{ p.get(\"height\"); }}\nfn draw() {{ use vectorcraft_render::size; {call}size(&json!({{\"height\": 1}})); }}"
            )
        };
        assert_eq!(keys(SET, &own("")), ["height"], "the import gives the function");
        assert_eq!(keys(SET, &own("size::<f64>(1.0); ")), ["height"], "a function can have types");
        for call in ["size::reset(); ", "size!(1); "] {
            assert!(keys(SET, &own(call)).is_empty(), "the import gives no function, and the call is to the one of the file: {call}");
        }
        let own =
            "fn set(s: &mut Session, p: &Value) { use vectorcraft_render::size; size::reset(); size(p); }\nfn size(p: &Value) { p.get(\"height\"); }";
        assert_eq!(keys(SET, own), ["height"], "the import gives a module");
    }

    #[test]
    fn a_name_that_is_given_another_value_is_not_the_parameter() {
        let number =
            |body: &str| format!("fn set(s: &mut Session, p: &Value) {{ number(p, \"height\"); }}\nfn number(p: &Value, mut key: &str) {{ {body} }}");
        for code in [
            number("key = \"width\"; p.get(key);"),
            number("if key.is_empty() { key = \"width\"; } p.get(key);"),
            number("if key.is_empty() { key = \"width\" } p.get(key);"),
            number("rename(&mut key); p.get(key);"),
            "fn set(s: &mut Session, mut p: &Value) { p = s.given(); p.get(\"height\"); }".to_owned(),
            "fn set(s: &mut Session, mut p: &Value) { p = s.given(); size(p); }\nfn size(p: &Value) { p.get(\"height\"); }".to_owned(),
        ] {
            assert!(keys(SET, &code).is_empty(), "{code}");
        }
        for code in [
            number("p.get(key); key = \"width\"; p.get(key);"),
            number("if key == \"width\" { return; } p.get(key);"),
            number("log!(key = 1); row.key = 1; p.get(key);"),
            "fn set(s: &mut Session, mut p: &Value) { p = p.get(\"height\"); }".to_owned(),
        ] {
            assert_eq!(keys(SET, &code), ["height"], "{code}");
        }
    }

    #[test]
    fn a_read_that_a_command_with_the_key_reaches_too_is_not_reported() {
        let both = format!("{SET}\n        cmd!(\"a.fit\", \"Fit\", [], None, \"{{height}}\", ok, set),");
        assert!(keys(&both, "fn set(s: &mut Session, p: &Value) { p.get(\"height\"); }").is_empty());
        let neither = format!("{SET}\n        cmd!(\"a.fit\", \"Fit\", [], None, \"{{depth}}\", ok, set),");
        assert_eq!(keys(&neither, "fn set(s: &mut Session, p: &Value) { p.get(\"height\"); }"), ["height"]);
    }

    #[test]
    fn a_read_in_a_function_that_other_code_reaches_is_not_reported() {
        let size = "fn size(p: &Value) { p.get(\"height\"); }\n";
        for code in [
            // The engine gives the function a value of its own.
            "fn set(s: &mut Session, p: &Value) { size(p); }\nfn draw() { size(&json!({\"height\": 1})); }",
            "fn set(s: &mut Session, p: &Value) { size(p); }\nfn draw(all: &[Value]) { all.iter().for_each(size); }",
            "fn set(s: &mut Session, p: &Value) { let p = &with_height(p); size(p); }",
            "fn set(s: &mut Session, p: &Value) { all(p).for_each(|p| size(p)); }",
            // The function that runs the command itself.
            "fn set(s: &mut Session, p: &Value) { size(p); }\nfn draw(s: &mut Session) { set(s, &json!({\"height\": 1})); }",
        ] {
            assert!(keys(SET, &format!("{size}{code}")).is_empty(), "{code}");
        }
        let src = format!(
            "pub fn specs() -> Vec<CommandSpec> {{\n    vec![\n{SET}\n    ]\n}}\npub {size}fn set(s: &mut Session, p: &Value) {{ size(p); }}\n"
        );
        let user = "use vectorcraft_engine::cmd::a;\nfn draw() { a::size(&json!({\"height\": 1})); }\n";
        assert_eq!(found(&[("crates/engine/src/cmd/a.rs", &src)]).len(), 1);
        assert!(found(&[("crates/engine/src/cmd/a.rs", &src), ("crates/ui-egui/src/a.rs", user)]).is_empty(), "another crate calls it");
        let user = "fn draw(all: &[Value]) { all.iter().for_each(vectorcraft_engine::cmd::a::size); }\nfn size() {}\n";
        assert!(found(&[("crates/engine/src/cmd/a.rs", &src), ("crates/ui-egui/src/a.rs", user)]).is_empty(), "another crate passes it on");
    }

    #[test]
    fn an_import_through_a_name_that_another_import_gives_leads_where_that_one_does() {
        let set = "fn set(s: &mut Session, p: &Value) { super::b::size(p); }\n";
        let src = format!("pub fn specs() -> Vec<CommandSpec> {{\n    vec![\n{SET}\n    ]\n}}\n{set}");
        let size = "pub(super) fn size(p: &Value) { p.get(\"height\"); }\n";
        let read = |parent: &str, imports: &str, call: &str| {
            let user = format!("{imports}\nfn draw() {{ {call}(&json!({{\"height\": 1}})); }}\n");
            let files = [
                ("crates/engine/src/cmd/mod.rs", parent),
                ("crates/engine/src/cmd/a.rs", src.as_str()),
                ("crates/engine/src/cmd/b.rs", size),
                ("crates/engine/src/cmd/c.rs", user.as_str()),
            ];
            found(&files).into_iter().map(|read| read.key).collect::<Vec<_>>()
        };
        let renamed = "mod b;\nuse b as helper;";
        for (parent, imports, call) in [
            ("mod b;", "use super::b as helper;\nuse helper::size;", "size"),
            ("mod b;", "use super::{b as helper};\nuse helper::*;", "size"),
            ("mod b;", "use super::b::{self as helper};\nuse helper::size;", "size"),
            ("mod b;", "use crate::cmd as up;\nuse up::b as helper;\nuse helper::size;", "size"),
            ("mod b;", "use inner::size;\nuse helper::inner;\nuse super::other as helper;", "size"),
            (renamed, "use super::*;\nuse helper::size;", "size"),
            (renamed, "use super::*;", "helper::size"),
            (renamed, "use super::*;\nuse helper::*;\nuse serde_json::Value;", "size"),
            // An import in another function, and one of the test code.
            (renamed, "use super::*;\nuse helper::*;\nfn other(v: &Value) { use serde_json::size; size(v); }", "size"),
            (renamed, "use super::*;\nuse helper::*;\n#[cfg(test)]\nuse serde_json::size;", "size"),
            ("mod b;", "use super::b::*;\n#[cfg(all(test, unix))]\n#[allow(unused)]\npub(crate) use serde_json::size;", "size"),
            // An import for some builds only, and one that comes before those of the file.
            (renamed, "use super::*;\n#[cfg(windows)]\nuse serde_json::size;\n#[cfg(not(windows))]\nuse helper::*;", "size"),
            (renamed, "use super::*;\nuse serde_json::size;\nfn other(v: &Value) { use helper::*; size(v); }", "size"),
            ("mod b;", "use super::b::*;\nfn other(v: &Value) { use serde_json::size; size(v); }", "size"),
            ("mod b;", "use super::b::*;\n#[cfg(windows)]\nuse serde_json::size;", "size"),
            ("mod b;", "use serde_json::size;", "use super::b::*; size"),
            // The `cfg` counts for the builds of the `cfg_attr` only.
            ("mod b;", "#[cfg_attr(any(), cfg(test))]\nuse super::b::size;", "size"),
            ("mod b;\nuse crate::cmd as up;\nuse b as helper;", "use super::*;\nuse up::helper;", "helper::size"),
            // Each item of a list has a path of its own.
            ("mod b;", "use {super::b as helper};\nuse helper::*;", "size"),
            ("mod b;", "use {serde_json::to_value, super::b::size};", "size"),
            ("mod b;", "use {serde_json::to_value, {super::b::{self as helper}}};\nuse helper::size;", "size"),
        ] {
            assert!(read(parent, imports, call).is_empty(), "the engine gives the function a value of its own: {imports} {call}");
        }
        for (parent, imports, call) in [
            ("mod b;", "use serde_json as helper;\nuse helper::size;", "size"),
            // The file gets no names of its parent, or gives the name to another crate itself.
            (renamed, "use helper::size;", "size"),
            (renamed, "use vectorcraft_doc::*;", "helper::size"),
            (renamed, "use super::*;\nuse serde_json as helper;", "helper::size"),
            // An import of the name comes before one of all items.
            (renamed, "use super::*;\nuse helper::*;\nuse serde_json::size;", "size"),
            ("mod b;", "use {super::b, serde_json::size};", "size"),
            // An import in the function that has the call comes before those of the file, and one in another
            // function gives nothing.
            (renamed, "use super::*;\nuse helper::*;", "use serde_json::size; size"),
            (renamed, "use super::*;\nuse helper::size;", "use serde_json::size; size"),
            ("mod b;", "use super::b::size;", "use serde_json::size; size"),
            ("mod b;", "use serde_json::size;\nfn other() { use super::b::size; }", "size"),
            // The `size::` is one of another path.
            ("mod b;", "use super::b::*;\nuse serde_json::size;\nuse vectorcraft_doc::{size::Kind, Node};", "size"),
            // The module gets the names of the file.
            ("mod b;", "use serde_json::size;\nmod needs {\n    use super::*;\n    fn draw(v: &Value) { size(v); }\n}", "size"),
            // The variants of an enum are no functions.
            ("mod b;", "use super::Kind;\nuse Kind::*;", "size"),
        ] {
            assert_eq!(read(parent, imports, call), ["height"], "another crate has the function: {imports} {call}");
        }
    }

    #[test]
    fn a_read_for_a_saved_step_is_not_reported() {
        for code in [
            "fn set(s: &mut Session, p: &Value) { let old = s.replaying() && p.get(\"height\").is_some(); }",
            "fn set(s: &mut Session, p: &Value) {\n    if !s.replaying() {\n        return;\n    }\n    p.get(\"height\");\n}",
            "fn set(s: &mut Session, p: &Value) { if !s.replaying() { s.fit(); } else { p.get(\"height\"); } }",
            "fn set(s: &mut Session, p: &Value) { let fresh = !s.replaying(); let old = !fresh && p.get(\"height\").is_some(); }",
            "fn set(s: &mut Session, p: &Value) { let ok = !s.replaying() || p.get(\"height\").is_some(); }",
            // The function that reads the key does not ask.
            "fn set(s: &mut Session, p: &Value) { if s.replaying() { old(p); } }\nfn old(p: &Value) { p.get(\"height\"); }",
        ] {
            assert!(keys(SET, code).is_empty(), "{code}");
        }
        for code in [
            "fn set(s: &mut Session, p: &Value) { if !s.replaying() { p.get(\"height\"); } }",
            "fn set(s: &mut Session, p: &Value) { s.keep(s.on && !s.replaying()); p.get(\"height\"); }",
            "fn set(s: &mut Session, p: &Value) { let least = if s.replaying() { 0 } else { 1 }; s.put(p.get(\"height\"), least); }",
            "fn set(s: &mut Session, p: &Value) { if s.replaying() { return old(s); } p.get(\"height\"); }",
            "fn set(s: &mut Session, p: &Value) { let on = s.on && !s.replaying(); on_or(p, \"height\", on); }\nfn on_or(p: &Value, key: &str, on: bool) { p.get(key); }",
            // The end of the function is the end of the statement.
            "fn set(s: &mut Session, p: &Value) { s.put(p.get(\"height\")) }\nfn other(s: &mut Session) { if s.replaying() { s.stop(); } }",
        ] {
            assert_eq!(keys(SET, code), ["height"], "the other steps read it: {code}");
        }
    }

    #[test]
    fn a_read_after_test_code_in_a_function_is_reported() {
        let code = "fn set(s: &mut Session, p: &Value) {\n    #[cfg(test)]\n    if let Some(run) = HOOK.take() {\n        run(p.get(\"depth\"));\n    }\n    p.get(\"height\");\n}";
        assert_eq!(keys(SET, code), ["height"]);
    }

    #[test]
    fn a_constant_is_read_from_the_module_that_its_path_names() {
        let src = format!(
            "const KEY: &str = \"height\";\npub fn specs() -> Vec<CommandSpec> {{\n    vec![\n{SET}\n    ]\n}}\nfn set(s: &mut Session, p: &Value) {{ p.get(size::KEY); }}\n"
        );
        let size = |key: &str| format!("pub const KEY: &str = \"{key}\";\n");
        let read = |key: &str| found(&[("crates/engine/src/cmd/a.rs", &src), ("crates/engine/src/cmd/size.rs", &size(key))]);
        assert!(read("width").is_empty(), "the text lists the key of the module");
        assert_eq!(read("depth").into_iter().map(|read| read.key).collect::<Vec<_>>(), ["depth"]);
    }

    #[test]
    fn a_name_with_another_text_is_not_read_as_the_constant_of_another_file() {
        for code in [
            "fn set(s: &mut Session, p: &Value) { const KEY: &str = \"width\"; p.get(KEY); }\nfn other() { const KEY: &str = \"left\"; }\n",
            "use vectorcraft_tools::{KEY, size};\nfn set(s: &mut Session, p: &Value) { p.get(KEY); }\n",
            "fn set(s: &mut Session, p: &Value) { p.get(vectorcraft_tools::b::KEY); }\n",
        ] {
            let src = format!("pub fn specs() -> Vec<CommandSpec> {{\n    vec![\n{SET}\n    ]\n}}\n{code}");
            let read = found(&[("crates/engine/src/cmd/a.rs", &src), ("crates/engine/src/cmd/b.rs", "const KEY: &str = \"depth\";\n")]);
            assert!(read.is_empty(), "{code}: {read:?}");
        }
        let given =
            "fn set(s: &mut Session, p: &Value) { number(p, \"height\"); }\nfn number(p: &Value, key: &str) { let key = other(key); p.get(key); }";
        assert!(keys(SET, given).is_empty(), "the function reads another key than the one it gets");
    }

    #[test]
    fn a_command_of_a_macro_is_reported_at_the_use_of_the_macro() {
        let made = super::command_specs::tests::MADE.replace("|s, p| set(s, p, $kind)", "|s, p| s.set(p.get(\"charAttrs\"), $kind)");
        let read = found(&[("crates/engine/src/cmd/textstyles.rs", &made)]);
        let expected = Unlisted {
            path: "crates/engine/src/cmd/textstyles.rs".into(),
            line: 15,
            key: "charAttrs".into(),
            commands: vec!["charStyle.set".into()],
        };
        assert_eq!(read, [expected], "the text of paraStyle.set lists it");
    }

    #[test]
    fn code_of_a_macro_can_get_a_name_from_each_import_of_its_file() {
        let size = "pub(super) fn set(p: &Value) { p.get(\"height\"); }\n";
        let read = |run: &str| {
            // Without the command whose id cannot be read: its `load` would be another use of the function.
            let made = super::command_specs::tests::MADE.replace("|s, p| set(s, p, $kind)", run).replace("\"{other}\", load", "\"{other}\", other");
            let made = format!("{made}fn load(s: &mut Session, p: &Value) {{ use super::size::set as put; put(p); }}\n");
            let read = found(&[("crates/engine/src/cmd/textstyles.rs", &made), ("crates/engine/src/cmd/size.rs", size)]);
            read.into_iter().map(|read| read.key).collect::<Vec<_>>()
        };
        assert_eq!(read("|s, p| s.load()"), ["height"]);
        assert_eq!(read("|s, p| put(&json!({\"height\": 1}))"), [""; 0], "where the code of a macro goes is not known");
    }

    #[test]
    fn a_test_that_gives_a_command_an_unlisted_parameter_is_reported_wherever_it_is() {
        let made = super::command_specs::tests::MADE.to_owned();
        let test = |allow: &str| {
            format!(
                "#[test]\nfn t() {{\n    let mut s = session();\n{allow}    s.execute(\"charStyle.set\", &json!({{\"name\": \"A\", \"charAttrs\": 1}})).unwrap();\n}}\n"
            )
        };
        let files =
            |src: String| [("crates/engine/src/cmd/textstyles.rs".to_owned(), made.clone()), ("crates/ui-egui/src/x_tests.rs".to_owned(), src)];
        let unlisted_in_tests = |sources: &[(String, String)]| {
            let known = Known::of(sources, sources, &|path| source_of(sources, path));
            super::in_files(sources, &known, &HashMap::new()).iter().map(super::Hit::show).collect::<Vec<String>>()
        };
        let shown = unlisted_in_tests(&files(test("")));
        assert_eq!(shown.len(), 1, "{shown:?}");
        assert!(
            shown[0].starts_with("crates/ui-egui/src/x_tests.rs:4:") && shown[0].contains("`charStyle.set` does not list `charAttrs`"),
            "{shown:?}"
        );
        assert!(unlisted_in_tests(&files(test("    // test-lint: allow unlisted-param the test is about the key\n"))).is_empty());
        assert!(unlisted_in_tests(&files(test("").replace("charStyle.set", "paraStyle.set"))).is_empty(), "the text lists it");
        let shown = unlisted_in_tests(&files(test("").replace("charStyle.set", "charStyle.sett")));
        assert!(matches!(&shown[..], [one] if one.contains(":4:") && one.contains("no command has the id `charStyle.sett`")), "{shown:?}");
        let run = "fn run(s: &mut Session, id: &str, p: Value) {\n    s.execute(id, &p).unwrap();\n}\n";
        let calls = "include!(\"tests/support.rs\");\n#[test]\nfn t() {\n    run(&mut session(), \"charStyle.set\", json!({\"charAttrs\": 1}));\n}\n";
        let mut included = files(calls.to_owned()).to_vec();
        included.push(("crates/ui-egui/src/tests/support.rs".to_owned(), run.to_owned()));
        let shown = unlisted_in_tests(&included);
        assert!(matches!(&shown[..], [one] if one.starts_with("crates/ui-egui/src/x_tests.rs:4:")), "a file that runs nothing itself: {shown:?}");
    }

    #[test]
    fn a_params_text_that_cannot_be_read_is_reported_in_a_file_without_a_test() {
        let shown = |allow: &str| {
            let src = format!(
                "pub fn specs() -> Vec<CommandSpec> {{\n    vec![\n{allow}        cmd!(\"a.set\", \"Set\", [], None, \"{{ids?, in any order}}\", ok, set),\n    ]\n}}\n"
            );
            let sources = [("crates/engine/src/cmd/a.rs".to_owned(), src)];
            let known = Known::of(&sources, &sources, &|path| source_of(&sources, path));
            super::in_files(&sources, &known, &HashMap::new()).iter().map(super::Hit::show).collect::<Vec<String>>()
        };
        let found = shown("");
        assert!(matches!(&found[..], [one] if one.starts_with("crates/engine/src/cmd/a.rs:3: [unread-params]")), "{found:?}");
        assert_eq!(shown("        // test-lint: allow unread-params the text is a sample\n"), [""; 0]);
    }

    #[test]
    fn a_file_whose_module_only_tests_load_can_name_an_unknown_command() {
        let path = "crates/ui-egui/src/refusals.rs";
        let sources = [
            (
                "crates/engine/src/cmd/file.rs",
                "pub fn specs() -> Vec<CommandSpec> {\n    vec![cmd!(\"file.close\", \"Close\", [], None, \"{}\", ok, run)]\n}\n",
            ),
            (crate::ui_commands::MIRROR, "pub const UI_COMMANDS: &[(&str, &str)] = &[(\"window.next\", \"Next\")];\n"),
            (path, "pub fn refuses(app: &mut App) {\n    assert!(app.run(\"file.shut\", json!({})).is_err());\n}\n"),
        ]
        .map(|(path, src)| (path.to_owned(), src.to_owned()));
        let known = Known::of(&sources, &sources, &|path| source_of(&sources, path));
        let shown =
            |cfgs: &HashMap<String, Vec<String>>| super::in_files(&sources, &known, cfgs).iter().map(|hit| hit.note.clone()).collect::<Vec<_>>();
        assert_eq!(shown(&HashMap::new()), ["no command has the id `file.shut`"]);
        assert_eq!(shown(&HashMap::from([(path.to_owned(), vec!["test".to_owned()])])), [""; 0]);
    }
}
