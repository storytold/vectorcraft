//! Two rules for what an object loses when another object takes its look or its place.
//!
//! `unsettled-look`: a Transform effect with Random on takes its shares from the id of the object that has
//! it. Output that puts the appearance of an object on a new one draws the copies in other places than the
//! document does. `random_transform::settle_appearance` and `settle_own` set the values that the object
//! takes before the new one gets them. The rule reads the crates that write or draw a document ([`OUTPUT`]).
//! It reports `a.appearance = b.appearance.clone()` and `a.appearance = std::mem::take(&mut b.appearance)`
//! in a function that also calls `alloc_id` or `reid` unless it calls a function in [`SETTLES`] before the
//! assignment. It does not check which object gets the new id. It does not find an appearance taken through
//! a local or in the fields of a new object, or an id that another function gives.
//!
//! `unsettled-members`: an object that leaves an Intertwine group, a live object or a compound path keeps what
//! only that container gave it, or loses text wrap options, a look and a group that has too few members left.
//! `intertwine::settle_members` settles this after a move. The rule reads the commands of the engine. It
//! reports a `remove_many` whose objects the code uses, in a function that does not call `settle_members`.
//! `textwrap::taken_to` is no such call: it gives an object its text wrap options and settles nothing else.
//! A standalone call or a call whose result goes to `let _`, also one with a type, or `_ =` deletes the objects and is
//! exempt.
//! The rule does not check the order of the calls or find objects taken one at a time with `remove`.
//!
//! Both rules read code that ships and look at each function by itself. A closure belongs to the function
//! around it, and a call in it counts only when the closure runs: a closure with a name runs where its name is
//! used, and the call that gets a closure without one runs it.

use super::flow::{Callable, Span, callables, closure_around, is_declared, receiver, runs, runs_before};
use super::loops::shipped;
use super::{File, Hit, Rule, arm_end, calls_at, contains, is_assignment, let_pattern_end, matching, norm, skip_turbofish, skip_ws, words};

/// The crates whose new objects have to draw the same as the objects of the document. A command of the engine
/// makes objects of its own, and each takes shares of its own.
const OUTPUT: [&str; 7] =
    ["crates/doc/src/", "crates/effects/src/", "crates/eps/src/", "crates/flatten/src/", "crates/pdf/src/", "crates/render/src/", "crates/svg/src/"];

/// What gives an object a new id.
const NEW_IDS: [&str; 2] = ["alloc_id", "reid"];

/// What sets the values that an object takes by its id.
const SETTLES: [&str; 3] = ["settle_appearance", "settle_own", "settle_deep"];

/// The folder of the commands.
const COMMANDS: &str = "crates/engine/src/cmd/";

/// What settles objects that left their container.
const MOVES: [&str; 1] = ["settle_members"];

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    let looks = OUTPUT.iter().any(|dir| file.path.starts_with(dir)) && NEW_IDS.iter().any(|name| contains(&file.m, name.as_bytes()));
    let members = file.path.starts_with(COMMANDS) && contains(&file.m, b"remove_many");
    if !looks && !members {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    let calls = calls_at(m, 0, m.len()).into_iter().filter(|&(at, ..)| !is_declared(m, at)).collect();
    let code = Code { file, m, all: callables(m), calls };
    if looks {
        let note = "the new object takes other random shares than the one that had this appearance";
        code.looks().into_iter().map(|at| file.hit(at, Rule::UnsettledLook, "", note.to_owned())).collect()
    } else {
        let note = "the objects keep what the container they left gave them";
        code.members().into_iter().map(|at| file.hit(at, Rule::UnsettledMembers, "", note.to_owned())).collect()
    }
}

/// The code of a file, with its functions and calls.
struct Code<'a> {
    file: &'a File<'a>,
    m: &'a [u8],
    /// The functions, and the closures with a name.
    all: Vec<Callable>,
    /// The calls as [`calls_at`] gives them, without the declarations of functions.
    calls: Vec<(usize, String, bool)>,
}

