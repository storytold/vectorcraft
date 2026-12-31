//! The `translated-status` rule: a status message that is stored in the language of the interface.
//!
//! The status bar keeps its message in English, translates it with `i18n::msg` when it draws, and gives the same
//! text to agents and scripts. `app.status(tl!("No document"))` stores the translation instead, so an agent reads
//! another text in each language, and the message stays in the old language after the language is changed.
//!
//! In the code of the interface and the apps that ships, the rule reports a `tl!` in the argument of `.status(…)`
//! and `.status_first(…)` of the app, or in the value of `ui.status`. It follows the argument into the `let` of a
//! local when the local is the whole argument. The rule does not report:
//!
//! - a `tl_later!`, which keeps the English text;
//! - a `.status(…)` of another value than `app`, such as a badge that draws its text itself;
//! - a field with another path than `ui.status`, because the code that draws it can expect the translation.

use super::flow::{Source, Span, arguments, callables, receiver, source, unborrowed};
use super::loops::shipped;
use super::{
    File, Hit, Rule, block_tail_start, calls_at, contains, enclosing_open, is_assignment, is_ident, let_body, loop_body, matching, norm, plain_local,
    skip_ws, statement_end, words,
};

/// The methods of the app that store a status message.
const SETTERS: &[&str] = &["status", "status_first"];

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    let interface = file.path.starts_with("crates/ui-") || file.path.starts_with("apps/");
    if !interface || !contains(&file.m, b"tl!") || !contains(&file.m, b"status") {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let set = calls_at(&m, 0, m.len()).into_iter().filter(|(at, name, method)| *method && SETTERS.contains(&name.as_str()) && is_app(&m, *at));
    let given = set.filter_map(|(at, ..)| match arguments(&m, at)[..] {
        [message] => Some((at, message)),
        _ => None,
    });
    let messages: Vec<(usize, Span)> =
        given.chain(words(&m, b"status", 0, m.len()).into_iter().filter_map(|at| Some((at, stored(&m, at)?)))).collect();
    if messages.is_empty() {
        return vec![];
    }
    let all = callables(&m);
    let hit = |(at, message): (usize, Span)| {
        let (from, to) = unborrowed(&m, message);
        let text = norm(&m[from..to]);
        let name = [".clone()", ".into()", ".to_owned()", ".to_string()"].iter().find_map(|end| text.strip_suffix(end)).unwrap_or(&text);
        let value = match plain_local(name).then(|| source(&m, &all, name, at)) {
            Some(Some(Source::Let(value))) => value,
            _ => (from, to),
        };
        let translated: Vec<usize> =
            calls_at(&m, value.0, value.1).into_iter().filter(|(tl, name, _)| name == "tl!" && in_value(&m, value, *tl)).map(|(tl, ..)| tl).collect();
        let (&first, set) = (translated.first()?, file.lines.of(at));
        let note = if file.lines.of(first) == set { String::new() } else { format!(", set on line {set},") };
        let hit = file.hit(first, Rule::TranslatedStatus, "", format!("the status bar's message{note} is stored in the language of the interface"));
        // A change of any of the texts counts.
        Some(Hit { gates: translated.iter().map(|&tl| file.lines.of(tl)).chain([set]).collect(), ..hit })
    };
    messages.into_iter().filter_map(hit).collect()
}

