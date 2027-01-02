//! The `letter-paper` rule: print settings that start on Letter paper in every region.
//!
//! `PrintSettings::default()` is on Letter. A session knows the paper of the system's region:
//! `Session::default_print_settings` gives the default settings on it, and `Session::first_print_settings`
//! those of a document that was never set up for printing, on the paper that was used last. Code that takes
//! `PrintSettings::default()` shows Letter, or the size of Letter, where A4 is in use.
//!
//! The rule reads the code that ships, except `crates/pdf`, which defines the settings and knows no session. It
//! reports `PrintSettings::default`, called or passed on as a function. It does not find:
//!
//! - `..Default::default()` in a `PrintSettings { … }`, which can be there for another option than the paper;
//! - a default that only a type names, as in `let set: PrintSettings = Default::default();` or
//!   `serde_json::from_value(v).unwrap_or_default()`;
//! - an import under another name.

use super::flow::path_start;
use super::loops::shipped;
use super::{File, Hit, Rule, contains, is_ident, words};

/// The crate that defines the settings.
const DEFINES: &str = "crates/pdf/";

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if file.path.starts_with(DEFINES) || !contains(&file.m, b"PrintSettings") {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let settings_of = |at: usize| {
        let of = m[..at].trim_ascii_end().strip_suffix(b"::")?.trim_ascii_end().strip_suffix(b"PrintSettings")?;
        (!of.last().copied().is_some_and(is_ident)).then_some(of.len())
    };
    let mut hits = vec![];
    for at in words(&m, b"default", 0, m.len()) {
        let Some(settings) = settings_of(at) else { continue };
        let note = "the settings are on Letter paper in every region".to_owned();
        let mut hit = file.hit(path_start(&m, settings), Rule::LetterPaper, "", note);
        // The path can have a line break in it.
        hit.last = file.lines.of(at);
        hits.push(hit);
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    const FILE: &str = "crates/ui-egui/src/dialogs/print.rs";

    /// Settings that a dialog opens with.
    const PLAIN: &str = "fn open(app: &App) -> Fields {\n    let set = PrintSettings::default();\n    fields_of(&set)\n}\n";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "letter-paper").collect()
    }

    #[test]
    fn settings_that_do_not_come_from_the_session_are_reported() {
        for path in [FILE, "crates/engine/src/cmd/print.rs", "apps/vectorcraft-cli/src/main.rs"] {
            assert_eq!(hits_in(path, PLAIN).iter().map(|h| h.line).collect::<Vec<_>>(), [2], "{path}");
        }
        for settings in [
            "vectorcraft_pdf::PrintSettings::default()",
            "saved.unwrap_or_else(PrintSettings::default)",
            "PrintSettings { media, ..PrintSettings::default() }",
            "PrintSettings\n        ::default()",
        ] {
            let src = PLAIN.replace("PrintSettings::default()", settings);
            assert_ne!(src, PLAIN);
            assert_eq!(hits_in(FILE, &src).len(), 1, "{settings}");
        }
    }

    #[test]
    fn settings_of_the_session_and_other_defaults_are_not_reported() {
        for settings in [
            "app.session.default_print_settings()",
            "app.session.first_print_settings()",
            "PrintSettings { print_layers, ..Default::default() }",
            "PlotPrintSettings::default()",
            "RasterExportOptions::default()",
            "PrintSettings::read(default)",
        ] {
            let src = PLAIN.replace("PrintSettings::default()", settings);
            assert_ne!(src, PLAIN);
            assert_eq!(hits_in(FILE, &src), [], "{settings}");
        }
        let text =
            PLAIN.replace("let set = PrintSettings::default();", "// Not PrintSettings::default().\n    let set = \"PrintSettings::default()\";");
        assert_eq!(hits_in(FILE, &text), []);
    }

    #[test]
    fn tests_and_the_crate_of_the_settings_are_not_read() {
        for path in ["crates/pdf/src/print.rs", "crates/ui-egui/src/dialogs/print/tests.rs", "crates/engine-tests-files/src/print.rs"] {
            assert_eq!(hits_in(path, PLAIN), [], "{path}");
        }
        assert_eq!(hits_in(FILE, &format!("#[cfg(test)]\nmod tests {{\n{PLAIN}}}\n")), []);
    }

    #[test]
    fn the_hit_takes_a_reason() {
        let found = hits_in(FILE, PLAIN);
        assert!(touches(&found[0], Some(&[2].into())) && !touches(&found[0], Some(&[3].into())));
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("letter-paper") && failed.contains("default_print_settings"), "{failed}");
        let allowed = PLAIN.replace("    let set", "    // test-lint: allow letter-paper only the marks are read\n    let set");
        assert_ne!(allowed, PLAIN);
        assert_eq!(hits_in(FILE, &allowed), []);
        // The path on two lines, below the comment.
        let split = PLAIN.replace("PrintSettings::", "\n        PrintSettings\n            ::");
        assert_eq!(hits_in(FILE, &split).iter().map(|h| (h.line, h.last)).collect::<Vec<_>>(), [(3, 4)]);
        let allowed =
            split.replace("        PrintSettings", "        // test-lint: allow letter-paper only the marks are read\n        PrintSettings");
        assert_ne!(allowed, split);
        assert_eq!(hits_in(FILE, &allowed), []);
    }
}
