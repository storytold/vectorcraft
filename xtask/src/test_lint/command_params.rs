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

use std::collections::{BTreeSet, HashMap};

use super::command_specs::{self, Spec};
use super::flow::{Callable, Source, Span, arguments, callables, calls_of, holder, is_method, path_start, receiver, source, unborrowed, unnamed};
use super::shared_process::use_tree;
use super::{
    File, Hit, Rule, calls_at, contains, effect_params, enclosing_open, in_regions, is_ident, mask, matching, norm, parallel, skip_turbofish,
    skip_ws, split_args, statement_end, statement_start, unescape, words,
};

/// The engine's own reader of a params text.
#[path = "../../../crates/engine/src/cmd/params/text.rs"]
mod text;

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
    /// The keys of the `params` of each effect.
    effects: Params,
    /// The functions of other files that run a command for each file, by the name it calls them by.
    helpers: HashMap<String, Vec<Helper>>,
}

/// A function that runs a command, or adds an effect, with one of its parameters, and that panics when
/// it is refused.
#[derive(Clone)]
struct Helper {
    name: String,
    of: Of,
    id: Given<String>,
    /// The parameter that holds the keys.
    keys: usize,
}

/// What takes the keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Of {
    Command,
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
    /// Whether each of its keys is a string literal.
    pub(super) whole: bool,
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
    Neither,
}

/// A call that runs a command.
struct Call {
    at: usize,
    /// Whether what it calls panics when the command is refused.
    panics: bool,
    way: Vec<Step>,
}

/// A run of a command in a function that is given the id or the keys, by the function's index.
struct Run {
    call: Call,
    callee: usize,
    of: Of,
    id: Given<String>,
    keys: Given<Keys>,
    fails: Fails,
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
}

/// The calls of each function, by its index: where each is, and its arguments.
type Calls = HashMap<usize, Vec<(usize, Vec<Span>)>>;

/// The keys of the commands that `files` declare.
pub(super) fn listed(files: &[(String, String)]) -> Params {
    keys_of(&command_specs::specs(files).1)
}

/// The keys of the commands of `specs`.
pub(super) fn keys_of(specs: &[Spec]) -> Params {
    let mut texts = HashMap::new();
    for spec in specs {
        texts.entry(spec.id.as_str()).or_insert(spec.text.as_str());
    }
    texts.iter().filter_map(|(id, text)| Some(((*id).to_owned(), accepted(&texts, text, 0)?))).collect()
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
        let shared: HashMap<&str, Vec<Helper>> =
            files.iter().map(|(path, _)| path.as_str()).zip(parallel::map(&files, |(path, src)| shared(path, src))).collect();
        let mut helpers = HashMap::new();
        for ((path, _), named) in users.iter().zip(&named) {
            let given = |named: &NamedFile| -> Vec<(String, Helper)> {
                let all = shared.get(named.path.as_str()).into_iter().flatten();
                let as_named = |helper: &Helper| match &named.item {
                    None => Some(helper.clone()),
                    Some((name, item)) => (helper.name == *item).then(|| Helper { name: name.clone(), ..helper.clone() }),
                };
                all.filter_map(as_named).map(|helper| (named.path.clone(), helper)).collect()
            };
            let found: Vec<(String, Helper)> = named.iter().flat_map(given).collect();
            let one = |(path, helper): &&(String, Helper)| found.iter().all(|(other, seen)| seen.name != helper.name || other == path);
            let own: Vec<Helper> = found.iter().filter(one).map(|(_, helper)| helper.clone()).collect();
            if !own.is_empty() {
                helpers.insert(path.clone(), own);
            }
        }
        Known { commands: listed(declaring), effects: effect_params::listed(declaring), helpers }
    }

    /// How many effects have keys that the rule checks.
    pub(super) fn effects(&self) -> usize {
        self.effects.len()
    }

    /// Whether the file can run a command.
    pub(super) fn concerns(&self, path: &str, src: &str) -> bool {
        self.helpers.contains_key(path) || runs_commands(src.as_bytes())
    }

    fn keys(&self, of: Of, id: &str) -> Option<&BTreeSet<String>> {
        match of {
            Of::Command => self.commands.get(id),
            Of::Effect => self.effects.get(id),
        }
    }
}