/// Whether `at` contributes to the message rather than choosing a branch or running before a block's tail.
fn in_value(m: &[u8], (from, to): Span, at: usize) -> bool {
    ![b"if".as_slice(), b"match"].into_iter().any(|keyword| {
        words(m, keyword, from, at).into_iter().filter(|&start| !m[..start].ends_with(b"r#")).any(|start| {
            let end = enclosing_open(m, start).and_then(|open| matching(m, open)).map_or(to, |close| to.min(close));
            let m = &m[..end];
            let head = skip_ws(m, start + keyword.len());
            let guard = if keyword == b"if" { guard_end(m, head) } else { None };
            let branch = guard.or_else(|| {
                if keyword == b"if" && m[head..].starts_with(b"let") && !m.get(head + 3).copied().is_some_and(is_ident) {
                    let_body(m, head + 3).map(|(_, open, _)| open)
                } else {
                    loop_body(m, head).map(|(open, _)| open)
                }
            });
            branch.is_some_and(|open| at < open)
        })
    }) && std::iter::successors(enclosing_open(m, at), |&open| enclosing_open(m, open))
        .take_while(|&open| open >= from)
        .filter(|&open| m[open] == b'{')
        .all(|open| matching(&m[..to], open).is_none_or(|close| at >= block_tail_start(m, open + 1, close)))
}

/// The `=>` after the condition at `from`, when it is the guard of a `match` arm.
fn guard_end(m: &[u8], from: usize) -> Option<usize> {
    let mut at = from;
    while at < m.len() {
        match m[at] {
            b'(' | b'[' => at = matching(m, at)? + 1,
            b'{' | b',' | b';' => return None,
            b'=' if m[at..].starts_with(b"=>") => return Some(at),
            _ => at += 1,
        }
    }
    None
}

/// Whether the method at `at` is called on the app: `app.status`, `self.app.status`.
fn is_app(m: &[u8], at: usize) -> bool {
    let (from, to) = receiver(m, at);
    m[from..to].trim_ascii().strip_suffix(b"app").is_some_and(|before| !before.last().is_some_and(|&c| is_ident(c)))
}

