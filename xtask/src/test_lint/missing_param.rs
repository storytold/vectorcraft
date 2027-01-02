//! The parameters that a command asks for before anything else, for the `missing-param` rule.
//!
//! The function that runs `graph.create` starts with `f_req(p, "x", …)?`, so
//! `s.execute("graph.create", &json!({"type": "pie"})).unwrap()` fails each time the test runs. The rule
//! reports a run in test code that has to succeed and that writes its whole object without such a key
//! ([`super::command_params`] finds the runs).
//!
//! A key is one that the command needs when its function asks for it with a function named `…_req`, on its
//! parameters, with a `?`, in a statement outside any block, and before a `return` that can succeed. The
//! function is found by its name: in the file that declares the command, or in the module that a `use` or
//! the path names. A command is left out when it is run by a closure, or when the function is not found or
//! there is more than one.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;

use super::command_params::{Params, after, literal, parameter};
use super::command_specs::{Code, Spec, declares};
use super::flow::{Callable, arguments, callables};
use super::shared_process::enclosing_brace;
use super::types::{name_len, plain_name};
use super::{
    calls_at, closure_body_start, contains, enclosing_block, enclosing_open, is_ident, mask, matching, norm, parallel, skip_ws, statement_end,
    use_leaves, without_leading_attributes, words,
};

const ENGINE_SRC: &str = "crates/engine/src";

/// The keys that each command of `specs` needs, by its id. `files` are the engine's sources and `codes` the
/// code that declares the commands.
pub(super) fn needed(files: &[(String, String)], codes: &[Code], specs: &[Spec]) -> Params {
    let runs: Vec<(&Spec, String)> = specs.iter().map(|spec| (spec, norm(&codes[spec.code].m[spec.run.0..spec.run.1]))).collect();
    let wanted: HashSet<&str> = runs.iter().filter_map(|(_, run)| name_of(run)).collect();
    let found = parallel::map(files, |(path, src)| if declares(path) { asking(src, &wanted) } else { vec![] });
    let mut placed = vec![];
    for ((path, _), found) in files.iter().zip(found) {
        placed.extend(found.into_iter().map(|(modules, name, keys)| (in_modules(path, &modules), name, keys)));
    }
    let mut functions = Functions::new();
    for (path, name, keys) in &placed {
        functions.entry(name.clone()).or_default().push((path.as_str(), keys.clone()));
    }
    let imports = parallel::map(codes, |code| (scoped_imports(&code.m), local_functions(&code.m, &wanted)));
    let keys = |(spec, run): &(&Spec, String)| {
        let (code, at) = (&codes[spec.code], spec.run.0);
        let (modules, _) = inline_modules(&code.m, at);
        // A module does not have the names of the one around it.
        let start = modules.last().map_or(0, |(open, _)| open + 1);
        let can_use = |scope: &Range<usize>| scope.start >= start && scope.contains(&at);
        let (imports, locals) = &imports[spec.code];
        let local = locals.iter().filter(|(scope, name)| name == run && can_use(scope)).map(|(scope, _)| scope.start).max();
        let name = name_of(run)?;
        let named = || imports.iter().filter(|(scope, path)| can_use(scope) && gives_name(path, name));
        // An import in the block of a function hides the ones around it, and a function of the module.
        let nearest = named().map(|(scope, _)| scope.start).max();
        // A function in a block around the command comes before the ones that `placed` has, unless an import is nearer.
        if local.is_some() && local >= nearest {
            return None;
        }
        let visible: Vec<&str> = named().filter(|(scope, _)| Some(scope.start) == nearest).map(|(_, path)| path.as_str()).collect();
        let run = match visible[..] {
            _ if nearest <= Some(start) || name != run => run,
            [path] => path,
            // The name comes from two imports, as under a `cfg`.
            _ => return None,
        };
        let names: Vec<String> = modules.into_iter().map(|(_, name)| name).collect();
        let keys = of_run(&functions, &in_modules(&code.path, &names), run, &visible)?;
        (!keys.is_empty()).then(|| (spec.id.clone(), keys.clone()))
    };
    runs.iter().filter_map(keys).collect()
}

/// The functions of each name: the file of each, as [`in_modules`] gives it, and the keys that it needs.
type Functions<'a> = HashMap<String, Vec<(&'a str, BTreeSet<String>)>>;

/// The functions among `wanted` that another block than the one of a module holds, each with that block.
fn local_functions(m: &[u8], wanted: &HashSet<&str>) -> Vec<(Range<usize>, String)> {
    let named = words(m, b"fn", 0, m.len()).into_iter().filter_map(|at| {
        let (from, to) = plain_name(m, skip_ws(m, at + "fn".len()));
        let name = std::str::from_utf8(&m[from..to]).ok().filter(|name| wanted.contains(name))?;
        Some((at, name.to_owned()))
    });
    named.filter(|&(at, _)| !inline_modules(m, at).1).filter_map(|(at, name)| Some((import_scope(m, at)?, name))).collect()
}

/// The start of the module that holds `at`: after the `{` of an inline one, or the start of the file.
pub(super) fn module_start(m: &[u8], at: usize) -> usize {
    inline_modules(m, at).0.last().map_or(0, |(open, _)| open + 1)
}

