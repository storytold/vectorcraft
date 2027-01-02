//! The `path-slash` rule: a path of the file system whose `\` becomes `/` on every system.
//!
//! `dir.to_string_lossy().replace('\\', "/")` writes a Windows path with `/`. On other systems `\` is
//! a character of a file's name, so the text names another file.
//!
//! In code that ships, the rule reports `replace('\\', "/")` on the text that `to_string_lossy`,
//! `to_str` or `display` gives, in the same expression or through one local. It does not report a call
//! that runs only on Windows: under `#[cfg(windows)]`, or in the block of an `if cfg!(windows)` or of an
//! `if windows`. Of a local that holds a tuple or a struct it reads only the part that the call replaces in,
//! and it skips a path that the value uses only in the condition of an `if`. It does not follow a parameter
//! or a second local, so it does not find a path that the function gets as text, and it reports a call after
//! `if !cfg!(windows) { return … }`.

use super::command_params::literal;
use super::flow::{Callable, Source, Span, arguments, bare, callables, receiver, source, unborrowed};
use super::loops::{checked_open, jump_target, shipped};
use super::name_scopes::binders;
use super::types::{after_attributes, plain_name};
use super::{
    File, Hit, Rule, arm_end, before_name, calls_at, cfg_expr_value, cfgs_at, contains, enclosing_open, find, matching, name_byte, skip_turbofish,
    skip_ws, split_args, statement_start, turbofish_head, unescape, words,
};

/// The methods that give the text of a path.
const TEXT_OF_PATH: [&str; 3] = ["to_string_lossy", "to_str", "display"];

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !contains(&file.m, b"replace") || !TEXT_OF_PATH.iter().any(|name| contains(&file.m, name.as_bytes())) {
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
            let (start, end) = plain_name(m, from);
            let Some(Source::Let(value)) = source(m, &all, &String::from_utf8_lossy(&m[start..end]), at) else { continue };
            let Some(part) = part_of(m, &all, value, value, (end, to)) else { continue };
            text = in_block(m, &all, value, part);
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
    let text = |arg: Span| literal(file.src, &file.m, arg);
    let character = |arg: Span| {
        let (from, to) = unborrowed(&file.m, arg);
        file.m[from..to].strip_prefix(b"'")?.strip_suffix(b"'")?;
        Some(unescape(&String::from_utf8_lossy(&file.src[from + 1..to - 1])))
    };
    text(*what).or_else(|| character(*what)).as_deref() == Some("\\") && text(*with).as_deref() == Some("/")
}

/// The part of the value of a local that `rest`, the code after the name of the local, reads: the element of a
/// tuple for `.1`, or what a struct gives its field for `.text`, also when the tuple or the struct is the value of a
/// block. It is the whole value for a method call, for an element of a value that is not written as a tuple, and for a
/// field of a value without braces, as `Link::new(text)`. `None` is a field that the value does not show. `whole` is the
/// code around `value` whose locals a field can read.
fn part_of(m: &[u8], all: &[Callable], whole: Span, mut value: Span, mut rest: Span) -> Option<Span> {
    loop {
        let dot = skip_ws(m, rest.0);
        if dot >= rest.1 || m[dot] != b'.' {
            return Some(value);
        }
        let (start, end) = plain_name(m, skip_ws(m, dot + 1));
        let name = &m[start..end];
        let (from, to) = block_value(m, value);
        if let Some(index) = std::str::from_utf8(name).ok().and_then(|name| name.parse::<usize>().ok()) {
            if m.get(from) != Some(&b'(') || matching(m, from) != Some(to - 1) {
                return Some(value);
            }
            value = *split_args(m, from + 1, to - 1).get(index)?;
        } else if m.get(skip_turbofish(m, skip_ws(m, end))) == Some(&b'(') {
            return Some(value);
        } else {
            let Some(open) = m[from..to].iter().position(|&c| c == b'{').map(|open| from + open) else { return Some(value) };
            if matching(m, open)? + 1 != to || !is_struct_path(&m[from..open]) {
                // The struct is in a branch, as in `if a { Link { text: … } } else { … }`.
                let given = |at: usize| field_at(m, (at, at + name.len()), from);
                return words(m, name, from, to).into_iter().filter_map(given).find(|&field| of_path(m, in_block(m, all, whole, field)));
            }
            value = split_args(m, open + 1, to - 1).into_iter().find_map(|(from, to)| {
                let (start, end) = plain_name(m, after_attributes(m, from, to));
                let colon = skip_ws(m, end);
                // `Link { text }` takes the local `text`.
                let given = if colon < to && m[colon] == b':' { colon + 1 } else { start };
                (&m[start..end] == name).then_some((given, to))
            })?;
        }
        rest.0 = end;
    }
}

