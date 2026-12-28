//! The `thread-spawn` rule finds thread starts that can panic.
//!
//! `std::thread::spawn` and the `spawn` of a `std::thread::Scope` panic when the system refuses the
//! thread, which it does when the process or the user has too many of them or memory runs out. The
//! `spawn` and `spawn_scoped` of `std::thread::Builder` return the error, so the code can do the work on
//! its own thread or report that it cannot.
//!
//! In code that ships, the rule finds calls and references to `std::thread::spawn` and
//! `Scope::spawn`, including through imports in inline modules. It finds method calls on a scope
//! from `std::thread::scope`, a parameter or a local typed as `std::thread::Scope`, or a local that
//! holds one.
//!
//! Code under a `cfg` that only `test` or a feature for tests turns on, such as
//! `any(test, feature = "test-access")`, does not ship. Code under `any(test, windows)` does.
//!
//! The rule reads the code of each build by itself, without what its `cfg`s leave out: for Linux,
//! FreeBSD, macOS, Windows and the web, with each feature on and off ([`builds`]).
//!
//! The rule skips scopes stored in fields, untyped parameters of named closures, qualified types
//! such as `<Scope<'_, '_>>::spawn`, paths that start with `crate::`, and re-exports from other files.

use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet};

use super::flow::{Callable, Source, Span, binding, callables, path_start, plain_let, receiver, unborrowed};
use super::loops::shipped;
use super::name_scopes::binders;
use super::reach::param_spans;
use super::shared_process::type_head;
use super::{
    CI_TARGETS, CfgSpan, File, Hit, PLATFORM_TARGETS, Rule, Target, angle_end, blank, cfg_expr_value, cfg_key_value, cfg_spans_of,
    cfg_value_in_build, closure_params_end, contains, enclosing_block, inline_module_name, is_ident, matching, norm, norm_words, pattern_binds,
    pattern_places, shadow_binding, skip_turbofish, skip_ws, statement_end, stringify_args, use_leaves, words,
};

const SPAWN: &str = "std::thread::spawn";
const SCOPE: &str = "std::thread::scope";
const SCOPE_TYPE: &str = "std::thread::Scope";

/// How many imports, modules or locals a name is followed through.
const STEPS: usize = 8;

/// How many features of one file are tried in every combination ([`builds`]).
const COMBINED: usize = 8;

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !contains(&file.m, b"spawn") || !contains(&file.m, b"thread") {
        return vec![];
    }
    let Some(mut m) = shipped(file, module_cfgs) else { return vec![] };
    for (open, close) in stringify_args(&m, 0, m.len()) {
        blank(&mut m, open + 1, close);
    }
    let mut cfgs = cfg_spans_of(&file.m, file.src, true);
    cfgs.extend(module_cfgs.iter().cloned().map(|pred| CfgSpan { pred, at: 0, end: 0, span: (0, m.len()) }));
    // One start can be in several builds.
    let found: BTreeMap<usize, &str> = builds(&m, &cfgs).flat_map(|code| starts(&code)).collect();
    found
        .into_iter()
        .map(|(at, call)| {
            let note = format!("`{call}` panics when the system can start no more threads");
            Hit { column: file.lines.column(at), ..file.hit(at, Rule::ThreadSpawn, "", note) }
        })
        .collect()
}

/// Where the code `m` of one build starts threads, and the function of the standard library that each
/// one uses.
fn starts(m: &[u8]) -> Vec<(usize, &'static str)> {
    let names = Names { m, imports: imports(m), all: OnceCell::new() };
    // An import can rename what another one renamed: `use std::thread::spawn as start; use self::start as launch;`.
    let mut spawns = BTreeSet::from(["spawn"]);
    loop {
        let renamed = names.imports.iter().filter(|i| i.path.last().is_some_and(|last| spawns.contains(last.as_str())));
        let more: Vec<&str> = renamed.map(|i| i.name.as_str()).filter(|name| !spawns.contains(name)).collect();
        if more.is_empty() {
            break;
        }
        spawns.extend(more);
    }
    let mut found = vec![];
    for name in spawns {
        for at in words(m, name.as_bytes(), 0, m.len()) {
            found.extend(names.starts(name, at).map(|call| (at, call)));
        }
    }
    found
}

/// Whether `atom` of a `cfg` predicate is `test` or a feature for tests, whose name can be any string literal.
fn is_test_atom(atom: &str) -> bool {
    let (key, value) = cfg_key_value(atom);
    atom == "test" || (key == "feature" && value.split(['-', '_']).any(|word| matches!(word, "test" | "testing")))
}

/// A name that a `use` brings in.
pub(super) struct Import {
    /// The brace of the block or the module that holds the `use`; `None` at the top of the file.
    pub(super) block: Option<usize>,
    /// `*` for every name of the path.
    pub(super) name: String,
    /// Path segments, with a leading `::` in `absolute` and a trailing `*` in `name`.
    pub(super) path: Vec<String>,
    /// Whether the path starts with `::`, so that its first name is always a crate.
    pub(super) absolute: bool,
    /// The `use` statement.
    pub(super) span: Span,
}

/// A target with its `target_vendor` and its `target_env`.
struct System {
    target: Target,
    vendor: &'static str,
    env: &'static str,
}

