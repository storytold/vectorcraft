//! The `dropped-notes` rule: a command that reads a native file without the notes about what the file
//! lost.
//!
//! `vectorcraft_format::load_file` gives the document with `depth_notes`, which say what of the file
//! this version could not use. `vectorcraft_format::load` gives the document alone, so a command that
//! uses art from it cannot warn that a part is missing.
//!
//! The rule reports `vectorcraft_format::load(…)` in the code of `crates/engine/src/cmd` that ships. It
//! does not check that a command which calls `load_file` gives the notes on.

use super::loops::shipped;
use super::{File, Hit, Rule, calls_at, contains};

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !file.path.starts_with("crates/engine/src/cmd/") || !contains(&file.m, b"vectorcraft_format::load") {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let loads = calls_at(&m, 0, m.len()).into_iter().filter(|(at, name, _)| name == "load" && m[..*at].ends_with(b"vectorcraft_format::"));
    loads.map(|(at, ..)| file.hit(at, Rule::DroppedNotes, "", "the notes about what the file lost are dropped".to_owned())).collect()
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "dropped-notes").collect()
    }

    const COMMAND: &str = "fn read(bytes: &[u8]) -> Option<Document> {\n    vectorcraft_format::load(bytes).ok()\n}\n";

    #[test]
    fn a_command_that_loads_a_file_without_its_notes_is_reported() {
        let found = hits_in("crates/engine/src/cmd/library.rs", COMMAND);
        assert_eq!(found.iter().map(|h| h.line).collect::<Vec<_>>(), [2]);
        assert!(touches(&found[0], Some(&[2].into())) && !touches(&found[0], Some(&[1].into())));
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("dropped-notes") && failed.contains("depth_notes"), "{failed}");
        let allowed = COMMAND.replace("    vector", "    // test-lint: allow dropped-notes no art of the file is used\n    vector");
        assert_ne!(allowed, COMMAND);
        assert_eq!(hits_in("crates/engine/src/cmd/library.rs", &allowed), []);
    }

    #[test]
    fn other_loads_and_other_code_are_not_reported() {
        for load in ["vectorcraft_format::load_file(bytes).ok()", "craft_format::load(bytes).ok()", "images.load(bytes).ok()"] {
            let src = COMMAND.replace("vectorcraft_format::load(bytes).ok()", load);
            assert_ne!(src, COMMAND);
            assert_eq!(hits_in("crates/engine/src/cmd/library.rs", &src), [], "{load}");
        }
        for path in ["crates/engine/src/session.rs", "crates/engine/src/cmd/library/tests.rs", "crates/engine-tests-files/src/cmd/library.rs"] {
            assert_eq!(hits_in(path, COMMAND), [], "{path}");
        }
        assert_eq!(hits_in("crates/engine/src/cmd/library.rs", &format!("#[cfg(test)]\nmod tests {{\n{COMMAND}}}\n")), []);
    }
}