/// The modules with a block around `at`, the outer one first: the `{` and the name of each. Also whether nothing
/// else, such as a function or an `impl`, is around `at`.
pub(super) fn inline_modules(m: &[u8], at: usize) -> (Vec<(usize, String)>, bool) {
    let (mut modules, mut is_direct) = (vec![], true);
    for open in std::iter::successors(enclosing_brace(m, at), |&open| enclosing_brace(m, open)) {
        let module = words(m, b"mod", 0, open).last().map(|&at| plain_name(m, skip_ws(m, at + "mod".len())));
        match module.filter(|&(from, to)| from < to && skip_ws(m, to) == open) {
            Some((from, to)) => modules.push((open, String::from_utf8_lossy(&m[from..to]).into_owned())),
            None => is_direct = false,
        }
    }
    modules.reverse();
    (modules, is_direct)
}

/// The file that would hold the `modules` of the file `path` if each had a file of its own.
fn in_modules(path: &str, modules: &[String]) -> String {
    match folder_of(path).filter(|_| !modules.is_empty()) {
        Some(folder) => format!("{folder}/{}.rs", modules.join("/")),
        None => path.to_owned(),
    }
}

/// The folder with the modules of the file `path`.
fn folder_of(path: &str) -> Option<&str> {
    if path == "crates/engine/src/lib.rs" { Some(ENGINE_SRC) } else { path.strip_suffix("/mod.rs").or_else(|| path.strip_suffix(".rs")) }
}

/// The last name of the path `run`. `None` for a closure.
fn name_of(run: &str) -> Option<&str> {
    run.bytes().all(|c| is_ident(c) || c == b':').then(|| run.rsplit("::").next()).flatten()
}

/// Whether the import `path`, as [`scoped_imports`] gives it, brings in `name`, also in place of another name.
fn gives_name(path: &str, name: &str) -> bool {
    path.strip_suffix(name).is_some_and(|rest| rest.is_empty() || rest.ends_with("::") || rest.ends_with(" as "))
}

/// The paths that the `use`s of a file name, each with its [`import_scope`]. An import under another name is
/// `a::b as name`.
fn scoped_imports(m: &[u8]) -> Vec<(Range<usize>, String)> {
    import_leaves(m).filter_map(|(at, path)| Some((import_scope(m, at)?, path))).collect()
}

/// The import that gives the code at `at` its `name`: where it is, and the path of what it names, without an `as`. `leaves`
/// are the [`import_leaves`]. The one in the nearest block counts, and one outside the module of `at` does not. `None` also
/// when that block gives the name to two things, as under a `cfg`.
pub(super) fn import_at(m: &[u8], leaves: &[(usize, String)], name: &str, at: usize) -> Option<(usize, String)> {
    let named = leaves.iter().filter(|(_, path)| !name.is_empty() && gives_name(path, name));
    let in_sight = named.filter_map(|(place, path)| {
        let scope = import_scope(m, *place).filter(|scope| scope.contains(&at) && module_start(m, *place) == module_start(m, at))?;
        Some((scope.start, *place, path.split(" as ").next().unwrap_or_default()))
    });
    let found: Vec<(usize, usize, &str)> = in_sight.collect();
    let nearest = found.iter().map(|&(start, ..)| start).max()?;
    let mut given = found.iter().filter(|&&(start, ..)| start == nearest);
    let &(_, place, path) = given.next()?;
    given.all(|&(_, _, other)| other == path).then(|| (place, path.to_owned()))
}

/// The offset and path of each leaf in the file's imports, with raw names without their `r#`: `a::b` or
/// `a::b as name`.
pub(super) fn import_leaves(m: &[u8]) -> impl Iterator<Item = (usize, String)> + '_ {
    let tree = move |at: usize| {
        let (mut from, end) = (at + "use".len(), statement_end(m, at));
        let mut tree = String::new();
        // `r#as` is the name of a module or an item.
        for word in words(m, b"as", from, end).into_iter().filter(|&word| !m[..word].ends_with(b"r#")) {
            tree += &norm(&m[from..word]);
            tree += " as ";
            from = word + "as".len();
        }
        (tree + &norm(&m[from..end])).replace("r#", "")
    };
    words(m, b"use", 0, m.len()).into_iter().flat_map(move |at| use_leaves(&tree(at)).into_iter().map(move |path| (at, path)))
}

/// The block or the file in which the name that the `use` or the `type` at `at` declares can be used.
pub(super) fn import_scope(m: &[u8], at: usize) -> Option<Range<usize>> {
    enclosing_brace(m, at).map_or(Some(0..m.len()), |open| matching(m, open).map(|close| open + 1..close))
}

/// The [`import_leaves`] without spaces: `a::basname` for `a::b as name`.
pub(super) fn imports_at(m: &[u8]) -> impl Iterator<Item = (usize, String)> + '_ {
    import_leaves(m).map(|(at, path)| (at, path.replace(' ', "")))
}

