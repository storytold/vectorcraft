//! The `link-on-ui` rule: a command that reads linked files on the UI thread.
//!
//! `links.update`, `links.relink` and `links.embed` read and decode files. In the interface, `placing::update`,
//! `placing::relink`, `placing::relink_one` and `placing::embed` read them on another thread first and then run
//! the command, which finds them read. A command that runs without them freezes the window for a large file or
//! a slow drive.
//!
//! The rule reports `run` and `execute` calls of these commands in the code of `crates/ui-egui` that ships,
//! outside the arguments of a `placing::` call. It reads commands that the call names in a literal. A function
//! that one of the shared functions runs says so in an allow comment.

use super::command_params::literal;
use super::flow::arguments;
use super::loops::shipped;
use super::{File, Hit, Rule, calls_at, contains, matching, name_byte, skip_ws};

const COMMANDS: [&str; 3] = ["links.embed", "links.relink", "links.update"];
const SHARED: [&str; 4] = ["embed", "relink", "relink_one", "update"];

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !file.path.starts_with("crates/ui-egui/src/") || !contains(file.src, b"\"links.") {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let calls = calls_at(&m, 0, m.len());
    let shared = calls.iter().filter(|(at, name, method)| !method && SHARED.contains(&name.as_str()) && is_of_placing(&m[..*at]));
    let shared: Vec<(usize, usize)> = shared.filter_map(|(at, name, _)| Some((*at, matching(&m, skip_ws(&m, at + name.len()))?))).collect();
    let mut out = vec![];
    for (at, name, method) in &calls {
        if !method || !matches!(name.as_str(), "run" | "execute") || shared.iter().any(|(from, to)| from < at && at < to) {
            continue;
        }
        let Some(command) = arguments(&m, *at).first().and_then(|first| literal(file.src, &m, *first)) else { continue };
        if COMMANDS.contains(&command.as_str()) {
            out.push(file.hit(*at, Rule::LinkOnUi, "", format!("`{command}` reads its files on the UI thread")));
        }
    }
    out
}

/// Whether the path `head` before a name ends with the module `placing`. Whitespace can be around the `::`.
fn is_of_placing(head: &[u8]) -> bool {
    let module = head.trim_ascii_end().strip_suffix(b"::").and_then(|path| path.trim_ascii_end().strip_suffix(b"placing"));
    module.is_some_and(|before| !before.last().copied().is_some_and(name_byte))
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file};
    use super::Hit;

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "link-on-ui").collect()
    }

    const PANEL: &str = "crates/ui-egui/src/panels/links.rs";
    const DIRECT: &str = "fn show(app: &mut VectorcraftApp, p: Value) {\n    app.run(\"links.update\", p).ok();\n}\n";

    #[test]
    fn a_command_that_reads_links_at_once_is_reported() {
        for call in [
            "app.run(\"links.update\"",
            "app.run(\"links.relink\"",
            "app.session.execute(\"links.embed\"",
            "app.run(r\"links.update\"",
            "app.run(r#\"links.relink\"#",
        ] {
            let src = DIRECT.replace("app.run(\"links.update\"", call);
            assert_eq!(hits_in(PANEL, &src).iter().map(|h| h.line).collect::<Vec<_>>(), [2], "{call}");
        }
        let found = hits_in(PANEL, DIRECT);
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("link-on-ui") && failed.contains("placing::update"), "{failed}");
        let allowed = DIRECT.replace("    app", "    // test-lint: allow link-on-ui placing::update runs it\n    app");
        assert_ne!(allowed, DIRECT);
        assert_eq!(hits_in(PANEL, &allowed), []);
    }

    #[test]
    fn a_command_after_its_files_were_read_and_other_code_are_not_reported() {
        let shared = "fn show(app: &mut VectorcraftApp, p: Value) {\n    crate::placing::update(app, p, true, |app, p| {\n        app.run(\"links.update\", p).map(drop)\n    });\n}\n";
        assert_eq!(hits_in(PANEL, shared), []);
        for (path, count) in [
            ("other::update", 1),
            ("not_placing::update", 1),
            ("crate::placing:: update", 0),
            ("crate :: placing /* reads the files */ ::\n        update", 0),
        ] {
            assert_eq!(hits_in(PANEL, &shared.replace("crate::placing::update", path)).len(), count, "{path}");
        }
        assert_eq!(hits_in(PANEL, &DIRECT.replace("links.update", "links.check")), []);
        assert_eq!(hits_in(PANEL, &DIRECT.replace("\"links.update\"", "r\"links.check\"")), []);
        for path in ["crates/engine/src/cmd/links.rs", "crates/ui-egui/src/panels/tests.rs", "crates/ui-egui-tests-canvas/src/tests/place.rs"] {
            assert_eq!(hits_in(path, DIRECT), [], "{path}");
        }
        assert_eq!(hits_in(PANEL, &format!("#[cfg(test)]\nmod tests {{\n{DIRECT}}}\n")), []);
    }
}