/// Linux, FreeBSD, macOS, Windows with Windows 7, and the web.
fn systems() -> Vec<System> {
    const LINUX_AARCH64: Target = Target { os: "linux", family: "unix", arch: "aarch64" };
    const WEB: Target = Target { os: "unknown", family: "wasm", arch: "wasm32" };
    let targets = CI_TARGETS.iter().chain(PLATFORM_TARGETS.iter().map(|(_, target)| target)).chain([&LINUX_AARCH64, &WEB]);
    let of = |target: &Target| {
        let kinds: &[(&'static str, &'static str)] = match target.os {
            "linux" => &[("unknown", "gnu"), ("unknown", "musl")],
            "macos" => &[("apple", "")],
            "windows" => &[("pc", "msvc"), ("pc", "gnu"), ("win7", "msvc"), ("win7", "gnu")],
            _ => &[("unknown", "")],
        };
        kinds.iter().map(|&(vendor, env)| System { target: *target, vendor, env }).collect::<Vec<_>>()
    };
    targets.flat_map(of).collect()
}

/// The code `m` in each build for the [`systems`], with spaces for what the `cfgs` leave out there.
/// Builds with the same code count once.
///
/// Features, and other settings whose values the system does not tell, are on and off in every
/// combination. A file with more than [`COMBINED`] of them is read once for each system, with all the code
/// that they can turn on.
pub(super) fn builds(m: &[u8], cfgs: &[CfgSpan]) -> impl Iterator<Item = Vec<u8>> {
    let mut left_out = BTreeSet::new();
    for system in &systems() {
        let open: BTreeSet<_> = cfgs.iter().flat_map(|cfg| open_settings(&cfg.pred, system)).collect();
        let open: Vec<_> = open.into_iter().collect();
        let combined = if open.len() <= COMBINED { open.len() } else { 0 };
        for on in 0..1usize << combined {
            let chosen = |atom: &str| open[..combined].binary_search(&cfg_key_value(atom)).ok().map(|i| (on >> i) & 1 == 1);
            let is_off = |cfg: &CfgSpan| cfg_expr_value(&cfg.pred, &|atom| atom_in_build(atom, system).or_else(|| chosen(atom))) == Some(false);
            left_out.insert(cfgs.iter().map(is_off).collect::<Vec<bool>>());
        }
    }
    left_out.into_iter().map(move |off| {
        let mut code = m.to_vec();
        for (cfg, _) in cfgs.iter().zip(off).filter(|(_, off)| *off) {
            blank(&mut code, cfg.span.0, cfg.span.1 + 1);
        }
        code
    })
}

/// The settings in a `cfg` predicate whose values the system does not tell: each key and its value.
fn open_settings<'a>(pred: &'a str, system: &System) -> Vec<(&'a str, String)> {
    let open = RefCell::new(vec![]);
    cfg_expr_value(pred, &|atom| {
        let value = atom_in_build(atom, system);
        if value.is_none() {
            open.borrow_mut().push(cfg_key_value(atom));
        }
        value
    });
    open.into_inner()
}

/// The value of `atom` of a `cfg` predicate in a build for `system` that ships, which has no feature for
/// tests; `None` when the system does not tell it. The shared evaluator assumes 64-bit targets, and the
/// web build uses 32-bit pointers.
fn atom_in_build(atom: &str, system: &System) -> Option<bool> {
    if is_test_atom(atom) {
        return Some(false);
    }
    let (key, value) = cfg_key_value(atom);
    match key {
        "target_pointer_width" if system.target.arch == "wasm32" => Some(value == "32"),
        "target_vendor" => Some(value == system.vendor),
        "target_env" => Some(value == system.env),
        "target_endian" => Some(value == "little"),
        _ => cfg_value_in_build(atom, &system.target, false),
    }
}

/// The names that the `use` statements of the code `m` bring in.
pub(super) fn imports(m: &[u8]) -> Vec<Import> {
    let mut out = vec![];
    for at in words(m, b"use", 0, m.len()) {
        let (from, end) = (skip_ws(m, at + "use".len()), statement_end(m, at));
        // `impl Trait + use<'a>` captures a lifetime.
        if from >= end || m[from] == b'<' {
            continue;
        }
        let block = around(m, at);
        for leaf in use_leaves(&norm_words(&m[from..end])) {
            let (source, alias) = leaf.split_once(" as ").map_or((leaf.as_str(), None), |(source, alias)| (source, Some(alias)));
            let (source, absolute) = source.strip_prefix("::").map_or((source, false), |path| (path, true));
            let mut path: Vec<String> = source.strip_suffix("::self").unwrap_or(source).split("::").map(str::to_owned).collect();
            let name = alias.map(str::to_owned).or_else(|| path.last().cloned()).unwrap_or_default();
            if name == "*" {
                path.pop();
            }
            out.push(Import { block, name, path, absolute, span: (at, end) });
        }
    }
    out
}

/// The brace of the block around `at`.
fn around(m: &[u8], at: usize) -> Option<usize> {
    enclosing_block(m, at).map(|(open, _)| open)
}

/// Whether `code` ends with `word` as a whole word.
pub(super) fn ends_with_word(code: &[u8], word: &str) -> bool {
    code.strip_suffix(word.as_bytes()).is_some_and(|before| !before.last().copied().is_some_and(is_ident))
}

/// What the names of a file stand for in one build.
struct Names<'a> {
    /// The code of the build.
    m: &'a [u8],
    imports: Vec<Import>,
    /// The functions and the named closures, read at the first lookup of a local.
    all: OnceCell<Vec<Callable>>,
}