/// The keys of what runs a command, which the file `path` names `run` where it can use `imports`. `None` when the
/// name comes from two imports, as under a `cfg`.
fn of_run<'f>(functions: &'f Functions, path: &str, run: &str, imports: &[&str]) -> Option<&'f BTreeSet<String>> {
    let name = name_of(run)?;
    let named = functions.get(name)?;
    let own: Vec<_> = named.iter().filter(|(file, _)| *file == path).collect();
    if !run.contains("::") && !own.is_empty() {
        return only(&own);
    }
    let leads = |path: &str| path.strip_suffix(name).is_some_and(|module| module.ends_with("::"));
    let ways: BTreeSet<&str> = if leads(run) { [run].into() } else { imports.iter().copied().filter(|path| leads(path)).collect() };
    let way = ways.first().filter(|_| ways.len() == 1).copied()?;
    let in_module = |module: &str| {
        let files = [format!("{module}.rs"), format!("{module}/mod.rs")];
        let is_module = |file: &str| {
            if module == ENGINE_SRC { file == "crates/engine/src/lib.rs" } else { files.iter().any(|candidate| file == candidate.as_str()) }
        };
        named.iter().filter(|(file, _)| is_module(file)).collect::<Vec<_>>()
    };
    if way.starts_with("crate::") || way.starts_with("super::") {
        return only(&in_module(&qualified_module(path, way)?));
    }
    let relative = way.strip_prefix("self::").unwrap_or(way);
    let Some((modules, _)) = relative.rsplit_once("::") else { return only(&own) };
    let module = modules.replace("::", "/");
    let folder = folder_of(path)?;
    let below = in_module(&format!("{folder}/{module}"));
    if !below.is_empty() {
        return only(&below);
    }
    let (parent, _) = folder.rsplit_once('/')?;
    only(&in_module(&format!("{parent}/{module}")))
}

/// The module of a path from the crate or a parent.
fn qualified_module(path: &str, way: &str) -> Option<String> {
    let (mut folder, mut rest) = if let Some(rest) = way.strip_prefix("crate::") { (ENGINE_SRC, rest) } else { (folder_of(path)?, way) };
    while let Some(after) = rest.strip_prefix("super::") {
        if folder == ENGINE_SRC {
            return None;
        }
        folder = folder.rsplit_once('/')?.0;
        rest = after;
    }
    let Some((modules, _)) = rest.rsplit_once("::") else { return Some(folder.to_owned()) };
    Some(format!("{folder}/{}", modules.replace("::", "/")))
}

/// The keys of the only function of `found`.
fn only<'f>(found: &[&'f (&str, BTreeSet<String>)]) -> Option<&'f BTreeSet<String>> {
    if let [one] = found { Some(&one.1) } else { None }
}

/// The functions of `src` among `wanted`: the inline modules around each, its name, and the keys that it needs. One
/// inside an `impl` or another function is not what a name or an import leads to, so it is left out.
fn asking(src: &str, wanted: &HashSet<&str>) -> Vec<(Vec<String>, String, BTreeSet<String>)> {
    // Masking each file takes long. After a comment, the name is known only in the masked text.
    let can_be_wanted = |(at, word): (usize, &str)| {
        let rest = src[at + word.len()..].trim_start();
        rest.starts_with('/') || wanted.contains(&rest[..rest.bytes().take_while(|&c| is_ident(c)).count()])
    };
    if !src.match_indices("fn").any(can_be_wanted) {
        return vec![];
    }
    let m = mask(src);
    let all = callables(&m);
    let named = all.iter().enumerate().filter(|(_, c)| c.scope.is_none() && wanted.contains(c.name.as_str()));
    let own = |(index, c): (usize, &Callable)| {
        let (modules, is_direct) = inline_modules(&m, c.span.0);
        let modules = modules.into_iter().map(|(_, name)| name).collect();
        is_direct.then(|| (modules, c.name.clone(), keys(src, &m, &all, index)))
    };
    named.filter_map(own).collect()
}

/// The keys that the function `index` of `all` needs in its second parameter.
fn keys(src: &str, m: &[u8], all: &[Callable], index: usize) -> BTreeSet<String> {
    let (open, close) = all[index].body;
    let mut found = BTreeSet::new();
    for (at, name, method) in calls_at(m, open, close) {
        if method || !name.ends_with("_req") {
            continue;
        }
        let args = arguments(m, at);
        let [params, key, ..] = args[..] else { continue };
        let is_asked = after(m, at).is_some_and(|next| m.get(next) == Some(&b'?'));
        if is_asked && always_runs(m, &all[index], at, true) && !in_skipping_macro(m, open, at) && parameter(m, all, params) == Some((index, 1)) {
            found.extend(literal(src.as_bytes(), m, key));
        }
    }
    found
}

/// Whether a macro around the read can skip its arguments.
fn in_skipping_macro(m: &[u8], body: usize, at: usize) -> bool {
    std::iter::successors(enclosing_open(m, at), |&open| enclosing_open(m, open)).take_while(|&open| open > body).any(|open| {
        let Some(head) = m[..open].trim_ascii_end().strip_suffix(b"!") else { return false };
        let head = head.trim_ascii_end();
        let len = head.iter().rev().take_while(|&&c| is_ident(c) || c >= 0x80).count();
        !matches!(&head[head.len() - len..], b"" | b"json" | b"format" | b"vec")
    })
}