impl Code<'_> {
    /// The body of the innermost function around `at`.
    fn owner(&self, at: usize) -> Option<Span> {
        self.all.iter().filter(|c| c.scope.is_none()).map(|c| c.body).filter(|&(from, to)| from < at && at < to).max()
    }

    /// Whether `function` calls one of `names` before the code at the given offset runs.
    fn calls_one_of(&self, names: &[&str], function: Span, before: usize) -> bool {
        // Both can run in one call of a closure around them, where the order of the code in that closure counts.
        let is_before = |at: usize| self.run_of(before, at, &mut vec![]).into_iter().any(|run| at < run && runs_before(self.m, &self.all, at, run));
        self.calls.iter().any(|(at, name, _)| names.contains(&name.as_str()) && self.owner(*at) == Some(function) && is_before(*at))
    }

    /// The way to the first run of the code at `at`: where the outermost closure around it that does not hold `other` runs,
    /// then where that one runs the next closure, and `at` itself at the end. It is only `at` when no closure is around it
    /// or nothing runs the closure. `seen` has the closures around the code that runs it.
    fn run_of(&self, at: usize, other: usize, seen: &mut Vec<usize>) -> Vec<usize> {
        let around = closure_around(self.m, &self.all, at).filter(|(span, _)| !(span.0 <= other && other < span.1) && !seen.contains(&span.0));
        let Some((span, own)) = around else { return vec![at] };
        seen.push(span.0);
        // The call that gets a closure without a name runs it.
        let places = own.map_or_else(|| vec![span.0], |own| runs(self.file, &self.all, own));
        // Of two places in one closure, the first one in it runs first.
        let mut way = places.into_iter().map(|place| self.run_of(place, other, seen)).min().unwrap_or_default();
        seen.pop();
        way.push(at);
        way
    }

    /// Where a new object gets the appearance of another one as it is.
    fn looks(&self) -> Vec<usize> {
        let taken = words(self.m, b"appearance", 0, self.m.len()).into_iter().filter(|&at| takes_a_look(self.m, at));
        let unsettled =
            |at: &usize| self.owner(*at).is_some_and(|own| self.calls_one_of(&NEW_IDS, own, own.1) && !self.calls_one_of(&SETTLES, own, *at));
        taken.filter(unsettled).collect()
    }

    /// Where objects leave their containers to be used again.
    fn members(&self) -> Vec<usize> {
        let taken = self.calls.iter().filter(|(at, name, method)| *method && name == "remove_many" && !is_dropped(self.m, *at, name));
        taken.map(|(at, ..)| *at).filter(|&at| self.owner(at).is_some_and(|own| !self.calls_one_of(&MOVES, own, own.1))).collect()
    }
}

/// Whether the `appearance` at `at` is a field that gets the appearance of another object.
fn takes_a_look(m: &[u8], at: usize) -> bool {
    let equals = skip_ws(m, at + "appearance".len());
    if !m[..at].trim_ascii_end().ends_with(b".") || !is_assignment(m, equals) {
        return false;
    }
    let value = norm(&m[equals + 1..arm_end(m, equals + 1)]);
    let moved = ["std::mem::take(", "core::mem::take(", "mem::take("].iter().any(|take| value.starts_with(take));
    value.ends_with(".appearance.clone()") || moved && value.ends_with(".appearance)")
}

/// Whether the statement containing the method call discards its result.
fn is_dropped(m: &[u8], at: usize, name: &str) -> bool {
    let (from, _) = receiver(m, at);
    let before = m[..from].trim_ascii_end();
    let start = discard_prefix(before).unwrap_or(before);
    if !matches!(start.last(), None | Some(b';' | b'{' | b'}')) {
        return false;
    }
    let mut end = after_call(m, at + name.len());
    while let Some(at) = end {
        let next = skip_ws(m, at);
        end = match m.get(next) {
            Some(b';') => return true,
            Some(b'?') => Some(next + 1),
            Some(b'.') if m[next..].starts_with(b".map_err") => after_call(m, next + ".map_err".len()),
            _ => None,
        };
    }
    false
}

/// The code before a trailing `let _ =`, `let _: Vec<Node> =` or `_ =`.
fn discard_prefix(before: &[u8]) -> Option<&[u8]> {
    let end = before.strip_suffix(b"=")?.len();
    // The last `let` of the code, when nothing but a type is between its `_` and the `=`.
    let typed = || {
        let at = words(before, b"let", 0, end).pop()?;
        let name = skip_ws(before, at + "let".len());
        let colon = skip_ws(before, name + 1);
        (before.get(name) == Some(&b'_') && before.get(colon) == Some(&b':') && let_pattern_end(before, name) == end).then_some(&before[..at])
    };
    if let Some(start) = typed() {
        return Some(start.trim_ascii_end());
    }
    let head = before[..end].trim_ascii_end().strip_suffix(b"_")?;
    let trimmed = head.trim_ascii_end();
    let start = if head.len() > trimmed.len() { trimmed.strip_suffix(b"let").unwrap_or(trimmed) } else { trimmed };
    Some(start.trim_ascii_end())
}

