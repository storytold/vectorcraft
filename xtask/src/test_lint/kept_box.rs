//! The `kept-box` rule: a command that puts art in the place of an object and does not keep the box of
//! the envelopes around it.
//!
//! An envelope maps its contents from their box. When the art has other bounds than the object, the
//! envelope draws it, and the other art in it, at another place and size.
//! `Document::keep_envelope_sources` runs an edit and gives the envelopes the box they had.
//!
//! The rule reports an edit of the session ([`EDITS`]) in the code of `crates/engine/src/cmd` that ships,
//! in a function whose name has a word of [`REPLACES`]. The function, or a function of the same file that
//! the edit calls, has to use one of [`KEEPS`]. Which objects it gives is not checked.

use super::flow::{Callable, arguments, callables};
use super::loops::shipped;
use super::{File, Hit, Rule, calls_at};

/// The methods of a session that change the document.
const EDITS: [&str; 3] = ["edit", "edit_keeping_template_sources", "edit_with_placed_backdrops"];
/// The words in the name of a function that puts art in the place of an object.
const REPLACES: [&str; 5] = ["expand", "outline", "outlines", "rasterize", "flatten"];
/// The methods of a document that keep the box of the envelopes around replaced objects, and the function
/// that keeps the box of one envelope.
const KEEPS: [&str; 3] = ["keep_envelope_sources", "keep_envelope_sources_each", "keep_envelope_source"];

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !file.path.starts_with("crates/engine/src/cmd/") {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let functions: Vec<Callable> = callables(&m).into_iter().filter(|c| c.scope.is_none()).collect();
    let keeps = |(from, to): (usize, usize)| calls_at(&m, from, to).iter().any(|(_, name, _)| KEEPS.contains(&name.as_str()));
    let mut out = vec![];
    for (at, name, method) in calls_at(&m, 0, m.len()) {
        if !method || !EDITS.contains(&name.as_str()) {
            continue;
        }
        let around = functions.iter().filter(|f| (f.body.0..f.body.1).contains(&at)).min_by_key(|f| f.body.1 - f.body.0);
        let Some(f) = around.filter(|f| f.name.split('_').any(|word| REPLACES.contains(&word))) else { continue };
        let calls = arguments(&m, at).into_iter().flat_map(|(from, to)| calls_at(&m, from, to));
        let called: Vec<String> = calls.filter(|(_, _, method)| !method).map(|(_, name, _)| name).collect();
        if keeps(f.body) || functions.iter().any(|f| called.contains(&f.name) && keeps(f.body)) {
            continue;
        }
        let note = format!("`{}` does not keep the box of the envelopes around what it replaces", f.name);
        out.push(file.hit(at, Rule::KeptBox, "", note));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "kept-box").collect()
    }

    const PATH: &str = "crates/engine/src/cmd/stars.rs";
    const COMMAND: &str = "fn expand_star(s: &mut Session, ids: &[NodeId]) -> Result<()> {\n    s.edit(\"Expand Star\", |d, _| put_art(d, ids))\n}\n\nfn put_art(d: &mut Document, ids: &[NodeId]) -> Result<()> {\n    ids.iter().try_for_each(|id| d.remove(*id))\n}\n";

    /// [`COMMAND`] with `new` for `old`, which it has.
    fn command_with(old: &str, new: &str) -> String {
        assert!(COMMAND.contains(old), "{old}");
        COMMAND.replace(old, new)
    }

    #[test]
    fn a_command_that_replaces_objects_without_keeping_the_box_is_reported() {
        let found = hits_in(PATH, COMMAND);
        assert_eq!(found.iter().map(|h| h.line).collect::<Vec<_>>(), [2]);
        assert!(touches(&found[0], Some(&[2].into())) && !touches(&found[0], Some(&[1].into())));
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("kept-box") && failed.contains("keep_envelope_sources"), "{failed}");
        let allowed = command_with("    s.edit", "    // test-lint: allow kept-box a star has the bounds of its art\n    s.edit");
        assert_eq!(hits_in(PATH, &allowed), []);
        for (old, new) in [
            ("s.edit(", "s.edit_keeping_template_sources("),
            ("s.edit(", "s.edit_with_placed_backdrops("),
            ("fn expand_star", "fn star_outlines"),
            ("fn expand_star", "fn rasterize"),
            ("fn expand_star", "fn flatten"),
        ] {
            assert_eq!(hits_in(PATH, &command_with(old, new)).len(), 1, "{new}");
        }
    }

    #[test]
    fn a_kept_box_and_other_edits_are_not_reported() {
        for (old, new) in [
            ("put_art(d, ids))", "d.keep_envelope_sources(ids, |d| put_art(d, ids)))"),
            ("ids.iter().try_for_each(|id| d.remove(*id))", "d.keep_envelope_sources_each(ids, |d, id| d.remove(id))"),
            ("ids.iter().try_for_each(|id| d.remove(*id))", "live::keep_envelope_source(put(d, ids)?, source)"),
            ("fn expand_star", "fn move_star"),
            ("fn expand_star", "fn expanded_star"),
            ("s.edit(", "s.select("),
        ] {
            assert_eq!(hits_in(PATH, &command_with(old, new)), [], "{new}");
        }
        for path in ["crates/engine/src/session.rs", "crates/engine/src/cmd/stars/tests.rs", "crates/engine-tests-paint/src/cmd/stars.rs"] {
            assert_eq!(hits_in(path, COMMAND), [], "{path}");
        }
        assert_eq!(hits_in(PATH, &format!("#[cfg(test)]\nmod tests {{\n{COMMAND}}}\n")), []);
    }
}