impl Names<'_> {
    fn all(&self) -> &[Callable] {
        self.all.get_or_init(|| callables(self.m))
    }

    /// The function of the standard library that the `name` at `at` starts a thread with.
    fn starts(&self, name: &str, at: usize) -> Option<&'static str> {
        let m = self.m;
        let next = skip_turbofish(m, skip_ws(m, at + name.len()));
        let before = m[..at].trim_ascii_end();
        if before.ends_with(b".") && !before.ends_with(b"..") {
            let scoped = name == "spawn" && m.get(next) == Some(&b'(') && self.is_scope(receiver(m, at), STEPS);
            return scoped.then_some("Scope::spawn");
        }
        // A declaration, a macro, a lifetime, a field or a parameter with its type, and a module of that name.
        let declared = ["fn", "mod"].iter().any(|word| ends_with_word(before, word));
        let is_macro = m.get(next) == Some(&b'!') && m.get(next + 1) != Some(&b'=');
        if declared || is_macro || before.ends_with(b"'") || m.get(next) == Some(&b':') || self.imports.iter().any(|i| i.span.0 < at && at < i.span.1)
        {
            return None;
        }
        let from = path_start(m, at);
        if self.is((from, at + name.len()), SPAWN) {
            return (!self.declares(name, at)).then_some("std::thread::spawn");
        }
        let owner = m[from..at].strip_suffix(b"::").filter(|owner| name == "spawn" && !owner.is_empty())?;
        self.is((from, from + owner.len()), SCOPE_TYPE).then_some("Scope::spawn")
    }

    /// Whether the `name` at `at` is a new one in the pattern of a `let` or of a function's parameter:
    /// `let (spawn, count) = …`. [`Names::bound`] finds the names in other patterns.
    fn declares(&self, name: &str, at: usize) -> bool {
        let is_place = |(from, to): Span| from <= at && at < to && pattern_places(self.m, name.as_bytes(), from, to).contains(&at);
        binders(self.m).let_declares(name.as_bytes(), at)
            || self.all().iter().any(|own| own.span.0 < at && at < own.body.0 && self.parameters(own).into_iter().any(is_place))
    }

    /// Whether the path at `span` names the item `target`.
    fn is(&self, (from, to): Span, target: &str) -> bool {
        let text = norm(&self.m[from..to]);
        // `::std` always names the crate.
        if let Some(path) = text.strip_prefix("::") {
            return path == target;
        }
        let path: Vec<String> = text.split("::").map(str::to_owned).collect();
        // A local does not hide a type of the same name.
        let local = path.len() == 1 && target != SCOPE_TYPE && self.bound(&text, from).is_some();
        !local && self.leads(&path, around(self.m, from), target, STEPS, false)
    }

    /// What binds the local `name` at `at` ([`binding`]), also in the value of a `static` or a `const`, and
    /// in the pattern of a function's parameter.
    fn bound(&self, name: &str, at: usize) -> Option<(usize, Option<Source>)> {
        let local = binding(self.m, self.all(), name, at).or_else(|| {
            let from = shadow_binding(self.m, name, at)?;
            let given = self.m[from..].starts_with(b"let").then(|| plain_let(self.m, from)).flatten();
            Some((from, given.filter(|(own, _)| own == name).map(|(_, value)| Source::Let(value))))
        });
        let around = |own: &&Callable| own.scope.is_none() && own.body.0 <= at && at <= own.body.1;
        let function = self.all().iter().filter(around).max_by_key(|own| own.body.0);
        // `binding` reads a parameter that is one name.
        let pattern = function.filter(|own| local.as_ref().is_none_or(|(from, _)| *from < own.body.0));
        let binds = |&(from, to): &Span| pattern_binds(self.m, name.as_bytes(), from, to);
        match pattern.filter(|own| self.parameters(own).iter().any(binds)) {
            Some(own) => Some((own.body.0, None)),
            None => local,
        }
    }

    /// The pattern and the type of each parameter of `own`.
    fn parameters(&self, own: &Callable) -> Vec<Span> {
        parameter_list(self.m, own).map_or(vec![], |list| param_spans(self.m, list))
    }

    /// Follow imports and inline modules.
    /// A path already qualified by a module must find a name in that module.
    fn leads(&self, path: &[String], mut block: Option<usize>, target: &str, steps: usize, qualified: bool) -> bool {
        let (Some((first, rest)), Some(steps)) = (path.split_first(), steps.checked_sub(1)) else { return false };
        if first == "self" || first == "super" {
            let mut module = self.module(block);
            if first == "super" {
                // The module around the file is in another one.
                let Some(open) = module else { return false };
                module = self.module(around(self.m, open));
            }
            return self.leads(rest, module, target, steps, true);
        }
        // What a `*` import has to name for `path` to lead to the target: `std::thread` for `spawn`.
        let module = target.strip_suffix(&format!("::{}", path.join("::")));
        loop {
            let here = |i: &&Import| i.block == block;
            let mut named = self.imports.iter().filter(here).filter(|i| &i.name == first).peekable();
            if named.peek().is_some() {
                return named.any(|i| {
                    let full = [&i.path, rest].concat();
                    // The path in `use std;` starts at the crate, and so does the one in `use ::std::thread;`.
                    if i.absolute || i.path.first() == Some(first) {
                        full.join("::") == target
                    } else {
                        self.leads(&full, block, target, steps, false)
                    }
                });
            }
            if let Some(at) = self.declaration(first, block) {
                let open = skip_ws(self.m, at + first.len());
                return self.m.get(open) == Some(&b'{')
                    && inline_module_name(&self.m[..open]).is_some()
                    && self.leads(rest, Some(open), target, steps, true);
            }
            let mut every = self.imports.iter().filter(here).filter(|i| i.name == "*");
            let gives = |i: &Import| {
                if i.absolute {
                    return module == Some(i.path.join("::").as_str());
                }
                // `use workers::*;` of a module in this file gives what that module imports.
                if i.path.first().is_some_and(|first| self.declaration(first, block).is_some()) {
                    return self.leads(&[&i.path, path].concat(), block, target, steps, false);
                }
                module.is_some_and(|module| self.leads(&i.path, block, module, steps, false))
            };
            if every.clone().any(gives) {
                return true;
            }
            let Some(open) = block else { break };
            // A module sees the names of the one around it only through `use super::*`.
            if inline_module_name(&self.m[..open]).is_some() && !every.any(|i| i.path == ["super"]) {
                break;
            }
            block = around(self.m, open);
        }
        !qualified && path.join("::") == target
    }

    /// The brace of the module that holds `block`; `None` for the module that the file is.
    fn module(&self, mut block: Option<usize>) -> Option<usize> {
        while let Some(open) = block.filter(|&open| inline_module_name(&self.m[..open]).is_none()) {
            block = around(self.m, open);
        }
        block
    }

    /// The offset of a name declared in this block.
    fn declaration(&self, name: &str, block: Option<usize>) -> Option<usize> {
        let m = self.m;
        let (from, to) = block.map_or((0, m.len()), |open| (open, matching(m, open).unwrap_or(m.len())));
        words(m, name.as_bytes(), from, to).into_iter().find(|&at| {
            let before = m[..at].trim_ascii_end();
            ["fn", "mod", "type", "struct", "enum", "trait"].iter().any(|word| ends_with_word(before, word))
                && around(m, at) == block
                && type_head(m, at).is_none()
        })
    }

    /// Whether the expression at `span` is a local or a parameter that holds a scope of `std::thread::scope`.
    fn is_scope(&self, span: Span, steps: usize) -> bool {
        let m = self.m;
        let (from, to) = unborrowed(m, span);
        let Some(steps) = steps.checked_sub(1).filter(|_| from < to && m[from..to].iter().all(|&c| is_ident(c))) else { return false };
        let name = norm(&m[from..to]);
        match self.bound(&name, from) {
            // By the type that the `let` writes, or by the value.
            Some((start, Some(Source::Let(value)))) => {
                type_start(m, (start, value.0)).is_some_and(|at| self.is_scope_type(at)) || self.is_scope(value, steps)
            }
            Some((_, Some(Source::Param(own, index)))) => {
                let param = self.parameters(&self.all()[own]).get(index).copied();
                param.and_then(|param| type_start(m, param)).is_some_and(|at| self.is_scope_type(at))
            }
            // A closure that no `let` binds starts at its `|`.
            Some((pipe, None)) if m.get(pipe) == Some(&b'|') => self.gives_scope(pipe, &name),
            _ => false,
        }
    }

    /// Whether the closure whose parameters start at `pipe` gets a scope as its parameter `name`.
    fn gives_scope(&self, pipe: usize, name: &str) -> bool {
        let m = self.m;
        let Some(end) = closure_params_end(m, pipe, m.len()) else { return false };
        let params = param_spans(m, (pipe + 1, end));
        let is_named = |&(from, to): &Span| {
            let to = type_start(m, (from, to)).map_or(to, |at| at - 1);
            let pattern = norm_words(&m[from..to]);
            pattern.strip_prefix("mut ").unwrap_or(&pattern) == name
        };
        let Some(index) = params.iter().position(is_named) else { return false };
        if let Some(at) = type_start(m, params[index]) {
            return self.is_scope_type(at);
        }
        let before = m[..pipe].trim_ascii_end();
        let before = if ends_with_word(before, "move") { before[..before.len() - "move".len()].trim_ascii_end() } else { before };
        // The closure is the first argument of a call.
        let Some(callee) = before.strip_suffix(b"(").map(<[u8]>::trim_ascii_end) else { return false };
        // `scope::<_, ()>(…)`: the path ends before the generic arguments.
        let generics = callee.ends_with(b">").then(|| {
            let ends_here = |at: &usize| m[*at..].starts_with(b"::") && skip_turbofish(m, *at) == before.len() - 1;
            (0..callee.len()).rev().find(ends_here)
        });
        let callee = generics.flatten().map_or(callee, |at| &callee[..at]);
        let from = path_start(m, callee.len());
        index == 0 && from < callee.len() && !m[..from].trim_ascii_end().ends_with(b".") && self.is((from, callee.len()), SCOPE)
    }

    /// Whether the type at `at` is a scope or a reference to one: `&'scope Scope<'scope, '_>`.
    fn is_scope_type(&self, at: usize) -> bool {
        let m = self.m;
        let ident = |from: usize| m[from..].iter().take_while(|&&c| is_ident(c)).count();
        let mut from = skip_ws(m, at);
        loop {
            from = match m.get(from) {
                Some(b'&') => skip_ws(m, from + 1),
                Some(b'\'') => skip_ws(m, from + 1 + ident(from + 1)),
                _ if m[from.min(m.len())..].starts_with(b"mut ") => skip_ws(m, from + "mut ".len()),
                _ => break,
            };
        }
        let to = from + m[from.min(m.len())..].iter().take_while(|&&c| is_ident(c) || c == b':').count();
        from < to && self.is((from, to), SCOPE_TYPE)
    }
}