/// Whether the call at `at` runs in the body, before a return that can skip it.
pub(super) fn always_runs(m: &[u8], c: &Callable, at: usize, allows_error_return: bool) -> bool {
    let (open, close) = c.body;
    let body = if c.scope.is_some() { closure_body_start(m, open, close + 1) } else { open };
    if at < body || at > close {
        return false;
    }
    let block = enclosing_block(m, at);
    let start = if m[body] == b'{' {
        if block.is_none_or(|(open, _)| open != body) {
            return false;
        }
        statement_start(&m[..at], body + 1)
    } else {
        if block != enclosing_block(m, body) {
            return false;
        }
        body
    };
    !is_conditional(&m[start..at])
        && words(m, b"return", body, at).into_iter().all(|ret| allows_error_return && m[skip_ws(m, ret + "return".len())..].starts_with(b"Err"))
}

/// Whether the code at `at`, directly in the block that opens at `open`, can be left out of its statement:
/// `exact.then(|| check(v))`, `exact && check(v)`.
pub(super) fn can_skip(m: &[u8], open: usize, at: usize) -> bool {
    is_conditional(&m[statement_start(&m[..at], open + 1)..at])
}

/// The words that a statement or an item starts with that ends with its block.
const BLOCKS: &[&[u8]] = &[
    b"const", b"else", b"enum", b"extern", b"fn", b"for", b"if", b"impl", b"loop", b"match", b"mod", b"pub", b"struct", b"trait", b"unsafe", b"while",
];

/// Whether the block from `open` to `close` ends the statement that starts at `from`. The block of `ready && { true }`
/// and of `let size = if wide { 2 } else { 1 };` does not, nor does a block in the head of an `if` or a `match`.
fn ends_statement(m: &[u8], from: usize, open: usize, close: usize) -> bool {
    let head = without_leading_attributes(&m[from..open]).trim_ascii();
    let is_macro = head.strip_suffix(b"!").is_some_and(|path| path.iter().all(|&c| is_ident(c) || matches!(c, b':' | b' ')));
    let is_label = head.starts_with(b"'");
    let goes_on = m.get(skip_ws(m, close + 1)).is_some_and(|next| b".?=!<>&|+/%^{".contains(next));
    !goes_on && (head.is_empty() || is_macro || is_label || BLOCKS.contains(&&head[..name_len(head, 0)]))
}

/// The start of the last statement, outside nested brackets.
fn statement_start(before: &[u8], mut at: usize) -> usize {
    let mut start = at;
    while let Some(&c) = before.get(at) {
        match c {
            b'(' | b'[' | b'{' => {
                let Some(close) = matching(before, at) else { break };
                if c == b'{' && ends_statement(before, start, at, close) {
                    start = close + 1;
                }
                at = close;
            }
            b';' => start = at + 1,
            _ => {}
        }
        at += 1;
    }
    start
}

/// Whether the code after `before`, the start of a statement, can be left out: it is in a closure, an arm or a
/// condition, or under an attribute. The head of an `if`, a `match`, a `for` or a `while` runs each time the
/// statement starts. What a closed pair of brackets holds, as in `f(a && b) + `, decides nothing for the code after it.
fn is_conditional(before: &[u8]) -> bool {
    let (mut around, mut at) = (vec![], 0);
    while let Some(&c) = before.get(at) {
        around.push(c);
        let close = if matches!(c, b'(' | b'[' | b'{') { matching(before, at) } else { None };
        at = close.unwrap_or(at + 1);
    }
    around.contains(&b'|')
        || [&b"&&"[..], b"=>", b"#["].iter().any(|text| contains(&around, text))
        || [&b"else"[..], b"loop", b"async"].iter().any(|word| !words(&around, word, 0, around.len()).is_empty())
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeSet, HashMap};

    use super::super::command_params::Known;
    use super::super::command_specs::specs;
    use super::super::{Ctx, Hit, finish, lint_file, touches};
    use super::{Functions, asking, mask, needed, of_run, scoped_imports};

    const CHART: &str = r#"
use edit::{create, set_type as set_kind};
use super::shared::flip;
pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!("graph.create", "Create", [], None, "{type?, x: pt, y: pt, width?: pt}", ok, create),
        cmd!("graph.point", "Point", [], None, "{index, name?}", ok, point),
        cmd!("graph.flip", "Flip", [], None, "{axis}", ok, flip),
        cmd!("graph.name", "Name", [], None, "{name}", ok, |s, p| name(s, p)),
    ]
}
fn point(s: &mut Session, p: &Value) -> Result<Value> {
    if s.is_empty() {
        return Err(EngineError::Empty);
    }
    let index = u64_req(p, "index", "graph.point")?;
    s.point(index, str_req(p, "name", "graph.point").ok())
}
"#;
    const EDIT: &str = r#"
