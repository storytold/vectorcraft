//! The `builtin-workspace` rule: a test that saves a workspace under the name of a built-in one.
//!
//! The app refuses such a name, so `app.run("window.workspace.new", json!({"name": "Tracing"})).unwrap()` panics
//! each time the test runs. It compiles, so only a run of the test shows it.
//!
//! The names come from `builtins` in `crates/ui-egui/src/workspaces.rs`. A name counts in any case, and also as
//! the id of the workspace, with `-` for each space. The rule reports, in test code, a name written out in a
//! `run` or `execute` of `window.workspace.new` and in `save_as(&mut app.ui, …)`, when `unwrap` or `expect`
//! follows the call. It does not report a call whose error the test checks, or one with `?`, whose error the code
//! around it can check. It does not find a name that comes from a local or that a function of the test gets.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use super::flow::{Span, arguments};
use super::{File, Hit, Rule, calls_at, contains, in_regions, item_at, literals_in, mask, norm, skip_ws, statement_end, words};

const WORKSPACES: &str = include_str!("../../../crates/ui-egui/src/workspaces.rs");

/// The names and the ids of the built-in workspaces, in lower case.
fn builtin_names() -> &'static BTreeSet<String> {
    static NAMES: OnceLock<BTreeSet<String>> = OnceLock::new();
    NAMES.get_or_init(|| names_in(WORKSPACES))
}

/// The names that `builtins` in `src` gives to `w`, each a literal or a constant of the file, and their ids.
fn names_in(src: &str) -> BTreeSet<String> {
    let m = mask(src);
    let body = words(&m, b"fn", 0, m.len()).into_iter().filter_map(|at| item_at(&m, at)).find(|(name, ..)| *name == b"builtins");
    let Some((_, _, open, close)) = body else { return BTreeSet::new() };
    let text = |from: usize, to: usize| literals_in(src.as_bytes(), &m, from, to).first().map(|text| String::from_utf8_lossy(text).to_lowercase());
    let constant = |name: &[u8]| {
        let at = words(&m, name, 0, m.len()).into_iter().find(|&at| m[..at].trim_ascii_end().ends_with(b"const"))?;
        text(at, statement_end(&m, at))
    };
    let calls = calls_at(&m, open, close).into_iter().filter(|(_, name, method)| !method && name == "w");
    let names = calls.filter_map(|(at, ..)| {
        let (from, to) = *arguments(&m, at).first()?;
        text(from, to).or_else(|| constant(m[from..to].trim_ascii()))
    });
    names.flat_map(|name| [name.replace(' ', "-"), name]).collect()
}

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    if !contains(file.src, b"window.workspace.new") && !contains(m, b"save_as") {
        return vec![];
    }
    let mut hits = vec![];
    for (at, name, method) in calls_at(m, 0, m.len()) {
        if !in_regions(&file.regions, at) {
            continue;
        }
        let args = arguments(m, at);
        let [first, second, ..] = args[..] else { continue };
        let saved = match name.as_str() {
            "run" | "execute" if method && literal(file, first).as_deref() == Some("window.workspace.new") => name_param(file, second),
            "save_as" if !method && norm(&m[first.0..first.1]).ends_with(".ui") => literal(file, second),
            _ => None,
        };
        let Some(saved) = saved.filter(|saved| builtin_names().contains(&saved.trim().to_lowercase())) else { continue };
        let Some(unwrap) = unwrap_of(m, second.1) else { continue };
        let note = format!("saves a workspace as \"{saved}\", the name of a built-in one, which the app refuses");
        let mut hit = file.hit(at, Rule::BuiltinWorkspace, file.test_at(at), note);
        hit.last = file.lines.of(unwrap);
        hits.push(hit);
    }
    hits
}

/// The text of the argument when it is a string literal and nothing else.
fn literal(file: &File, (from, to): Span) -> Option<String> {
    let whole = norm(&file.m[from..to]).trim_start_matches('&') == "\"\"";
    let text = whole.then(|| literals_in(file.src, &file.m, from, to)).into_iter().flatten().next();
    text.map(|text| String::from_utf8_lossy(&text).into_owned())
}

/// The name in the params `json!({"name": "…"})`.
fn name_param(file: &File, (from, to): Span) -> Option<String> {
    let params = norm(&file.m[from..to]).replace(",}", "}");
    let texts = literals_in(file.src, &file.m, from, to);
    let params = params.trim_start_matches('&').trim_start_matches("serde_json::");
    match &texts[..] {
        [key, name] if params == "json!({\"\":\"\"})" && key == b"name" => Some(String::from_utf8_lossy(name).into_owned()),
        _ => None,
    }
}

