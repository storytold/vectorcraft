//! The `unlisted-param` rule: a test that gives a command a parameter which the command's params
//! text does not list.
//!
//! `s.execute("text.setFormat", &json!({"ids": [t], "tabs": tabs})).unwrap()` sets no tabs: the
//! command does not read `tabs`. The commands in `UNCHECKED` of `crates/engine/src/cmd/params.rs`,
//! and the ones whose text refers to one of those, are not checked for unlisted keys, so the test goes
//! on without the setting it is about.
//!
//! The rule takes the id and the params text of each command from the engine's source
//! ([`super::command_specs`]), and reads the text with the engine's own reader: the keys of the params
//! object, of the objects it can take instead (`{…} or {…}`)
//! and of the commands that a `…` entry names. In test code, it checks the keys written in the
//! `json!` of an `execute` or a `preview` whose failure fails the test (`unwrap()`, `expect(…)`, `?`,
//! `unwrap_or_else` with a panic), also when a function or a closure of the file passes the id or the
//! parameters on to it, or gives its error to a caller that needs it to succeed, directly or through
//! more functions. The `json!` can also be the value of a local that is not `mut`. It does not report a
//! call that the test expects to be refused, a key that another command of the same function takes, or
//! a command whose text leaves its keys open.
//!
//! The other commands refuse such a key before they read anything. When the code drops that refusal
//! ([`drops_refusal`]), as in `let _ = s.execute("document.psdInfo", &p);`, the test passes and the command
//! never ran. The rule reports the key there too, also one in a local or a parameter that the code gives to
//! a command that takes the key as well. It does not report a key that the function gives to that command
//! instead of this one, or a run whose refusal the tests expect as the `None` of a function.
//!
//! The `params` of `effect.apply` are the parameters of the effect that its `effect` names. When the
//! test writes the id of a built-in effect, the rule checks their keys against the effect's declaration
//! ([`super::effect_params`]).
//!
//! A function gives an error to its caller with a `?`, with a `return`, or as its value, which can come
//! from a branch of an `if` or a `match`.
//!
//! A function that panics when the command is refused can also come from a file that this one brings in
//! with `include!`, or by its name from a module of another crate of the workspace
//! (`use vectorcraft_testkit::fixtures::exec`). For anything else the rule reads one file at a time. It
//! takes a run with a `?`, in a function that nothing in the file
//! calls, or that only functions which call each other call, to need to succeed. When a test of another
//! file expects the function to give the error, the key takes a `test-lint: allow` with the reason.
//!
//! The runs that the rule finds are also the ones whose ids the `unknown-command` rule checks
//! ([`super::unknown_command`]), and in which the `missing-param` rule looks for the keys that the command
//! needs ([`super::missing_param`]).

use std::collections::{BTreeSet, HashMap, HashSet};

use super::command_specs::{self, Spec};
use super::flow::{
    Callable, Source, Span, arguments, binding, callables, calls_of, holder, is_method, path_start, receiver, source, unborrowed, unnamed,
};
use super::shared_process::{Scope, scope_at, use_tree};
use super::unknown_command::{self, Ids, answer_at, drops_refusal, expects_none, gives_none};
use super::{
    File, Hit, Rule, brace_depths, calls_at, closure_body_start, closure_params_end, contains, effect_params, enclosing_open, in_regions, is_ident,
    literals_in, loops, mask, matching, missing_param, name_scopes, norm, parallel, runs_instead, skip_turbofish, skip_ws, split_args, statement_end,
    statement_start, unescape, words,
};

/// The engine's own reader of a params text.
#[path = "../../../crates/engine/src/cmd/params/text.rs"]
mod text;

/// The file of the engine's check of the parameters, with its list of the commands that it does not check.
pub(super) const CHECKS: &str = "crates/engine/src/cmd/params.rs";

/// The keys each command takes, by its id. A command that takes other keys too is left out.
pub(super) type Params = HashMap<String, BTreeSet<String>>;

/// The methods of a session that run a command with new parameters.
const RUNS: &[&str] = &["execute", "preview"];

/// The most `…` entries that lead from one text to the next, as in the engine.
const MAX_DEPTH: usize = 4;

/// The commands that add the effect named by their `effect` (or `id`) with the keys of their `params`.
const EFFECT_COMMANDS: &[&str] = &["effect.apply", "appearance.addEffect"];

/// The most functions, each called by the next, that an id and parameters are followed through.
const MAX_WAY: usize = 4;

/// What the rule needs beyond the file.
#[derive(Default)]
pub struct Known {
    commands: Params,
    /// The commands that refuse every key which their text does not list. Empty when [`CHECKS`] was not read.
    strict: HashSet<String>,
    /// The keys that each command needs, for the `missing-param` rule.
    needed: Params,
    /// The ids of the commands, for the `unknown-command` rule.
    ids: Ids,
    /// The keys of the `params` of each effect.
    effects: Params,
    /// What each file gets from other files, when a function that runs a command is among it.
    brought: HashMap<String, Brought>,
}

/// What a file gets from the files that it includes and from the other crates that it imports.
#[derive(Default)]
struct Brought {
    /// The functions that run a command, each by the name that the file calls it by.
    helpers: Vec<(Home, Helper)>,
    /// The items that an `include!` brings in: the scope of the `include!`, and the name.
    included: Vec<Vec<String>>,
}

/// Where a function of another file is.
#[derive(Clone, PartialEq, Eq)]
enum Home {
    /// One of [`Brought::included`].
    Included(Vec<String>),
    /// Its path from its crate, whose name comes first.
    Crate(Vec<String>),
}

/// A function that runs a command, or adds an effect, with one of its parameters, and that panics when
/// it is refused, drops the refusal, or gives it to its caller.
#[derive(Clone, PartialEq, Eq)]
struct Helper {
    name: String,
    of: Of,
    /// The parameter that holds the id of the command that adds the effect, as in [`Run::command`].
    command: Option<usize>,
    id: Given<String>,
    /// The parameter that holds the keys. `None` when only the id counts: the function writes the keys,
    /// also gives them to another command, or gives the refusal to its caller. When it drops the refusal,
    /// another command counts only when the function runs it instead of this one.
    keys: Option<usize>,
    /// What it does with the refusal.
    fails: Fails,
    /// Whether it gives its caller `None` in place of the refusal.
    none: bool,
    /// The parameters that hold the command of another run of the function, which adds another effect
    /// with the same keys. The function counts only for a command that adds none.
    rivals: Vec<usize>,
    /// Whether the command gets the object that the function is given.
    whole: bool,
}

/// What another file can call or import of a file.
struct Shared {
    /// The functions that run a command, each with the modules of the file around it.
    helpers: Vec<(Vec<String>, Helper)>,
    /// Its functions, and its imports outside any module: the modules around each, and its name.
    names: BTreeSet<Vec<String>>,
}

/// What takes the keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Of {
    Command,
    /// A command that the app runs. The rule reads only its id.
    App,
    Effect,
}

/// The id or the keys of a run.
#[derive(Clone, PartialEq, Eq)]
enum Given<T> {
    Written(T),
    /// The parameter of the function around the run that holds them.
    Param(usize),
}

/// A value, with the index of the function whose parameter holds it.
type Held<T> = (Option<usize>, Given<T>);

/// The keys of parameters, with where each is.
type Keys = Vec<(usize, String)>;

/// An object written in the code.
pub(super) struct Object {
    pub(super) fields: Vec<Field>,
    /// Where the last key that is not a string literal is.
    pub(super) unread: Option<usize>,
}

/// A key of an [`Object`], where it is, and the code of its value.
pub(super) struct Field {
    at: usize,
    pub(super) name: String,
    value: Span,
}

/// What an error of a call does.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fails {
    /// It ends the test.
    Test,
    /// The function around the call gives it to its caller.
    Caller,
    /// The code drops it.
    Dropped,
    Neither,
}

/// A call that runs a command.
#[derive(Clone)]
struct Call {
    at: usize,
    /// Whether what it calls panics when the command is refused, or drops the refusal.
    panics: bool,
    /// Whether the refusal is dropped.
    drops: bool,
    /// Whether what it calls gives `None` in place of the refusal.
    none: bool,
    /// Whether the code shows every key that the command gets.
    whole: bool,
    way: Vec<Step>,
}

/// What a run gives its keys to.
struct Taker {
    of: Of,
    /// The function and its parameter that hold the id of the command, as in [`Run::command`].
    command: Option<(usize, usize)>,
    id: Held<String>,
}

/// A run of a command in a function that is given the id or the keys, by the function's index.
struct Run {
    call: Call,
    callee: usize,
    of: Of,
    /// For an effect, the parameter that holds the id of the command. The run adds the effect only when
    /// that is one of [`EFFECT_COMMANDS`]. `None` when it is known to be one.
    command: Option<usize>,
    id: Given<String>,
    keys: Given<Keys>,
    fails: Fails,
}

impl Run {
    /// Whether the function makes only one of the two runs.
    fn runs_instead_of(&self, other: &Self, file: &File, all: &[Callable]) -> bool {
        runs_instead(file, all, all[self.callee].body.0, self.call.at, other.call.at, true)
    }
}

/// A call of the function around a [`Run`], by the index of the run.
#[derive(Clone)]
struct Step {
    run: usize,
    at: usize,
    args: Vec<Span>,
}

/// A run whose id and keys are written in the file, and the calls that take its error to a test.
struct Ready {
    call: Call,
    of: Of,
    id: String,
    keys: Keys,
    followed: Vec<usize>,
    /// The calls that take its error to where the code drops it.
    dropping: Vec<usize>,
}

/// The calls of each function, by its index: where each is, and its arguments.
type Calls = HashMap<usize, Vec<(usize, Vec<Span>)>>;

/// The params text of each command of `specs`, by its id.
fn texts_of(specs: &[Spec]) -> HashMap<&str, &str> {
    let mut texts = HashMap::new();
    for spec in specs {
        texts.entry(spec.id.as_str()).or_insert(spec.text.as_str());
    }
    texts
}

/// The keys of the commands of `specs`.
pub(super) fn keys_of(specs: &[Spec]) -> Params {
    let texts = texts_of(specs);
    texts.iter().filter_map(|(id, text)| Some(((*id).to_owned(), accepted(&texts, &HashSet::new(), text, 0)?))).collect()
}

/// The commands of `specs` that refuse every key which their text does not list: not the ones that the
/// engine leaves unchecked, nor one whose text refers to such a command. None when `declaring` does not
/// have the engine's list of these.
fn strict(specs: &[Spec], declaring: &[(String, String)]) -> HashSet<String> {
    let Some(unchecked) = unchecked(declaring) else { return HashSet::new() };
    let texts = texts_of(specs);
    let refuses = |id: &str, text: &str| !unchecked.contains(id) && accepted(&texts, &unchecked, text, 0).is_some();
    texts.iter().filter(|(id, text)| refuses(id, text)).map(|(id, _)| (*id).to_owned()).collect()
}

/// The ids in the `UNCHECKED` of [`CHECKS`].
fn unchecked(declaring: &[(String, String)]) -> Option<HashSet<String>> {
    let (_, src) = declaring.iter().find(|(path, _)| path == CHECKS)?;
    let m = mask(src);
    let at = words(&m, b"UNCHECKED", 0, m.len()).into_iter().find(|&at| m[..at].trim_ascii_end().ends_with(b"const"))?;
    let list = at + m[at..].iter().position(|&c| c == b'=')?;
    let open = list + m[list..].iter().position(|&c| c == b'[')?;
    let ids = literals_in(src.as_bytes(), &m, open, matching(&m, open)?);
    Some(ids.iter().map(|id| String::from_utf8_lossy(id).into_owned()).collect())
}

/// Whether `code` can run a command with parameters of its own.
pub(super) fn runs_commands(code: &[u8]) -> bool {
    RUNS.iter().any(|name| contains(code, name.as_bytes()))
}

impl Known {
    /// What the rule needs for the files `users`. `declaring` holds the files that declare the commands
    /// and the effects, and `read` gives any other file of the tree.
    pub(super) fn of(declaring: &[(String, String)], users: &[(String, String)], read: &dyn Fn(&str) -> Option<String>) -> Known {
        let named = parallel::map(users, |(path, src)| named_files(path, src));
        let paths: BTreeSet<&str> = named.iter().flatten().map(|named| named.path.as_str()).collect();
        let files: Vec<(String, String)> = paths.into_iter().filter_map(|path| Some((path.to_owned(), read(path)?))).collect();
        let shared: HashMap<&str, Shared> =
            files.iter().map(|(path, _)| path.as_str()).zip(parallel::map(&files, |(path, src)| shared(path, src))).collect();
        let brought = users.iter().zip(&named).map(|((path, _), named)| (path.clone(), Brought::of(named, &shared)));
        let brought = brought.filter(|(_, brought)| !brought.helpers.is_empty()).collect();
        let (codes, specs) = command_specs::specs(declaring);
        let needed = missing_param::needed(declaring, &codes, &specs);
        let (commands, strict) = (keys_of(&specs), strict(&specs, declaring));
        Known { commands, strict, needed, ids: Ids::of(declaring), effects: effect_params::listed(declaring), brought }
    }

    /// Whether the ids of the app's commands were read.
    pub(super) fn has_app_ids(&self) -> bool {
        self.ids.has_app()
    }

    /// Whether the engine's list of the commands that it does not check was read.
    pub(super) fn has_checks(&self) -> bool {
        !self.strict.is_empty()
    }

    /// How many effects have keys that the rule checks.
    pub(super) fn effects(&self) -> usize {
        self.effects.len()
    }

    /// Whether the file can run a command.
    pub(super) fn concerns(&self, path: &str, src: &str) -> bool {
        self.brought.contains_key(path) || runs_commands(src.as_bytes()) || unknown_command::concerns(path, src.as_bytes())
    }

    fn keys(&self, of: Of, id: &str) -> Option<&BTreeSet<String>> {
        match of {
            Of::Command => self.commands.get(id),
            Of::App => None,
            Of::Effect => self.effects.get(id),
        }
    }

    /// Whether the engine refuses a key that [`Self::keys`] does not hold.
    fn refuses(&self, of: Of, id: &str) -> bool {
        match of {
            Of::Command => self.strict.contains(id),
            Of::App => false,
            Of::Effect => true,
        }
    }
}