/// Just past the `:` between the pattern and the type of the parameter at `span`.
fn type_start(m: &[u8], (from, to): Span) -> Option<usize> {
    (from..to).find(|&at| m[at] == b':' && m.get(at + 1) != Some(&b':') && !m[..at].ends_with(b":")).map(|at| at + 1)
}

/// The parameters of a function or of a closure with a name, without the brackets around them.
pub(super) fn parameter_list(m: &[u8], own: &Callable) -> Option<Span> {
    if own.scope.is_some() {
        let pipe = (own.span.0..own.body.0).find(|&at| m[at] == b'|')?;
        return Some((pipe + 1, own.body.0));
    }
    let after = skip_ws(m, skip_ws(m, own.span.0 + "fn".len()) + own.name.len());
    let list = if m.get(after) == Some(&b'<') { skip_ws(m, angle_end(m, after)) } else { after };
    (m.get(list) == Some(&b'(')).then(|| matching(m, list)).flatten().map(|close| (list + 1, close))
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    fn hits_in(path: &str, src: &str, ctx: &Ctx) -> Vec<Hit> {
        lint_file(path, src, ctx).into_iter().filter(|h| h.rule.id() == "thread-spawn").collect()
    }

    fn lines(src: &str) -> Vec<usize> {
        hits_in("crates/x/src/load.rs", src, &Ctx::default()).iter().map(|h| h.line).collect()
    }

    #[test]
    fn a_start_that_can_panic_is_reported() {
        for (src, found) in [
            ("fn f() {\n    std::thread::spawn(read);\n    ::std::thread::spawn(read);\n}\n", vec![2, 3]),
            ("use std::thread;\nfn f() {\n    let t = thread::spawn(move || read());\n    thread::spawn::<_, ()>(read);\n}\n", vec![3, 4]),
            // Passed on as a value.
            ("use std::thread;\nfn f(jobs: Jobs) {\n    jobs.map(thread::spawn).collect()\n}\n", vec![3]),
            (
                "use std::{sync::Arc, thread::{self as workers, spawn as start}};\nfn f() {\n    start(read);\n    workers::spawn(read);\n}\n",
                vec![3, 4],
            ),
            ("use std::thread::*;\nfn f() {\n    spawn(read);\n}\n", vec![3]),
            // One import that starts from another.
            ("use std::thread as workers;\nuse workers::spawn as launch;\nfn f() {\n    launch(read);\n}\n", vec![4]),
            ("use std::thread::spawn as start;\nuse self::start as launch;\nfn f() {\n    launch(read);\n}\n", vec![4]),
            // A module takes the names of the one around it.
            ("use std::thread;\nmod a {\n    use super::*;\n    fn f() {\n        thread::spawn(read);\n    }\n}\n", vec![5]),
            ("use std::thread;\nmod a {\n    fn f() {\n        super::thread::spawn(read);\n    }\n}\n", vec![4]),
            (
                "mod workers {\n    pub use std::thread::spawn;\n}\nmod pool {\n    pub fn spawn(work: fn()) {}\n}\nfn f() {\n    workers::spawn(read);\n    pool::spawn(read);\n}\n",
                vec![8],
            ),
            // A `cfg` chooses what the name stands for.
            (
                "#[cfg(windows)]\nuse pool::spawn as launch;\n#[cfg(unix)]\nuse std::thread::spawn as launch;\nfn f() {\n    launch(read);\n}\n",
                vec![6],
            ),
            // The call builds where the import does.
            (
                "#[cfg(not(windows))]\nuse pool::spawn;\n#[cfg(windows)]\nuse std::thread::spawn;\n#[cfg(target_os = \"windows\")]\nfn f() {\n    spawn(read);\n}\n",
                vec![7],
            ),
            (
                "use std::thread::spawn;\nfn f() {\n    #[cfg(unix)]\n    use rayon::spawn;\n    #[cfg(unix)]\n    spawn(read);\n    spawn(read);\n}\n",
                vec![7],
            ),
            (
                "fn f() {\n    #[cfg(all(target_arch = \"wasm32\", target_pointer_width = \"32\"))]\n    std::thread::spawn(read);\n    #[cfg(all(target_arch = \"wasm32\", target_pointer_width = \"64\"))]\n    std::thread::spawn(read);\n}\n",
                vec![3],
            ),
            ("#[cfg(all(target_os = \"linux\", target_arch = \"aarch64\"))]\nfn f() {\n    std::thread::spawn(read);\n}\n", vec![3]),
            // Every name of a module that has another name here.
            ("use std::thread as workers;\nuse workers::*;\nfn f() {\n    spawn(read);\n}\n", vec![4]),
            ("mod workers {\n    pub use std::thread::spawn;\n}\nuse workers::*;\nfn f() {\n    spawn(read);\n}\n", vec![6]),
            // `::std` is the crate, also beside a module with the name `std`.
            ("mod std {}\nuse ::std::thread::spawn;\nfn f() {\n    spawn(read);\n}\n", vec![4]),
            ("mod std {}\nuse ::std::thread as workers;\nfn f() {\n    workers::spawn(read);\n}\n", vec![4]),
            ("mod std {}\nuse ::std::thread::*;\nfn f() {\n    spawn(read);\n}\n", vec![4]),
            // The import in the function is one for tests and for Windows.
            (
                "use std::thread::spawn;\nfn f() {\n    #[cfg(any(feature = \"test-access\", windows))]\n    use pool::spawn;\n    #[cfg(not(windows))]\n    spawn(read);\n}\n",
                vec![6],
            ),
            // The import and the local that hide the name are not in every build.
            ("use std::thread::spawn;\nfn f() {\n    #[cfg(feature = \"optional\")]\n    use pool::spawn;\n    spawn(read);\n}\n", vec![5]),
            (
                "use std::thread::spawn;\nfn f() {\n    #[cfg(feature = \"a\")]\n    use a::spawn;\n    #[cfg(feature = \"b\")]\n    use b::spawn;\n    #[cfg(feature = \"c\")]\n    use c::spawn;\n    #[cfg(feature = \"d\")]\n    use d::spawn;\n    #[cfg(feature = \"e\")]\n    use e::spawn;\n    spawn(read);\n}\n",
                vec![13],
            ),
            ("use std::thread::spawn;\nfn f() {\n    #[cfg(windows)]\n    let spawn = pool;\n    spawn(read);\n}\n", vec![5]),
            // The call needs two of five features on and the others off.
            (
                "fn f() {\n    #[cfg(all(feature = \"a\", feature = \"b\", not(feature = \"c\"), not(feature = \"d\"), not(feature = \"e\")))]\n    std::thread::spawn(read);\n}\n",
                vec![3],
            ),
            // The call needs one of nine features on and the others off.
            (
                "fn f() {\n    #[cfg(all(not(any(feature = \"a\", feature = \"b\", feature = \"c\", feature = \"d\", feature = \"e\", feature = \"f\", feature = \"h\", feature = \"i\")), feature = \"g\"))]\n    std::thread::spawn(read);\n}\n",
                vec![3],
            ),
            ("#[cfg(target_vendor = \"win7\")]\nfn f() {\n    std::thread::spawn(read);\n}\n", vec![3]),
            // The value of the `let` still names the import.
            ("use std::thread::spawn;\nfn f() {\n    let (spawn, count) = (spawn, 1);\n    spawn(read);\n}\n", vec![3]),
            // Outside a function.
            (
                "static DONE: LazyLock<()> = LazyLock::new(|| {\n    std::thread::scope(|s| {\n        let same = s;\n        same.spawn(read);\n    });\n});\n",
                vec![4],
            ),
            ("static DONE: LazyLock<()> = LazyLock::new(|| {\n    std::thread::scope(|s| {\n        s.spawn(read);\n    });\n});\n", vec![3]),
            ("static WORKER: LazyLock<Worker> = LazyLock::new(|| std::thread::spawn(read));\n", vec![1]),
        ] {
            assert_eq!(lines(src), found, "{src}");
        }
    }

    #[test]
    fn a_start_in_a_scope_is_reported() {
        for (src, found) in [
            (
                "fn f() {\n    std::thread::scope(|s| {\n        s.spawn(read);\n        s.spawn(|| {\n            s.spawn(read);\n        });\n    });\n}\n",
                vec![3, 4, 5],
            ),
            (
                "use std::thread::scope as scoped;\nfn f() {\n    scoped(move |s| -> bool {\n        let done = vec![s.spawn(read)];\n        true\n    });\n}\n",
                vec![4],
            ),
            ("fn f() {\n    std::thread::scope::<_, Vec<u8>>(|s| {\n        s.spawn(read);\n    });\n}\n", vec![3]),
            (
                "#[cfg(unix)]\nuse rayon::{Scope, scope};\n#[cfg(windows)]\nuse std::thread::{Scope, scope};\nfn f() {\n    scope(|s| {\n        #[cfg(unix)]\n        s.spawn(|_| read());\n        #[cfg(windows)]\n        s.spawn(read);\n    });\n}\nfn typed(s: &Scope<'_, '_>) {\n    #[cfg(unix)]\n    s.spawn(|_| read());\n    #[cfg(windows)]\n    s.spawn(read);\n}\n",
                vec![10, 17],
            ),
            // A local with the name of the type.
            ("use std::thread::Scope;\nfn f(s: &Scope<'_, '_>) {\n    let Scope = 1;\n    Scope::spawn(s, read);\n}\n", vec![4]),
            // The local that hides the scope is in the Windows build only.
            (
                "struct Other;\nfn f() {\n    std::thread::scope(|s| {\n        #[cfg(windows)]\n        let s = Other;\n        #[cfg(unix)]\n        s.spawn(read);\n    });\n}\n",
                vec![7],
            ),
            // Another name for the scope.
            ("fn f() {\n    std::thread::scope(|s| {\n        let same = &s;\n        same\n            .spawn(read);\n    });\n}\n", vec![5]),
            // A scope by its type.
            (
                "use std::thread::Scope;\nfn f<'scope>(count: usize, s: &'scope Scope<'scope, '_>) {\n    s.spawn(read);\n    Scope::spawn(s, read);\n}\n",
                vec![3, 4],
            ),
            // The type of the local, whose value the rule cannot read.
            ("use std::thread::Scope;\nfn f(pool: &Pool) {\n    let s: &Scope<'_, '_> = pool.scope();\n    s.spawn(read);\n}\n", vec![4]),
            (
                "use std::thread::*;\nfn f(s: &rayon::Scope<'_>) {\n    type Scope<'a> = rayon::Scope<'a>;\n    Scope::spawn(s, |_| read());\n    std::thread::spawn(read);\n}\n",
                vec![5],
            ),
            (
                "use std::thread;\nfn f() {\n    let more = |s: &thread::Scope<'_, '_>| s.spawn(read);\n    each(|n, s: &thread::Scope<'_, '_>| s.spawn(read));\n}\n",
                vec![3, 4],
            ),
            // The scope of another library around it, and the outer scope inside that one.
            (
                "fn f() {\n    std::thread::scope(|s| {\n        rayon::scope(|r| {\n            r.spawn(read);\n            s.spawn(read);\n        });\n    });\n}\n",
                vec![5],
            ),
        ] {
            assert_eq!(lines(src), found, "{src}");
        }
    }

    #[test]
    fn a_start_that_returns_its_error_is_not_reported() {
        for src in [
            "use std::thread;\nfn f() -> std::io::Result<()> {\n    thread::Builder::new().spawn(read)?;\n    std::process::Command::new(\"thread\").spawn()?;\n    Ok(())\n}\n",
            "fn f() {\n    std::thread::scope(|s| {\n        if std::thread::Builder::new().spawn_scoped(s, read).is_err() {\n            read();\n        }\n    });\n}\n",
            "// std::thread::spawn(read)\nfn f() -> &'static str {\n    show(\"std::thread::spawn(read)\");\n    stringify!(std::thread::spawn(read))\n}\n",
        ] {
            assert!(lines(src).is_empty(), "{src}");
        }
    }

    #[test]
    fn the_spawn_of_other_code_is_not_reported() {
        for src in [
            "use std::thread;\nuse tokio::task::spawn;\nfn f() {\n    spawn(async { read() });\n    pool::thread::spawn(read);\n    crate::thread::spawn(read);\n}\n",
            "use std::thread;\nfn f(s: &rayon::Scope<'_>) {\n    s.spawn(|_| read());\n    rayon::scope(|s| s.spawn(|_| read()));\n}\n",
            // A name bound again inside the scope.
            "fn f() {\n    std::thread::scope(|s| {\n        rayon::scope(|s| s.spawn(|_| read()));\n        for s in pools() {\n            s.spawn(read);\n        }\n        if let Some(s) = pool() {\n            s.spawn(read);\n        }\n        match pool() {\n            Some(s) => s.spawn(read),\n            None => {}\n        }\n        let s = pool();\n        s.spawn(read);\n    });\n}\n",
            // A function, a parameter, a local and a module that hide the import.
            "use std::thread::*;\nfn f() {\n    fn spawn(work: fn()) {}\n    spawn(read);\n}\n",
            "use std::thread::spawn;\nfn f(spawn: fn(fn())) {\n    spawn(read);\n}\n",
            // A pattern that binds the name.
            "use std::thread::spawn;\nfn f() {\n    let (spawn,) = (|| {},);\n    spawn();\n}\n",
            "use std::thread::spawn;\nfn f() {\n    let Pool { spawn, .. } = pool();\n    if let Some(spawn) = spawn {\n        spawn(read);\n    }\n}\n",
            "use std::thread::spawn;\nfn f((spawn, count): (fn(fn()), usize)) {\n    spawn(read);\n}\n",
            "use std::thread::spawn;\nfn f() {\n    for (spawn, _) in pools() {\n        spawn(read);\n    }\n    match pool() {\n        Some(spawn) => spawn(read),\n        None => {}\n    }\n    each(|(spawn, work)| spawn(work));\n}\n",
            // Every macOS build has the vendor.
            "use std::thread::spawn;\nfn f() {\n    #[cfg(target_vendor = \"apple\")]\n    let spawn = pool;\n    #[cfg(target_os = \"macos\")]\n    spawn(read);\n}\n",
            // A Windows build has one environment.
            "use std::thread::spawn;\nfn f() {\n    #[cfg(not(target_env = \"msvc\"))]\n    use pool::spawn;\n    #[cfg(target_env = \"gnu\")]\n    spawn(read);\n}\n",
            // One feature chooses between two other libraries, and the import and the call need the same one.
            "use std::thread::spawn;\nfn f() {\n    #[cfg(feature = \"optional\")]\n    use pool::spawn;\n    #[cfg(not(feature = \"optional\"))]\n    use rayon::spawn;\n    spawn(read);\n}\n",
            "use std::thread::spawn;\nfn f() {\n    #[cfg(feature = \"optional\")]\n    use pool::spawn;\n    #[cfg(feature = \"optional\")]\n    spawn(read);\n}\n",
            "use std::thread::scope;\nfn f() {\n    let scope = rayon::scope;\n    scope(|s| s.spawn(|_| read()));\n}\n",
            "use std::thread as workers;\nmod a {\n    mod workers {\n        pub fn spawn(work: fn()) {}\n    }\n    fn f() {\n        workers::spawn(read);\n    }\n}\n",
            // A module does not see the imports of the one around it.
            "use std::thread::spawn;\nmod a {\n    use pool::*;\n    fn f() {\n        spawn(read);\n    }\n}\n",
            // A crate with the name of a module of the file.
            "mod workers {\n    pub use std::thread::spawn;\n}\nuse ::workers::spawn;\nfn f() {\n    spawn(read);\n}\n",
            "mod workers {\n    pub use std::thread::spawn;\n}\nuse ::workers::*;\nfn f() {\n    spawn(read);\n}\n",
            // The import of another system.
            "#[cfg(unix)]\nuse pool::spawn;\n#[cfg(windows)]\nuse std::thread::spawn;\n#[cfg(unix)]\nfn f() {\n    spawn(read);\n}\n",
            // The scope of another library outside a function.
            "static DONE: LazyLock<()> = LazyLock::new(|| {\n    std::thread::scope(|s| rayon::scope(|s| s.spawn(|_| read())));\n});\n",
            // A macro and a method of that name.
            "use std::thread::spawn;\nfn f() {\n    spawn!(read);\n}\n",
            "use std::thread;\nimpl Pool {\n    fn spawn(&self) {}\n    fn f(&self) {\n        self.spawn();\n        Pool::spawn(self);\n    }\n}\n",
        ] {
            assert!(lines(src).is_empty(), "{src}");
        }
    }

    #[test]
    fn code_that_only_tests_build_is_not_read() {
        let src = "fn f() {\n    std::thread::spawn(read);\n}\n";
        for path in ["apps/x/src/main.rs", "crates/x/src/import/build.rs"] {
            assert_eq!(hits_in(path, src, &Ctx::default()).len(), 1, "{path}");
        }
        for path in ["xtask/src/main.rs", "crates/x/build.rs", "crates/x/examples/load.rs", "crates/x/src/tests.rs", "crates/testkit/src/lib.rs"] {
            assert!(hits_in(path, src, &Ctx::default()).is_empty(), "{path}");
        }
        for (pred, found) in [
            ("test", 0),
            ("any(test, feature = \"test-access\")", 0),
            ("all(feature = \"testing\", any(test, unix))", 0),
            ("feature = r\"test-access\"", 0),
            ("feature = r#\"testing\"#", 0),
            ("feature = \"\\x74est-access\"", 0),
            ("feature = r\"latest\"", 1),
            ("any(test, windows)", 1),
            ("not(test)", 1),
            ("not(feature = \"testing\")", 1),
            ("feature = \"latest\"", 1),
        ] {
            let gated = format!("#[cfg({pred})]\nmod a {{\n{src}}}\n");
            assert_eq!(lines(&gated).len(), found, "{gated}");
            let statement = format!("fn f() {{\n    #[cfg({pred})]\n    std::thread::spawn(read);\n}}\n");
            assert_eq!(lines(&statement).len(), found, "{statement}");
            // The `cfg` of the module's declaration in another file.
            let path = "crates/x/src/support.rs";
            let ctx = Ctx { module_cfgs: [(path.to_owned(), vec![pred.replace(' ', "")])].into(), ..Ctx::default() };
            assert_eq!(hits_in(path, src, &ctx).len(), found, "{pred}");
        }
        // An import for tests does not name what ships.
        let import = "use pool::start;\n#[cfg(test)]\nuse std::thread::spawn as start;\nfn f() {\n    start(read);\n}\n";
        assert!(lines(import).is_empty(), "an import for tests");
        let path = "crates/x/src/support.rs";
        let ctx = Ctx { module_cfgs: [(path.to_owned(), vec!["windows".to_owned()])].into(), ..Ctx::default() };
        let src = "#[cfg(windows)]\nuse rayon::spawn;\n#[cfg(unix)]\nuse std::thread::spawn;\nfn f() {\n    spawn(read);\n    #[cfg(unix)]\n    std::thread::spawn(read);\n    std::thread::spawn(read);\n}\n";
        let found: Vec<_> = hits_in(path, src, &ctx).iter().map(|h| h.line).collect();
        assert_eq!(found, [9]);
    }

    #[test]
    fn the_hit_names_the_call_and_takes_a_reason() {
        let src = "fn f() {\n    std::thread::spawn(read);\n    std::thread::scope(|s| {\n        s.spawn(read);\n    });\n}\n";
        let found = hits_in("crates/x/src/load.rs", src, &Ctx::default());
        let shown: Vec<_> = found.iter().map(|h| (h.line, h.note.as_str())).collect();
        assert_eq!(
            shown,
            [
                (2, "`std::thread::spawn` panics when the system can start no more threads"),
                (4, "`Scope::spawn` panics when the system can start no more threads"),
            ]
        );
        assert!(touches(&found[0], Some(&[2].into())));
        assert!(!touches(&found[0], Some(&[3].into())), "the line after it");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("thread-spawn") && failed.contains("spawn_scoped"), "{failed}");
        let allowed =
            src.replace("    std::thread::spawn", "    // test-lint: allow thread-spawn the caller catches the panic\n    std::thread::spawn");
        assert_eq!(lines(&allowed), [5], "only the start under the comment is allowed");
        let bare = src.replace("    std::thread::spawn", "    // test-lint: allow thread-spawn\n    std::thread::spawn");
        assert_eq!(lines(&bare), [3, 5], "an allow comment needs a reason");
    }
}
