//! The `path-slash` rule: a path of the file system whose `\` becomes `/` on every system.
//!
//! `dir.to_string_lossy().replace('\\', "/")` writes a Windows path with `/`. On other systems `\` is
//! a character of a file's name, so the text names another file.
//!
//! In code that ships, the rule reports `replace('\\', "/")` on the text that `to_string_lossy`,
//! `to_str` or `display` gives, in the same expression or through one local. It does not report a call
//! that runs only on Windows: under `#[cfg(windows)]`, or in the block of an `if cfg!(windows)` or of an
//! `if windows`. It does not follow a parameter or a second local, so it does not find a path that the
//! function gets as text, and it reports a call after `if !cfg!(windows) { return … }`.

use super::flow::{Source, Span, arguments, callables, receiver, source};
use super::loops::shipped;
use super::{File, Hit, Rule, calls_at, cfg_expr_value, cfgs_at, contains, enclosing_open, is_ident, statement_start, words};

/// The methods that give the text of a path.
const TEXT_OF_PATH: [&str; 3] = ["to_string_lossy", "to_str", "display"];

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !contains(&file.m, b".replace") || !TEXT_OF_PATH.iter().any(|name| contains(&file.m, name.as_bytes())) {
        return vec![];
    }
    if module_cfgs.iter().any(|pred| only_windows(pred)) {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    let calls = calls_at(m, 0, m.len()).into_iter().filter(|(_, name, method)| *method && name == "replace");
    let slashed: Vec<usize> = calls.map(|(at, ..)| at).filter(|&at| to_slashes(file, &arguments(m, at))).collect();
    if slashed.is_empty() {
        return vec![];
    }
    let all = callables(m);
    let mut hits = vec![];
    for at in slashed {
        let (from, to) = receiver(m, at);
        let mut text = (from, to);
        if !of_path(m, text) {
            let name = from + m[from..to].iter().take_while(|&&c| is_ident(c)).count();
            let Some(Source::Let(value)) = source(m, &all, &String::from_utf8_lossy(&m[from..name]), at) else { continue };
            text = value;
        }
        if !of_path(m, text) || on_windows(file, m, at) {
            continue;
        }
        let mut hit = file.hit(at, Rule::PathSlash, "", "a `\\` in a name of the path becomes a `/` on every system".to_owned());
        for (from, to) in [text, (from, at)] {
            hit.gates.extend(file.lines.of(from)..=file.lines.of(to.saturating_sub(1)));
        }
        hits.push(hit);
    }
    hits
}

/// Whether the arguments of `replace` write a `/` for each `\`.
fn to_slashes(file: &File, args: &[Span]) -> bool {
    let [what, with] = args else { return false };
    matches!(file.src_norm(*what).as_str(), r"'\\'" | r#""\\""# | r##"r"\""##) && file.src_norm(*with) == "\"/\""
}

/// Whether the expression asks for the text of a path.
fn of_path(m: &[u8], (from, to): Span) -> bool {
    calls_at(m, from, to).iter().any(|(_, name, method)| *method && TEXT_OF_PATH.contains(&name.as_str()))
}

/// Whether the code at `at` runs only on Windows.
fn on_windows(file: &File, m: &[u8], at: usize) -> bool {
    if cfgs_at(&file.cfgs, at).iter().any(|(pred, ..)| only_windows(pred)) {
        return true;
    }
    let mut inside = at;
    while let Some(open) = enclosing_open(m, inside) {
        if m[open] == b'{' {
            let head = condition_start(m, open);
            // An `if` inside a block of the condition is not the one that `open` belongs to.
            let outside = enclosing_open(m, open);
            let own_if = words(m, b"if", head, open).into_iter().rfind(|&at| enclosing_open(m, at) == outside);
            if own_if.is_some_and(|at| asks_for_windows(&file.src_norm((at + "if".len(), open)))) {
                return true;
            }
        }
        inside = open;
    }
    false
}

/// Where the statement that has its block at `open` starts. A block that is an operand of the condition
/// (`a && { b() }`) does not start another statement.
fn condition_start(m: &[u8], open: usize) -> usize {
    let operand = |head: usize| {
        let block = enclosing_open(m, m[..head].trim_ascii_end().strip_suffix(b"}")?.len())?;
        let before = m[..block].trim_ascii_end();
        (before.ends_with(b"&&") || before.ends_with(b"||")).then_some(block)
    };
    let mut head = statement_start(m, 0, open);
    while let Some(block) = operand(head) {
        head = statement_start(m, 0, block);
    }
    head
}

/// Whether the condition, without whitespace, holds only on Windows.
fn asks_for_windows(condition: &str) -> bool {
    let either = operands(condition, "||");
    if either.len() > 1 {
        return either.into_iter().all(asks_for_windows);
    }
    let both = operands(condition, "&&");
    if both.len() > 1 {
        return both.into_iter().any(asks_for_windows);
    }
    if let Some(inner) = condition.strip_prefix('(').and_then(|rest| rest.strip_suffix(')')) {
        return asks_for_windows(inner);
    }
    let cfg = condition.strip_prefix("cfg!(").and_then(|pred| pred.strip_suffix(')'));
    condition == "windows" || cfg.is_some_and(only_windows)
}

/// The parts of `condition` between the `operator`s outside its brackets.
fn operands<'a>(condition: &'a str, operator: &str) -> Vec<&'a str> {
    let (mut parts, mut depth, mut start) = (vec![], 0usize, 0);
    for (at, c) in condition.char_indices() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            _ if depth == 0 && at >= start && condition[at..].starts_with(operator) => {
                parts.push(&condition[start..at]);
                start = at + operator.len();
            }
            _ => {}
        }
    }
    parts.push(&condition[start..]);
    parts
}