/// What a struct that the code from `from` can have as its value gives its field with the name at `name`: the code after
/// the `:`, or the name itself in `Link { text }`. `None` for a name that is no field, and for one in the pattern of a
/// `let`.
fn field_at(m: &[u8], name: Span, from: usize) -> Option<Span> {
    let (at, end) = name;
    let is_entry = matches!(before_name(m, at).last(), Some(b'{' | b',' | b']'));
    let open = enclosing_open(m, at).filter(|&open| is_entry && m[open] == b'{')?;
    let head = turbofish_head(m[..open].trim_ascii_end());
    let start = head.len() - head.iter().rev().take_while(|&&c| name_byte(c)).count();
    if !is_result(m, (start, open), from) {
        return None;
    }
    let next = skip_ws(m, end);
    match m.get(next)? {
        b':' => (m.get(next + 1) != Some(&b':')).then(|| (next + 1, arm_end(m, next + 1))),
        // `Link { text }`, and not the block of `if own { text }`.
        b',' | b'}' => {
            let is_struct = String::from_utf8_lossy(&head[start..]).starts_with(char::is_uppercase);
            (is_struct && !binders(m).let_declares(&m[at..end], at)).then_some(name)
        }
        _ => None,
    }
}

/// Whether the struct with its name at `start` and its `{` at `open` can be the value of the code from `from`. It is not
/// when it is in a statement with a `;` or in the head of an `if` or a `match`, or in the value of a field
/// (`Link { label: Label { … } }`). A `break` gives its value to the loop or the block that it leaves.
fn is_result(m: &[u8], (start, open): Span, from: usize) -> bool {
    let in_head_of = |word: &[u8]| words(m, word, from, start).into_iter().any(|at| start < head_end(m, at + word.len(), open + 1));
    if in_head_of(b"if") || in_head_of(b"match") {
        return false;
    }
    let mut at = open;
    while let Some(around) = enclosing_open(m, at).filter(|&around| around >= from) {
        let is_jump = |jump: &usize| enclosing_open(m, *jump) == Some(around) && at < arm_end(m, *jump);
        at = if let Some(jump) = words(m, b"break", around + 1, at).into_iter().rfind(is_jump) {
            let Some((target, _)) = jump_target(m, jump).filter(|&(target, _)| target >= from) else { return false };
            target
        } else if m.get(arm_end(m, at)) == Some(&b';') || is_in_field(m, around, at) {
            return false;
        } else {
            around
        };
    }
    true
}

/// Whether the code at `at`, in the brackets that open at `around`, is in what a struct gives one of its fields:
/// `Link { label: Label { … } }`.
fn is_in_field(m: &[u8], around: usize, at: usize) -> bool {
    let Some((from, to)) = split_args(m, around + 1, at).pop().filter(|_| m[around] == b'{') else { return false };
    let (start, end) = plain_name(m, after_attributes(m, from, to));
    let colon = skip_ws(m, end);
    // Not the `::` of a path.
    start < end && colon < to && m[colon] == b':' && m.get(colon + 1) != Some(&b':')
}