/// A file whose functions another one can call by their name: all of them, or one item by a name of its own.
struct NamedFile {
    path: String,
    item: Option<(String, String)>,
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
        found.push(NamedFile { path: parts.join("/"), item: None });
    }
    for at in words(&m, b"use", 0, m.len()) {
        let mut items = vec![];
        use_tree(&m, (at + "use".len(), statement_end(&m, at)), &[], &mut items);
        for (name, item) in items {
            let [first, modules @ .., last] = &item[..] else { continue };
            let Some(library) = first.strip_prefix("vectorcraft_").filter(|_| name != "*" && !modules.is_empty()) else { continue };
            let path = format!("crates/{}/src/{}.rs", library.replace('_', "-"), modules.join("/"));
            found.push(NamedFile { path, item: Some((name, last.clone())) });
        }
    }
    found
}

/// The functions of the file that run a command for the files that include it or import them.
fn shared(path: &str, src: &str) -> Vec<Helper> {
    let file = File::new(path, src);
    let all = callables(&file.m);
    let runs = Walk::of(&file, &all, &[]).runs;
    let alone = |callee: usize| all.iter().filter(|c| c.scope.is_none() && c.name == all[callee].name).count() == 1;
    let mut found: Vec<Helper> = vec![];
    for run in runs.iter().filter(|run| run.fails == Fails::Test && all[run.callee].scope.is_none() && !is_method(&all[run.callee])) {
        let Given::Param(keys) = run.keys else { continue };
        let others = runs.iter().filter(|other| other.callee == run.callee && other.keys == run.keys);
        let one = others.clone().all(|other| other.of == run.of && other.id == run.id);
        let name = &all[run.callee].name;
        if one && alone(run.callee) && !found.iter().any(|seen| seen.name == *name && seen.of == run.of && seen.id == run.id && seen.keys == keys) {
            found.push(Helper { name: name.clone(), of: run.of, id: run.id.clone(), keys });
        }
    }
    found
}

/// The runs of a file, from the calls that take the id and the parameters to the ones that write them.
struct Walk<'a> {
    file: &'a File<'a>,
    all: &'a [Callable],
    calls: Calls,
    runs: Vec<Run>,
    ready: Vec<Ready>,
}