impl Brought {
    /// What the files `named` bring in, from what each of them holds.
    fn of(named: &[NamedFile], shared: &HashMap<&str, Shared>) -> Brought {
        let mut brought = Brought::default();
        for named in named {
            let Some(shared) = shared.get(named.path.as_str()) else { continue };
            let found: Vec<(Home, Helper)> = match &named.item {
                Item::Every(scope) => {
                    brought.included.extend(shared.names.iter().map(|path| [&scope[..], path].concat()));
                    let place = |(modules, helper): &(Vec<String>, Helper)| [&scope[..], modules, std::slice::from_ref(&helper.name)].concat();
                    shared.helpers.iter().map(|helper| (Home::Included(place(helper)), helper.1.clone())).collect()
                }
                Item::One(name, path) => {
                    let own = shared.helpers.iter().filter(|(modules, helper)| modules.is_empty() && path.last() == Some(&helper.name));
                    own.map(|(_, helper)| (Home::Crate(path.clone()), Helper { name: name.clone(), ..helper.clone() })).collect()
                }
            };
            for helper in found {
                if !brought.helpers.contains(&helper) {
                    brought.helpers.push(helper);
                }
            }
        }
        // Two files that give one scope a function of the same name are not told apart.
        let Brought { helpers, included } = &mut brought;
        helpers.retain(|(home, _)| !matches!(home, Home::Included(place) if included.iter().filter(|other| *other == place).count() > 1));
        brought
    }
}

/// A file whose functions another one can call by their name.
struct NamedFile {
    path: String,
    item: Item,
}

/// What a file can call of a [`NamedFile`].
enum Item {
    /// All of it, in the scope of the `include!`.
    Every(Vec<String>),
    /// The item of a `use`: the name it has in the file, and its path.
    One(String, Vec<String>),
}

/// The files that `src` includes, and those of the workspace's other crates that it imports an item of.
fn named_files(path: &str, src: &str) -> Vec<NamedFile> {
    if !src.contains("include!") && !src.contains("vectorcraft_") {
        return vec![];
    }
    let m = mask(src);
    let mut found = vec![];
    let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
    for at in words(&m, b"include", 0, m.len()) {
        let open = skip_ws(&m, skip_ws(&m, at + "include".len()) + 1);
        if m.get(skip_ws(&m, at + "include".len())) != Some(&b'!') || m.get(open) != Some(&b'(') {
            continue;
        }
        let Some(name) = matching(&m, open).and_then(|close| literal(src.as_bytes(), &m, (open + 1, close))) else { continue };
        let mut parts: Vec<&str> = folder.split('/').collect();
        for part in name.split('/') {
            match part {
                ".." => _ = parts.pop(),
                "." => {}
                part => parts.push(part),
            }
        }
        found.push(NamedFile { path: parts.join("/"), item: Item::Every(scope_at(&m, at)) });
    }
    for at in words(&m, b"use", 0, m.len()) {
        let mut items = vec![];
        use_tree(&m, (at + "use".len(), statement_end(&m, at)), &[], &mut items);
        for (name, item) in items {
            let [first, modules @ .., _] = &item[..] else { continue };
            let Some(library) = first.strip_prefix("vectorcraft_").filter(|_| name != "*" && !modules.is_empty()) else { continue };
            let path = format!("crates/{}/src/{}.rs", library.replace('_', "-"), modules.join("/"));
            found.push(NamedFile { path, item: Item::One(name, item) });
        }
    }
    found
}

/// What the files that include the file or import from it can use of it.
fn shared(path: &str, src: &str) -> Shared {
    let file = File::new(path, src);
    let m = &file.m;
    let all = callables(m);
    let runs = Walk::of(&file, &all, &Brought::default()).runs;
    let depths = brace_depths(m);
    // The modules around a function, and `None` for one in a block, which other files cannot name.
    let modules = |at: usize| {
        let scope = if depths[at] == 0 { vec![] } else { scope_at(m, at) };
        scope.iter().all(|part| !part.starts_with('{')).then_some(scope)
    };
    let alone = |callee: usize| all.iter().filter(|c| c.scope.is_none() && c.name == all[callee].name).count() == 1;
    let mut helpers = vec![];
    let ends = |run: &Run| run.fails != Fails::Neither;
    for run in runs.iter().filter(|run| ends(run) && all[run.callee].scope.is_none() && !is_method(&all[run.callee])) {
        let fails = run.fails;
        let (keys, rivals) = match run.keys {
            Given::Param(keys) if fails != Fails::Caller => {
                let others = runs.iter().filter(|other| other.callee == run.callee && other.keys == run.keys && other.of != Of::App);
                let others = others.filter(|other| (other.of, other.command, &other.id) != (run.of, run.command, &run.id));
                let others = others.filter(|other| fails != Fails::Dropped || run.runs_instead_of(other, &file, &all));
                // `None` when another run always takes the keys too: only the id counts then.
                let rivals = others.map(|other| other.command).collect::<Option<Vec<usize>>>();
                (rivals.is_some().then_some(keys), rivals.unwrap_or_default())
            }
            _ => (None, vec![]),
        };
        let whole = run.call.whole && passes(m, &all, &runs, run) && run.call.way.iter().all(|step| passes(m, &all, &runs, &runs[step.run]));
        let helper = Helper {
            name: all[run.callee].name.clone(),
            of: run.of,
            command: run.command,
            id: run.id.clone(),
            keys,
            fails,
            none: run.call.none,
            rivals,
            whole,
        };
        let Some(modules) = modules(all[run.callee].span.0).filter(|_| alone(run.callee)) else { continue };
        if !helpers.contains(&(modules.clone(), helper.clone())) {
            helpers.push((modules, helper));
        }
    }
    let functions = all.iter().filter(|c| c.scope.is_none());
    let mut names: BTreeSet<Vec<String>> = functions.filter_map(|c| Some([modules(c.span.0)?, vec![c.name.clone()]].concat())).collect();
    for at in words(m, b"use", 0, m.len()).into_iter().filter(|&at| depths[at] == 0) {
        let mut items = vec![];
        use_tree(m, (at + "use".len(), statement_end(m, at)), &[], &mut items);
        names.extend(items.into_iter().map(|(name, _)| vec![name]));
    }
    Shared { helpers, names }
}

/// Whether the function always runs the command with these keys. It passes any keys it receives
/// unchanged and to only one command.
fn passes(m: &[u8], all: &[Callable], runs: &[Run], run: &Run) -> bool {
    let c = &all[run.callee];
    if !missing_param::always_runs(m, c, run.call.at, false) {
        return false;
    }
    let Given::Param(index) = run.keys else { return true };
    let is_changed = c.params.get(index).is_none_or(|name| {
        words(m, name.as_bytes(), c.span.0, c.body.1).into_iter().any(|at| {
            // `mut p: Value`, `p: &mut Value` and `&mut p`.
            let ty = skip_ws(m, skip_ws(m, at + name.len()) + 1);
            m[..at].trim_ascii_end().ends_with(b"mut") || m[ty..].starts_with(b"&mut")
        })
    });
    !is_changed && runs.iter().filter(|other| other.callee == run.callee && other.keys == run.keys).count() == 1
}

/// Whether the command adds the effect that its parameters name.
fn adds_effect(id: &str) -> bool {
    EFFECT_COMMANDS.contains(&id)
}

/// The runs of a file, from the calls that take the id and the parameters to the ones that write them.
struct Walk<'a> {
    file: &'a File<'a>,
    all: &'a [Callable],
    calls: Calls,
    runs: Vec<Run>,
    ready: Vec<Ready>,
    /// What takes each written key: the call that it is given to, and what that call gives it to. The
    /// id is `None` when the call does not show it.
    taken: HashMap<usize, Vec<(usize, Of, Option<String>)>>,
}