/// The value that `part` of `value` has: what it reads of the local that it starts with ([`part_of`]), when a block in
/// `value` binds that.
fn in_block(m: &[u8], all: &[Callable], value: Span, mut part: Span) -> Span {
    while !of_path(m, part) {
        let (from, to) = bare(m, part);
        let (start, end) = plain_name(m, from);
        if start == end {
            break;
        }
        let local = source(m, all, &String::from_utf8_lossy(&m[start..end]), start);
        let Some(Source::Let(own)) = local.filter(|own| matches!(own, Source::Let(own) if value.0 <= own.0 && own.1 <= start)) else { break };
        let Some(read) = part_of(m, all, value, own, (end, to)) else { break };
        part = read;
    }
    part
}

/// The expression that gives `value` its value: without the parentheses around it, and the last one of a plain block.
fn block_value(m: &[u8], mut value: Span) -> Span {
    loop {
        let (from, to) = bare(m, value);
        if from >= to || m[from] != b'{' || matching(m, from) != Some(to - 1) {
            return (from, to);
        }
        let last = (from + 1..to - 1).rev().find(|&at| m[at] == b';' && enclosing_open(m, at) == Some(from));
        value = (last.unwrap_or(from) + 1, to - 1);
    }
}

/// Whether `head`, the code of an expression before its first `{`, names a struct: `kit::Link` or `Link::<u8>`, and not
/// `unsafe`, `match kind` or nothing.
fn is_struct_path(head: &[u8]) -> bool {
    let head = head.trim_ascii_end();
    let in_path = |c: &u8| name_byte(*c) || matches!(c, b':' | b'#' | b'<' | b'>' | b',');
    !matches!(head, b"" | b"async" | b"const" | b"loop" | b"unsafe") && head.iter().all(in_path)
}

/// Where the head of an `if` or a `match` that starts at `from`, after the keyword, ends within `m[..to]`: at the `{` of
/// its block, or at the `=>` of the arm whose guard it is.
fn head_end(m: &[u8], from: usize, to: usize) -> usize {
    checked_open(&m[..to], from).into_iter().chain(find(&m[..to], b"=>", from)).min().unwrap_or(to)
}