pub fn create(s: &mut Session, params: &Value) -> Result<Value> {
    let at = (f_req(params, "x", "graph.create")?, f_req(params, "y", "graph.create")?);
    let kind = params.get("type").map(|_| str_req(params, "type", "graph.create")).transpose()?;
    if kind.is_some() {
        let depth = f_req(params, "depth", "graph.create")?;
    }
    let other = json!({});
    let wide = f_req(&other, "wide", "graph.create")?;
    if s.is_ready() {
        return Ok(Value::Null);
    }
    f_req(params, "late", "graph.create")?;
    Ok(Value::Null)
}
"#;
    const SHARED: &str = "pub fn flip(s: &mut Session, p: &Value) -> Result<Value> {\n    s.flip(str_req(p, \"axis\", \"graph.flip\")?)\n}\n";

    /// The hits of `src` in a test file.
    fn hits_in(src: &str) -> Vec<Hit> {
        let path = "crates/x/src/tests.rs";
        let declaring = [
            ("crates/engine/src/cmd/chart.rs", CHART),
            ("crates/engine/src/cmd/chart/edit.rs", EDIT),
            ("crates/engine/src/cmd/shared.rs", SHARED),
            // Another function of the name.
            ("crates/engine/src/draw.rs", "fn create(p: &Value) {}\nfn flip() {}\n"),
        ];
        let owned = |(path, src): (&str, &str)| (path.to_owned(), src.to_owned());
        let params = Known::of(&declaring.map(owned), &[owned((path, src))], &|_| None);
        lint_file(path, src, &Ctx { params, ..Ctx::default() }).into_iter().filter(|h| h.rule.id() == "missing-param").collect()
    }

    fn notes(body: &str) -> Vec<String> {
        hits_in(&format!("#[test]\nfn t() {{\n{body}\n}}\n")).into_iter().map(|h| h.note).collect()
    }

    #[test]
    fn a_run_without_a_parameter_that_the_command_needs_is_reported() {
        let of_create = |keys: &str| vec![format!("`graph.create` fails without {keys}")];
        assert_eq!(notes(r#"s.execute("graph.create", &json!({"type": "pie"})).unwrap();"#), of_create("`x` and `y`"));
        assert_eq!(notes(r#"s.execute("graph.create", &json!({"x": 1, "width": 4})).expect("made");"#), of_create("`y`"));
        assert_eq!(notes(r#"assert!(s.execute("graph.create", &json!({"x": 1})).unwrap().is_object());"#), of_create("`y`"));
        assert_eq!(notes("let p = json!({\"y\": 1});\ns.execute(\"graph.create\", &p).unwrap();"), of_create("`x`"));
        assert_eq!(
            notes(r#"s.execute("graph.point", &json!({})).unwrap();"#),
            ["`graph.point` fails without `index`"],
            "an early error is no result"
        );
        assert_eq!(notes(r#"s.execute("graph.flip", &json!({})).unwrap();"#), ["`graph.flip` fails without `axis`"], "through a `use` of a module");
    }

    #[test]
    fn a_qualified_run_uses_the_module_that_its_path_names() {
        let path = "crates/engine/src/cmd/chart.rs";
        let own = "crates/engine/src/cmd/chart/shared.rs";
        for shared in ["crates/engine/src/cmd/shared.rs", "crates/engine/src/cmd/shared/mod.rs"] {
            let keys = BTreeSet::from(["x".to_owned()]);
            let mut functions = Functions::from([("create".to_owned(), vec![(own, ["wrong".to_owned()].into()), (shared, keys.clone())])]);
            for run in ["crate::cmd::shared::create", "super::shared::create"] {
                assert_eq!(of_run(&functions, path, run, &[]), Some(&keys), "{run}");
            }
            assert_eq!(of_run(&functions, path, "crate::other::shared::create", &[]), None);
            functions.get_mut("create").unwrap().retain(|(file, _)| *file == own);
            assert_eq!(of_run(&functions, path, "super::shared::create", &[]), None);
        }
    }

    #[test]
    fn a_relative_run_uses_its_full_module_path() {
        let path = "crates/engine/src/cmd/chart.rs";
        let own = "crates/engine/src/cmd/chart/nested/edit.rs";
        let sibling = "crates/engine/src/cmd/nested/edit.rs";
        let mut functions = Functions::from([("create".to_owned(), vec![(own, ["x".to_owned()].into()), (sibling, ["y".to_owned()].into())])]);
        let x = BTreeSet::from(["x".to_owned()]);
        let y = BTreeSet::from(["y".to_owned()]);
        for run in ["nested::edit::create", "self::nested::edit::create"] {
            assert_eq!(of_run(&functions, path, run, &[]), Some(&x), "{run}");
        }
        for source in ["use nested::edit::create;", "use self::nested::edit::create;"] {
            let imports = scoped_imports(&mask(source));
            let imports: Vec<&str> = imports.iter().map(|(_, path)| path.as_str()).collect();
            assert_eq!(of_run(&functions, path, "create", &imports), Some(&x), "{source}");
        }
        assert_eq!(of_run(&functions, path, "create", &["nested::edit::create", "other::create"]), None, "one of two imports");
        functions.get_mut("create").unwrap().retain(|(file, _)| *file == sibling);
        assert_eq!(of_run(&functions, path, "nested::edit::create", &[]), Some(&y));
        assert_eq!(of_run(&functions, path, "other::edit::create", &[]), None);
        functions.get_mut("create").unwrap()[0].0 = "crates/engine/src/cmd/chart/nested/edit/mod.rs";
        assert_eq!(of_run(&functions, path, "nested::edit::create", &[]), Some(&y));
    }

    #[test]
    fn a_brace_in_an_argument_keeps_the_condition_in_the_statement() {
        let src = r#"
fn create(s: &mut Session, p: &Value) -> Result<Value> {
    let _ = has_x && check(json!({}), f64_req(p, "x", C)?);
    if has_x { s.update(); }
    let y = f64_req(p, "y", C)?;
    Ok(json!(y))
}
"#;
        assert_eq!(asking(src, &["create"].into()), [(vec![], "create".to_owned(), BTreeSet::from(["y".to_owned()]))]);
    }

    #[test]
    fn an_import_counts_only_in_its_own_module() {
        let src = "mod unrelated {\n    use super::a::create;\n}\nuse super::b::create;\n\
                   pub fn specs() -> Vec<CommandSpec> {\n    vec![cmd!(\"b.make\", \"Make\", [], None, \"{x?, y?}\", ok, create)]\n}\n";
        let handler = |key: &str| format!("pub fn create(s: &mut Session, p: &Value) -> Result<Value> {{\n    s.make(f64_req(p, {key:?}, C)?)\n}}\n");
        let files = [("chart", src.to_owned()), ("a", handler("x")), ("b", handler("y"))];
        let files = files.map(|(name, src)| (format!("crates/engine/src/cmd/{name}.rs"), src));
        let (codes, specs) = specs(&files);
        let found = needed(&files, &codes, &specs);
        assert_eq!(found, HashMap::from([("b.make".to_owned(), BTreeSet::from(["y".to_owned()]))]));
    }

    /// An import in the function of a command hides the imports and the function of the file.
    #[test]
    fn the_import_of_the_innermost_block_counts() {
        let handler = |key: &str| format!("pub fn create(s: &mut Session, p: &Value) -> Result<Value> {{\n    s.make(f64_req(p, {key:?}, C)?)\n}}\n");
        for (outer, inner, key) in [
            ("use super::a::create;\n", "use super::b::create;", Some("y")),
            (handler("z").as_str(), "use super::b::create;", Some("y")),
            ("use super::a::create;\n", "", Some("x")),
            ("", "use super::b::create;", Some("y")),
            // The import of another name that ends the same way.
            ("use super::a::create;\n", "use super::b::canvascreate;", Some("x")),
            (handler("z").as_str(), "use super::b::canvascreate;", Some("z")),
            ("use super::a::create;\n", "use super::b::{canvascreate, make as created};", Some("x")),
            // Nothing is known of a function under another name, or of two imports in one block.
            ("use super::a::create;\n", "use super::b::make as create;", None),
            ("", "#[cfg(unix)] use super::a::create; #[cfg(windows)] use super::b::create;", None),
            (handler("z").as_str(), "#[cfg(unix)] use super::a::create; #[cfg(windows)] use super::b::create;", None),
            // The nearest of a function in a block and an import counts.
            ("", format!("{} {{ use super::b::create;", handler("z")).as_str(), Some("y")),
            ("", format!("use super::b::create; {{ {}", handler("z")).as_str(), None),
            ("use super::b::create;\n", handler("z").as_str(), None),
        ] {
            let close = "}".repeat(inner.matches('{').count() - inner.matches('}').count());
            let src = format!(
                "{outer}pub fn specs() -> Vec<CommandSpec> {{\n    {inner}\n    vec![cmd!(\"b.make\", \"Make\", [], None, \"{{x?, y?, z?}}\", ok, create)]\n{close}}}\n"
            );
            let files = [("chart", src.clone()), ("a", handler("x")), ("b", handler("y"))];
            let files = files.map(|(name, src)| (format!("crates/engine/src/cmd/{name}.rs"), src));
            let (codes, specs) = specs(&files);
            assert_eq!(specs.len(), 1, "{src}");
            let wanted: HashMap<String, BTreeSet<String>> =
                key.into_iter().map(|key| ("b.make".to_owned(), BTreeSet::from([key.to_owned()]))).collect();
            assert_eq!(needed(&files, &codes, &specs), wanted, "{src}");
        }
    }

    /// A rename in a list of imports belongs to its own entry.
    #[test]
    fn each_import_keeps_its_own_name() {
        let imports = scoped_imports(&mask(
            "use super::b::{canvascreate, make\n    as r#create, r#type::{self as kind}};\nuse super::r#as::{create, make as r#as};",
        ));
        let mut paths: Vec<&str> = imports.iter().map(|(_, path)| path.as_str()).collect();
        paths.sort_unstable();
        assert_eq!(
            paths,
            ["super::as::create", "super::as::make as as", "super::b::canvascreate", "super::b::make as create", "super::b::type::self as kind"]
        );
    }

    /// A command in a module with a block uses the function of that module, and not the one of the file around it.
    #[test]
    fn a_handler_is_found_in_the_module_of_its_command() {
        let handler = |key: &str| format!("fn create(s: &mut Session, p: &Value) -> Result<Value> {{\n    s.make(f64_req(p, {key:?}, C)?)\n}}\n");
        let command = |id: &str, run: &str| {
            format!("pub fn specs() -> Vec<CommandSpec> {{\n    vec![cmd!({id:?}, \"Make\", [], None, \"{{x?, y?, z?}}\", ok, {run})]\n}}\n")
        };
        let src = [
            handler("x"),
            command("b.file", "create"),
            format!("mod own {{\n{}{}}}\n", handler("y"), command("b.own", "create")),
            format!("mod outer {{\nmod r#inner {{\n{}{}}}\n}}\n", handler("z"), command("b.inner", "create")),
            format!("mod above {{\n{}}}\n", command("b.above", "super::create")),
            format!("mod imported {{\nuse super::own::create;\n{}}}\n", command("b.imported", "create")),
            // This one does not compile without an import, so nothing is known of it.
            format!("mod unknown {{\n{}}}\n", command("b.unknown", "create")),
            // The function in the block of the command is not read.
            format!("mod local {{\nuse super::own::create;\nfn all() {{\n{}{}}}\n}}\n", handler("z"), command("b.local", "create")),
        ];
        let files = [("crates/engine/src/cmd/chart.rs".to_owned(), src.concat())];
        let (codes, specs) = specs(&files);
        let found = needed(&files, &codes, &specs);
        let keys = [("b.file", "x"), ("b.own", "y"), ("b.inner", "z"), ("b.above", "x"), ("b.imported", "y")];
        assert_eq!(found, keys.map(|(id, key)| (id.to_owned(), BTreeSet::from([key.to_owned()]))).into());
    }

    /// The keys that the function `create` needs, or `None` when `src` has no such function of its own.
    fn asked(src: &str) -> Option<Vec<String>> {
        let mut found = asking(src, &["create"].into());
        found.retain(|(modules, ..)| modules.is_empty());
        match &found[..] {
            [] => None,
            [(_, name, keys)] if name == "create" => Some(keys.iter().cloned().collect()),
            more => panic!("{more:?}"),
        }
    }

    #[test]
    fn a_handler_is_found_with_any_space_and_only_at_the_top_of_its_file() {
        for head in ["fn create", "fn\ncreate", "fn  create", "fn /* makes it */ create", "fn // makes it\ncreate"] {
            let src = format!("pub {head}(s: &mut Session, p: &Value) -> Result<Value> {{\n    s.make(f64_req /* width */ (p, \"x\", C)?)\n}}\n");
            assert_eq!(asked(&src), Some(vec!["x".to_owned()]), "{head}");
            for around in ["mod unrelated", "impl Maker", "fn outer()"] {
                assert_eq!(asked(&format!("use edit::create;\n{around} {{\n{src}}}\n")), None, "{around}: {head}");
            }
        }
        assert_eq!(asked("fn create(s: &mut Session, p: &Value) {}\n"), Some(vec![]));
        assert_eq!(asked("// fn create(p: &Value) {}\nfn created() {}\n"), None);
    }

    #[test]
    fn a_read_counts_when_its_statement_cannot_leave_it_out() {
        for (body, is_needed) in [
            ("if has_x { s.update(); }\n    let x = f64_req(p, \"x\", C)?;", true),
            ("if has_x { s.update(); } else { s.clear(); }\n    f64_req(p, \"x\", C)?;", true),
            ("log! { s }\n    f64_req(p, \"x\", C)?;", true),
            // A block that is an operand.
            ("let _ = ready && { true } == bool_req(p, \"x\", C)?;", false),
            ("if ready && { true } == bool_req(p, \"x\", C)? { s.update(); }", false),
            ("let _ = { true } == bool_req(p, \"x\", C)?;", true),
            // A condition or a closure in brackets that are closed before the read.
            ("let _ = f64::from(u8::from(has_x && wide)) + f64_req(p, \"x\", C)?;", true),
            ("let _ = rows.iter().any(|row| row.on) && bool_req(p, \"x\", C)?;", false),
            // The head of a statement with a block runs, and its block can be left out.
            ("match str_req(p, \"x\", C)? { \"a\" => s.a(), _ => s.b() }", true),
            ("if bool_req(p, \"x\", C)? { s.update(); }", true),
            ("for v in list_req(p, \"x\", C)? { s.add(v); }", true),
            ("while bool_req(p, \"x\", C)? { s.update(); }", true),
            ("match kind { Kind::A => s.a(f64_req(p, \"x\", C)?), Kind::B => s.b() }", false),
            ("if ready { s.a() } else if bool_req(p, \"x\", C)? { s.b() }", false),
            ("if ready && bool_req(p, \"x\", C)? { s.b() }", false),
            ("let _ = ready.then(|| f64_req(p, \"x\", C)).transpose()?;", false),
        ] {
            let src = format!("fn create(s: &mut Session, p: &Value) -> Result<Value> {{\n    {body}\n    Ok(json!(1))\n}}\n");
            let expected = if is_needed { vec!["x".to_owned()] } else { vec![] };
            assert_eq!(asked(&src), Some(expected), "{body}");
        }
    }

    #[test]
    fn a_read_counts_only_in_macros_that_evaluate_their_arguments() {
        let src = r#"
fn create(s: &mut Session, p: &Value) -> Result<Value> {
    assert!(s.is_ready(), "{}", str_req(p, "details", C)?);
    assert![s.is_ready(), "{}", json!((str_req(p, "nested", C)?))];
    Ok(serde_json::json! (vec![format!("{}", str_req(p, "name", C)?)]))
}
"#;
        assert_eq!(asking(src, &["create"].into()), [(vec![], "create".to_owned(), BTreeSet::from(["name".to_owned()]))]);
    }

    #[test]
    fn a_run_that_can_have_the_parameter_or_can_fail_is_not_reported() {
        for body in [
            r#"s.execute("graph.create", &json!({"x": 1, "y": 2})).unwrap();"#,
            r#"assert!(s.execute("graph.create", &json!({"x": 1})).is_err());"#,
            r#"s.execute("graph.create", &json!({"x": 1})).unwrap_err();"#,
            r#"s.execute("graph.create", &json!({"x": 1, key: 2})).unwrap();"#,
            r#"s.execute("graph.create", &given).unwrap();"#,
            "let mut p = json!({\"x\": 1});\np[\"y\"] = json!(2);\ns.execute(\"graph.create\", &p).unwrap();",
            r#"s.execute("graph.name", &json!({})).unwrap();"#,
        ] {
            assert_eq!(notes(body), Vec::<String>::new(), "{body}");
        }
    }

    #[test]
    fn a_function_between_the_test_and_the_command_can_add_the_parameter() {
        let hits = |run: &str| {
            hits_in(&format!("{run}#[test]\nfn t() {{\n    run(s, json!({{\"x\": 1}}));\n}}\n")).iter().map(|h| h.line).collect::<Vec<_>>()
        };
        assert_eq!(hits("fn run(s: &mut Session, p: Value) {\n    s.execute(\"graph.create\", &p).unwrap();\n}\n"), [6]);
        assert_eq!(
            hits("fn run(s: &mut Session, mut p: Value) {\n    p[\"y\"] = json!(2);\n    s.execute(\"graph.create\", &p).unwrap();\n}\n"),
            [0; 0]
        );
        // Through a `&mut`, the function can write to the object.
        for (kind, lines) in [("&'a Value", vec![6]), ("&'a mut Value", vec![]), ("&'_ mut Value", vec![]), ("& mut Value", vec![])] {
            let src = format!(
                "fn run<'a>(s: &mut Session, p: {kind}) {{\n    s.execute(\"graph.create\", p).unwrap();\n}}\n\
                 #[test]\nfn t() {{\n    run(s, &mut json!({{\"x\": 1}}));\n}}\n"
            );
            assert_eq!(hits_in(&src).iter().map(|h| h.line).collect::<Vec<_>>(), lines, "{kind}");
        }
        let matched = "fn run(s: &mut Session, p: Value) {\n    match s.execute(\"graph.create\", &p) {\n        Ok(v) => v,\n        Err(e) => panic!(\"{e}\"),\n    };\n}\n";
        assert_eq!(hits(matched), [9], "the head of a `match` always runs");
        let either = "fn run(s: &mut Session, p: Value) {\n    match s.kind() {\n        0 => s.execute(\"graph.create\", &p).unwrap(),\n        _ => s.execute(\"graph.name\", &p).unwrap(),\n    };\n}\n";
        assert_eq!(hits(either), [0; 0], "only one of the two commands runs");
    }

    #[test]
    fn a_helper_that_can_skip_the_run_is_not_reported() {
        for body in [
            r#"if p.get("y").is_some() { s.execute("graph.create", &p).unwrap(); }"#,
            r#"return; s.execute("graph.create", &p).unwrap();"#,
            r#"let _ = p.get("y").is_some() && s.execute("graph.create", &p).unwrap().is_object();"#,
        ] {
            let src = format!("fn run(s: &mut Session, p: Value) {{ {body} }}\n#[test]\nfn t() {{ run(s, json!({{\"x\": 1}})); }}\n");
            assert!(hits_in(&src).is_empty(), "{body}");
        }
        let written = r#"
fn run(s: &mut Session, id: &str) {
    if s.is_ready() {
        s.execute(id, &json!({"x": 1})).unwrap();
    }
}
#[test]
fn t() { run(s, "graph.create"); }
"#;
        assert!(hits_in(written).is_empty());
        assert_eq!(notes(r#"let run = |p| s.execute("graph.create", &p).unwrap(); run(json!({"x": 1}));"#), ["`graph.create` fails without `y`"]);
    }

    #[test]
    fn the_hit_covers_its_call_and_takes_a_reason() {
        let src = "#[test]\nfn t() {\n    s.execute(\n        \"graph.flip\",\n        &json!({}),\n    )\n    .unwrap();\n}\n";
        let hits = hits_in(src);
        assert_eq!(hits.iter().map(|h| (h.line, h.test.as_str())).collect::<Vec<_>>(), [(3, "t")]);
        assert!(touches(&hits[0], Some(&[5].into())) && !touches(&hits[0], Some(&[1].into())));
        let failed = finish(&hits, 0, 1, "main").unwrap_err();
        assert!(failed.contains("missing-param: give the command the parameter"), "{failed}");
        assert_eq!(hits_in(&src.replace("    s.execute", "    // test-lint: allow missing-param the fixture answers first\n    s.execute")), []);
    }
}