impl<'a> Walk<'a> {
    fn of(file: &'a File<'a>, all: &'a [Callable], brought: &Brought) -> Walk<'a> {
        let m = &file.m;
        let mut walk = Walk { file, all, calls: Calls::new(), runs: vec![], ready: vec![], taken: HashMap::new() };
        let mut scopes = HashMap::new();
        for (at, name, method) in calls_at(m, 0, m.len()) {
            let of = match name.as_str() {
                name if RUNS.contains(&name) => Of::Command,
                _ => Of::App,
            };
            let direct = method && (of == Of::Command || name == "run" && unknown_command::in_app(file.path));
            let named = !method && brought.helpers.iter().any(|(_, helper)| helper.name == name);
            if !direct && !named || !in_regions(&file.regions, at) {
                continue;
            }
            let args = arguments(m, at);
            if direct {
                let [id, given] = args[..] else { continue };
                let Some(id) = walk.id(id) else {
                    if let Some(object) = walk.object(given) {
                        walk.take(&object, at, of, None);
                    }
                    continue;
                };
                walk.give(Call { at, panics: false, drops: false, none: false, whole: true, way: vec![] }, Taker { of, command: None, id }, given);
                continue;
            }
            for helper in walk.called(brought, &mut scopes, &name, at) {
                let other = |index: &usize| args.get(*index).and_then(|&arg| walk.text(arg)).is_none_or(|id| adds_effect(&id));
                let keys = helper.keys.filter(|_| !helper.rivals.iter().any(other));
                let Some(taker) = walk.taker(helper.of, helper.command, &helper.id, &args) else { continue };
                let whole = helper.whole && keys.is_some();
                let call =
                    Call { at, panics: helper.fails != Fails::Caller, drops: helper.fails == Fails::Dropped, none: helper.none, whole, way: vec![] };
                match keys {
                    None => walk.add(call, taker, (None, Given::Written(vec![]))),
                    Some(keys) => {
                        let Some(&given) = args.get(keys) else { continue };
                        walk.give(call, taker, given);
                    }
                }
            }
        }
        let mut next = 0;
        while next < walk.runs.len() {
            walk.follow(next);
            next += 1;
        }
        walk
    }

    /// The functions of other files that the call of `name` at `at` runs. The modules and the imports of
    /// the file lead from the call to one: another function of the name can be in scope there.
    fn called<'b>(&self, brought: &'b Brought, scopes: &mut HashMap<String, Scope>, name: &str, at: usize) -> Vec<&'b Helper> {
        let (file, m) = (self.file, &self.file.m);
        if path_start(m, at) != at || binding(m, self.all, name, at).is_some() {
            return vec![];
        }
        let new = || Scope::of_functions(file, name).including(name, &brought.included);
        let scope = scopes.entry(name.to_owned()).or_insert_with(new);
        let Some(led) = scope.leads_to(file, name, at) else { return vec![] };
        if self.all.iter().any(|c| c.scope.is_none() && c.name == name && scope.declared(file, name, c.span.0) == led) {
            return vec![];
        }
        let home = |home: &Home| match home {
            Home::Included(place) => scope.crate_path(place) == led,
            Home::Crate(path) => *path == led,
        };
        brought.helpers.iter().filter(|(place, helper)| helper.name == name && home(place)).map(|(_, helper)| helper).collect()
    }

    /// What a run gives its keys to when its function gets `args`. `None` when the code does not show it,
    /// or when the run is for an effect and the command adds none.
    fn taker(&self, of: Of, command: Option<usize>, id: &Given<String>, args: &[Span]) -> Option<Taker> {
        let held = |index: usize| args.get(index).and_then(|&arg| self.id(arg));
        let command = match command.map(held) {
            None => None,
            Some(Some((_, Given::Written(id)))) if adds_effect(&id) => None,
            Some(Some((Some(own), Given::Param(index)))) => Some((own, index)),
            Some(_) => return None,
        };
        let id = match id {
            Given::Written(id) => (None, Given::Written(id.clone())),
            Given::Param(index) => held(*index)?,
        };
        Some(Taker { of, command, id })
    }

    /// Adds the runs that the call makes with the parameters `given`: the command itself, and the effect
    /// that it adds.
    fn give(&mut self, mut call: Call, taker: Taker, given: Span) {
        // The command of the effect, when this one can add one: known, or the parameter that holds it.
        let command = match &taker.id {
            _ if taker.of != Of::Command => None,
            (_, Given::Written(id)) => adds_effect(id).then_some(None),
            (own, Given::Param(index)) => own.map(|own| Some((own, *index))),
        };
        if let Some(command) = command
            && let Some(object) = self.object(given)
        {
            let last = |name: &str| object.fields.iter().rfind(|field| field.name == name);
            // `json!` keeps the last value of a key, and a key that is not a literal can be any of these.
            let value = |name: &str| last(name).filter(|field| object.unread.is_none_or(|unread| unread < field.at)).map(|field| field.value);
            // The command reads `id` when `effect` is not a text.
            let effect = last("effect").is_some_and(|field| !is_no_text(&self.file.m, field.value));
            let effect = if effect || object.unread.is_some() { "effect" } else { "id" };
            if let (Some(effect), Some(params)) = (value(effect), value("params"))
                && let Some(id) = self.id(effect)
            {
                self.give(call.clone(), Taker { of: Of::Effect, command, id }, params);
            }
        }
        let keys = match self.object(given) {
            Some(object) => {
                let id = if let Given::Written(id) = &taker.id.1 { Some(id.as_str()) } else { None };
                self.take(&object, call.at, taker.of, id);
                call.whole &= object.unread.is_none();
                (None, Given::Written(object.fields.into_iter().map(|field| (field.at, field.name)).collect()))
            }
            None => match parameter(&self.file.m, self.all, given) {
                Some((own, index)) => (Some(own), Given::Param(index)),
                // The id of the run is read without its keys.
                None => {
                    call.whole = false;
                    (None, Given::Written(vec![]))
                }
            },
        };
        self.add(call, taker, keys);
    }

    /// Records that the call at `at` gives the keys of `object` to the command or the effect `id`.
    fn take(&mut self, object: &Object, at: usize, of: Of, id: Option<&str>) {
        if of == Of::App {
            return;
        }
        for field in &object.fields {
            self.taken.entry(field.at).or_default().push((at, of, id.map(str::to_owned)));
        }
    }

    fn add(&mut self, mut call: Call, taker: Taker, (of_keys, keys): Held<Keys>) {
        let (m, at) = (&self.file.m, call.at);
        let Taker { of, command, id: (of_id, id) } = taker;
        let owners = [of_keys, of_id, command.map(|(own, _)| own)];
        let Some(callee) = owners.into_iter().flatten().next() else {
            let (Given::Written(id), Given::Written(keys)) = (id, keys) else { return };
            let (mut followed, mut dropping) = (Some(vec![]), None);
            if !call.panics {
                followed = must_succeed(self.file, self.all, &mut self.calls, at);
                dropping = dropped(self.file, self.all, &mut self.calls, at);
                call.drops = followed.is_none();
            }
            if followed.is_some() || dropping.is_some() {
                let (followed, dropping) = (followed.unwrap_or_default(), dropping.unwrap_or_default());
                self.ready.push(Ready { call, of, id, keys, followed, dropping });
            }
            return;
        };
        if owners.into_iter().flatten().any(|own| own != callee) {
            return;
        }
        let fails = match holder(self.all, at).filter(|&own| own == callee) {
            _ if call.drops => Fails::Dropped,
            _ if call.panics || unwraps(m, at) => Fails::Test,
            _ if drops_refusal(self.file, self.all, at) => Fails::Dropped,
            Some(own) if gives_error(m, self.all, own, at) => Fails::Caller,
            _ => Fails::Neither,
        };
        call.none = giving(m, self.all, at) == Some(callee) && (call.none || gives_none(m, at));
        self.runs.push(Run { call, callee, of, command: command.map(|(_, index)| index), id, keys, fails });
    }

    /// Adds what the callers of the function around a run give it.
    fn follow(&mut self, index: usize) {
        let run = &self.runs[index];
        if run.fails == Fails::Neither || run.call.way.len() >= MAX_WAY {
            return;
        }
        let (of, command, id, keys) = (run.of, run.command, run.id.clone(), run.keys.clone());
        let drops = run.fails == Fails::Dropped;
        let none = run.call.none;
        let (panics, whole, way) = (drops || run.fails == Fails::Test, run.call.whole, run.call.way.clone());
        let (file, all, callee) = (self.file, self.all, run.callee);
        let callers = self.calls.entry(callee).or_insert_with(|| calls_of(file, all, callee)).clone();
        for (at, args) in callers {
            let Some(taker) = self.taker(of, command, &id, &args) else { continue };
            let given = match &keys {
                Given::Param(index) => args.get(*index).copied(),
                Given::Written(_) => None,
            };
            let call = Call { at, panics, drops, none, whole, way: way.iter().cloned().chain([Step { run: index, at, args }]).collect() };
            match (&keys, given) {
                (Given::Written(keys), _) => self.add(call, taker, (None, Given::Written(keys.clone()))),
                (Given::Param(_), Some(given)) => self.give(call, taker, given),
                _ => {}
            }
        }
    }

    /// The id that `arg` holds, or the parameter that it is.
    fn id(&self, arg: Span) -> Option<Held<String>> {
        let m = &self.file.m;
        let written = self.text(arg).map(|id| (None, Given::Written(id)));
        written.or_else(|| parameter(m, self.all, arg).map(|(own, index)| (Some(own), Given::Param(index))))
    }

    /// The text of a literal, or of a local that holds one.
    fn text(&self, arg: Span) -> Option<String> {
        let (src, m) = (self.file.src, &self.file.m);
        literal(src, m, arg).or_else(|| literal(src, m, local(m, self.all, arg)?))
    }

    /// The object of a `json!`, or of a local that holds one.
    fn object(&self, arg: Span) -> Option<Object> {
        let (src, m) = (self.file.src, &self.file.m);
        // In a `json!`, a value is written without another one.
        let inside = m[..skip_ws(m, arg.0)].trim_ascii_end().ends_with(b":");
        object(src, m, arg, inside).or_else(|| object(src, m, local(m, self.all, arg)?, false))
    }

    /// The text that the first call of `way` gives the parameter `index`, also when the function around
    /// that call only passes on what the next call gives it.
    fn written(&self, way: &[Step], index: usize) -> Option<String> {
        let (step, outer) = way.split_first()?;
        let arg = *step.args.get(index)?;
        self.text(arg).or_else(|| {
            let (own, index) = parameter(&self.file.m, self.all, arg)?;
            self.written(outer, index).filter(|_| self.runs[outer[0].run].callee == own)
        })
    }

    /// Where the first of the calls at `calls` that is given the text `id` has it.
    fn place_of(&self, id: &str, mut calls: impl Iterator<Item = usize>) -> Option<usize> {
        let m = &self.file.m;
        calls.find_map(|at| {
            let arg = arguments(m, at).into_iter().find(|&arg| self.text(arg).is_some_and(|text| text == id))?;
            Some(skip_ws(m, arg.0))
        })
    }

    /// The values of the locals that give the calls at `calls` a command, an effect or parameters.
    fn locals(&self, calls: impl Iterator<Item = usize>) -> Vec<Span> {
        let m = &self.file.m;
        let mut args: Vec<Span> = calls.flat_map(|at| arguments(m, at)).collect();
        let mut found = vec![];
        let mut next = 0;
        while let Some(&arg) = args.get(next) {
            next += 1;
            found.extend(local(m, self.all, arg));
            for field in self.object(arg).into_iter().flat_map(|object| object.fields) {
                if ["effect", "id", "params"].contains(&field.name.as_str()) && !args.contains(&field.value) {
                    args.push(field.value);
                }
            }
        }
        found
    }

    /// The keys of a run that no other run of the functions on its way takes, and no other call that
    /// gets the same local. A function can give the parameters to the command that takes them:
    /// `match kind { … }`. For a run whose refusal is dropped, only a run or a call that the function makes instead
    /// of it counts.
    fn untaken(&self, known: &Known, ready: &Ready) -> Keys {
        let mut keys = ready.keys.clone();
        for (place, step) in ready.call.way.iter().enumerate() {
            let run = &self.runs[step.run];
            let same = |other: &Run| matches!((&other.keys, &run.keys), (Given::Param(a), Given::Param(b)) if a == b);
            let others = self.runs.iter().enumerate().filter(|&(i, other)| i != step.run && other.callee == run.callee && same(other));
            let others = others.filter(|(_, other)| !ready.call.drops || run.runs_instead_of(other, self.file, self.all));
            for (_, other) in others.filter(|(_, other)| other.of != Of::App) {
                let command = other.command.and_then(|index| self.written(&ready.call.way[place..], index));
                if command.is_some_and(|id| !adds_effect(&id)) {
                    continue;
                }
                let id = match &other.id {
                    Given::Written(id) => Some(id.clone()),
                    Given::Param(index) => step.args.get(*index).and_then(|&arg| self.text(arg)),
                };
                let listed = id.and_then(|id| known.keys(other.of, &id));
                keys.retain(|(_, key)| listed.is_some_and(|listed| !listed.contains(key)));
            }
        }
        // The call that the keys are written for.
        let first = ready.call.way.iter().map(|step| &self.runs[step.run]).find(|run| matches!(run.keys, Given::Written(_)));
        let given = first.map_or(ready.call.at, |run| run.call.at);
        // Whether the function around both calls makes only one of them.
        let is_instead = |other: usize| {
            let holds = |own: &&Callable| [given, other].iter().all(|at| (own.body.0..=own.body.1).contains(at));
            let around = self.all.iter().filter(holds).max_by_key(|own| own.body.0);
            around.is_some_and(|own| runs_instead(self.file, self.all, own.body.0, given, other, true))
        };
        keys.retain(|(at, key)| {
            let others = self.taken.get(at).into_iter().flatten().filter(|(other, ..)| *other != given);
            let mut others = others.filter(|(other, ..)| !ready.call.drops || is_instead(*other));
            others.all(|(_, of, id)| id.as_ref().and_then(|id| known.keys(*of, id)).is_some_and(|listed| !listed.contains(key)))
        });
        keys
    }

    /// The keys that the command of `ready` needs and does not get, as text. `None` when it has them all, or
    /// when the code does not show every key that it gets.
    fn missing(&self, known: &Known, ready: &Ready) -> Option<String> {
        let passes = |step: &Step| passes(&self.file.m, self.all, &self.runs, &self.runs[step.run]);
        if ready.of != Of::Command || !ready.call.whole || !ready.call.way.iter().all(passes) {
            return None;
        }
        let needed = known.needed.get(&ready.id)?.iter().filter(|needed| !ready.keys.iter().any(|(_, key)| key == *needed));
        let missing: Vec<String> = needed.map(|key| format!("`{key}`")).collect();
        (!missing.is_empty()).then(|| missing.join(" and "))
    }

    /// What is wrong with the keys of `ready`, each with where it is: the ones that its command or its effect
    /// does not list, and the ones that the command needs. A run whose refusal is dropped has only the keys
    /// that the engine refuses.
    fn faults(&self, known: &Known, ready: &Ready) -> Vec<(usize, Rule, String)> {
        let (id, drops) = (&ready.id, ready.call.drops);
        let dropped = if drops { ", and the refusal is dropped" } else { "" };
        let note = |key: &str| match ready.of {
            Of::Effect => format!("the effect `{id}` does not take `{key}`{dropped}"),
            _ => format!("the params text of `{id}` does not list `{key}`{dropped}"),
        };
        let listed = known.keys(ready.of, id).filter(|_| !drops || known.refuses(ready.of, id));
        let given = listed.map_or(vec![], |_| self.untaken(known, ready));
        let unlisted = given.into_iter().filter(|(_, key)| listed.is_some_and(|listed| !listed.contains(key)));
        let missing = if drops { None } else { self.missing(known, ready) };
        let missing = missing.map(|keys| (ready.call.at, Rule::MissingParam, format!("`{id}` fails without {keys}")));
        unlisted.map(|(at, key)| (at, Rule::UnlistedParam, note(&key))).chain(missing).collect()
    }
}

pub(super) fn hits(file: &File, known: &Known) -> Vec<Hit> {
    let nothing = Brought::default();
    let brought = known.brought.get(file.path).unwrap_or(&nothing);
    let runs = runs_commands(&file.m) || unknown_command::concerns(file.path, &file.m);
    if known.commands.is_empty() || !runs && brought.helpers.is_empty() {
        return vec![];
    }
    let all = callables(&file.m);
    let walk = Walk::of(file, &all, brought);
    // One key, or one id, can reach several runs: a change of any of them counts.
    let mut hits: Vec<((usize, Option<String>), Hit)> = vec![];
    for ready in &walk.ready {
        let (id, at) = (&ready.id, ready.call.at);
        let way = ready.call.way.iter().flat_map(|step| [step.at, walk.runs[step.run].call.at]).chain([at]);
        let unknown = match ready.of {
            Of::Command => known.ids.lacks(id),
            Of::App => known.ids.app_lacks(id),
            Of::Effect => false,
        };
        let faults = if unknown {
            vec![(walk.place_of(id, way.clone()).unwrap_or(at), Rule::UnknownCommand, unknown_command::note(id, ready.call.drops))]
        } else {
            walk.faults(known, ready)
        };
        if faults.is_empty() {
            continue;
        }
        let lost = if ready.call.drops { losing(file, &all, ready) } else { Some(vec![]) };
        let Some(lost) = lost else { continue };
        let locals = walk.locals(way.clone()).into_iter().flat_map(|(from, to)| file.lines.of(skip_ws(&file.m, from))..=file.lines.of(to));
        let dropped = unknown || ready.call.drops;
        let dropping = ready.dropping.iter().filter(|_| dropped);
        let calls: Vec<usize> = way.chain(ready.followed.iter().chain(dropping).chain(&lost).copied()).collect();
        // A drop is the statement of the answer, from its `let _ =` to the code after it.
        let drops = calls.iter().filter(|&&at| dropped && drops_refusal(file, &all, at)).map(|&at| answer_at(&file.m, at));
        let drops = drops.flat_map(|at| file.lines.of(unknown_command::statement(&file.m, at))..=*lines_of(file, at).end());
        let gates: Vec<usize> = calls.iter().flat_map(|&at| lines_of(file, at)).chain(drops).chain(locals).collect();
        for (place, rule, note) in faults {
            // One call of a helper can stand for two ids.
            let of = (rule != Rule::UnlistedParam).then(|| id.clone());
            let what = (place, of);
            if let Some((_, seen)) = hits.iter_mut().find(|(seen, _)| *seen == what) {
                seen.gates.extend(&gates);
                continue;
            }
            let mut hit = file.hit(place, rule, file.test_at(at), note);
            hit.gates.extend(&gates);
            hits.push((what, hit));
        }
    }
    hits.into_iter().map(|(_, hit)| hit).collect()
}

/// The calls that lose the refusal of a run whose error the code drops: where the code drops it, or the calls of a
/// function that gives its caller `None` in its place. `None` when the tests expect the refusal: an assertion
/// needs the `None` of each of these calls ([`expects_none`]).
fn losing(file: &File, all: &[Callable], ready: &Ready) -> Option<Vec<usize>> {
    let m = &file.m;
    let mut calls: Vec<usize> = ready.dropping.iter().copied().filter(|&at| drops_refusal(file, all, at)).collect();
    // A call of a function that drops the error itself.
    if calls.is_empty() {
        if !ready.call.none {
            return Some(vec![ready.call.at]);
        }
        calls.push(ready.call.at);
    }
    let (mut lost, mut expected, mut followed) = (vec![], false, HashSet::new());
    while let Some(at) = calls.pop() {
        if expects_none(file, all, at) {
            expected = true;
            continue;
        }
        match giving(m, all, at) {
            Some(own) if followed.insert(own) => calls.extend(calls_of(file, all, own).iter().map(|&(at, _)| at)),
            Some(_) => {}
            None => lost.push(at),
        }
    }
    (!expected || !lost.is_empty()).then_some(lost)
}

/// The function that gives its caller the error of the call at `at`, or `None` in its place. What calls a closure without
/// a name is not known.
fn giving(m: &[u8], all: &[Callable], at: usize) -> Option<usize> {
    holder(all, at).filter(|&own| unnamed(m, all, at).is_none() && (gives_none(m, at) || gives_error(m, all, own, at)))
}

/// The lines of the call at `at`, up to the `.` or the `?` after it.
fn lines_of(file: &File, at: usize) -> std::ops::RangeInclusive<usize> {
    let end = after(&file.m, at).filter(|&next| matches!(file.m.get(next), Some(b'.' | b'?')));
    let end = end.or_else(|| arguments(&file.m, at).last().map(|&(_, to)| to)).unwrap_or(at);
    file.lines.of(at)..=file.lines.of(end)
}

/// Where the code after the call whose name starts at `at` starts.
pub(super) fn after(m: &[u8], at: usize) -> Option<usize> {
    let name = m[at..].iter().take_while(|&&c| is_ident(c)).count();
    let open = skip_turbofish(m, skip_ws(m, at + name));
    Some(skip_ws(m, matching(m, open)? + 1))
}

