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

use super::command_params::{Params, after, literal, parameter};
use super::command_specs::{Code, Spec, declares};
use super::flow::{Callable, arguments, callables};
use super::{
    calls_at, closure_body_start, contains, enclosing_block, enclosing_open, is_ident, mask, matching, norm, parallel, skip_ws, statement_end,
    use_leaves, words,
};

const ENGINE_SRC: &str = "crates/engine/src";

/// The keys that each command of `specs` needs, by its id. `files` are the engine's sources and `codes` the
/// code that declares the commands.
pub(super) fn needed(files: &[(String, String)], codes: &[Code], specs: &[Spec]) -> Params {
    let runs: Vec<(&Spec, String)> = specs.iter().map(|spec| (spec, norm(&codes[spec.code].m[spec.run.0..spec.run.1]))).collect();
    let wanted: HashSet<&str> = runs.iter().filter_map(|(_, run)| name_of(run)).collect();
    let mut functions = Functions::new();
    for ((path, _), found) in files.iter().zip(parallel::map(files, |(path, src)| if declares(path) { asking(src, &wanted) } else { vec![] })) {
        for (name, keys) in found {
            functions.entry(name).or_default().push((path.as_str(), keys));
        }
    }
    let imports = parallel::map(codes, |code| imports(&code.m));
    let keys = |(spec, run): &(&Spec, String)| {
        let keys = of_run(&functions, &codes[spec.code].path, run, &imports[spec.code])?;
        (!keys.is_empty()).then(|| (spec.id.clone(), keys.clone()))
    };
    runs.iter().filter_map(keys).collect()
}

/// The functions of each name: the file of each, and the keys that it needs.
type Functions<'a> = HashMap<String, Vec<(&'a str, BTreeSet<String>)>>;

/// The last name of the path `run`. `None` for a closure.
fn name_of(run: &str) -> Option<&str> {
    run.bytes().all(|c| is_ident(c) || c == b':').then(|| run.rsplit("::").next()).flatten()
}

/// The paths that the `use`s of a file name.
fn imports(m: &[u8]) -> Vec<String> {
    imports_at(m).map(|(_, path)| path).collect()
}

/// The offset and path of each leaf in the file's imports.
pub(super) fn imports_at(m: &[u8]) -> impl Iterator<Item = (usize, String)> + '_ {
    let tree = move |at: usize| norm(&m[at + "use".len()..statement_end(m, at)]);
    words(m, b"use", 0, m.len()).into_iter().flat_map(move |at| use_leaves(&tree(at)).into_iter().map(move |path| (at, path)))
}

/// The keys of what runs a command, which the file `path` names `run`.
fn of_run<'f>(functions: &'f Functions, path: &str, run: &str, imports: &[String]) -> Option<&'f BTreeSet<String>> {
    let name = name_of(run)?;
    let named = functions.get(name)?;
    let own: Vec<_> = named.iter().filter(|(file, _)| *file == path).collect();
    if !run.contains("::") && !own.is_empty() {
        return only(&own);
    }
    let mut paths = std::iter::once(run).chain(imports.iter().map(String::as_str));
    let way = paths.find(|path| path.strip_suffix(name).is_some_and(|module| module.ends_with("::")))?;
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
    let folder = if path == "crates/engine/src/lib.rs" { ENGINE_SRC } else { path.strip_suffix("/mod.rs").or_else(|| path.strip_suffix(".rs"))? };
    let below = in_module(&format!("{folder}/{module}"));
    if !below.is_empty() {
        return only(&below);
    }
    let (parent, _) = folder.rsplit_once('/')?;
    only(&in_module(&format!("{parent}/{module}")))
}

/// The module of a path from the crate or a parent.
fn qualified_module(path: &str, way: &str) -> Option<String> {
    let (mut folder, mut rest) = if let Some(rest) = way.strip_prefix("crate::") {
        (ENGINE_SRC, rest)
    } else {
        let module =
            if path == "crates/engine/src/lib.rs" { ENGINE_SRC } else { path.strip_suffix("/mod.rs").or_else(|| path.strip_suffix(".rs"))? };
        (module, way)
    };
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

/// The functions of `src` among `wanted`, each with the keys that it needs.
fn asking(src: &str, wanted: &HashSet<&str>) -> Vec<(String, BTreeSet<String>)> {
    let names = src.match_indices("fn ").map(|(at, _)| src[at + "fn ".len()..].trim_start());
    let mut declared = names.map(|rest| &rest[..rest.bytes().take_while(|&c| is_ident(c)).count()]).filter(|name| wanted.contains(name)).peekable();
    if declared.peek().is_none() {
        return vec![];
    }
    if !src.contains("_req(") {
        return declared.map(|name| (name.to_owned(), BTreeSet::new())).collect();
    }
    let m = mask(src);
    let all = callables(&m);
    let own = all.iter().enumerate().filter(|(_, c)| c.scope.is_none() && wanted.contains(c.name.as_str()));
    own.map(|(index, c)| (c.name.clone(), keys(src, &m, &all, index))).collect()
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

/// The start of the last statement, outside nested brackets.
fn statement_start(before: &[u8], mut at: usize) -> usize {
    let mut start = at;
    while let Some(&c) = before.get(at) {
        match c {
            b'(' | b'[' | b'{' => {
                let Some(close) = matching(before, at) else { break };
                at = close;
                if c == b'{' {
                    start = at + 1;
                }
            }
            b';' => start = at + 1,
            _ => {}
        }
        at += 1;
    }
    start
}

/// Whether the code after `before`, the start of a statement, can be left out: it is in a closure, an arm or a
/// condition, or under an attribute.
fn is_conditional(before: &[u8]) -> bool {
    before.contains(&b'|')
        || [&b"&&"[..], b"=>", b"#["].iter().any(|text| contains(before, text))
        || [&b"if"[..], b"match", b"else", b"while", b"for", b"loop", b"async"].iter().any(|word| !words(before, word, 0, before.len()).is_empty())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::super::command_params::Known;
    use super::super::{Ctx, Hit, finish, lint_file, touches};
    use super::{Functions, asking, imports, mask, of_run};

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
            assert_eq!(of_run(&functions, path, "create", &imports(&mask(source))), Some(&x), "{source}");
        }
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
        assert_eq!(asking(src, &["create"].into()), [("create".to_owned(), BTreeSet::from(["y".to_owned()]))]);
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
        assert_eq!(asking(src, &["create"].into()), [("create".to_owned(), BTreeSet::from(["name".to_owned()]))]);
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