/// The value that an assignment gives the `status` at `at` of the app's `ui`.
fn stored(m: &[u8], at: usize) -> Option<Span> {
    let equals = skip_ws(m, at + "status".len());
    let (from, to) = receiver(m, at);
    let of_ui = m[from..to].trim_ascii().strip_suffix(b"ui").is_some_and(|before| before.trim_ascii_end().ends_with(b"."));
    (of_ui && is_assignment(m, equals)).then(|| (equals + 1, statement_end(m, equals)))
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, lint_file, touches};
    use super::Hit;

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "translated-status").collect()
    }

    /// The lines with a hit in a function with `body`, whose first line is line 2.
    fn found(body: &str) -> Vec<usize> {
        let src = format!("fn close(app: &mut App, name: &str) {{\n{body}\n}}\n");
        hits_in("crates/ui-egui/src/closed.rs", &src).into_iter().map(|h| h.line).collect()
    }

    #[test]
    fn a_stored_translation_is_reported() {
        for (body, line) in [
            ("app.status(tl!(\"No document\"));", 2),
            ("app.status(tl!(\"No document\").to_string());", 2),
            ("self.app.status(tl!(\"No document\"));", 2),
            ("app\n    .status(\n        crate::i18n::fmt(tl!(\"{name} is open\"), &[(\"name\", name)]),\n    );", 4),
            ("app.status(format!(\"{} {name}\", tl!(\"Could not open\")));", 2),
            ("app.status(if first { tl!(\"No variable\") } else { tl!(\"No data set\") });", 2),
            ("match r {\n    Err(e) => app.status(tl!(\"No document\")),\n    Ok(_) => {}\n}", 3),
            ("app.status(match r {\n    Some(n) if n == 0 => tl!(\"No data set\"),\n    _ => \"Ready\",\n});", 3),
            ("app.status(match r {\n    Some(n) => if n { \"Ready\" } else { \"Waiting\" },\n    None => tl!(\"No data set\"),\n});", 4),
            ("app.status_first(tl!(\"Safe Mode is on\"));", 2),
            ("app.ui.status = tl!(\"No document\").into();", 2),
            ("let reason = tl!(\"No document\");\nlog(reason);\napp.status(reason);", 2),
            ("let reason = crate::i18n::fmt(tl!(\"{name} is open\"), &[]);\napp.status(reason.clone());", 2),
        ] {
            assert_eq!(found(body), [line], "{body}");
        }
    }

    #[test]
    fn an_english_status_and_other_texts_are_not_reported() {
        for body in [
            "app.status(\"No document\");",
            "app.status(crate::i18n::fmt(\"{name} is open\", &[(\"name\", name)]));",
            "app.status(tl_later!(\"No document\"));",
            "app.status(error);",
            "app.status(match label { s if s == tl!(\"Open\") => \"Ready\", _ => \"Waiting\" });",
            "ui.label(tl!(\"No document\")); app.status(\"No document\");",
            "let label = tl!(\"No document\"); let label = message(r); app.status(label); ui.label(label);",
            // Another `status`.
            "Badge::new().status(tl!(\"Ready\")).show(ui);",
            "row.status(tl!(\"Ready\"));",
            "let status = tl!(\"Ready\"); ui.label(status);",
            "let row = Row { status: tl!(\"Ready\") };",
            "self.status = Some(tl!(\"Ready\"));",
            "if app.ui.status == tl!(\"Ready\") { close(); }",
            "app.status_shown(tl!(\"Ready\"));",
            "// test-lint: allow translated-status the text names a menu item\napp.status(tl!(\"Ready\"));",
        ] {
            assert_eq!(found(body), [0; 0], "{body}");
        }
        let src = "fn close(app: &mut App) {\n    app.status(tl!(\"No document\"));\n}\n";
        for (path, count) in [
            ("crates/ui-dialogs/src/variables.rs", 1),
            ("apps/vectorcraft/src/main.rs", 1),
            ("crates/engine/src/session.rs", 0),
            ("crates/ui-egui/src/closed/tests.rs", 0),
        ] {
            assert_eq!(hits_in(path, src).len(), count, "{path}");
        }
        assert_eq!(hits_in("crates/ui-egui/src/closed.rs", &format!("#[cfg(test)]\nmod checks {{\n{src}}}\n")).len(), 0);
    }

    #[test]
    fn a_change_of_the_call_or_of_the_local_counts() {
        let src = "fn close(app: &mut App) {\n    let reason = tl!(\"No document\");\n    log(reason);\n    app.status(reason);\n}\n";
        let branches = "fn close(app: &mut App) {\n    app.status(if first {\n        tl!(\"No variable\")\n    } else {\n        tl!(\"No data set\")\n    });\n}\n";
        let block = concat!(
            "fn close(app: &mut App) {\n",
            "    app.status({\n",
            "        log(tl!(\"Opening\"));\n",
            "        if first {\n",
            "            log(tl!(\"Checking\"));\n",
            "            tl!(\"No variable\")\n",
            "        } else {\n",
            "            match r {\n",
            "                Ok(_) => tl!(\"No data set\"),\n",
            "                Err(_) => { tl!(\"Could not open\") }\n",
            "            }\n",
            "        }\n",
            "    });\n",
            "}\n",
        );
        let choices = concat!(
            "fn close(app: &mut App) {\n",
            "    app.status(if name ==\n",
            "        tl!(\"Ready\") {\n",
            "        crate::i18n::fmt(tl!(\"{name} is open\"), &[])\n",
            "    } else {\n",
            "        match label(tl!(\"Open\")) {\n",
            "            true => format!(\"{}\", tl!(\"No document\")),\n",
            "            false => \"Ready\",\n",
            "        }\n",
            "    });\n",
            "}\n",
        );
        for (src, lines) in [(src, vec![2, 4]), (branches, vec![2, 3, 5]), (block, vec![2, 6, 9, 10]), (choices, vec![2, 4, 7])] {
            let hits = hits_in("crates/ui-egui/src/closed.rs", src);
            assert_eq!(hits.len(), 1, "{src}");
            let counting: Vec<usize> = (1..=src.lines().count()).filter(|&line| touches(&hits[0], Some(&[line].into()))).collect();
            assert_eq!(counting, lines, "{src}");
        }
    }
}