/// The end of the call whose name ends at `end`.
fn after_call(m: &[u8], end: usize) -> Option<usize> {
    matching(m, skip_turbofish(m, skip_ws(m, end))).map(|close| close + 1)
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    const FLATTEN: &str = "crates/flatten/src/apply.rs";
    const COMMAND: &str = "crates/engine/src/cmd/layer.rs";

    fn hits_in(rule: &str, path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == rule).collect()
    }

    fn lines(rule: &str, path: &str, src: &str) -> Vec<usize> {
        hits_in(rule, path, src).iter().map(|h| h.line).collect()
    }

    const LOOK: &str = concat!(
        "fn grouped(d: &mut Document, n: &mut Node) -> Node {\n",
        "    let mut g = Node::group(d.alloc_id(), vec![]);\n",
        "    g.appearance = n.appearance.clone();\n",
        "    g\n}\n",
    );

    #[test]
    fn a_new_object_that_gets_the_look_of_another_one_is_reported() {
        for path in ["crates/doc/src/live.rs", "crates/eps/src/writer.rs", "crates/pdf/src/export.rs", FLATTEN] {
            assert_eq!(lines("unsettled-look", path, LOOK), [3], "{path}");
        }
        for value in ["std::mem::take(&mut n.appearance)", "mem::take(&mut n.appearance)", "layers[0]\n        .appearance\n        .clone()"] {
            let src = LOOK.replace("n.appearance.clone()", value);
            assert_ne!(src, LOOK);
            assert_eq!(lines("unsettled-look", FLATTEN, &src), [3], "{value}");
        }
        let copy = LOOK.replace("Node::group(d.alloc_id(), vec![])", "d.reid(&n)");
        assert_ne!(copy, LOOK);
        assert_eq!(lines("unsettled-look", FLATTEN, &copy), [3]);
        let late = LOOK.replace("    g\n", "    settle_own(n);\n    g\n");
        assert_ne!(late, LOOK);
        assert_eq!(lines("unsettled-look", FLATTEN, &late), [3]);
        let other = format!("{LOOK}fn other(n: &mut Node) {{\n    settle_own(n);\n}}\n");
        assert_eq!(lines("unsettled-look", FLATTEN, &other), [3], "another function settles its own object");
        let declared = LOOK.replace("    g.appearance", "    fn settle_own(n: &mut Node) {}\n    g.appearance");
        assert_ne!(declared, LOOK);
        assert_eq!(lines("unsettled-look", FLATTEN, &declared), [4], "nothing calls it");
        let called = declared.replace("    g.appearance", "    settle_own(n);\n    g.appearance");
        assert_eq!(lines("unsettled-look", FLATTEN, &called), [0; 0]);
    }

    #[test]
    fn a_closure_settles_nothing_until_it_runs() {
        for (settle, found) in [
            ("let deferred = || settle_own(n);", vec![4]),
            ("let deferred = || settle_own(n); later(|| 1);", vec![4]),
            ("let deferred = || settle_own(n); let unused = || deferred();", vec![4]),
            ("drop(|| settle_own(n));", vec![4]),
            ("let deferred = || settle_own(n); deferred();", vec![]),
            ("let deferred = || settle_own(n); each(deferred);", vec![]),
            ("let deferred = || settle_own(n); let used = || deferred(); used();", vec![]),
            ("each(|| settle_own(n));", vec![]),
            ("n.iter_mut().for_each(|n| settle_own(n));", vec![]),
        ] {
            let src = LOOK.replace("    g.appearance", &format!("    {settle}\n    g.appearance"));
            assert_ne!(src, LOOK);
            assert_eq!(lines("unsettled-look", FLATTEN, &src), found, "{settle}");
        }
        // It runs after the new object has the look.
        let late =
            LOOK.replace("    g.appearance", "    let deferred = || settle_own(n);\n    g.appearance").replace("    g\n", "    deferred();\n    g\n");
        assert!(late.contains("deferred();"));
        assert_eq!(lines("unsettled-look", FLATTEN, &late), [4]);
        let inside = LOOK.replace(
            "    g.appearance = n.appearance.clone();",
            "    let fill = || {\n        settle_own(n);\n        g.appearance = n.appearance.clone();\n    };\n    fill();",
        );
        assert_ne!(inside, LOOK);
        assert_eq!(lines("unsettled-look", FLATTEN, &inside), [0; 0], "both are in one closure");
        // Each is in a closure of its own, and the order of the calls counts.
        for (calls, found) in [
            ("settle();\n    copy();", vec![]),
            ("copy();\n    settle();", vec![4]),
            ("copy();", vec![4]),
            // The call of a closure that calls the other one counts.
            ("let outer = || copy();\n    settle();\n    outer();", vec![]),
            ("let outer = || copy();\n    outer();\n    settle();", vec![4]),
            ("let outer = || n.iter().for_each(|_| copy());\n    settle();\n    outer();", vec![]),
            // One closure calls both.
            ("let mut outer = || { settle(); copy(); };\n    outer();", vec![]),
            ("let mut outer = || { copy(); settle(); };\n    outer();", vec![4]),
            ("let mut outer = || { copy(); settle(); copy(); };\n    outer();", vec![4]),
            ("let mut outer = || { settle(); copy(); };\n    copy();\n    outer();", vec![4]),
            ("let mut both = || { settle(); copy(); };\n    let mut outer = || both();\n    outer();", vec![]),
            ("let one = || settle();\n    let two = || copy();\n    let mut outer = || { one(); two(); };\n    outer();", vec![]),
            ("let one = || settle();\n    let two = || copy();\n    let mut outer = || { two(); one(); };\n    outer();", vec![4]),
            ("n.iter().for_each(|_| { settle(); copy(); });", vec![]),
            ("n.iter().for_each(|_| { copy(); settle(); });", vec![4]),
            // A borrow that is dropped runs nothing.
            ("let _ = &copy;\n    settle();\n    copy();", vec![]),
            ("settle_own(n);\n    copy();", vec![]),
        ] {
            let src = LOOK.replace(
                "    g.appearance = n.appearance.clone();",
                &format!("    let settle = || settle_own(n);\n    let copy = || g.appearance = n.appearance.clone();\n    {calls}"),
            );
            assert_ne!(src, LOOK);
            assert_eq!(lines("unsettled-look", FLATTEN, &src), found, "{calls}");
        }
        // Nothing makes the object, or settles the ones that moved.
        let unmade = LOOK.replace("Node::group(d.alloc_id(), vec![])", "black_square();\n    let renew = || d.alloc_id()");
        assert_ne!(unmade, LOOK);
        assert_eq!(lines("unsettled-look", FLATTEN, &unmade), [0; 0]);
        for (call, found) in [("", vec![2]), ("    settle();\n", vec![])] {
            let src = MOVE.replace("    insert(", &format!("    let settle = || settle_members(d, &[], &[], None);\n{call}    insert("));
            assert_ne!(src, MOVE);
            assert_eq!(lines("unsettled-members", COMMAND, &src), found, "{call}");
        }
    }

    #[test]
    fn appearance_assignments_can_end_without_a_semicolon() {
        for assignment in [
            "if copy { g.appearance = layers[index(x, y)].appearance.clone() }",
            "match source { Some(k) => g.appearance = k.appearance.clone(), None => () }",
            "consume(g.appearance = std::mem::take(&mut n.appearance));",
        ] {
            let src = LOOK.replace("g.appearance = n.appearance.clone();", assignment);
            assert_eq!(lines("unsettled-look", FLATTEN, &src), [3], "{assignment}");
        }
    }

    #[test]
    fn a_look_that_is_settled_or_stays_on_its_id_is_not_reported() {
        for settle in ["settle_appearance(&mut n.appearance, n.id.0);", "random_transform::settle_own(n);", "settle_deep(n, room);"] {
            let src = LOOK.replace("    g.appearance", &format!("    {settle}\n    g.appearance"));
            assert_ne!(src, LOOK);
            assert_eq!(lines("unsettled-look", FLATTEN, &src), [0; 0], "{settle}");
        }
        for (old, new) in [
            ("d.alloc_id()", "n.id"),
            ("g.appearance = n.appearance.clone()", "g.appearance = black_square().appearance"),
            ("g.appearance = n.appearance.clone()", "g.appearance = Appearance::none()"),
            ("g.appearance = n.appearance.clone()", "let same = g.appearance == n.appearance.clone()"),
            ("g.appearance = n.appearance.clone()", "g.appearance.effects = n.effects_as_group()"),
        ] {
            let src = LOOK.replace(old, new);
            assert_ne!(src, LOOK);
            assert_eq!(lines("unsettled-look", FLATTEN, &src), [0; 0], "{new}");
        }
        assert_eq!(lines("unsettled-look", COMMAND, LOOK), [0; 0], "an object that a command makes takes its own shares");
    }

    const MOVE: &str = "fn moved(d: &mut Document, ids: &[NodeId]) -> Result<()> {\n    let taken = d.remove_many(ids)?;\n    insert(d, taken)\n}\n";

    #[test]
    fn objects_taken_out_of_their_containers_are_reported() {
        assert_eq!(lines("unsettled-members", COMMAND, MOVE), [2]);
        for body in [
            "    let taken = if copy { copies(d) } else { d.remove_many(ids)? };\n    insert(d, taken)",
            "    let _taken = d.remove_many(&ids)?;\n    Ok(())",
            "    let _taken: Vec<Node> = d.remove_many(&ids)?;\n    Ok(())",
            "    let taken = d.remove_many(ids)?; fn settle_members() {}\n    insert(d, taken)",
            "    _ = d.remove_many(&ids)?.into_iter().for_each(insert);\n    Ok(())",
            "    insert(d, d.remove_many(ids)?)",
            "    d.remove_many(ids)?.into_iter().for_each(insert);\n    Ok(())",
            "    d.remove_many(ids).map(|taken| insert(taken, taken_to(d, id, to)))",
        ] {
            let src = format!("fn moved(d: &mut Document, ids: &[NodeId]) -> Result<()> {{\n{body}\n}}\n");
            assert_eq!(lines("unsettled-members", COMMAND, &src), [2], "{body}");
        }
        let other = format!("{MOVE}fn other(d: &mut Document) {{\n    settle_members(d, &[], &[], None);\n}}\n");
        assert_eq!(lines("unsettled-members", COMMAND, &other), [2], "another function settles its own objects");
    }

    #[test]
    fn deleted_and_settled_objects_are_not_reported() {
        for body in [
            "    d.remove_many(ids)?;\n    Ok(())",
            "    let _ = d.remove_many(&ids)?;\n    Ok(())",
            "    let _: Vec<Arc<Node>> = d.remove_many(&ids)?;\n    Ok(())",
            "    d.touch();\n    let _: [Node; 2] = d.remove_many(&ids)?;\n    Ok(())",
            "    _ = d.remove_many(&ids)?;\n    Ok(())",
            "    d.children(id)?;\n    d.remove_many(ids).map_err(|e| bad(C, format!(\"remove: {e}\")))?;\n    Ok(())",
            "    if gone {\n        d.remove_many(ids)?;\n    }\n    d\n        .remove_many(&outer)?;\n    Ok(())",
            "    let taken = d.remove_many(ids)?;\n    insert(d, taken);\n    super::intertwine::settle_members(d, &placed, &left, None)",
            "    let taken = d.remove(id)?;\n    insert(d, taken)",
        ] {
            let src = format!("fn moved(d: &mut Document, ids: &[NodeId]) -> Result<()> {{\n{body}\n}}\n");
            assert_eq!(lines("unsettled-members", COMMAND, &src), [0; 0], "{body}");
        }
        assert_eq!(lines("unsettled-members", "crates/doc/src/node/ops.rs", MOVE), [0; 0], "the rule is for commands");
    }

    #[test]
    fn only_code_that_ships_is_read() {
        for (rule, path, src) in [("unsettled-look", FLATTEN, LOOK), ("unsettled-members", COMMAND, MOVE)] {
            assert_eq!(lines(rule, path, &format!("#[cfg(test)]\nmod tests {{\n{src}}}\n")), [0; 0], "{rule}");
            assert_eq!(lines(rule, &path.replace(".rs", "/tests.rs"), src), [0; 0], "{rule}");
        }
    }

    #[test]
    fn a_hit_takes_a_reason() {
        for (rule, path, src, line, method) in [
            ("unsettled-look", FLATTEN, LOOK, "    g.appearance", "settle_appearance"),
            ("unsettled-members", COMMAND, MOVE, "    let taken", "settle_members"),
        ] {
            let found = hits_in(rule, path, src);
            assert_eq!(found.len(), 1, "{rule}");
            assert!(touches(&found[0], Some(&[found[0].line].into())) && !touches(&found[0], Some(&[1].into())), "{rule}");
            let failed = finish(&found, 0, 1, "main").unwrap_err();
            assert!(failed.contains(rule) && failed.contains(method), "{failed}");
            let allowed = src.replace(line, &format!("    // test-lint: allow {rule} the object has no such effect or container\n{line}"));
            assert_ne!(allowed, src);
            assert_eq!(lines(rule, path, &allowed), [0; 0], "{rule}");
        }
    }
}