/// Where the `unwrap` or `expect` is that follows the call whose second argument ends at `end`.
fn unwrap_of(m: &[u8], end: usize) -> Option<usize> {
    let comma = skip_ws(m, end);
    let close = skip_ws(m, comma + usize::from(m.get(comma) == Some(&b',')));
    if m.get(close) != Some(&b')') {
        return None;
    }
    let dot = skip_ws(m, close + 1);
    if m.get(dot) != Some(&b'.') {
        return None;
    }
    let method = skip_ws(m, dot + 1);
    let is_named = |name: &str| m[method..].starts_with(name.as_bytes()) && m.get(skip_ws(m, method + name.len())) == Some(&b'(');
    (is_named("unwrap") || is_named("expect")).then_some(method)
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::{Hit, builtin_names, names_in};

    const PLAIN: &str = "#[test]\nfn t() {\n    let mut app = app();\n    app.run(\"window.workspace.new\", json!({\"name\": \"Tracing\"})).unwrap();\n    assert_eq!(current(&app), \"Tracing\");\n}\n";

    const CALL: &str = "app.run(\"window.workspace.new\", json!({\"name\": \"Tracing\"})).unwrap();";

    fn hits(src: &str) -> Vec<Hit> {
        lint_file("crates/ui-egui/src/panel_docking/tests.rs", src, &Ctx::default())
            .into_iter()
            .filter(|h| h.rule.id() == "builtin-workspace")
            .collect()
    }

    fn with(call: &str) -> Vec<Hit> {
        let src = PLAIN.replace(CALL, call);
        assert_ne!(src, PLAIN);
        hits(&src)
    }

    #[test]
    fn the_names_are_those_of_the_app() {
        for name in ["essentials", "essentials classic", "essentials-classic", "tracing", "touch", "printing-and-proofing"] {
            assert!(builtin_names().contains(name), "{name}: {:?}", builtin_names());
        }
        let src = "const FIRST: &str = \"My First\";\nfn builtins() -> Vec<Builtin> {\n    let w = |name, f| Builtin { name, f };\n    vec![w(FIRST, |x| x.open(\"color\")), w(\"Web\", |_| {})]\n}\nfn other() {\n    w(\"Not This\", |_| {});\n}\n";
        assert_eq!(names_in(src).into_iter().collect::<Vec<_>>(), ["my first", "my-first", "web"]);
    }

    #[test]
    fn a_workspace_saved_under_a_built_in_name_is_reported() {
        assert_eq!(hits(PLAIN).iter().map(|h| (h.line, h.test.as_str())).collect::<Vec<_>>(), [(4, "t")]);
        for call in [
            "app.run(\"window.workspace.new\", json!({\"name\": \"touch\"})).expect(\"saved\");",
            "app.run(\"window.workspace.new\", serde_json::json!({\"name\": \"Printing-and-Proofing\"})).unwrap();",
            "h.app.run(\n        \"window.workspace.new\",\n        json!({\n            \"name\": \"Web\",\n        }),\n    )\n    .unwrap();",
            "panel.app().execute(\"window.workspace.new\", &json!({\"name\": \"Layout\"})).unwrap();",
            "save_as(&mut app.ui, \"Painting\").unwrap();",
            "crate::workspaces::save_as(&mut app.ui, \" Essentials \").unwrap();",
        ] {
            assert_eq!(with(call).len(), 1, "{call}");
        }
    }

    #[test]
    fn another_name_and_a_checked_error_are_not_reported() {
        for call in [
            "app.run(\"window.workspace.new\", json!({\"name\": \"My Traces\"})).unwrap();",
            "assert!(app.run(\"window.workspace.new\", json!({\"name\": \"Tracing\"})).is_err());",
            "let e = app.run(\"window.workspace.new\", json!({\"name\": \"Tracing\"})).unwrap_err();",
            "let save = || {\n        app.run(\"window.workspace.new\", json!({\"name\": \"Tracing\"}))?;\n        Ok(())\n    };\n    assert!(save().is_err());",
            "app.run(\"window.workspace\", json!({\"name\": \"Tracing\"})).unwrap();",
            "app.run(\"window.workspace.new\", json!({\"name\": name})).unwrap();",
            "app.run(\"window.workspace.new\", json!({\"title\": \"Tracing\"})).unwrap();",
            "assert!(save_as(&mut app.ui, \"Tracing\").is_err());",
            "save_as(&mut app.doc, \"Tracing\").unwrap();",
            "save_as(&mut app.ui, \"My Traces\").unwrap();",
            "let id = \"window.workspace.new\";",
        ] {
            assert_eq!(with(call), [], "{call}");
        }
        // Code that ships.
        let ships = PLAIN.replace("#[test]\n", "");
        let found = lint_file("crates/ui-egui/src/workspaces.rs", &ships, &Ctx::default());
        assert_eq!(found.iter().filter(|h| h.rule.id() == "builtin-workspace").count(), 0);
    }

    #[test]
    fn the_hit_takes_a_reason() {
        let found = hits(PLAIN);
        assert!(touches(&found[0], Some(&[4].into())) && !touches(&found[0], Some(&[5].into())));
        // The `unwrap` on a line of its own.
        let found = with(&CALL.replace(".unwrap", "\n        .unwrap"));
        assert!(touches(&found[0], Some(&[5].into())) && !touches(&found[0], Some(&[6].into())));
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("builtin-workspace") && failed.contains("crates/ui-egui/src/workspaces.rs"), "{failed}");
        let allowed =
            PLAIN.replace("    app.run", "    // test-lint: allow builtin-workspace the test has its own list of built-in ones\n    app.run");
        assert_ne!(allowed, PLAIN);
        assert_eq!(hits(&allowed), []);
    }
}