/// Whether the predicate of a `cfg` can hold on no other system than Windows.
fn only_windows(pred: &str) -> bool {
    let named = |atom: &str| matches!(atom, "windows" | "target_os=\"windows\"" | "target_family=\"windows\"");
    cfg_expr_value(pred, &|atom| named(atom).then_some(false)) == Some(false)
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "path-slash").collect()
    }

    fn in_function(body: &str) -> usize {
        hits_in("crates/x/src/folder.rs", &format!("fn text(dir: &Path, windows: bool) -> String {{\n{body}\n}}\n")).len()
    }

    #[test]
    fn a_path_whose_backslashes_become_slashes_on_every_system_is_reported() {
        for body in [
            r#"    dir.to_string_lossy().replace('\\', "/")"#,
            r#"    dir.to_string_lossy().replace("\\", "/")"#,
            r#"    dir.join("a").display().to_string().replace('\\', "/")"#,
            r#"    dir.to_str().unwrap().replace('\\', "/")"#,
            "    dir\n        .to_string_lossy()\n        .replace('\\\\', \"/\")",
            "    let abs = std::path::absolute(dir).map_or_else(|_| String::new(), |p| p.to_string_lossy().into_owned());\n    abs.replace('\\\\', \"/\")",
            // The block of another system, and of a condition that also holds there.
            r#"    if !cfg!(windows) { dir.to_string_lossy().replace('\\', "/") } else { String::new() }"#,
            r#"    if cfg!(windows) { String::new() } else { dir.to_string_lossy().replace('\\', "/") }"#,
            r#"    if cfg!(windows) || dir.is_absolute() { dir.to_string_lossy().replace('\\', "/") } else { String::new() }"#,
            r#"    if cfg!(windows) || { ready() } { dir.to_string_lossy().replace('\\', "/") } else { String::new() }"#,
            r#"    if cfg!(windows) && { ready() } { String::new() } else { dir.to_string_lossy().replace('\\', "/") }"#,
            r#"    if cfg!(any(windows, target_os = "macos")) { dir.to_string_lossy().replace('\\', "/") } else { String::new() }"#,
        ] {
            assert_eq!(in_function(body), 1, "{body}");
        }
    }

    #[test]
    fn a_windows_path_and_other_text_are_not_reported() {
        for body in [
            r#"    if cfg!(windows) { dir.to_string_lossy().replace('\\', "/") } else { dir.to_string_lossy().into_owned() }"#,
            r#"    if windows && dir.is_absolute() { dir.to_string_lossy().replace('\\', "/") } else { String::new() }"#,
            r#"    if cfg!(windows) && (dir.is_file() || dir.is_dir()) { dir.to_string_lossy().replace('\\', "/") } else { String::new() }"#,
            r#"    if cfg!(windows) && { ready() } { dir.to_string_lossy().replace('\\', "/") } else { String::new() }"#,
            r#"    if cfg!(windows) && { if ready() { a } else { b } } { dir.to_string_lossy().replace('\\', "/") } else { String::new() }"#,
            r#"    if cfg!(windows) && { ready() } && { dir.is_dir() } { dir.to_string_lossy().replace('\\', "/") } else { String::new() }"#,
            r#"    if (windows || cfg!(windows)) { dir.to_string_lossy().replace('\\', "/") } else { String::new() }"#,
            r#"    if cfg!(target_os = "windows") { for d in dir { out.push(d.to_string_lossy().replace('\\', "/")); } }"#,
            "    #[cfg(windows)]\n    let text = dir.to_string_lossy().replace('\\\\', \"/\");\n    text",
            // Other replacements, and text that is no path of this system.
            r#"    dir.to_string_lossy().replace('\\', "\\\\")"#,
            r#"    dir.to_string_lossy().replace(' ', "/")"#,
            r#"    link.href.replace('\\', "/")"#,
            "    let name = dir.to_string_lossy();\n    let name = stored(&link);\n    name.replace('\\\\', \"/\")",
        ] {
            assert_eq!(in_function(body), 0, "{body}");
        }
    }

    #[test]
    fn only_code_that_ships_is_read() {
        let src = "fn text(dir: &Path) -> String {\n    dir.to_string_lossy().replace('\\\\', \"/\")\n}\n";
        assert_eq!(hits_in("crates/x/src/folder.rs", src).len(), 1);
        assert_eq!(hits_in("crates/x/src/tests.rs", src), []);
        assert_eq!(hits_in("crates/x/src/folder.rs", &format!("#[cfg(test)]\nmod tests {{\n{src}}}\n")), []);
        let windows = Ctx { module_cfgs: [("crates/x/src/folder.rs".to_owned(), vec!["windows".to_owned()])].into(), ..Ctx::default() };
        assert_eq!(lint_file("crates/x/src/folder.rs", src, &windows), []);
    }

    #[test]
    fn the_hit_is_the_replacement_and_takes_a_reason() {
        let src = "fn text(dir: &Path) -> String {\n    let text = dir.to_string_lossy();\n    text.replace('\\\\', \"/\")\n}\n";
        let found = hits_in("crates/x/src/folder.rs", src);
        assert_eq!(found.iter().map(|h| h.line).collect::<Vec<_>>(), [3]);
        assert!(touches(&found[0], Some(&[2].into())), "the text of the path");
        assert!(!touches(&found[0], Some(&[1].into())));
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("path-slash") && failed.contains("cfg!(windows)"), "{failed}");
        let allowed = src.replace("    text.", "    // test-lint: allow path-slash the folder's name is fixed\n    text.");
        assert_ne!(src, allowed);
        assert_eq!(hits_in("crates/x/src/folder.rs", &allowed), []);
    }
}
