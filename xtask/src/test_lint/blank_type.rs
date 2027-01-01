//! The `blank-type` rule: type that counts as empty because its text is only white space.
//!
//! White space can draw. Spaces and tabs with an underline or a strikethrough have a bar, a tab can have a
//! leader, and a space that starts a list paragraph has the marker of the list before it. A command that takes
//! such type for empty deletes art, or says that there is none. `vectorcraft_effects::is_empty_type` tells
//! whether a type object is empty, `vectorcraft_effects::type_draws` whether it draws anything, and
//! `vectorcraft_effects::drawn_runs` which of its runs do.
//!
//! The rule reads the code that ships, and reports `plain_text()` followed by `trim()`, `trim_start()` or
//! `trim_end()` and `is_empty()`. It does not find a text that is kept in a local first, or the same question
//! about the text of one run.

use super::loops::shipped;
use super::{File, Hit, Rule, contains, words};

/// The calls after `plain_text` that ask whether the text is only white space.
const ASKS: [&[u8]; 3] = [b"().trim().is_empty()", b"().trim_start().is_empty()", b"().trim_end().is_empty()"];

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    const TEXT: &[u8] = b"plain_text";
    if !contains(&file.m, TEXT) {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    let found = words(m, TEXT, 0, m.len()).into_iter().filter(|at| asks_for_blank(&m[at + TEXT.len()..]));
    found.map(|at| file.hit(at, Rule::BlankType, "", "the type counts as empty though its white space can draw".to_owned())).collect()
}

/// Does `rest` start with one of [`ASKS`], on one line or on several?
fn asks_for_blank(rest: &[u8]) -> bool {
    ASKS.iter().any(|calls| {
        let mut code = rest.iter().filter(|c| !c.is_ascii_whitespace());
        calls.iter().all(|c| code.next() == Some(c))
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    const FILE: &str = "crates/engine/src/cmd/pathops.rs";

    const PLAIN: &str = "fn is_junk(t: &TextObject) -> bool {\n    t.plain_text().trim().is_empty()\n}\n";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "blank-type").collect()
    }

    #[test]
    fn type_that_counts_as_empty_by_its_characters_is_reported() {
        for path in [FILE, "crates/cad/src/hpgl/write/left_out.rs", "apps/cli/src/main.rs"] {
            assert_eq!(hits_in(path, PLAIN).iter().map(|h| h.line).collect::<Vec<_>>(), [2], "{path}");
        }
        for (asked, line) in [
            ("!t.plain_text().trim().is_empty()", 2),
            ("story.plain_text().trim_end().is_empty()", 2),
            ("t.plain_text().trim_start().is_empty()", 2),
            ("t\n        .plain_text()\n        .trim()\n        .is_empty()", 3),
        ] {
            let src = PLAIN.replace("t.plain_text().trim().is_empty()", asked);
            assert!(src.contains(asked), "{asked}");
            assert_eq!(hits_in(FILE, &src).iter().map(|h| h.line).collect::<Vec<_>>(), [line], "{asked}");
        }
    }

    #[test]
    fn other_questions_about_the_text_are_not_reported() {
        for other in [
            "t.plain_text().is_empty()",
            "t.plain_text().trim() == name",
            "t.plain_text().trim().len() > 3",
            "t.name().trim().is_empty()",
            "!vectorcraft_effects::type_draws(n)",
            "\"t.plain_text().trim().is_empty()\".is_empty()",
        ] {
            let src = PLAIN.replace("t.plain_text().trim().is_empty()", other);
            assert_ne!(src, PLAIN, "{other}");
            assert_eq!(hits_in(FILE, &src), [], "{other}");
        }
        assert_eq!(hits_in(FILE, &format!("#[cfg(test)]\nmod tests {{\n{PLAIN}}}\n")), [], "a test module");
        assert_eq!(hits_in("crates/engine/src/cmd/pathops/tests.rs", PLAIN), [], "a test file");
        let ctx = Ctx { module_cfgs: [(FILE.to_owned(), vec!["test".to_owned()])].into(), ..Ctx::default() };
        assert!(lint_file(FILE, PLAIN, &ctx).iter().all(|h| h.rule.id() != "blank-type"), "a file that only test builds load");
    }

    #[test]
    fn the_hit_takes_a_reason() {
        let found = hits_in(FILE, PLAIN);
        assert!(touches(&found[0], Some(&[2].into())) && !touches(&found[0], Some(&[1].into())));
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("blank-type") && failed.contains("type_draws"), "{failed}");
        let allowed = PLAIN.replace("    t.plain", "    // test-lint: allow blank-type only the characters are searched\n    t.plain");
        assert_ne!(allowed, PLAIN);
        assert_eq!(hits_in(FILE, &allowed), []);
    }
}
