//! The `stored-family` rule: the own name of a font's family taken without the check for a composite font of
//! that name.
//!
//! Type that names a family is set in the document's composite font of that name when it has one. A command that
//! takes the own name of an installed family from `FontDb::stored_family` and stores it can therefore set the
//! type in another font. `family_to_set` refuses a font that a composite font hides, and `named_family` says
//! whether the name given is a composite font's.
//!
//! The rule reports a call of `stored_family` in the code that ships, outside `crates/text`. It does not find a
//! family name that is read from a face.

use super::loops::shipped;
use super::{File, Hit, Rule, calls_at, contains};

/// Finds the calls of `stored_family`, as a method and by its path, in the code of `file` that ships. A file of
/// `crates/text` gives none, nor does one in a module that `module_cfgs`, which it inherits, keep to test builds.
pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if file.path.starts_with("crates/text/") || !contains(&file.m, b"stored_family") {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let called = |at: usize| {
        // `r#stored_family` is the same name as `stored_family`.
        let before = m[..at].strip_suffix(b"r#").unwrap_or(&m[..at]).trim_ascii_end();
        before.ends_with(b"::") || (before.ends_with(b".") && !before.ends_with(b".."))
    };
    let calls = calls_at(&m, 0, m.len()).into_iter().filter(|(at, name, _)| name == "stored_family" && called(*at));
    calls.map(|(at, ..)| file.hit(at, Rule::StoredFamily, "", "a composite font can have this family name".to_owned())).collect()
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "stored-family").collect()
    }

    const COMMAND: &str = "fn family(db: &FontDb, font: &str) -> Option<String> {\n    db.stored_family(font, \"Regular\")\n}\n";

    #[test]
    fn a_family_name_taken_past_the_check_is_reported() {
        for path in ["crates/engine/src/cmd/fonts.rs", "crates/ui-egui/src/app/fonts.rs", "apps/vectorcraft/src/main.rs"] {
            assert_eq!(hits_in(path, COMMAND).iter().map(|h| h.line).collect::<Vec<_>>(), [2], "{path}");
        }
        let calls =
            ["FontDb::stored_family(db, ", "FontDb:: /* by path */ stored_family(db, ", "FontDb::r#stored_family(db, ", "db.r#stored_family("];
        for call in calls {
            let other_call = COMMAND.replace("db.stored_family(", call);
            assert_ne!(other_call, COMMAND);
            assert_eq!(hits_in("crates/engine/src/cmd/fonts.rs", &other_call).iter().map(|h| h.line).collect::<Vec<_>>(), [2], "{call}");
        }
        let found = hits_in("crates/engine/src/cmd/fonts.rs", COMMAND);
        assert!(touches(&found[0], Some(&[2].into())) && !touches(&found[0], Some(&[1].into())));
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("stored-family") && failed.contains("family_to_set"), "{failed}");
        let allowed = COMMAND.replace("    db", "    // test-lint: allow stored-family the name is not stored\n    db");
        assert_ne!(allowed, COMMAND);
        assert_eq!(hits_in("crates/engine/src/cmd/fonts.rs", &allowed), []);
    }

    #[test]
    fn the_font_database_and_other_code_are_not_reported() {
        let other = "fn stored_family(font: &str) -> &str {\n    font\n}\nfn stored(t: &Type) -> &str {\n    &t.stored_family\n}\n";
        for (path, src) in [
            ("crates/engine/src/cmd/fonts.rs", other),
            ("crates/text/src/fontdb/composite.rs", COMMAND),
            ("crates/engine/src/cmd/fonts/tests.rs", COMMAND),
            ("crates/engine-tests-files/src/cmd/fonts.rs", COMMAND),
        ] {
            assert_eq!(hits_in(path, src), [], "{path}");
        }
        assert_eq!(hits_in("crates/engine/src/cmd/fonts.rs", &format!("#[cfg(test)]\nmod tests {{\n{COMMAND}}}\n")), []);
    }
}