impl<'a> Walk<'a> {
    fn of(file: &'a File<'a>, all: &'a [Callable], helpers: &[Helper]) -> Walk<'a> {
        let m = &file.m;
        let mut walk = Walk { file, all, calls: Calls::new(), runs: vec![], ready: vec![] };
        let helpers: Vec<&Helper> = helpers.iter().filter(|helper| !all.iter().any(|c| c.name == helper.name)).collect();
        for (at, name, method) in calls_at(m, 0, m.len()) {
            let direct = method && RUNS.contains(&name.as_str());
            let called: Vec<&&Helper> = helpers.iter().filter(|helper| !method && helper.name == name && path_start(m, at) == at).collect();
            if !direct && called.is_empty() || !in_regions(&file.regions, at) {
                continue;
            }
            let args = arguments(m, at);
            if direct {
                let [id, given] = args[..] else { continue };
                walk.give(Call { at, panics: false, way: vec![] }, Of::Command, walk.id(id), given);
            }
            for helper in called {
                let id = match &helper.id {
                    Given::Written(id) => Some((None, Given::Written(id.clone()))),
                    Given::Param(index) => args.get(*index).and_then(|&arg| walk.id(arg)),
                };
                let Some(&given) = args.get(helper.keys) else { continue };
                walk.give(Call { at, panics: true, way: vec![] }, helper.of, id, given);
            }
        }
        let mut next = 0;
        while next < walk.runs.len() {
            walk.follow(next);
            next += 1;
        }
        walk
    }

    /// Adds the runs that the call makes with the parameters `given`: the command itself, and the effect
    /// that it adds.
    fn give(&mut self, call: Call, of: Of, id: Option<Held<String>>, given: Span) {
        let Some(id) = id else { return };
        if of == Of::Command && matches!(&id.1, Given::Written(id) if EFFECT_COMMANDS.contains(&id.as_str())) {
            let fields = self.object(given).map_or(vec![], |object| object.fields);
            let value = |name: &str| fields.iter().find(|field| field.name == name).map(|field| field.value);
            if let (Some(effect), Some(params)) = (value("effect").or_else(|| value("id")), value("params")) {
                let call = Call { at: call.at, panics: call.panics, way: call.way.clone() };
                self.give(call, Of::Effect, self.id(effect), params);
            }
        }
        let keys = match self.object(given) {
            Some(object) => (None, Given::Written(object.fields.into_iter().map(|field| (field.at, field.name)).collect())),
            None => match parameter(&self.file.m, self.all, given) {
                Some((own, index)) => (Some(own), Given::Param(index)),
                None => return,
            },
        };
        self.add(call, of, id, keys);
    }

    fn add(&mut self, call: Call, of: Of, (of_id, id): Held<String>, (of_keys, keys): Held<Keys>) {
        let (m, at) = (&self.file.m, call.at);
        let Some(callee) = of_keys.or(of_id) else {
            let (Given::Written(id), Given::Written(keys)) = (id, keys) else { return };
            let followed = if call.panics { Some(vec![]) } else { must_succeed(self.file, self.all, &mut self.calls, at) };
            if let Some(followed) = followed {
                self.ready.push(Ready { call, of, id, keys, followed });
            }
            return;
        };
        if of_id.is_some_and(|of_id| of_id != callee) {
            return;
        }
        let fails = match holder(self.all, at).filter(|&own| own == callee) {
            _ if call.panics || unwraps(m, at) => Fails::Test,
            Some(own) if gives_error(m, self.all, own, at) => Fails::Caller,
            _ => Fails::Neither,
        };
        self.runs.push(Run { call, callee, of, id, keys, fails });
    }

    /// Adds what the callers of the function around a run give it.
    fn follow(&mut self, index: usize) {
        let run = &self.runs[index];
        if run.fails == Fails::Neither || run.call.way.len() >= MAX_WAY {
            return;
        }
        let (of, id, keys, panics, way) = (run.of, run.id.clone(), run.keys.clone(), run.fails == Fails::Test, run.call.way.clone());
        let (file, all, callee) = (self.file, self.all, run.callee);
        let callers = self.calls.entry(callee).or_insert_with(|| calls_of(file, all, callee)).clone();
        for (at, args) in callers {
            let id = match &id {
                Given::Written(id) => Some((None, Given::Written(id.clone()))),
                Given::Param(index) => args.get(*index).and_then(|&arg| self.id(arg)),
            };
            let given = match &keys {
                Given::Param(index) => args.get(*index).copied(),
                Given::Written(_) => None,
            };
            let call = Call { at, panics, way: way.iter().cloned().chain([Step { run: index, at, args }]).collect() };
            match (&keys, given, id) {
                (Given::Written(keys), _, Some(id)) => self.add(call, of, id, (None, Given::Written(keys.clone()))),
                (Given::Param(_), Some(given), id) => self.give(call, of, id, given),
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

    /// The keys of a run that no other run of the functions on its way takes. A function can give the
    /// parameters to the command that takes them: `match kind { … }`.
    fn untaken(&self, known: &Known, ready: &Ready) -> Keys {
        let mut keys = ready.keys.clone();
        for step in &ready.call.way {
            let run = &self.runs[step.run];
            let same = |other: &Run| matches!((&other.keys, &run.keys), (Given::Param(a), Given::Param(b)) if a == b);
            let others = self.runs.iter().enumerate().filter(|&(i, other)| i != step.run && other.callee == run.callee && same(other));
            for (_, other) in others {
                let id = match &other.id {
                    Given::Written(id) => Some(id.clone()),
                    Given::Param(index) => step.args.get(*index).and_then(|&arg| self.text(arg)),
                };
                let listed = id.and_then(|id| known.keys(other.of, &id));
                keys.retain(|(_, key)| listed.is_some_and(|listed| !listed.contains(key)));
            }
        }
        keys
    }
}

pub(super) fn hits(file: &File, known: &Known) -> Vec<Hit> {
    let helpers = known.helpers.get(file.path).map(Vec::as_slice).unwrap_or_default();
    if known.commands.is_empty() || !runs_commands(&file.m) && helpers.is_empty() {
        return vec![];
    }
    let all = callables(&file.m);
    let walk = Walk::of(file, &all, helpers);
    // One key can reach several runs: a change of any of them counts.
    let mut hits: Vec<(usize, Hit)> = vec![];
    for ready in &walk.ready {
        let (id, at) = (&ready.id, ready.call.at);
        let Some(listed) = known.keys(ready.of, id) else { continue };
        let way = ready.call.way.iter().flat_map(|step| [step.at, walk.runs[step.run].call.at]);
        let gates: Vec<usize> = way.chain([at]).chain(ready.followed.iter().copied()).flat_map(|at| lines_of(file, at)).collect();
        for (key_at, key) in walk.untaken(known, ready).into_iter().filter(|(_, key)| !listed.contains(key)) {
            if let Some((_, seen)) = hits.iter_mut().find(|(seen, _)| *seen == key_at) {
                seen.gates.extend(&gates);
                continue;
            }
            let note = match ready.of {
                Of::Command => format!("the params text of `{id}` does not list `{key}`"),
                Of::Effect => format!("the effect `{id}` does not take `{key}`"),
            };
            let mut hit = file.hit(key_at, Rule::UnlistedParam, file.test_at(at), note);
            hit.gates.extend(&gates);
            hits.push((key_at, hit));
        }
    }
    hits.into_iter().map(|(_, hit)| hit).collect()
}

/// The lines of the call at `at`, up to the `.` or the `?` after it.
fn lines_of(file: &File, at: usize) -> std::ops::RangeInclusive<usize> {
    let end = after(&file.m, at).filter(|&next| matches!(file.m.get(next), Some(b'.' | b'?')));
    let end = end.or_else(|| arguments(&file.m, at).last().map(|&(_, to)| to)).unwrap_or(at);
    file.lines.of(at)..=file.lines.of(end)
}

/// Where the code after the call whose name starts at `at` starts.
fn after(m: &[u8], at: usize) -> Option<usize> {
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
    let m = &file.m;
    // The calls that the error can go through, each once, and the pairs of a call and a caller of the
    // function around it. Two paths can meet in one caller, and functions can call each other.
    let (mut reached, mut steps) = (vec![at], vec![]);
    let mut fails = vec![];
    let mut next = 0;
    while let Some(&at) = reached.get(next) {
        next += 1;
        if unwraps(m, at) {
            fails.push(at);
            continue;
        }
        let Some(own) = holder(all, at).filter(|&own| gives_error(m, all, own, at)) else { continue };
        let callers = calls.entry(own).or_insert_with(|| calls_of(file, all, own)).iter().map(|&(at, _)| at);
        // A call of the function in itself gives the error to the same callers.
        let callers: Vec<usize> = callers.filter(|&at| holder(all, at) != Some(own) || unwraps(m, at)).collect();
        // A test, or a function that only other files call, also through functions that call each other.
        let test = || file.tests.iter().any(|t| t.open == all[own].body.0);
        if callers.is_empty() && (asks(m, at) || test()) || !callers.is_empty() && asks(m, at) && starts_elsewhere(file, all, calls, own) {
            fails.push(at);
        }
        for caller in callers {
            steps.push((at, caller));
            if !reached.contains(&caller) {
                reached.push(caller);
            }
        }
    }
    // Back from the calls that fail a test to the ones that lead to them.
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
        let Some(open) = enclosing_open(m, from).filter(|&open| m[open] == b'{') else { return false };
        let (Some(end), Some(start)) = (matching(m, open), block_start(m, open)) else { return false };
        (from, next) = (start, skip_ws(m, end + 1));
        while words(m, b"else", next, m.len().min(next + "else".len())) == [next] {
            let mut open = next;
            while !matches!(m.get(open), None | Some(b'{')) {
                open = if matches!(m[open], b'(' | b'[') { matching(m, open).map_or(m.len(), |close| close + 1) } else { open + 1 };
            }
            let Some(end) = matching(m, open) else { return false };
            next = skip_ws(m, end + 1);
        }
    }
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
        b"unwrap_or_else" => arguments(m, from).first().is_some_and(|&(from, to)| contains(&m[from..to], b"panic!")),
        _ => false,
    }
}

/// Whether the block at `open` is a `match` on the call at `at` that panics in its only `Err(…)` arm.
fn panics_on_error(m: &[u8], at: usize, open: usize) -> bool {
    let start = statement_start(m, 0, at);
    let on_call = |from: &usize| m[from + "match".len()..at].iter().all(|&c| is_ident(c) || c == b'.' || c.is_ascii_whitespace());
    let Some(close) = words(m, b"match", start, at).last().filter(|from| on_call(from)).and_then(|_| matching(m, open)) else { return false };
    let arms = split_args(m, open + 1, close).into_iter().map(|(from, to)| m[from..to].trim_ascii_start());
    let errors: Vec<&[u8]> = arms.filter(|arm| !arm.starts_with(b"Ok(") && !arm.is_empty()).collect();
    matches!(errors[..], [error] if error.starts_with(b"Err(") && contains(error, b"panic!"))
}

/// The function whose parameter `arg` is, and the index of the parameter.
fn parameter(m: &[u8], all: &[Callable], arg: Span) -> Option<(usize, usize)> {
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
    words(m, b"mut", statement_start(m, 0, value.0), value.0).is_empty().then_some(value)
}

/// The keys written in the object of a `json!`, with where each is. `None` for another expression.
pub(super) fn keys(file: &File, arg: Span) -> Option<Keys> {
    let object = object(file.src, &file.m, arg, false)?;
    Some(object.fields.into_iter().map(|field| (field.at, field.name)).collect())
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
    let fields: Vec<Field> = entries.iter().filter_map(|&entry| field(entry)).collect();
    Some(Object { whole: fields.len() == entries.len(), fields })
}

/// The keys that a text lists in its object, without the ones that a `…` entry stands for.
pub(super) fn listed_keys(text: &str) -> Option<BTreeSet<String>> {
    Some(text::doc_keys(text).ok()?.keys.into_iter().map(str::to_owned).collect())
}

/// The value of `arg` when it is a string literal and nothing else.
fn literal(src: &[u8], m: &[u8], arg: Span) -> Option<String> {
    let (from, to) = unborrowed(m, arg);
    let inside = m[from..to].strip_prefix(b"\"")?.strip_suffix(b"\"")?;
    (!inside.contains(&b'"')).then(|| unescape(&String::from_utf8_lossy(&src[from + 1..to - 1])))
}

/// Every key that a command with this params text takes, or `None` when it takes others too or the
/// text does not read: `accepted` of `crates/engine/src/cmd/params.rs`.
fn accepted(texts: &HashMap<&str, &str>, text: &str, depth: usize) -> Option<BTreeSet<String>> {
    let read = text::doc_keys(text).ok()?;
    let mut keys: BTreeSet<String> = read.keys.into_iter().map(str::to_owned).collect();
    for entry in read.more {
        let named: Vec<&str> = text::named_ids(entry).filter_map(|id| texts.get(id).copied()).collect();
        if named.is_empty() || depth > MAX_DEPTH {
            return None;
        }
        for text in named {
            keys.extend(accepted(texts, text, depth + 1)?);
        }
    }
    Some(keys)
}

#[cfg(test)]
mod tests {
    use super::super::command_reads::source_of;
    use super::super::effect_params::tests::CATALOG;
    use super::super::{Ctx, finish, lint_file, touches};
    use super::{Known, Params, listed, text};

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
            format!("let p = json!({{\"tracking\": 1}});\nlet p = json!({{\"align\": 1}});\n{run}"),
            format!("let p = json!({{\"tracking\": 1}});\nlet p = only_listed(p);\n{run}"),
            format!("let p = json!({{\"tracking\": 1}});\n{}", run.replace("unwrap", "unwrap_err")),
        ] {
            assert_eq!(notes(&body), [""; 0], "{body}");
        }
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
            // The error goes to a local, to a closure's caller or nowhere.
            "let run = if n > 0 { RUN } else { other(s) };\n    check(run)",
            "let run = match n {\n        0 => RUN,\n        _ => other(s),\n    };\n    check(run)",
            "check(|s| {\n        return RUN;\n    })",
            "check(|s| if n > 0 { RUN } else { other(s) })",
            "if RUN.is_err() {\n        return other(s);\n    }\n    other(s)",
            "return Ok(json!([RUN.is_ok()]));",
            "let _ = RUN;\n    other(s)",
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