/// Whether a `?` comes after the call at `at`.
fn asks(m: &[u8], at: usize) -> bool {
    after(m, at).is_some_and(|next| m.get(next) == Some(&b'?'))
}

/// Every call that takes an error of the call at `at` to where it fails a test, `at` among them: a call
/// that panics, or one whose function gives the error to a caller that does. `None` when no test needs
/// the call to succeed.
fn must_succeed(file: &File, all: &[Callable], calls: &mut Calls, at: usize) -> Option<Vec<usize>> {
    ends_of(file, all, calls, at, false)
}

/// Every call that takes an error of the call at `at` to where the code drops it, `at` among them. `None`
/// when no code drops it.
fn dropped(file: &File, all: &[Callable], calls: &mut Calls, at: usize) -> Option<Vec<usize>> {
    ends_of(file, all, calls, at, true)
}

/// The calls of [`must_succeed`], or with `drops` the ones of [`dropped`].
fn ends_of(file: &File, all: &[Callable], calls: &mut Calls, at: usize, drops: bool) -> Option<Vec<usize>> {
    let m = &file.m;
    let ends = |at: usize| if drops { drops_refusal(file, all, at) } else { unwraps(m, at) };
    // The calls that the error can go through, each once, and the pairs of a call and a caller of the
    // function around it. Two paths can meet in one caller, and functions can call each other.
    let (mut reached, mut steps) = (vec![at], vec![]);
    let mut fails = vec![];
    let mut next = 0;
    while let Some(&at) = reached.get(next) {
        next += 1;
        if ends(at) {
            fails.push(at);
            continue;
        }
        if drops_refusal(file, all, at) {
            continue;
        }
        let Some(own) = holder(all, at).filter(|&own| gives_error(m, all, own, at)) else { continue };
        let callers = calls.entry(own).or_insert_with(|| calls_of(file, all, own)).iter().map(|&(at, _)| at);
        // A call of the function in itself gives the error to the same callers.
        let callers: Vec<usize> = callers.filter(|&at| holder(all, at) != Some(own) || ends(at)).collect();
        // A test, or a function that only other files call, also through functions that call each other.
        let test = || file.tests.iter().any(|t| t.open == all[own].body.0);
        let alone = || callers.is_empty() && (asks(m, at) || test());
        if !drops && (alone() || !callers.is_empty() && asks(m, at) && starts_elsewhere(file, all, calls, own)) {
            fails.push(at);
        }
        for caller in callers {
            steps.push((at, caller));
            if !reached.contains(&caller) {
                reached.push(caller);
            }
        }
    }
    // Back from these calls to the ones that lead to them.
    let mut next = 0;
    while let Some(&failing) = fails.get(next) {
        next += 1;
        for &(at, _) in steps.iter().filter(|&&(_, caller)| caller == failing) {
            if !fails.contains(&at) {
                fails.push(at);
            }
        }
    }
    fails.contains(&at).then_some(fails)
}

/// Whether `own` gives an error of the call at `at` in its body to its caller: with a `?`, or as a value
/// of its own ([`is_value`]).
fn gives_error(m: &[u8], all: &[Callable], own: usize, at: usize) -> bool {
    asks(m, at) || after(m, at).is_some_and(|next| is_value(m, all, own, receiver(m, at).0, next))
}

/// Whether the expression from `from`, with the code after it from `next`, is a value of `own`: the last
/// one of its body, one after a `return`, or one of an `if`, a `match` or a block that is such a value.
fn is_value(m: &[u8], all: &[Callable], own: usize, mut from: usize, mut next: usize) -> bool {
    let close = all[own].body.1;
    loop {
        if next > close || (next == close && m[close] == b'}') {
            return true;
        }
        let head = m[..from].trim_ascii_end();
        let ends = matches!(m[next], b';' | b',' | b'}');
        if ends && head.strip_suffix(b"return").is_some_and(|head| !head.last().copied().is_some_and(is_ident)) {
            // A `return` in a closure without a name gives the value to what calls the closure.
            return unnamed(m, all, from).is_none();
        }
        // The value of a `match` arm, whose `,` can be left out after a block, or the last one of a block.
        let arm = head.ends_with(b"=>") && (ends || m[from] == b'{');
        if !arm && !(m[next] == b'}' && matches!(head.last(), Some(b'{' | b';' | b'}'))) {
            return false;
        }
        let Some(around) = with_value_at(m, from) else { return false };
        (from, next) = around;
    }
}

/// Where the `if`, the `match` or the plain block starts whose value is the one at `from` in its braces, and where
/// the code after it and its `else` starts.
pub(super) fn with_value_at(m: &[u8], from: usize) -> Option<(usize, usize)> {
    let open = enclosing_open(m, from).filter(|&open| m[open] == b'{')?;
    let start = block_start(m, open)?;
    let mut next = skip_ws(m, matching(m, open)? + 1);
    while words(m, b"else", next, m.len().min(next + "else".len())) == [next] {
        let mut open = next;
        while !matches!(m.get(open), None | Some(b'{')) {
            open = if matches!(m[open], b'(' | b'[') { matching(m, open).map_or(m.len(), |close| close + 1) } else { open + 1 };
        }
        next = skip_ws(m, matching(m, open)? + 1);
    }
    Some((start, next))
}

/// Where the `if`, the `match` or the plain block with the `{` at `open` starts, the first `if` for an
/// `else`. `None` for a block that gives its last value to nothing around it, such as a loop.
fn block_start(m: &[u8], mut open: usize) -> Option<usize> {
    loop {
        let mut from = open;
        while from > 0 && !matches!(m[from - 1], b';' | b'{' | b'}' | b',' | b'(' | b'[') && !m[..from].ends_with(b"=>") {
            from = if matches!(m[from - 1], b')' | b']') { enclosing_open(m, from - 1)? } else { from - 1 };
        }
        let head = skip_ws(m, from);
        if m[head..].starts_with(b"else") && m[..from].ends_with(b"}") {
            open = enclosing_open(m, from - 1)?;
            continue;
        }
        let first = |word: &[u8]| words(m, word, from, open).first().copied();
        return match first(b"if").into_iter().chain(first(b"match")).min() {
            Some(at) => Some(at),
            None if head == open || norm(&m[head..open]) == "unsafe" => Some(head),
            None if norm(&m[head..open]) == "return" => Some(open),
            None => None,
        };
    }
}

/// Whether only `own` and functions that it calls in turn call it in the file, each to give its error
/// on: then only other files start them.
fn starts_elsewhere(file: &File, all: &[Callable], calls: &mut Calls, own: usize) -> bool {
    let mut above = |own: usize| {
        let mut found = vec![own];
        let mut own_calls = false;
        let mut next = 0;
        while let Some(&callee) = found.get(next) {
            next += 1;
            for &(at, _) in calls.entry(callee).or_insert_with(|| calls_of(file, all, callee)).iter() {
                let caller = holder(all, at).filter(|&caller| gives_error(&file.m, all, caller, at))?;
                own_calls |= caller == own;
                if !found.contains(&caller) {
                    found.push(caller);
                }
            }
        }
        Some((found, own_calls))
    };
    above(own).is_some_and(|(callers, _)| callers.len() == 1 || callers.iter().all(|&caller| above(caller).is_some_and(|(_, own)| own)))
}

/// Whether the call at `at` panics when it gives an error.
fn unwraps(m: &[u8], at: usize) -> bool {
    let Some(next) = after(m, at) else { return false };
    if m.get(next) == Some(&b'{') {
        return panics_on_error(m, at, next);
    }
    if m.get(next) != Some(&b'.') {
        return false;
    }
    let from = skip_ws(m, next + 1);
    let to = from + m[from..].iter().take_while(|&&c| is_ident(c)).count();
    match &m[from..to] {
        b"unwrap" | b"expect" => true,
        b"unwrap_or_else" => arguments(m, from).first().is_some_and(|&(from, to)| {
            let from = skip_ws(m, from);
            let pipe = if m[from..].starts_with(b"move") { skip_ws(m, from + "move".len()) } else { from };
            let list = closure_params_end(m, pipe, to).filter(|_| m[pipe] == b'|');
            list.is_some_and(|list| always_panics(m, closure_body_start(m, list, to)))
        }),
        _ => false,
    }
}

/// Whether the expression at `from` always panics: a `panic!`, or a block with one as a statement of its
/// own that no `return`, `?`, `break` or `continue` before it can skip. One in an `if` is for some errors
/// only.
fn always_panics(m: &[u8], from: usize) -> bool {
    let is_panic = |at: usize| m.get(skip_ws(m, at + "panic".len())) == Some(&b'!');
    let from = skip_ws(m, from);
    let Some(close) = matching(m, from).filter(|_| m[from] == b'{') else {
        let end = from + m[from..].iter().take_while(|&&c| is_ident(c) || c == b':').count();
        return (&m[from..end] == b"panic" || m[from..end].ends_with(b"::panic")) && is_panic(end - "panic".len());
    };
    words(m, b"panic", from, close).into_iter().filter(|&at| is_panic(at) && enclosing_open(m, at) == Some(from)).any(|at| {
        let path = path_start(m, at);
        let before = &m[from..path];
        // A `break` without a label ends only the loop around it.
        let loops = loops::loops(before);
        let local = |at: usize, word: &[u8]| {
            before.get(skip_ws(before, at + word.len())) != Some(&b'\'') && loops.iter().any(|l| l.open < at && at < l.close)
        };
        let jumps = |word: &[u8]| words(before, word, 0, before.len()).into_iter().any(|at| !local(at, word));
        let leaves = before.contains(&b'?') || !words(before, b"return", 0, before.len()).is_empty() || jumps(b"break") || jumps(b"continue");
        matches!(before.trim_ascii_end().last(), Some(b'{' | b';' | b'}')) && !leaves
    })
}

/// Whether the block at `open` is a `match` on the call at `at` that always panics in its only `Err(…)` arm.
fn panics_on_error(m: &[u8], at: usize, open: usize) -> bool {
    let start = statement_start(m, 0, at);
    let on_call = |from: &usize| m[from + "match".len()..at].iter().all(|&c| is_ident(c) || c == b'.' || c.is_ascii_whitespace());
    let Some(close) = words(m, b"match", start, at).last().filter(|from| on_call(from)).and_then(|_| matching(m, open)) else { return false };
    let body = &m[open..=close];
    let binders = name_scopes::binders(body);
    let arms = binders.arms().iter().filter(|arm| arm.owner.is_some_and(|(open, _)| open == 0));
    let arms = arms.map(|arm| (body[arm.start..].trim_ascii_start(), arm.arrow + "=>".len()));
    let errors: Vec<(&[u8], usize)> = arms.filter(|(arm, _)| !arm.starts_with(b"Ok(")).collect();
    matches!(errors[..], [(error, value)] if error.starts_with(b"Err(") && always_panics(body, value))
}

/// The function whose parameter `arg` is, and the index of the parameter.
pub(super) fn parameter(m: &[u8], all: &[Callable], arg: Span) -> Option<(usize, usize)> {
    let (name, at) = named(m, arg)?;
    match source(m, all, name, at)? {
        Source::Param(callee, index) => Some((callee, index)),
        Source::Let(_) => None,
    }
}

/// The name that `arg` is, or that it clones, with where it is.
fn named(m: &[u8], arg: Span) -> Option<(&str, usize)> {
    let (from, to) = unborrowed(m, arg);
    let name = m[from..to].strip_suffix(b".clone()").unwrap_or(&m[from..to]);
    let name = std::str::from_utf8(name).ok().filter(|name| !name.is_empty() && name.bytes().all(is_ident))?;
    Some((name, from))
}

/// The value of the local that `arg` names, when no code can change it.
fn local(m: &[u8], all: &[Callable], arg: Span) -> Option<Span> {
    let (name, at) = named(m, arg)?;
    let Some(Source::Let(value)) = source(m, all, name, at) else { return None };
    // Neither `let mut p = …` nor `let p = &mut …`.
    words(m, b"mut", statement_start(m, 0, value.0), unborrowed(m, value).0).is_empty().then_some(value)
}

/// The keys written in the object of a `json!`, with where each is. `None` for another expression.
pub(super) fn keys(file: &File, arg: Span) -> Option<Keys> {
    let object = object(file.src, &file.m, arg, false)?;
    Some(object.fields.into_iter().map(|field| (field.at, field.name)).collect())
}

/// Whether a value in a `json!` is written out as something other than a text: `null`, a number, a truth
/// value, a list or an object.
fn is_no_text(m: &[u8], (from, to): Span) -> bool {
    let value = norm(&m[from..to]);
    let digits = value.strip_prefix('-').unwrap_or(&value);
    let is_number = digits.starts_with(|c: char| c.is_ascii_digit()) && digits.chars().all(|c| c.is_ascii_digit() || c == '.' || c == '_');
    is_number || value.starts_with(['[', '{']) || matches!(value.as_str(), "null" | "true" | "false")
}

/// The object of a `json!`, or for `inside` also one without it, as a value in a `json!`. `None` for
/// another expression.
pub(super) fn object(src: &[u8], m: &[u8], arg: Span, inside: bool) -> Option<Object> {
    let (from, to) = unborrowed(m, arg);
    let from = if m[from..to].starts_with(b"serde_json::") { from + "serde_json::".len() } else { from };
    let (from, to) = match m[from..to].strip_prefix(b"json!") {
        Some(rest) => {
            let open = from + "json!".len() + skip_ws(rest, 0);
            if m.get(open) != Some(&b'(') || matching(m, open) != Some(to - 1) {
                return None;
            }
            (skip_ws(m, open + 1), to - 1)
        }
        None if inside => (from, to),
        None => return None,
    };
    let close = matching(m, from).filter(|&close| m[from] == b'{' && close < to && skip_ws(m, close + 1).min(to) == to)?;
    let field = |(from, to): Span| {
        let at = skip_ws(m, from);
        let end = at + 1 + m.get(at..to)?.strip_prefix(b"\"")?.iter().position(|&c| c == b'"')?;
        let colon = skip_ws(m, end + 1);
        let name = unescape(&String::from_utf8_lossy(&src[at + 1..end]));
        (m.get(colon) == Some(&b':')).then_some(Field { at, name, value: (colon + 1, to) })
    };
    let entries: Vec<Span> = split_args(m, from + 1, close).into_iter().filter(|&(from, to)| skip_ws(m, from) < to).collect();
    let unread = entries.iter().rfind(|&&entry| field(entry).is_none()).map(|&(from, _)| from);
    Some(Object { fields: entries.into_iter().filter_map(field).collect(), unread })
}