/// Whether the expression asks for the text of a path, other than in the condition of an `if`.
fn of_path(m: &[u8], (from, to): Span) -> bool {
    // `if let Some(text) = dir.to_str()` takes the text.
    let asked = |at: usize| {
        words(m, b"if", from, at).into_iter().any(|own| {
            let end = head_end(m, own + "if".len(), to);
            at < end && words(m, b"let", own, end).is_empty()
        })
    };
    calls_at(m, from, to).iter().any(|(at, name, method)| *method && TEXT_OF_PATH.contains(&name.as_str()) && !asked(*at))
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
            // Other ways to write the call and its arguments.
            r#"    dir.to_string_lossy(). replace('\\', "/")"#,
            r#"    dir.to_string_lossy().replace('\\', r"/")"#,
            r#"    dir.to_string_lossy().replace('\x5c', "/")"#,
            r###"    dir.to_string_lossy().replace(r#"\"#, r#"/"#)"###,
            r#"    let größe = dir.to_string_lossy(); größe.replace('\\', "/")"#,
            // The part of a local, and the text that an `if let` takes.
            r#"    let pair = ("a", dir.to_string_lossy()); pair.1.replace('\\', "/")"#,
            r#"    let pair = ("a", (dir.to_string_lossy(), 1)); pair.1.0.replace('\\', "/")"#,
            r#"    let link = Link { id: 1, text: dir.to_string_lossy() }; link.text.replace('\\', "/")"#,
            r#"    let link = if own { Link { text: name() } } else { Link { text: dir.to_string_lossy() } }; link.text.replace('\\', "/")"#,
            r##"    let link = Link { r#type: dir.to_string_lossy() }; link.r#type.replace('\\', "/")"##,
            r##"    let link = if own { Link { r#type: dir.to_string_lossy() } } else { none() }; link.r#type.replace('\\', "/")"##,
            r#"    let link = kit::Link { id: 1, #[cfg(unix)] text: dir.to_string_lossy() }; link.text.replace('\\', "/")"#,
            // The tuple or the struct is the value of a block.
            r#"    let link = { Link { text: dir.to_string_lossy() } }; link.text.replace('\\', "/")"#,
            r#"    let link = { let id = next(); (Link { id, text: dir.to_string_lossy() }) }; link.text.replace('\\', "/")"#,
            r#"    let link = unsafe { Link { text: dir.to_string_lossy() } }; link.text.replace('\\', "/")"#,
            r#"    let pair = { ("a", dir.to_string_lossy()) }; pair.1.replace('\\', "/")"#,
            // A local of that block has the text.
            r#"    let pair = { let raw = dir.to_string_lossy(); (raw, 0) }; pair.0.replace('\\', "/")"#,
            r#"    let pair = { let raw = dir.to_string_lossy(); let own = raw.trim(); (own.to_owned(), 0) }; pair.0.replace('\\', "/")"#,
            r#"    let pair = { let raw = (1, dir.to_string_lossy()); (raw.1, 0) }; pair.0.replace('\\', "/")"#,
            r#"    let link = { let text = dir.to_string_lossy(); Link { id: 1, text } }; link.text.replace('\\', "/")"#,
            // The struct with that local is in a branch.
            r#"    let link = { let text = dir.to_string_lossy().into_owned(); if own { Link { text } } else { Link { text: String::new() } } }; link.text.replace('\\', "/")"#,
            r#"    let link = { let text = dir.to_string_lossy(); if own { none() } else { Link { id: 1, text: text } } }; link.text.replace('\\', "/")"#,
            r#"    let link = if own { let text = dir.to_string_lossy(); Link { #[cfg(unix)] text, id: 1 } } else { none() }; link.text.replace('\\', "/")"#,
            r#"    let link = { let raw = dir.to_string_lossy(); let one = match kind { 1 => Link { text: raw }, _ => none() }; (one.text, 0) }; link.0.replace('\\', "/")"#,
            r#"    let link = { let text = dir.to_string_lossy(); match kind { 1 if own => Link { text }, _ => none() } }; link.text.replace('\\', "/")"#,
            r#"    let link = { let text = dir.to_string_lossy(); if own { Étiquette { text } } else { none() } }; link.text.replace('\\', "/")"#,
            // A `break` gives the struct to the local.
            r#"    let link = loop { break Link { text: dir.to_string_lossy() }; }; link.text.replace('\\', "/")"#,
            r#"    let link = loop { let text = dir.to_string_lossy(); if own { break Link { text }; } }; link.text.replace('\\', "/")"#,
            r#"    let link = loop { break if own { Link { text: dir.to_string_lossy() } } else { none() }; }; link.text.replace('\\', "/")"#,
            r#"    let link = 'done: { if own { break 'done Link { text: dir.to_string_lossy() }; } none() }; link.text.replace('\\', "/")"#,
            // The local has a raw name.
            r##"    let r#type = dir.to_string_lossy(); r#type.replace('\\', "/")"##,
            r##"    let link = { let r#type = dir.to_string_lossy(); Link { r#type } }; link.r#type.replace('\\', "/")"##,
            r##"    let link = { let mut r#type: Text = dir.to_string_lossy(); if own { Link { r#type } } else { none() } }; link.r#type.replace('\\', "/")"##,
            r#"    let link = Link::new(dir.to_string_lossy()); link.text.replace('\\', "/")"#,
            r#"    let parts = split(dir.to_string_lossy()); parts.1.replace('\\', "/")"#,
            r#"    let text = if let Some(text) = dir.to_str() { text } else { "" }; text.trim().replace('\\', "/")"#,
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
            r#"    dir.to_string_lossy().replace(r"\\", "/")"#,
            r#"    let pair = (dir.to_string_lossy(), r"a\b"); pair.1.replace('\\', "/")"#,
            r#"    let link = Link { text: r"a\b", dir: dir.to_string_lossy() }; link.text.replace('\\', "/")"#,
            r#"    let link = { Link { text: r"a\b", dir: dir.to_string_lossy() } }; link.text.replace('\\', "/")"#,
            r#"    let pair = { (dir.to_string_lossy(), r"a\b") }; pair.1.replace('\\', "/")"#,
            r#"    let pair = { let raw = (dir.to_string_lossy(), r"a\b"); (raw.1, 0) }; pair.0.replace('\\', "/")"#,
            r#"    let pair = { let raw = dir.to_string_lossy(); let own = r"a\b"; (raw, own) }; pair.1.replace('\\', "/")"#,
            r#"    let link = if own { Link { text: a, dir: dir.to_string_lossy() } } else { none() }; link.text.replace('\\', "/")"#,
            // A branch reads the nearest local, and a pattern or a block gives the field nothing.
            r#"    let link = { let text = dir.to_string_lossy(); if own { let text = name(); Link { text } } else { none() } }; link.text.replace('\\', "/")"#,
            r#"    let link = { let text = dir.to_string_lossy(); if own { Link { text: name(), dir: text } } else { none() } }; link.text.replace('\\', "/")"#,
            r#"    let link = { let text = dir.to_string_lossy(); if let Kind { text } = kind { Link { id: text } } else { none() } }; link.text.replace('\\', "/")"#,
            r#"    let link = { let text = dir.to_string_lossy(); match kind { Kind { text } => Link { id: text }, _ => none() } }; link.text.replace('\\', "/")"#,
            r#"    let link = { let text = dir.to_string_lossy(); if own { text } else { none() } }; link.text.replace('\\', "/")"#,
            // Another struct in the branch has the text.
            r#"    let link = if own { let text = dir.to_string_lossy(); let label = Label { text }; Link { text: name(), label } } else { none() }; link.text.replace('\\', "/")"#,
            r#"    let link = if own { let label = Label { text: dir.to_string_lossy() }; Link { text: name(), label } } else { none() }; link.text.replace('\\', "/")"#,
            r#"    let link = if own { Link { label: kit::Label { text: dir.to_string_lossy() }, text: name() } } else { none() }; link.text.replace('\\', "/")"#,
            r#"    let link = { let text = dir.to_string_lossy(); if check(Label { text }) { Link { text: name() } } else { none() } }; link.text.replace('\\', "/")"#,
            r#"    let link = { let text = dir.to_string_lossy(); match kind_of(Label { text }) { 1 => Link { text: name() }, _ => none() } }; link.text.replace('\\', "/")"#,
            r#"    let link = if own { Link { label: wrap(Label { text: dir.to_string_lossy() }), text: name() } } else { none() }; link.text.replace('\\', "/")"#,
            // A `break` gives the struct to another loop.
            r#"    let link = if own { loop { break Link { text: dir.to_string_lossy() }; }; Link { text: name() } } else { none() }; link.text.replace('\\', "/")"#,
            r#"    let link = if own { Link { label: loop { break Label { text: dir.to_string_lossy() }; }, text: name() } } else { none() }; link.text.replace('\\', "/")"#,
            // A local with a raw name gets another value.
            r##"    let mut r#type = dir.to_string_lossy(); r#type = name(); r#type.replace('\\', "/")"##,
            r##"    let mut r#type = dir.to_string_lossy(); (r#type, id) = name(); r#type.replace('\\', "/")"##,
            r#"    let text = if dir.to_str().is_some() { r"a\b" } else { r"c\d" }; text.replace('\\', "/")"#,
            r#"    let text = match dir { d if d.to_str().is_some() => r"a\b", _ => r"c\d" }; text.replace('\\', "/")"#,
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