/// The keys that a text lists in its object, without the ones that a `…` entry stands for.
pub(super) fn listed_keys(text: &str) -> Option<BTreeSet<String>> {
    Some(text::doc_keys(text).ok()?.keys.into_iter().map(str::to_owned).collect())
}

/// Why the keys of a params text cannot be read, or `None` when they can.
pub(super) fn unread(text: &str) -> Option<String> {
    text::doc_keys(text).err()
}

/// The value of `arg` when it is a string literal, `"…"`, `r"…"` or `r#"…"#`, and nothing else.
pub(super) fn literal(src: &[u8], m: &[u8], arg: Span) -> Option<String> {
    let (from, to) = unborrowed(m, arg);
    let raw = m[from..to].strip_prefix(b"r");
    let text = raw.unwrap_or(&m[from..to]);
    let hashes = if raw.is_some() { text.iter().take_while(|&&c| c == b'#').count() } else { 0 };
    let inside = text[hashes..text.len().checked_sub(hashes)?.max(hashes)].strip_prefix(b"\"")?.strip_suffix(b"\"")?;
    let start = from + usize::from(raw.is_some()) + hashes + 1;
    let value = String::from_utf8_lossy(&src[start..start + inside.len()]);
    (!inside.contains(&b'"')).then(|| if raw.is_some() { value.into_owned() } else { unescape(&value) })
}

/// Every key that a command with this params text takes, or `None` when it takes others too, the text does
/// not read, or it refers to a command in `unchecked`: `accepted` of [`CHECKS`].
fn accepted(texts: &HashMap<&str, &str>, unchecked: &HashSet<String>, text: &str, depth: usize) -> Option<BTreeSet<String>> {
    let read = text::doc_keys(text).ok()?;
    let mut keys: BTreeSet<String> = read.keys.into_iter().map(str::to_owned).collect();
    for entry in read.more {
        let named: Vec<&str> = text::named_ids(entry).filter(|id| texts.contains_key(id)).collect();
        if named.is_empty() || depth > MAX_DEPTH || named.iter().any(|&id| unchecked.contains(id)) {
            return None;
        }
        for id in named {
            keys.extend(accepted(texts, unchecked, texts[id], depth + 1)?);
        }
    }
    Some(keys)
}

#[cfg(test)]
mod tests {
    use super::super::command_reads::source_of;
    use super::super::effect_params::tests::CATALOG;
    use super::super::{Ctx, finish, lint_file, touches};
    use super::{CHECKS, Known, Params, command_specs, keys_of, strict, text};

    /// Commands as the engine declares them: one with two forms, one that refers to another, one that
    /// takes any key, and one with a quote in its text.
    const COMMANDS: &str = r#"
pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!("text.setFormat", "Format", [], None, "{ids?|id?, leftIndent?: pt, align?: \"left\"|\"right\"} the paragraphs or {marks: [{id, start}]} alone", ok, run),
        cmd!("text.setStyle", "Style", ["Type"], None, "{ids?, tracking?: 1/1000 em, weight?: {value, axis?} (as `a, b`)} sets it", |s| s.has(), run),
        cmd!(query "paint.setStroke", "Stroke", [], None, "{mode?, …the paint as text.setStyle (or none)}", ok, run, schema: &SCHEMA),
        cmd!("effect.apply", "Effect", [], None, "{effect, …the settings of the effect}", ok, run),
    ]
}
"#;

    /// The engine's list of the commands that it does not check: one of [`COMMANDS`], which the text of
    /// another one names.
    const UNCHECKED: &str = "pub const UNCHECKED: &[&str] = &[\n    \"text.setStyle\",\n];\n";

    const DROPPED: &str = "the params text of `text.setFormat` does not list `tracking`, and the refusal is dropped";

    /// The keys of the commands that `files` declare.
    fn listed(files: &[(String, String)]) -> Params {
        keys_of(&command_specs::specs(files).1)
    }

    fn params() -> Params {
        listed(&[("crates/engine/src/cmd/text.rs".to_owned(), COMMANDS.to_owned())])
    }

    fn hits(src: &str) -> Vec<super::Hit> {
        hits_beside(src, &[])
    }

    /// The hits of `src` in `crates/x/src/tests.rs`, with the files `others` in the tree.
    fn hits_beside(src: &str, others: &[(&str, &str)]) -> Vec<super::Hit> {
        let path = "crates/x/src/tests.rs";
        let own = |(path, src): &(&str, &str)| ((*path).to_owned(), (*src).to_owned());
        let declaring = [
            ("crates/engine/src/cmd/text.rs", COMMANDS),
            ("crates/effects/src/catalog.rs", CATALOG),
            ("crates/effects/src/solids.rs", "pub const EXTRUDE: &str = \"threeD.extrude\";\n"),
            (CHECKS, UNCHECKED),
        ];
        let others: Vec<(String, String)> = others.iter().map(own).collect();
        let known = Known::of(&declaring.each_ref().map(own), &[own(&(path, src))], &|path| source_of(&others, path));
        let ctx = Ctx { params: known, ..Ctx::default() };
        lint_file(path, src, &ctx).into_iter().filter(|h| h.rule.id() == "unlisted-param").collect()
    }

    fn notes(body: &str) -> Vec<String> {
        hits(&format!("#[test]\nfn t() {{\n{body}\n}}\n")).into_iter().map(|h| h.note).collect()
    }

    #[test]
    fn the_params_text_gives_the_keys_of_each_form_and_of_the_commands_it_names() {
        let params = params();
        let keys = |id: &str| params.get(id).map(|keys| keys.iter().map(String::as_str).collect::<Vec<_>>());
        assert_eq!(keys("text.setFormat"), Some(vec!["align", "id", "ids", "leftIndent"]), "a text after the object hides the next one");
        assert_eq!(keys("text.setStyle"), Some(vec!["ids", "tracking", "weight"]));
        assert_eq!(keys("paint.setStroke"), Some(vec!["ids", "mode", "tracking", "weight"]));
        assert_eq!(keys("effect.apply"), None, "a `…` entry that names no command");
        let read = text::doc_keys("{a: x|y, b?: 1 | c?: 2} or {d} | {e?=3, …f as g.h} does it, {i}").unwrap();
        assert_eq!((read.keys, read.more), (vec!["a", "b", "c", "d", "e"], vec!["f as g.h"]));
        assert!(text::doc_keys("no object").is_err() && text::doc_keys("{a").is_err() && text::doc_keys("{1}").is_err());
        let elsewhere = listed(&[("crates/ui-egui/src/cmd.rs".to_owned(), COMMANDS.to_owned())]);
        assert!(elsewhere.is_empty(), "a command of the window has its own parameters: {elsewhere:?}");
    }

    #[test]
    fn a_key_that_the_command_does_not_list_is_reported() {
        let tracking = "the params text of `text.setFormat` does not list `tracking`";
        for body in [
            "s.execute(\"text.setFormat\", &json!({\"ids\": [1], \"tracking\": 100})).unwrap();",
            "s.preview(\"text.setFormat\", &serde_json::json!({\"tracking\": [1, 2], \"align\": \"left\"})).expect(\"runs\");",
            "s.execute(\n    \"text.setFormat\",\n    &json!({\n        // The spacing.\n        \"tracking\": {\"align\": 1},\n    }),\n)\n.unwrap();",
            "s.execute(\"text.setFormat\", &json!({\"tracking\": 1})).unwrap_or_else(|e| panic!(\"{e}\"));",
            "let run = |s: &mut Session, id: &str, p: Value| s.execute(id, &p).unwrap();\nrun(&mut s, \"text.setFormat\", json!({\"tracking\": 1}));",
            "let run = |s: &mut Session, id: &str| s.execute(id, &json!({\"tracking\": 1})).unwrap();\nrun(&mut s, \"text.setFormat\");",
            "let run = |s: &mut Session, p: Value| s.execute(\"text.setFormat\", &p);\nrun(&mut s, json!({\"tracking\": 1})).unwrap();",
            "let run = |s: &mut Session, p: Value| {\n    s.execute(\"text.setFormat\", &p)\n};\nrun(&mut s, json!({\"tracking\": 1})).unwrap();",
        ] {
            assert_eq!(notes(body), [tracking], "{body}");
        }
        let two = notes("s.execute(\"paint.setStroke\", &json!({\"width\": 1, \"mode\": 2, \"x\": 3})).unwrap();");
        assert_eq!(two, ["`width`", "`x`"].map(|key| format!("the params text of `paint.setStroke` does not list {key}")));
        let helpers = "fn run(s: &mut Session, id: &str, p: Value) -> Value {\n    s.execute(id, &p).unwrap_or_else(|e| panic!(\"{id}: {e}\"))\n}\n\
                       fn format(s: &mut Session, p: &Value) -> Result<()> {\n    s.execute(\"text.setFormat\", p)?;\n    Ok(())\n}\n";
        let calls = "#[test]\nfn t() {\n    run(&mut s, \"text.setFormat\", json!({\"tracking\": 1}));\n    format(&mut s, &json!({\"tracking\": 2})).unwrap();\n}\n";
        let found = hits(&format!("{helpers}{calls}"));
        assert_eq!(found.iter().map(|h| (h.line, h.note.as_str())).collect::<Vec<_>>(), [(10, tracking), (11, tracking)]);
    }

    #[test]
    fn a_listed_key_a_refusal_and_open_parameters_are_not_reported() {
        for body in [
            "s.execute(\"text.setFormat\", &json!({\"ids\": [1], \"align\": {\"tracking\": 1}})).unwrap();",
            "s.execute(\"paint.setStroke\", &json!({\"tracking\": 1})).unwrap();",
            "s.execute(\"text.setFormat\", &json!({\"al\\x69gn\": 1})).unwrap();",
            "s.execute(\"effect.apply\", &json!({\"effect\": \"blur\", \"radius\": 1})).unwrap();",
            "s.execute(\"plugin.run\", &json!({\"any\": 1})).unwrap();",
            "s.execute(\"text.setFormat\", &json!([\"tracking\"])).unwrap();",
            "assert!(s.execute(\"text.setFormat\", &json!({\"tracking\": 1})).is_err());",
            "let e = s.execute(\"text.setFormat\", &json!({\"tracking\": 1})).unwrap_err();",
            "let r = s.execute(\"text.setFormat\", &json!({\"tracking\": 1}));\nassert!(r.unwrap_err().to_string().contains(\"tracking\"));",
            "let e = s.execute(\"text.setFormat\", &json!({\"tracking\": 1})).map(|_| String::new()).unwrap_or_else(|e| e.to_string());",
            "s.replay(\"text.setFormat\", &json!({\"tracking\": 1})).unwrap();",
            "app.run(\"text.setFormat\", json!({\"tracking\": 1})).unwrap();",
            "let refused = |s: &mut Session, id: &str, p: Value| s.execute(id, &p).unwrap_err();\nrefused(&mut s, \"text.setFormat\", json!({\"tracking\": 1}));",
        ] {
            assert_eq!(notes(body), [""; 0], "{body}");
        }
        let refused = "fn format(s: &mut Session, p: &Value) -> Result<()> {\n    s.execute(\"text.setFormat\", p)?;\n    Ok(())\n}\n\
                       #[test]\nfn t() {\n    assert!(format(&mut s, &json!({\"tracking\": 1})).is_err());\n    format(&mut s, &json!({\"tracking\": 1})).unwrap_err();\n}\n";
        let found = hits(refused);
        assert!(found.is_empty(), "the test expects the function to give the error: {found:?}");
        let bad = "fn bad(s: &mut Session) -> Result<()> {\n    s.execute(\"text.setFormat\", &json!({\"tracking\": 1}))?;\n    Ok(())\n}\n\
                   #[test]\nfn t() {\n    assert!(bad(&mut s).is_err());\n}\n";
        assert_eq!(hits(bad).len(), 0, "the same with the parameters in the function");
        assert_eq!(hits(&bad.replace("assert!(bad(&mut s).is_err())", "bad(&mut s).unwrap()")).len(), 1);
        let choice = "fn run(s: &mut Session, kind: &str, p: Value) {\n    match kind {\n        \"style\" => s.execute(\"text.setStyle\", &p).unwrap(),\n        \
                      _ => s.execute(\"text.setFormat\", &p).unwrap(),\n    };\n}\n\
                      #[test]\nfn t() {\n    run(&mut s, \"style\", json!({\"tracking\": 1}));\n}\n";
        assert_eq!(hits(choice).len(), 0, "one of the commands takes the key");
        let neither = hits(&choice.replace("tracking", "width"));
        assert_eq!(neither.len(), 1, "one key, one hit");
        assert!([3, 4].iter().all(|&line| touches(&neither[0], Some(&[line].into()))), "a change of either run");
        let shipped = "pub fn set(s: &mut Session) {\n    s.execute(\"text.setFormat\", &json!({\"tracking\": 1})).unwrap();\n}\n";
        let known = Known { commands: params(), ..Known::default() };
        let found = lint_file("crates/x/src/format.rs", shipped, &Ctx { params: known, ..Ctx::default() });
        assert!(found.is_empty(), "code that ships: {found:?}");
    }

    #[test]
    fn a_key_whose_refusal_the_code_drops_is_reported() {
        let run = "s.execute(\"text.setFormat\", &json!({\"tracking\": 1}))";
        let given = "run(&mut s, \"text.setFormat\", json!({\"tracking\": 1}));";
        let conditional = "    s.execute(\"text.setStyle\", &p).unwrap();\n    if s.has_type() {\n        \
                           let _ = s.execute(\"text.setFormat\", &p);\n    }";
        let repeated = "    for kind in kinds() {\n        match kind {\n            \
                        0 => { let _ = s.execute(\"text.setStyle\", &p); }\n            \
                        _ => { let _ = s.execute(\"text.setFormat\", &p); }\n        }\n    }";
        let repeated_return = "    for kind in kinds() {\n        if kind == 0 {\n            \
                               let _ = s.execute(\"text.setStyle\", &p);\n            return;\n        }\n        \
                               let _ = s.execute(\"text.setFormat\", &p);\n    }";
        let repeated_continue = repeated_return.replace("return;", "continue;");
        // The `return` leaves only the closure.
        let closure_return = "    kinds().for_each(|_| {\n        let _ = s.execute(\"text.setStyle\", &p);\n        return;\n    });\n    \
                              let _ = s.execute(\"text.setFormat\", &p);";
        let closure_if = "    kinds().for_each(|kind| {\n        if kind == 0 {\n            let _ = s.execute(\"text.setStyle\", &p);\n            \
                          return;\n        }\n    });\n    let _ = s.execute(\"text.setFormat\", &p);";
        // The other builds do not have the `return`.
        let cfg_return = "    if s.has_type() {\n        let _ = s.execute(\"text.setStyle\", &p);\n        #[cfg(unix)]\n        return;\n    }\n    \
                          let _ = s.execute(\"text.setFormat\", &p);";
        for body in [
            format!("let _ = {run};"),
            format!("{run}.ok();"),
            format!("let _ = no_panic({run});"),
            format!("no_panic(\n    {run},\n)\n.ok();"),
            format!("let _ = no_panic(no_panic({run}));"),
            format!("let run = |s: &mut Session, id: &str, p: Value| {{\n    let _ = no_panic(s.execute(id, &p));\n}};\n{given}"),
            "let run = |s: &mut Session, p: Value| {\n    let _ = s.execute(\"text.setFormat\", &p);\n    None::<u64>\n};\n\
             assert!(run(&mut s, json!({\"tracking\": 1})).is_none());"
                .to_owned(),
            format!("let run = |s: &mut Session, id: &str, p: Value| no_panic(s.execute(id, &p)).ok()?[\"id\"].as_u64();\n{given}"),
            format!("let run = |s: &mut Session, id: &str, p: Value| s.execute(id, &p);\nlet _ = {given}"),
            // The other command takes the key.
            format!(
                "let p = json!({{\"tracking\": 1}});\ns.execute(\"text.setStyle\", &p).unwrap();\nlet _ = {};",
                run.replace("json!({\"tracking\": 1})", "p")
            ),
            format!(
                "let both = |s: &mut Session, p: Value| {{\n    let _ = s.execute(\"text.setStyle\", &p);\n    let _ = s.execute(\"text.setFormat\", &p);\n}};\n{}",
                given.replace("run(&mut s, \"text.setFormat\"", "both(&mut s")
            ),
        ] {
            assert_eq!(notes(&body), [DROPPED], "{body}");
        }
        // A closure needs no braces around its `return`.
        let closure_only = "    if s.has_type() {\n        let _ = s.execute(\"text.setStyle\", &p);\n        let _done = || return;\n    }\n    \
                            let _ = s.execute(\"text.setFormat\", &p);";
        let closure_match = "    kinds().for_each(|kind| match kind {\n        0 => {\n            let _ = s.execute(\"text.setStyle\", &p);\n            \
                             return;\n        }\n        _ => {}\n    });\n    let _ = s.execute(\"text.setFormat\", &p);";
        let conditional_runs = [conditional, repeated, repeated_return, repeated_continue.as_str(), closure_return, closure_if, cfg_return];
        for body in conditional_runs.into_iter().chain([closure_only, closure_match]) {
            let src = format!("let both = |s: &mut Session, p: Value| {{\n{body}\n}};\nboth(&mut s, json!({{\"tracking\": 1}}));");
            assert_eq!(notes(&src), [DROPPED], "{src}");
        }
        let effect = "let _ = s.execute(\"effect.apply\", &json!({\"effect\": \"threeD.extrude\", \"params\": {\"position\": 1}}));";
        assert_eq!(notes(effect), ["the effect `threeD.extrude` does not take `position`, and the refusal is dropped"]);
        // A function of another file.
        let (one, both) = (given.replace("run(", "exec("), given.replace("run(&mut s, \"text.setFormat\"", "exec(&mut s"));
        let conditional = format!("pub fn exec(s: &mut Session, p: Value) {{\n{conditional}\n}}\n");
        for (exec, call) in [
            ("pub fn exec(s: &mut Session, id: &str, p: Value) {\n    let _ = no_panic(s.execute(id, &p));\n}\n", one.as_str()),
            (
                "pub fn exec(s: &mut Session, p: Value) {\n    let _ = s.execute(\"text.setStyle\", &p);\n    \
                 let _ = s.execute(\"text.setFormat\", &p);\n}\n",
                both.as_str(),
            ),
            (conditional.as_str(), both.as_str()),
        ] {
            let src = format!("use vectorcraft_testkit::fixtures::exec;\n#[test]\nfn t() {{\n    {call}\n}}\n");
            let found = hits_beside(&src, &[("crates/testkit/src/fixtures.rs", exec)]);
            assert_eq!(found.iter().map(|h| (h.line, h.note.as_str())).collect::<Vec<_>>(), [(4, DROPPED)], "{exec}");
        }
    }

    #[test]
    fn a_dropped_refusal_is_reported_only_for_a_key_that_the_engine_refuses() {
        for body in [
            // The engine does not check the command, or the one that its text names.
            "let _ = s.execute(\"text.setStyle\", &json!({\"made\": 1}));",
            "let _ = s.execute(\"paint.setStroke\", &json!({\"made\": 1}));",
            "let _ = s.execute(\"effect.apply\", &json!({\"effect\": \"threeD.extrude\", \"made\": 1}));",
            "let _ = no_panic(s.execute(\"text.setFormat\", &json!({\"align\": 1})));",
            "assert!(no_panic(s.execute(\"text.setFormat\", &json!({\"tracking\": 1}))).is_err());",
            "let e = no_panic(s.execute(\"text.setFormat\", &json!({\"tracking\": 1}))).unwrap_err();",
            "let made = s.execute(\"text.setFormat\", &json!({\"tracking\": 1})).ok();\nassert!(made.is_none());",
            "if let Ok(made) = s.execute(\"text.setFormat\", &json!({\"tracking\": 1})) {\n    check(made);\n}",
            // The function runs one of the two commands.
            "let one = |s: &mut Session, p: Value| {\n    if s.has_type() {\n        let _ = s.execute(\"text.setStyle\", &p);\n    } else {\n        let _ = s.execute(\"text.setFormat\", &p);\n    }\n};\none(&mut s, json!({\"tracking\": 1}));",
            // The test expects the `None` in place of the refusal.
            "let made = |s: &mut Session| s.execute(\"text.setFormat\", &json!({\"tracking\": 1})).ok()?[\"id\"].as_u64();\nassert!(made(&mut s).is_none());",
            "let made = |s: &mut Session, p: Value| s.execute(\"text.setFormat\", &p).ok()?[\"id\"].as_u64();\nassert_eq!(made(&mut s, json!({\"tracking\": 1})), None);",
        ] {
            assert_eq!(notes(body), [""; 0], "{body}");
        }
        let matched = "    match kind() {\n        0 => { let _ = s.execute(\"text.setStyle\", &p); }\n        \
                       _ => { let _ = s.execute(\"text.setFormat\", &p); }\n    }";
        let returned = "    if s.has_type() {\n        let _ = s.execute(\"text.setStyle\", &p);\n        return;\n    }\n    \
                        let _ = s.execute(\"text.setFormat\", &p);";
        for body in [matched, returned] {
            let src = format!("let one = |s: &mut Session, p: Value| {{\n{body}\n}};\none(&mut s, json!({{\"tracking\": 1}}));");
            assert_eq!(notes(&src), [""; 0], "{src}");
            let exec = format!("pub fn exec(s: &mut Session, p: Value) {{\n{body}\n}}\n");
            let src = "use vectorcraft_testkit::fixtures::exec;\n#[test]\nfn t() {\n    exec(&mut s, json!({\"tracking\": 1}));\n}\n";
            assert!(hits_beside(src, &[("crates/testkit/src/fixtures.rs", exec.as_str())]).is_empty(), "{exec}");
        }
        let refusing = |checks: &str| {
            let files = [("crates/engine/src/cmd/text.rs", COMMANDS), (CHECKS, checks)].map(|(path, src)| (path.to_owned(), src.to_owned()));
            let mut ids: Vec<String> = strict(&command_specs::specs(&files).1, &files).into_iter().collect();
            ids.sort();
            ids
        };
        assert_eq!(refusing(UNCHECKED), ["text.setFormat"]);
        assert_eq!(refusing("pub const UNCHECKED: &[&str] = &[];\n"), ["paint.setStroke", "text.setFormat", "text.setStyle"]);
        assert_eq!(refusing("fn checked() {}\n"), [""; 0], "without the list it is not known what the engine checks");
    }

    #[test]
    fn a_change_of_the_code_that_drops_a_refusal_counts() {
        let touched = |src: &str| {
            let found = hits(src);
            assert_eq!(found.iter().map(|h| h.note.as_str()).collect::<Vec<_>>(), [DROPPED], "{src}");
            (1..=12).filter(|&line| touches(&found[0], Some(&[line].into()))).collect::<Vec<usize>>()
        };
        let split = "#[test]\nfn t() {\n    let _ =\n        no_panic(s.execute(\"text.setFormat\", &json!({\"tracking\": 1})));\n}\n";
        assert_eq!(touched(split), [3, 4], "the `let _ =` above the run");
        let asked = "fn seed(s: &mut Session) -> Option<Value> {\n    let made = no_panic(s.execute(\"text.setFormat\", &json!({\"tracking\": 1})))\n        .ok()?;\n    Some(made)\n}\n\
                     #[test]\nfn t() {\n    seed(&mut s);\n}\n";
        assert_eq!(touched(asked), [2, 3, 8], "the `.ok()?` below the run, and the call that loses the `None`");
        let expecting = "    assert!(seed(&mut s).is_none());\n}\n#[test]\nfn u() {\n    let _ = seed(&mut s);\n}\n";
        let both = asked.replace("    seed(&mut s);\n}\n", expecting);
        assert_eq!(touched(&both), [2, 3, 12], "only the other test expects the `None`");
        assert_eq!(hits(&both.replace("let _ = seed(&mut s);", "assert_eq!(seed(&mut s), None);")).len(), 0, "both tests expect it");
        let value = "fn seed(s: &mut Session) -> Result<Value> {\n    let _ = s.execute(\"text.setFormat\", &json!({\"tracking\": 1}));\n    other(s)\n}\n\
                     #[test]\nfn t() {\n    seed(&mut s).unwrap();\n}\n";
        assert_eq!(touched(value), [2], "the function gives the result of another call");
    }

    #[test]
    fn a_key_that_the_effect_does_not_take_is_reported() {
        let position = "the effect `threeD.extrude` does not take `position`";
        let run = "let run = |s: &mut Session, id: &str, p: Value| s.execute(id, &p).unwrap();\n";
        for body in [
            "s.execute(\"effect.apply\", &json!({\"ids\": [1], \"effect\": \"threeD.extrude\", \"params\": {\"position\": \"front\"}})).unwrap();",
            "s.execute(\"appearance.addEffect\", &json!({\"id\": \"threeD.extrude\", \"params\": {\"position\": 1, \"depth\": 2}})).unwrap();",
            "let params = json!({\"position\": \"front\", \"cap\": true});\ns.execute(\"effect.apply\", &json!({\"effect\": \"threeD.extrude\", \"params\": params})).unwrap();",
            "let id = \"threeD.extrude\";\nlet all = json!({\"effect\": id, \"params\": json!({\"position\": 1})});\ns.execute(\"effect.apply\", &all).unwrap();",
            "let solid = |s: &mut Session, p: Value| s.execute(\"effect.apply\", &json!({\"effect\": \"threeD.extrude\", \"params\": p})).unwrap();\nsolid(&mut s, json!({\"position\": 1}));",
            "let add = |s: &mut Session, effect: &str, p: Value| s.execute(\"effect.apply\", &json!({\"effect\": effect, \"params\": p.clone()})).unwrap();\nadd(&mut s, \"threeD.extrude\", json!({\"position\": 1}));",
        ] {
            assert_eq!(notes(body), [position], "{body}");
        }
        let through =
            |params: &str| notes(&format!("{run}run(&mut s, \"effect.apply\", json!({{\"effect\": \"warp.arc\", \"params\": {params}}}));"));
        assert_eq!(through("{\"bend\": 1, \"arc\": 2}"), ["the effect `warp.arc` does not take `arc`"]);
        assert_eq!(through("{\"bend\": 1, \"style\": \"x\", \"horizontal\": 2}"), [""; 0], "the keys of the text and of the defaults");
    }

    #[test]
    fn the_id_names_the_effect_when_effect_is_no_text() {
        let given = |effect: &str| {
            let params = format!("{{\"effect\": {effect}, \"id\": \"threeD.extrude\", \"params\": {{\"position\": 1}}}}");
            notes(&format!("s.execute(\"effect.apply\", &json!({params})).unwrap();"))
        };
        for effect in ["null", "false", "3", "-1.5", "[\"warp.arc\"]", "{\"id\": \"warp.arc\"}"] {
            assert_eq!(given(effect), ["the effect `threeD.extrude` does not take `position`"], "{effect}");
        }
        assert_eq!(given("\"warp.arc\""), ["the effect `warp.arc` does not take `position`"]);
        for effect in ["effect", "name()", "1.to_string()"] {
            assert_eq!(given(effect), [""; 0], "{effect} can be a text");
        }
    }

    #[test]
    fn an_effect_that_is_not_known_or_that_the_test_expects_to_be_refused_is_not_reported() {
        for body in [
            "s.execute(\"effect.apply\", &json!({\"effect\": \"threeD.extrude\", \"params\": {\"depth\": {\"position\": 1}, \"perspective\": 1, \"cap\": false}})).unwrap();",
            "s.execute(\"effect.apply\", &json!({\"effect\": \"made.up\", \"params\": {\"position\": 1}})).unwrap();",
            "s.execute(\"effect.apply\", &json!({\"effect\": \"keyed\", \"params\": {\"position\": 1}})).unwrap();",
            "s.execute(\"effect.apply\", &json!({\"effect\": \"plugin.any\", \"params\": {\"position\": 1}})).unwrap();",
            "for id in [\"threeD.extrude\"] {\n    s.execute(\"effect.apply\", &json!({\"effect\": id, \"params\": {\"position\": 1}})).unwrap();\n}",
            "let e = s.execute(\"effect.apply\", &json!({\"effect\": \"threeD.extrude\", \"params\": {\"position\": 1}})).unwrap_err();",
            "assert!(s.execute(\"effect.apply\", &json!({\"effect\": \"threeD.extrude\", \"params\": {\"position\": 1}})).is_err());",
            "s.execute(\"text.made\", &json!({\"effect\": \"threeD.extrude\", \"params\": {\"position\": 1}})).unwrap();",
        ] {
            assert_eq!(notes(body), [""; 0], "{body}");
        }
    }

    #[test]
    fn the_parameters_can_be_in_a_local_that_nothing_changes() {
        let run = "s.execute(\"text.setFormat\", &p).unwrap();";
        let reported = ["the params text of `text.setFormat` does not list `tracking`"];
        for body in [
            format!("let p = json!({{\"tracking\": 1}});\n{run}"),
            format!("let p: Value = json!({{\"tracking\": 1}});\n{}", run.replace("&p", "&p.clone()")),
            format!("let p = json!({{\"align\": 1}});\nlet p = json!({{\"tracking\": 1}});\n{run}"),
        ] {
            assert_eq!(notes(&body), reported, "{body}");
        }
        for body in [
            format!("let mut p = json!({{\"tracking\": 1}});\np = json!({{}});\n{run}"),
            format!("let p = &mut json!({{\"tracking\": 1}});\n*p = json!({{}});\n{}", run.replace("&p", "p")),
            format!("let p = json!({{\"tracking\": 1}});\nlet p = json!({{\"align\": 1}});\n{run}"),
            format!("let p = json!({{\"tracking\": 1}});\nlet p = only_listed(p);\n{run}"),
            format!("let p = json!({{\"tracking\": 1}});\n{}", run.replace("unwrap", "unwrap_err")),
        ] {
            assert_eq!(notes(&body), [""; 0], "{body}");
        }
    }

    #[test]
    fn a_key_of_a_local_that_another_call_takes_is_not_reported() {
        let style = "s.execute(\"text.setStyle\", &p).unwrap()";
        let format = "s.execute(\"text.setFormat\", &p).unwrap()";
        let given =
            |key: &str, other: &str| format!("let p = json!({{\"{key}\": 1}});\nmatch kind {{\n    \"other\" => {other},\n    _ => {format},\n}};");
        for (key, other, count, what) in [
            ("tracking", style, 0, "`text.setStyle` takes it"),
            ("tracking", "s.execute(&id(), &p).unwrap()", 0, "the command is not known"),
            ("made", style, 1, "neither command takes it"),
        ] {
            let body = given(key, other);
            assert_eq!(notes(&body).len(), count, "{what}: {body}");
        }
        let exec = "let exec = |s: &mut Session, id: &str, p: &Value| s.execute(id, p).unwrap();\nlet p = json!({\"tracking\": 1});\n";
        let body = format!("{exec}exec(&mut s, \"text.setStyle\", &p);\nexec(&mut s, \"text.setFormat\", &p);");
        assert_eq!(notes(&body), [""; 0], "two calls of one function: {body}");
    }

    /// The refusal of a call that drops it is lost, so only a call that runs instead of it can take the key.
    #[test]
    fn a_key_of_a_local_that_a_call_takes_instead_of_a_dropped_one_is_not_reported() {
        let style = "let _ = s.execute(\"text.setStyle\", &p);";
        let format = "let _ = s.execute(\"text.setFormat\", &p);";
        let object = "let p = json!({\"tracking\": 1});\n";
        for body in [
            format!("match kind {{\n    0 => {{ {style} }}\n    _ => {{ {format} }}\n}}"),
            format!("if s.has_type() {{\n    {format}\n}} else {{\n    {style}\n}}"),
            format!("if s.has_type() {{\n    {style}\n    return;\n}}\n{format}"),
            format!("let run = |s: &mut Session| {{\n    if s.has_type() {{ {style} }} else {{ {format} }}\n}};\nrun(&mut s);"),
        ] {
            assert_eq!(notes(&format!("{object}{body}")), [""; 0], "{body}");
        }
        for body in [
            format!("{style}\n{format}"),
            format!("if s.has_type() {{\n    {style}\n}}\n{format}"),
            format!("if s.has_type() {{\n    {style}\n    let _done = || return;\n}}\n{format}"),
            format!("for kind in kinds() {{\n    if kind == 0 {{ {style} }} else {{ {format} }}\n}}"),
            format!("if s.has_type() {{ {} }} else {{ {format} }}", style.replace("text.setStyle", "text.setFormat")),
        ] {
            let found = notes(&format!("{object}{body}"));
            assert_eq!(found.first().map(String::as_str), Some(DROPPED), "{body}");
        }
    }

    #[test]
    fn a_change_of_a_local_that_a_run_reads_counts_as_a_change_of_the_run() {
        let src = "#[test]\nfn t() {\n    let effect = \"threeD.extrude\";\n    let id = \"effect.apply\";\n    let other = \"left\";\n    \
                   let p = json!({\n        \"bend\": 1,\n    });\n    s.execute(id, &json!({\"effect\": effect, \"params\": p})).unwrap();\n}\n";
        let found = hits(src);
        assert_eq!(found.iter().map(|h| h.line).collect::<Vec<_>>(), [7], "{src}");
        let missing: Vec<usize> = [3, 4, 6, 8, 9].into_iter().filter(|line| !found[0].gates.contains(line)).collect();
        assert_eq!((missing, found[0].gates.contains(&5)), (vec![], false), "{:?}", found[0].gates);
    }

    #[test]
    fn a_function_of_an_included_file_or_of_an_import_runs_the_command() {
        let run = "fn run(s: &mut Session, id: &str, p: Value) -> Value {\n    s.execute(id, &p).unwrap_or_else(|e| panic!(\"{e}\"))\n}\n";
        let exec = "pub fn exec(s: &mut Session, id: &str, p: Value) -> Value {\n    match s.execute(id, &p) {\n        Ok(v) => v,\n        Err(e) => panic!(\"{e}\"),\n    }\n}\n";
        let test =
            |head: &str, call: &str| format!("{head}\n#[test]\nfn t() {{\n    {call}(&mut s, \"text.setFormat\", json!({{\"tracking\": 1}}));\n}}\n");
        let include = "include!(\"../../y/src/tests/support.rs\");";
        let support = "crates/y/src/tests/support.rs";
        let import = "use vectorcraft_testkit::fixtures::{exec, session};";
        let fixtures = "crates/testkit/src/fixtures.rs";
        for (src, path, helper) in [
            (test(include, "run"), support, run),
            (test(import, "exec"), fixtures, exec),
            (test("use vectorcraft_testkit::fixtures::exec as run;", "run"), fixtures, exec),
        ] {
            let found = hits_beside(&src, &[(path, helper)]);
            assert_eq!(found.iter().map(|h| (h.line, h.test.as_str())).collect::<Vec<_>>(), [(4, "t")], "{src}");
            assert!(hits_beside(&src, &[]).is_empty(), "a file that is not read: {src}");
        }
        let solid = "json!({\"effect\": \"threeD.extrude\", \"params\": {\"position\": 1}})";
        let effect = test(include, "run").replace("text.setFormat", "effect.apply").replace("json!({\"tracking\": 1})", solid);
        assert_eq!(hits_beside(&effect, &[(support, run)]).len(), 1, "{effect}");
        let own = format!("{}fn run(s: &mut Session, id: &str, p: Value) {{\n    record(id, p);\n}}\n", test(include, "run"));
        let two = test(&format!("{include}\ninclude!(\"./tests/more.rs\");"), "run");
        for (src, others, what) in [
            (test(include, "run"), vec![(support, run.replace("unwrap_or_else(|e| panic!(\"{e}\"))", "unwrap_err()"))], "a refusal"),
            (
                test(include, "run"),
                vec![(support, run.replace("-> Value", "-> Result<Value>").replace(".unwrap_or_else(|e| panic!(\"{e}\"))", ""))],
                "a result",
            ),
            (test(import, "exec"), vec![(fixtures, exec.replace("panic!(\"{e}\")", "json!(e.to_string())"))], "an error it keeps"),
            (test(import, "other::exec"), vec![(fixtures, exec.to_owned())], "a function of another module"),
            (test(import, "session"), vec![(fixtures, exec.to_owned())], "another function"),
            (own, vec![(support, run.to_owned())], "a function of the file"),
            (two, vec![(support, run.to_owned()), ("crates/x/src/tests/more.rs", run.to_owned())], "one of two functions"),
        ] {
            let others: Vec<(&str, &str)> = others.iter().map(|(path, src)| (*path, src.as_str())).collect();
            assert!(hits_beside(&src, &others).is_empty(), "{what}: {src}");
        }
    }

    #[test]
    fn a_function_of_another_file_counts_only_where_the_call_reaches_it() {
        let run = "pub fn run(s: &mut Session, id: &str, p: Value) {\n    s.execute(id, &p).unwrap();\n}\n";
        let (fixtures, support) = ("crates/testkit/src/fixtures.rs", "crates/y/src/tests/support.rs");
        let import = "use vectorcraft_testkit::fixtures::run;";
        let include = "include!(\"../../y/src/tests/support.rs\");";
        let call = "run(&mut s, \"text.setFormat\", json!({\"tracking\": 1}));";
        let test = |name: &str, head: &str| format!("#[test]\nfn {name}() {{\n    {head}\n    {call}\n}}\n");
        let own = "fn run(s: &mut Session, id: &str, p: Value) {\n    record(id, p);\n}\n";
        for (src, path, tests, what) in [
            (format!("use super::quiet::run;\n{}{}", test("t", import), test("u", "")), fixtures, "t", "an import of the test"),
            (format!("{}{}", test("t", import), test("u", "use super::quiet::run;")), fixtures, "t", "each test has an import"),
            (format!("{import}\n{}", test("t", "let run = quiet();")), fixtures, "", "a local"),
            (format!("{import}\n#[test]\nfn t() {{\n    each(|run| {{\n        {call}\n    }});\n}}\n"), fixtures, "", "a parameter"),
            (format!("{import}\n{}mod near {{\n{own}{}}}\n", test("t", ""), test("u", "")), fixtures, "t", "a function of a module"),
            (format!("use super::quiet::run;\n{}mod near {{\n{include}\n{}}}\n", test("t", ""), test("u", "")), support, "u", "an `include!`"),
            (format!("{include}\nmod near {{\n    use super::*;\n{}}}\n", test("t", "")), support, "t", "a `*` of the module around it"),
        ] {
            let found = hits_beside(&src, &[(path, run)]);
            assert_eq!(found.iter().map(|h| h.test.as_str()).collect::<Vec<_>>().join(" "), tests, "{what}: {src}");
        }
        let both = format!("{import}\nmod near {{\n    use super::*;\n{include}\n{}}}\n", test("t", ""));
        let quiet = run.replace("unwrap()", "unwrap_err()");
        assert!(hits_beside(&both, &[(fixtures, run), (support, &quiet)]).is_empty(), "the function of the nearer `include!`: {both}");
        let nested = format!("mod kit {{\n{run}}}\n");
        let named = format!("{include}\nuse kit::run;\n{}", test("t", ""));
        assert_eq!(hits_beside(&named, &[(support, &nested)]).len(), 1, "a function of a module that the `include!` brings in: {named}");
    }

    #[test]
    fn a_run_that_adds_no_effect_does_not_take_its_keys() {
        let both = "let both = |s: &mut Session, id: &str, p: Value| {\n    \
                    s.execute(\"effect.apply\", &json!({\"effect\": \"threeD.extrude\", \"params\": p})).unwrap();\n    \
                    s.execute(id, &json!({\"effect\": \"warp.arc\", \"params\": p})).unwrap();\n};\n";
        for (id, count) in [("text.made", 1), ("effect.apply", 0)] {
            let body = format!("{both}both(&mut s, \"{id}\", json!({{\"bend\": 1}}));");
            assert_eq!(notes(&body).len(), count, "{body}");
            let more = "let more = |s: &mut Session, p: Value, id: &str| both(s, id, p);\n";
            let body = format!("{both}{more}more(&mut s, json!({{\"bend\": 1}}), \"{id}\");");
            assert_eq!(notes(&body).len(), count, "through one more function: {body}");
            let shared = both.replace("let both = |", "pub fn both(").replace("Value| {", "Value) {").replace("};\n", "}\n");
            let src =
                format!("use vectorcraft_testkit::fixtures::both;\n#[test]\nfn t() {{\n    both(&mut s, \"{id}\", json!({{\"bend\": 1}}));\n}}\n");
            assert_eq!(hits_beside(&src, &[("crates/testkit/src/fixtures.rs", &shared)]).len(), count, "a function of another file: {src}");
        }
    }

    #[test]
    fn a_panic_for_some_of_the_errors_does_not_need_the_run_to_succeed() {
        let run = "s.execute(\"text.setFormat\", &json!({\"tracking\": 1}))";
        let matched = |error: &str| format!("let v = match {run} {{\n    Ok(v) => v,\n    Err(e) => {error}\n}};");
        let given = |error: &str| format!("let v = {run}.unwrap_or_else(|e| {error});");
        for error in [
            "{\n        if !e.to_string().contains(\"tracking\") {\n            panic!(\"{e}\");\n        }\n        Value::Null\n    }",
            "if expected(&e) { Value::Null } else { panic!(\"{e}\") }",
            "{\n        if expected(&e) {\n            return;\n        }\n        panic!(\"{e}\");\n    }",
            "expected(e, || panic!(\"{e}\"))",
        ] {
            for body in [matched(error), given(error)] {
                assert_eq!(notes(&body), [""; 0], "{body}");
            }
        }
        let after = "{\n        if long(&e) {\n            log(&e);\n        }\n        panic!(\"{e}\");\n    }";
        let looped = "{\n        for item in items() {\n            if item == e {\n                break;\n            }\n        }\n        panic!(\"{e}\");\n    }";
        let again = matched(&looped.replace("break;", "continue 'again;"));
        assert_eq!(notes(&again), [""; 0], "a jump to a loop around the match: {again}");
        for error in ["panic!(\"{e}\")", "std::panic!(\"{e}\")", after, looped] {
            for body in [matched(error), given(error)] {
                assert_eq!(notes(&body).len(), 1, "{body}");
            }
        }
        let blocks = format!("match {run} {{\n    Ok(_) => {{}}\n    Err(e) => panic!(\"{{e}}\"),\n}}");
        assert_eq!(notes(&blocks).len(), 1, "an arm without a `,` before the one with the error: {blocks}");
    }

    #[test]
    fn a_function_can_take_the_command_that_adds_the_effect_it_writes() {
        let position = "the effect `threeD.extrude` does not take `position`";
        let written = "let add = |s: &mut Session, id: &str| s.execute(id, &json!({\"effect\": \"threeD.extrude\", \"params\": {\"position\": 1}})).unwrap();\n";
        let passed =
            "let add = |s: &mut Session, id: &str, effect: &str, p: Value| s.execute(id, &json!({\"effect\": effect, \"params\": p})).unwrap();\n";
        let through = "let more = |s: &mut Session, id: &str| add(s, id);\n";
        for (body, call) in [
            (written.to_owned(), "add(&mut s, \"effect.apply\");"),
            (format!("{written}{through}"), "more(&mut s, \"effect.apply\");"),
            (passed.to_owned(), "add(&mut s, \"effect.apply\", \"threeD.extrude\", json!({\"position\": 1}));"),
        ] {
            assert_eq!(notes(&format!("{body}{call}")), [position], "{body}{call}");
            let other = call.replace("effect.apply", "text.made");
            assert_eq!(notes(&format!("{body}{other}")), [""; 0], "a command that adds no effect: {body}{other}");
        }
        let shared = "pub fn add(s: &mut Session, id: &str, p: Value) {\n    s.execute(id, &json!({\"effect\": \"threeD.extrude\", \"params\": p})).unwrap();\n}\n";
        for (id, count) in [("effect.apply", 1), ("text.made", 0)] {
            let src =
                format!("use vectorcraft_testkit::fixtures::add;\n#[test]\nfn t() {{\n    add(&mut s, \"{id}\", json!({{\"position\": 1}}));\n}}\n");
            assert_eq!(hits_beside(&src, &[("crates/testkit/src/fixtures.rs", shared)]).len(), count, "{src}");
        }
    }

    #[test]
    fn the_last_value_of_a_key_that_is_written_twice_counts() {
        let run = |object: &str| notes(&format!("s.execute(\"effect.apply\", &json!({object})).unwrap();"));
        let twice = "{\"effect\": \"threeD.extrude\", \"params\": {\"position\": 1}, \"params\": {\"depth\": 1}}";
        assert_eq!(run(twice), [""; 0], "the first `params` are not given");
        let other = "{\"effect\": \"threeD.extrude\", \"params\": {\"position\": 1}, \"effect\": \"made.up\"}";
        assert_eq!(run(other), [""; 0], "the first `effect` is not given");
        let last = "{\"effect\": \"made.up\", \"params\": {\"depth\": 1}, \"effect\": \"threeD.extrude\", \"params\": {\"position\": 1}}";
        assert_eq!(run(last), ["the effect `threeD.extrude` does not take `position`"]);
        let unread = "{\"effect\": \"threeD.extrude\", \"params\": {\"position\": 1}, (KEY): {\"depth\": 1}}";
        assert_eq!(run(unread), [""; 0], "a key that is not a literal");
        let before = "{(KEY): {\"depth\": 1}, \"effect\": \"threeD.extrude\", \"params\": {\"position\": 1}}";
        assert_eq!(run(before).len(), 1, "one that the literal keys come after");
    }

    #[test]
    fn an_error_is_followed_through_each_function_that_gives_it_to_its_caller() {
        let written = "fn inner(s: &mut Session) -> Result<()> {\n    s.execute(\"text.setFormat\", &json!({\"tracking\": 1}))?;\n    Ok(())\n}\n";
        let passed = "fn inner(s: &mut Session, p: Value) -> Result<()> {\n    s.execute(\"text.setFormat\", &p)?;\n    Ok(())\n}\n";
        for (inner, call) in [(written, "inner(s)"), (passed, "inner(s, json!({\"tracking\": 1}))")] {
            let asked = format!("{call}?;\n    Ok(())");
            let again = format!("if again {{\n        outer(s, false)?;\n    }}\n    {call}");
            for body in [asked.as_str(), call, again.as_str()] {
                let outer = format!("{inner}fn outer(s: &mut Session, again: bool) -> Result<()> {{\n    {body}\n}}\n");
                let found = |test: &str| hits(&format!("{outer}#[test]\n{test}\n"));
                let refused = found("fn t() {\n    assert!(outer(&mut s, true).is_err());\n}");
                assert!(refused.is_empty(), "the test expects the error that both functions give: {body}: {refused:?}");
                assert_eq!(found("fn t() {\n    outer(&mut s, true).unwrap();\n}").len(), 1, "{body}");
                assert_eq!(found("fn t() -> Result<()> {\n    outer(&mut s, true)?;\n    Ok(())\n}").len(), 1, "{body}");
                assert_eq!(found("fn t() -> Result<()> {\n    outer(&mut s, true)\n}").len(), 1, "the value of the test: {body}");
            }
            // The key is on line 2 or 6.
            let src =
                format!("{inner}fn outer(s: &mut Session) -> Result<()> {{\n    {asked}\n}}\n#[test]\nfn t() {{\n    outer(&mut s).unwrap();\n}}\n");
            let lines: Vec<usize> = (1..=12).filter(|&line| touches(&hits(&src)[0], Some(&[line].into()))).collect();
            assert_eq!(lines, [2, 6, 11], "a change of the run or of a call that leads to it");
            let more =
                format!("{src}#[test]\nfn u() {{\n    outer(&mut s).unwrap();\n}}\n#[test]\nfn v() {{\n    assert!(outer(&mut s).is_err());\n}}\n");
            let lines: Vec<usize> = (9..=20).filter(|&line| touches(&hits(&more)[0], Some(&[line].into()))).collect();
            assert_eq!(lines, [11, 15], "each test that needs the run to succeed, and not the one that expects a refusal");
        }
        let lines = |src: &str| {
            let found = hits(src);
            assert_eq!(found.len(), 1, "{found:?}");
            (1..=30).filter(|&line| touches(&found[0], Some(&[line].into()))).collect::<Vec<usize>>()
        };
        // `left` calls `inner` on line 6 and `right` on line 10. `both` calls the two on lines 14 and 15.
        let way = |name: &str| format!("fn {name}(s: &mut Session) -> Result<()> {{\n    inner(s)?;\n    Ok(())\n}}\n");
        let both = "fn both(s: &mut Session) -> Result<()> {\n    left(s)?;\n    right(s)?;\n    Ok(())\n}\n";
        let tests = "#[test]\nfn t() {\n    both(&mut s).unwrap();\n}\n#[test]\nfn u() {\n    assert!(right(&mut s).is_err());\n}\n";
        let meeting = format!("{written}{}{}{both}{tests}", way("left"), way("right"));
        assert_eq!(lines(&meeting), [2, 6, 10, 14, 15, 20], "each of the ways that meet in one caller");
        // `outer` calls `again` on line 6 and `inner` on line 7, and `again` calls `outer` on line 10.
        let turns = "fn outer(s: &mut Session, n: u8) -> Result<()> {\n    again(s, n)?;\n    inner(s)\n}\n\
                     fn again(s: &mut Session, n: u8) -> Result<()> {\n    outer(s, n - 1)\n}\n";
        let needed = format!("{written}{turns}#[test]\nfn t() {{\n    outer(&mut s, 1).unwrap();\n}}\n");
        assert_eq!(lines(&needed), [2, 6, 7, 10, 14], "functions that call each other");
        let refused = hits(&needed.replace("outer(&mut s, 1).unwrap()", "assert!(outer(&mut s, 1).is_err())"));
        assert!(refused.is_empty(), "the test expects the error of functions that call each other: {refused:?}");
        let uncalled = "pub fn seed(s: &mut Session, again: bool) -> Result<()> {\n    if again {\n        seed(s, false)?;\n    }\n    \
                        s.execute(\"text.setFormat\", &json!({\"tracking\": 1}))?;\n    Ok(())\n}\n";
        assert_eq!(hits(uncalled).len(), 1, "a function that only other files and itself call");
    }

    #[test]
    fn an_error_is_followed_from_a_return_and_from_a_branch() {
        let run = "s.execute(\"text.setFormat\", &json!({\"tracking\": 1}))";
        let found = |body: &str, test: &str| {
            let body = body.replace("RUN", run);
            hits(&format!("fn seed(s: &mut Session, n: u8) -> Result<Value> {{\n    {body}\n}}\n#[test]\nfn t() {{\n    {test}\n}}\n")).len()
        };
        for body in [
            "return RUN;",
            "if n > 0 {\n        return RUN;\n    }\n    other(s)",
            "match n {\n        0 => return RUN,\n        _ => {}\n    }\n    other(s)",
            "if n > 0 { RUN } else { other(s) }",
            "if n < 2 { other(s) } else if let Some(n) = next(n) { step(n); RUN } else if n < 4 { other(s) } else { last(s) }",
            "if n < 2 { other(s) } else { step(n); RUN }",
            "match n {\n        0 => RUN,\n        _ => other(s),\n    }",
            "match n {\n        0 => other(s),\n        _ => RUN\n    }",
            "match n {\n        n if n < 3 => {\n            step(n);\n            RUN\n        }\n        _ => other(s),\n    }",
            "match n {\n        0 => if ready(s) { RUN } else { other(s) },\n        _ => other(s),\n    }",
            "return if n > 0 { RUN } else { other(s) };",
            "return match n {\n        0 => RUN,\n        _ => other(s),\n    };",
            "{\n        step(n);\n        RUN\n    }",
        ] {
            assert_eq!(found(body, "seed(&mut s, 1).unwrap();"), 1, "{body}");
            assert_eq!(found(body, "assert!(seed(&mut s, 1).is_err());"), 0, "the test expects the error: {body}");
        }
        for body in [
            // The error goes to a local or to a closure's caller.
            "let run = if n > 0 { RUN } else { other(s) };\n    check(run)",
            "let run = match n {\n        0 => RUN,\n        _ => other(s),\n    };\n    check(run)",
            "check(|s| {\n        return RUN;\n    })",
            "check(|s| if n > 0 { RUN } else { other(s) })",
            "if RUN.is_err() {\n        return other(s);\n    }\n    other(s)",
            "return Ok(json!([RUN.is_ok()]));",
            "keep(match n {\n        0 => RUN,\n        _ => other(s),\n    })",
            "let kept = Kept { run: RUN };\n    check(kept)",
        ] {
            assert_eq!(found(body, "seed(&mut s, 1).unwrap();"), 0, "{body}");
        }
        // The parameters come from the test, and the run is in a branch.
        let given = "fn put(s: &mut Session, id: &str, p: Value) -> Result<Value> {\n    match s.ready() {\n        false => other(s),\n        true => s.execute(id, &p),\n    }\n}\n\
                     #[test]\nfn t() {\n    put(&mut s, \"text.setFormat\", json!({\"tracking\": 1})).unwrap();\n}\n";
        assert_eq!(hits(given).len(), 1);
        assert_eq!(hits(&given.replace(".unwrap()", ".unwrap_err()")).len(), 0);
    }

    #[test]
    fn functions_that_only_other_files_start_need_the_run_to_succeed() {
        let run = "s.execute(\"text.setFormat\", &json!({\"tracking\": 1}))?;";
        let seed = format!(
            "pub fn seed(s: &mut Session, n: u8) -> Result<()> {{\n    {run}\n    if n > 0 {{\n        again(s, n - 1)?;\n    }}\n    Ok(())\n}}\n"
        );
        let again = "fn again(s: &mut Session, n: u8) -> Result<()> {\n    seed(s, n)\n}\n";
        assert_eq!(hits(&format!("{seed}{again}")).len(), 1, "two functions that call each other");
        let third = format!("{seed}{}fn more(s: &mut Session, n: u8) -> Result<()> {{\n    seed(s, n)\n}}\n", again.replace("seed(", "more("));
        assert_eq!(hits(&third).len(), 1, "three functions");
        let inner = format!("fn inner(s: &mut Session) -> Result<()> {{\n    {run}\n    Ok(())\n}}\n{}{again}", seed.replace(run, "inner(s)?;"));
        assert_eq!(hits(&inner).len(), 1, "a function that they call");
        for (test, count) in [("assert!(again(&mut s, 1).is_err());", 0), ("again(&mut s, 1).unwrap();", 1)] {
            let src = format!("{seed}{again}#[test]\nfn t() {{\n    {test}\n}}\n");
            assert_eq!(hits(&src).len(), count, "a test of the file calls them: {test}");
        }
        let refused = again.replace("    seed(s, n)\n", "    assert!(seed(s, n).is_err());\n    Ok(())\n");
        assert_eq!(hits(&format!("{seed}{refused}")).len(), 0, "one of them expects the error of the other");
    }

    #[test]
    fn the_hit_is_on_the_key_and_takes_a_reason() {
        let src = "#[test]\nfn t() {\ns.execute(\n    \"text.setFormat\",\n    &json!({\n        \"tracking\": 100\n    }),\n)\n.unwrap();\n}\n";
        let found = hits(src);
        assert_eq!(found.iter().map(|h| (h.line, h.test.as_str())).collect::<Vec<_>>(), [(6, "t")]);
        assert!(touches(&found[0], Some(&[6].into())), "the key");
        for (line, what) in [(3, "the call"), (4, "the id"), (9, "the `unwrap`")] {
            assert!(touches(&found[0], Some(&[line].into())), "{what}");
        }
        for (line, what) in [(2, "the line above"), (10, "the line below")] {
            assert!(!touches(&found[0], Some(&[line].into())), "{what}");
        }
        let helper = "fn set(s: &mut Session, p: Value) {\n    s.execute(\"text.setFormat\", &p)\n        .unwrap();\n}\n#[test]\nfn t() {\n    set(&mut s, json!({\"tracking\": 1}));\n}\n";
        let through = hits(helper);
        assert_eq!(through.iter().map(|h| h.line).collect::<Vec<_>>(), [7]);
        assert_eq!([1, 2, 3, 4].map(|line| touches(&through[0], Some(&[line].into()))), [false, true, true, false], "the run in the function");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("unlisted-param") && failed.contains("the command that takes the parameter"), "{failed}");
        let allowed = src.replace("        \"tracking\"", "        // test-lint: allow unlisted-param the key changes nothing\n        \"tracking\"");
        assert_ne!(src, allowed);
        assert!(hits(&allowed).is_empty());
    }
}
