//! The `clip-by-place` rule: code that takes the clipping path of a clip group or clipping layer by its
//! place among the members.
//!
//! Files keep the clipping path first, under the art. An open document keeps it on top, marked, so
//! `children.first()` is the lowest object that it clips there. `Node::clipping_path` and
//! `Node::clipping_path_index` find it by its mark, and `vectorcraft_doc::clipping_path_in` and
//! `split_clipping_path` do the same for a list of members.
//!
//! The rule reads the code that ships, without the importers, whose own new art has the clipping path
//! first. It looks where a clip is known:
//!
//! - in the arm of a `match`, after the value of an `if let` or `while let`, and after a `let`
//!   statement, for a pattern of `Group` or `Layer` with `clip: true`;
//! - in an `if`, its condition included, and in a match arm with a guard, that asks for `clip` or
//!   `….clips()`;
//! - in `take(if n.clips() { 1 } else { … })`;
//! - in an arm such as `([edge, mesh], true)` of a `match` on the children and `clip`.
//!
//! There it reports a read of the first or the second child, or of the ones from the second on:
//! `first()`, `split_first()`, `split_at(1)`, `get(0)`, `get(..1)`, `skip(1)`, `[1]`, `let [clip, art] =`
//! and the like. It does not report one where that code also names one of the four functions above,
//! `children_over_clipping_path` or `is_clipping_path`. It checks the receiver of a method that
//! takes a closure binding the list name. It finds no comparison of an index, such as `i == 0 && clip`.

use std::collections::BTreeSet;

use super::flow::{Span, arguments, binds, plain_let, receiver, unborrowed};
use super::loops::{checked_open, is_word, shipped};
use super::name_scopes::{Arm, binders};
use super::{
    File, Hit, Rule, block_close, calls_at, contains, enclosing_open, is_assignment, is_ident, let_body, let_pattern_end, matching, name_byte, norm,
    norm_words, pattern_binds, skip_turbofish, skip_ws, split_args, statement_end, top_level_at, top_level_contains, turbofish_head, words,
};

/// The file of the functions that find a clipping path.
const FINDERS: &str = "crates/doc/src/node/ops.rs";

/// What code that finds the clipping path by its mark names.
const BY_MARK: [&str; 6] =
    ["clipping_path", "clipping_path_index", "clipping_path_in", "split_clipping_path", "children_over_clipping_path", "is_clipping_path"];

/// Calls between a list and the read of one of its members.
const PLAIN: &[&str] =
    &["()", "?", "[..]", ".iter()", ".iter_mut()", ".into_iter()", ".as_slice()", ".unwrap()", ".unwrap_or_default()", ".map(Vec::as_slice)"];

/// The names of a clip's list of members and of the methods that give it.
const CHILDREN: [&[u8]; 2] = [b"children", b"children_mut"];

/// Reads of a member by its place, without whitespace.
const BY_PLACE: &[&str] = &[
    ".first()",
    ".first_mut()",
    ".split_first()",
    ".split_first_mut()",
    ".next()",
    ".split_at(1)",
    ".split_at_checked(1)",
    ".get(0)",
    ".get(1)",
    ".get(..1)",
    ".get(1..)",
    ".get_mut(0)",
    ".get_mut(1)",
    ".get_mut(..1)",
    ".get_mut(1..)",
    ".skip(1)",
    ".take(1)",
    ".nth(0)",
    ".nth(1)",
    "[0]",
    "[1]",
    "[..1]",
    "[1..]",
    "[..=0]",
];

/// Code where the members of a clip are in the list `list`, or in the children of `owner`.
struct Known {
    code: Span,
    /// Where the check for a clip reads the name of `owner`.
    checked: usize,
    list: String,
    owner: Option<String>,
    /// Whether the pattern of the clip gives `list` its name.
    binds_list: bool,
}

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    let importer = file.path.split('/').any(|part| part.starts_with("import"));
    if file.path.starts_with("xtask/") || importer || file.path == FINDERS || !contains(&file.m, b"clip") {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    let known = arms(m).into_iter().chain(lets(m)).chain(ifs(m));
    let mut found: BTreeSet<usize> = known.filter(|k| !finds_by_mark(m, k.code)).flat_map(|k| reads(m, &k)).collect();
    found.extend(takes(m));
    found.extend(pairs(m));
    let note = "the clipping path is taken by its place among the members".to_owned();
    found.into_iter().map(|at| file.hit(at, Rule::ClipByPlace, "", note.clone())).collect()
}

fn finds_by_mark(m: &[u8], (from, to): Span) -> bool {
    BY_MARK.iter().any(|name| !words(m, name.as_bytes(), from, to).is_empty())
}

/// The name that a pattern of a clip group or clipping layer gives its children: `children` when it
/// leaves them out. `None` for another pattern.
fn clip_pattern(pattern: &[u8]) -> Option<String> {
    let text = norm(pattern);
    if !(text.contains("Group{") || text.contains("Layer{")) || !text.split(['{', ',', '}']).any(|f| f == "clip:true") {
        return None;
    }
    Some(child_name(pattern))
}

/// The name a pattern gives its children, without the `ref` and the `mut` in front of it.
fn child_name(pattern: &[u8]) -> String {
    let text = norm_words(pattern);
    let given = text.split(['{', ',', '}']).find_map(|field| field.strip_prefix("children:")).unwrap_or("children");
    let given = given.strip_prefix("ref ").unwrap_or(given);
    given.strip_prefix("mut ").unwrap_or(given).to_owned()
}

/// The first separator outside the value's delimiters, or the given end.
fn value_end(m: &[u8], mut at: usize, end: usize, separator: impl Fn(usize) -> bool) -> usize {
    while at < end {
        if separator(at) {
            return at;
        }
        let next = skip_turbofish(m, at);
        at = if next > at {
            next
        } else if matches!(m[at], b'(' | b'[' | b'{') {
            matching(m, at).map_or(end, |close| close + 1)
        } else {
            at + 1
        };
    }
    end
}

/// The code that can read the names bound by the `let` at `at`.
fn let_scope(m: &[u8], at: usize, equals: usize) -> Option<Span> {
    let before = m[..at].trim_ascii_end();
    let tested = before.ends_with(b"&&")
        || [&b"if"[..], b"while"].iter().any(|word| before.len().checked_sub(word.len()).is_some_and(|start| is_word(before, start, word)));
    if !tested {
        let end = block_close(m, at);
        return Some(((statement_end(m, equals) + 1).min(end), end));
    }
    let (_, open, close) = let_body(m, at + "let".len())?;
    let value = equals + 1 + m[equals + 1..open].iter().take_while(|&&c| c == b'&' || c.is_ascii_whitespace()).count();
    let start = value_end(m, value, open, |at| m[at..].starts_with(b"&&"));
    // The next `let` in a chain can have braces in its pattern.
    if start < open
        && let Some(next) = checked_open(m, start + 2).filter(|&next| next > open)
    {
        return Some((start, matching(m, next)?));
    }
    Some((start, close))
}

/// The owners checked by required conditions, with `None` for a bare `clip` test.
fn asks_for_clip(m: &[u8], (from, to): Span) -> Vec<Option<String>> {
    let head = norm(&m[from..to]);
    if top_level_contains(&head, "||") {
        return vec![];
    }
    let mut start = 0;
    top_level_at(&head, "&&")
        .into_iter()
        .chain([head.len()])
        .filter_map(|end| {
            let test = &head[start..end];
            start = end + 2;
            if matches!(test, "clip" | "*clip") {
                return Some(None);
            }
            owner_name(test.strip_suffix(".clips()")?).map(Some)
        })
        .collect()
}

/// `name` when it is a name or a path of fields.
fn owner_name(name: &str) -> Option<String> {
    (!name.is_empty() && name.bytes().all(|c| is_ident(c) || c == b'.')).then(|| name.to_owned())
}

/// The object whose kind is read by a clip pattern.
fn kind_owner(m: &[u8], value: Span) -> Option<String> {
    let (from, to) = unborrowed(m, value);
    owner_name(norm(&m[from..to]).strip_suffix(".kind")?)
}

/// Whether the scrutinee or one of its tuple elements reads the owner or its kind.
fn reads_owner(m: &[u8], value: Span, owner: &str) -> bool {
    let (from, to) = unborrowed(m, value);
    if from < to && m[from] == b'(' && matching(m, from) == Some(to - 1) {
        return split_args(m, from + 1, to - 1).into_iter().any(|part| reads_owner(m, part, owner));
    }
    let value = norm(&m[from..to]);
    value == owner || value.strip_suffix(".kind") == Some(owner)
}

/// The scrutinee of the match containing this arm.
fn match_value(m: &[u8], arm: &Arm) -> Option<Span> {
    let (open, _) = arm.owner?;
    let start =
        words(m, b"match", 0, open).into_iter().rev().map(|at| at + "match".len()).find(|&start| checked_open(&m[..=open], start) == Some(open))?;
    Some((start, open))
}

/// The match arms of a clip, by their pattern or their guard.
fn arms(m: &[u8]) -> Vec<Known> {
    let known = |arm: &Arm| {
        let code = (arm.guard, arm.end);
        let pattern = &m[arm.start..arm.guard];
        let (list, owners) = if let Some(list) = clip_pattern(pattern) {
            (list, vec![match_value(m, arm).and_then(|value| kind_owner(m, value))])
        } else {
            let guard = (arm.guard < arm.arrow).then(|| (arm.guard + "if".len(), arm.arrow))?;
            (child_name(pattern), asks_for_clip(m, guard))
        };
        let binds_list = pattern_binds(m, list.as_bytes(), arm.start, arm.guard);
        let value = (binds_list && owners.iter().any(Option::is_some)).then(|| match_value(m, arm)).flatten();
        let owners = owners
            .into_iter()
            .filter(move |owner| !binds_list || owner.as_deref().is_none_or(|owner| value.is_some_and(|value| reads_owner(m, value, owner))));
        // The names of the pattern and of the guard are in scope after the `=>`.
        let checked = arm.arrow + 1;
        Some(owners.map(move |owner| Known { code, checked, list: list.clone(), owner, binds_list }))
    };
    binders(m).arms().iter().filter_map(known).flatten().collect()
}

/// The code after each `let` with the pattern of a clip: the condition and the body of an `if` or `while`,
/// or the rest of the block.
fn lets(m: &[u8]) -> Vec<Known> {
    let known = |at: usize| {
        let start = at + "let".len();
        let pattern = let_pattern_end(m, start);
        let list = clip_pattern(&m[start..pattern])?;
        let binds_list = pattern_binds(m, list.as_bytes(), start, pattern);
        let code = let_scope(m, at, pattern)?;
        let owner = (m.get(pattern) == Some(&b'=') && pattern < code.0)
            .then(|| (pattern + 1, value_end(m, pattern + 1, code.0, |at| m[at] == b';' || is_word(m, at, b"else"))))
            .and_then(|value| kind_owner(m, value));
        Some(Known { code, checked: at, list, owner, binds_list })
    };
    words(m, b"let", 0, m.len()).into_iter().filter_map(known).collect()
}

/// The condition and the body of each `if` that asks for a clip.
fn ifs(m: &[u8]) -> Vec<Known> {
    let known = |at: usize| {
        let open = checked_open(m, at + "if".len())?;
        let code = (at, matching(m, open)?);
        let owners = asks_for_clip(m, (at + "if".len(), open));
        // The names of an `if let` in the condition are in scope inside the brace.
        let checked = open + 1;
        Some(owners.into_iter().map(move |owner| Known { code, checked, list: "children".to_owned(), owner, binds_list: false }))
    };
    // The guard of a match arm is read with the arm.
    let guards: BTreeSet<usize> = binders(m).arms().iter().map(|arm| arm.guard).collect();
    words(m, b"if", 0, m.len()).into_iter().filter(|at| !guards.contains(at)).filter_map(known).flatten().collect()
}

/// Skips calls and operators between a list and a read of its members.
fn after_plain(mut rest: &str) -> &str {
    while let Some(next) = PLAIN.iter().find_map(|plain| rest.strip_prefix(*plain)) {
        rest = next;
    }
    rest
}

/// Whether only borrows, dereferences or parentheses precede the list in a value.
fn starts_value(m: &[u8], from: usize, at: usize) -> bool {
    let (from, to) = unborrowed(m, (from, at));
    m[from..to].iter().all(|&c| matches!(c, b'(' | b'&' | b'*') || c.is_ascii_whitespace())
}

/// The owner of a child list at the start of an expression, or an empty span for a bare list name.
fn child_source(m: &[u8], (from, to): Span, list: &[u8]) -> Option<Span> {
    [list, CHILDREN[0], CHILDREN[1]].into_iter().find_map(|name| {
        words(m, name, from, to).into_iter().find_map(|at| {
            let of = receiver(m, at);
            (from <= of.0 && starts_value(m, from, of.0) && (of.0 != of.1 || name == list)).then_some(of)
        })
    })
}

/// Whether the list belongs to the object checked for clipping.
fn same_owner(m: &[u8], of: Span, owner: Option<&str>) -> bool {
    of.0 == of.1 || owner.is_some_and(|owner| norm(&m[of.0..of.1]) == owner)
}

/// Whether the list belongs to the object of `known` and the object's name still stands for it there.
fn of_known(m: &[u8], of: Span, known: &Known) -> bool {
    let owner = known.owner.as_deref();
    if !same_owner(m, of, owner) {
        return false;
    }
    let Some(owner) = owner.filter(|_| of.0 != of.1) else { return true };
    let name = owner.split('.').next().unwrap_or_default().as_bytes();
    let scopes = binders(m);
    let bound =
        |at: usize| scopes.let_at(name, at, &|_| true).max(scopes.for_at(name, at)).max(scopes.arm_at(name, at)).max(scopes.closure_at(name, at));
    let checked = bound(known.checked);
    // `let mut n = n; n = other;` gives the new local another object.
    let is_assigned = |from: usize| {
        words(m, name, from, of.0).into_iter().any(|at| {
            let is_field = m[..at].trim_ascii_end().ends_with(b".");
            !is_field && !binds(m, at) && is_assignment(m, skip_ws(m, at + name.len()))
        })
    };
    let before = |at: &Option<usize>| at.filter(|&at| renames_itself(m, at, name) && !is_assigned(at)).map(bound);
    std::iter::successors(Some(bound(of.0)), before).any(|at| at == checked)
}

/// Whether the `let` at `at` gives `name` to the object that it stood for before: `let n = n;` or `let n = &*n;`.
fn renames_itself(m: &[u8], at: usize, name: &[u8]) -> bool {
    let value = is_word(m, at, b"let").then(|| plain_let(m, at)).flatten().filter(|(bound, _)| bound.as_bytes() == name);
    value.is_some_and(|(_, (from, to))| {
        let ends_value = |end: usize| m[end..to].iter().all(|&c| c == b')' || c.is_ascii_whitespace());
        words(m, name, from, to).first().is_some_and(|&start| starts_value(m, from, start) && ends_value(start + name.len()))
    })
}

/// The receiver of the method that takes the closure starting at `pipe` as an argument.
fn closure_receiver(m: &[u8], pipe: usize) -> Option<Span> {
    let open = enclosing_open(m, pipe).filter(|&open| m[open] == b'(')?;
    let close = matching(m, open)?;
    let direct =
        split_args(m, open + 1, close).into_iter().any(|(from, to)| from <= pipe && pipe < to && matches!(m[from..pipe].trim_ascii(), b"" | b"move"));
    let head = turbofish_head(m[..open].trim_ascii_end());
    let len = head.iter().rev().take_while(|&&c| name_byte(c)).count();
    let of = receiver(m, head.len() - len);
    (direct && len > 0 && of.0 != of.1).then_some(of)
}

/// The latest local binding of the list and the span of its value.
fn local_source(m: &[u8], from: usize, at: usize, name: &[u8]) -> Option<(usize, Span)> {
    words(m, b"let", from, at).into_iter().rev().find_map(|bound| {
        let start = bound + "let".len();
        let equals = let_pattern_end(m, start);
        if equals >= at || !pattern_binds(m, name, start, equals) {
            return None;
        }
        let (first, end) = let_scope(m, bound, equals)?;
        let value = (equals + usize::from(m[equals] == b'='), first);
        (value.0 <= first && first <= at && at < end).then_some((bound, value))
    })
}

/// Whether the bare list name still refers to the clip's children at this read.
fn reads_clip_list(m: &[u8], known: &Known, at: usize) -> bool {
    let from = known.code.0;
    let name = known.list.as_bytes();
    let scopes = binders(m);
    let local = local_source(m, from, at, name);
    let shadow =
        scopes.arm_at(name, at).filter(|&bound| from < bound).max(scopes.for_at(name, at).filter(|&bound| !known.binds_list || from < bound));
    let closure = scopes.closure_at(name, at).filter(|&bound| !known.binds_list || from < bound);
    let last = local.map(|(bound, _)| bound).max(shadow).max(closure);
    match last {
        Some(bound) if closure == Some(bound) => {
            closure_receiver(m, bound).and_then(|of| child_source(m, of, name)).is_some_and(|of| of_known(m, of, known))
        }
        Some(bound) if shadow == Some(bound) => false,
        _ => local.is_none_or(|(_, value)| child_source(m, value, name).is_some_and(|of| of_known(m, of, known))),
    }
}

/// Where the code reads a member of the list by its place.
fn reads(m: &[u8], known: &Known) -> Vec<usize> {
    let (from, to) = known.code;
    let name = known.list.as_bytes();
    let places = |word: &[u8]| {
        words(m, word, from, to)
            .into_iter()
            .filter(|&at| {
                let of = receiver(m, at);
                let end = statement_end(m, at).min(to);
                let after = at + word.len();
                let rest = norm(&m[after..end]);
                let rest = after_plain(&rest);
                let by_place = BY_PLACE.iter().any(|read| rest.starts_with(read)) || taken_apart(m, from, of.0, (at, after));
                by_place && if of.0 != of.1 { of_known(m, of, known) } else { word == name && reads_clip_list(m, known, at) }
            })
            .collect::<Vec<_>>()
    };
    let mut found = places(name);
    if known.owner.is_some() {
        for word in CHILDREN.into_iter().filter(|&word| word != name) {
            found.extend(places(word));
        }
    }
    found
}

/// Whether the list at `at` is the value of a `let` that names its members: `let [clip, art] = children`.
fn taken_apart(m: &[u8], from: usize, list: usize, (at, after): Span) -> bool {
    let Some(start) = words(m, b"let", from, list).pop() else { return false };
    let pattern = let_pattern_end(m, start + "let".len());
    let names = norm(&m[start + "let".len()..pattern]);
    let names = names.strip_prefix("Some(").unwrap_or(&names);
    if pattern >= list || !names.starts_with('[') || !names.contains(',') || !starts_value(m, pattern + 1, list) {
        return false;
    }
    let Some((end, _)) = let_scope(m, start, pattern).filter(|&(end, _)| at < end && after <= end) else { return false };
    let rest = norm(&m[after..end]);
    let mut rest = after_plain(&rest);
    while let Some(next) = rest.strip_prefix(')') {
        rest = after_plain(next);
    }
    let rest = rest.trim_end_matches(';');
    rest.is_empty() || rest.starts_with("else{")
}

/// Each `take(if clip { 1 } else { … })`, which keeps the first member of a clip.
fn takes(m: &[u8]) -> Vec<usize> {
    let first_of_clip = |at: &usize| {
        let Some(&(from, to)) = arguments(m, *at).first() else { return false };
        let from = skip_ws(m, from);
        let Some(open) = checked_open(m, from).filter(|open| is_word(m, from, b"if") && *open < to) else { return false };
        let owners = asks_for_clip(m, (from + "if".len(), open));
        if owners.is_empty() {
            return false;
        }
        let one = matching(m, open).is_some_and(|close| norm(&m[open + 1..close]) == "1");
        let of = receiver(m, *at);
        let members = if let Some(source) = child_source(m, of, b"children") {
            owners.iter().any(|owner| owner.is_none() || same_owner(m, source, owner.as_deref()))
        } else {
            is_word(m, of.0, b"members")
                || calls_at(m, of.0, of.1).into_iter().any(|(at, name, method)| !method && at == of.0 && name.ends_with("_members"))
        };
        one && members && !finds_by_mark(m, (of.0, to))
    };
    words(m, b"take", 0, m.len()).into_iter().filter(first_of_clip).collect()
}

/// Each arm `([a, b], true)` of a `match` on the children and `clip`.
fn pairs(m: &[u8]) -> Vec<usize> {
    let heads = words(m, b"match", 0, m.len()).into_iter().filter_map(|at| {
        let open = checked_open(m, at)?;
        let head = skip_ws(m, at + "match".len());
        let close = matching(m, head).filter(|_| m[head] == b'(')?;
        let parts = split_args(m, head + 1, close);
        let &[list, (from, to)] = parts.as_slice() else { return None };
        let clip = norm(&m[from..to]);
        (child_source(m, list, b"children").is_some() && matches!(clip.as_str(), "clip" | "*clip")).then_some(open)
    });
    let heads: BTreeSet<usize> = heads.collect();
    let taken = |arm: &&Arm| {
        let pattern = norm(&m[arm.start..arm.guard]);
        let members = pattern.strip_prefix("([").and_then(|rest| rest.strip_suffix("],true)"));
        arm.owner.is_some_and(|(open, _)| heads.contains(&open))
            && members.is_some_and(|members| members.contains(','))
            && !finds_by_mark(m, (arm.guard, arm.end))
    };
    binders(m).arms().iter().filter(taken).map(|arm| skip_ws(m, arm.start)).collect()
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    const FILE: &str = "crates/svg/src/export/paint.rs";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "clip-by-place").collect()
    }

    /// The lines of the hits in a function with the body `body`, whose first line is 2.
    fn lines(body: &str) -> Vec<usize> {
        hits_in(FILE, &format!("fn f(n: &Node) {{\n{body}\n}}\n")).iter().map(|h| h.line).collect()
    }

    #[test]
    fn a_clipping_path_taken_by_its_place_is_reported() {
        for body in [
            "match &n.kind {\nNodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. } => children.get(..1).unwrap_or_default(),\n_ => &[],\n}",
            "let clip = match &n.kind {\nNodeKind::Group { clip: true, .. } | NodeKind::Layer { clip: true, .. } => children.first(),\n_ => None,\n};",
            "match &n.kind {\nNodeKind::Group { children: under, clip: true } => under.get(1).map(|c| &**c),\n_ => None,\n}",
            "match n.kind {\nNodeKind::Group { children: ref art, clip: true } => art.first(),\n_ => None,\n}",
            "match n.kind {\nNodeKind::Group { children: ref mut art, clip } if *clip => art.first_mut(),\n_ => None,\n}",
            "// The name of the object comes from the condition itself.\nif let Some(n) = picked() && n.clips() { n.children()?.first(); }",
            "for n in all {\nif n.clips() { n.children()?.first(); }\n}",
            "match &n.kind {\nNodeKind::Group { clip: true, .. } => n.children().unwrap().first(),\n_ => None,\n}",
            "match lookup() {\nNodeKind::Group { children, clip: true } => children.first(),\n_ => None,\n}",
            "match &n.kind {\nNodeKind::Group { children, clip } if *clip => children[0].clone(),\n_ => n.clone(),\n}",
            "match &n.kind {\nNodeKind::Group { children: under, clip } if *clip => under.first(),\n_ => None,\n}",
            "match n {\nNode { kind: NodeKind::Group { children, .. }, .. } if n.clips() => children.first(),\n_ => None,\n}",
            "match &n.kind {\nNodeKind::Group { children, .. } if n.clips() => children.first(),\n_ => None,\n}",
            "match n.kind {\nNodeKind::Group { children, .. } if n.clips() => children.first(),\n_ => None,\n}",
            "match &mut n.kind {\nNodeKind::Group { children, .. } if n.clips() => children.first(),\n_ => None,\n}",
            "match (&n.kind, x) {\n(NodeKind::Group { children, .. }, _) if n.clips() => children.first(),\n_ => None,\n}",
            "let NodeKind::Group { children, clip: true } = &n.kind else { return };\nlet [clip, image] = children.as_slice() else { return };",
            "let NodeKind::Group { clip: true, .. } = &n.kind else { return };\nn.children().unwrap().first();",
            "if let NodeKind::Group { clip: true, .. } = &n.kind {\nn.children().unwrap().first();\n}",
            "if let NodeKind::Group { children, clip: true } = &n.kind\n&& let Some((clip, art)) = children.split_first() {}",
            "while let NodeKind::Group { children, clip: true } = next() {\nuse_it(children.first());\n}",
            "// The members.\nlet shapes = if n.clips() { children.get(..1).unwrap_or_default() } else { children.as_slice() };",
            "// The clipping path.\nif shown && n.clips() && let Some(path) = n.children().and_then(|children| children.first()) {}",
            "if n.clips() {\nn.children().and_then(|children| children.first());\n}",
            "if n.clips() && (shown || editing) {\nn.children().unwrap().first();\n}",
            "if a.clips() && b.clips() {\na.children().unwrap().first();\n}",
            "if a.clips() && b.clips() {\nb.children().unwrap().first();\n}",
            "// The clipping path.\nif n.clips() { use_it(n.children()?.first()); }",
            "if n.clips() {\nn.children_mut()?.first_mut();\n}",
            "// The clipping path.\nif n.clips() && let Some(children) = n.children() { use_it(&children[0]); }",
            "if n.clips() {\nlet Some([clip, art]) = n.children().map(Vec::as_slice) else { return };\n}",
            "if n.clips() {\nlet children = other.children()?; n.children().and_then(|children| children.first());\n}",
            "other.children().and_then(|children| {\nlet NodeKind::Group { children, clip: true } = &n.kind else { return None }; children.first()\n});",
            "match &n.kind { NodeKind::Group { children, clip: true } => { for children in batches { children.first(); }\nchildren.first() },\n_ => None,\n}",
            // A new local of the name for the same object.
            "if n.clips() {\nlet n = &*n; n.children()?.first();\n}",
            "if n.clips() {\nlet n = n; let n: &mut Node = &mut *(n); n.children()?.first();\n}",
            "if n.clips() {\nlet n = n; let children = n.children()?; children.first();\n}",
            "let NodeKind::Group { clip: true, .. } = &n.kind else { return };\nlet n = &n; n.children().unwrap().first();",
            "// The members.\nart_members(n).iter().take(if n.clips() { 1 } else { usize::MAX })",
            "// The members.\nn.children()?.iter().take(if n.clips() { 1 } else { usize::MAX })",
            "match (&children[..], clip) {\n([edge, mesh], true) => edge.path(),\n_ => None,\n}",
            "match (&children[..], *clip) {\n([edge, mesh], true) => edge.path(),\n_ => None,\n}",
        ] {
            assert_eq!(lines(body), [3], "{body}");
        }
    }

    #[test]
    fn a_clipping_path_found_by_its_mark_is_not_reported() {
        for body in [
            "match &n.kind {\nNodeKind::Group { children, clip: true } => {\nlet (_, mut clipped) = split_clipping_path(children)?;\nclipped.next()\n}\n_ => None,\n}",
            "if n.clips() {\nlet mask = children.iter().find(|c| c.is_clipping_path()).or_else(|| children.first());\n}",
            "match (&children[..], clip) {\n([below, above], true) => if n.clipping_path_index() == Some(1) { above } else { below },\n_ => return,\n}",
            "let shown = n.clipping_path().map_or(children.as_slice(), std::slice::from_ref);",
            "n.children_over_clipping_path().take(if n.clips() { 1 } else { usize::MAX })",
        ] {
            assert_eq!(lines(body), [0_usize; 0], "{body}");
        }
    }

    #[test]
    fn other_reads_of_children_are_not_reported() {
        for body in [
            "match &n.kind {\nNodeKind::Group { children, clip: false } => children.first(),\nNodeKind::Group { children, clip: true } => children.last(),\n_ => None,\n}",
            "match &other.kind {\nNodeKind::Group { children, .. } if n.clips() => children.first(),\n_ => None,\n}",
            "if !n.clips() { children.first(); }",
            "if n.clips() || shown { children.first(); }",
            "if !(shown && n.clips()) { n.children()?.first(); }",
            "if n.clips() && let Some(children) = art.children() { children.len(); children.first(); }",
            "if n.clips() { other.children().and_then(|children| children.first()); }",
            // Another object has the name of the checked one.
            "if n.clips() { let n = other; n.children().unwrap().first(); }",
            "if n.clips() { let n = other; let children = n.children()?; children.first(); }",
            "if n.clips() { let n = other; n.children().and_then(|children| children.first()); }",
            "if n.clips() { let n = other; let n = &*n; n.children().unwrap().first(); }",
            "if n.clips() { let mut n = n; n = other; n.children().unwrap().first(); }",
            "if n.clips() { let n = &n.parent; n.children().unwrap().first(); }",
            "if n.clips() { let n = &*other(n); n.children().unwrap().first(); }",
            "if n.clips() { for n in others { let n = &*n; n.children()?.first(); } }",
            "if n.clips() { for n in others { n.children()?.first(); } }",
            "if n.clips() { others.iter().map(|n| n.children()?.first()); }",
            "if n.clips() { match other { n => n.children()?.first() } }",
            "let NodeKind::Group { clip: true, .. } = &n.kind else { return };\nlet n = other;\nn.children().unwrap().first();",
            "if n.clips() { n.children().and_then(|children| other.children().and_then(|children| children.first())); }",
            "if n.clips() { other.children_mut()?.first_mut(); }",
            "let NodeKind::Group { children, clip: true } = &n.kind else { return children.first() };",
            "let NodeKind::Group { children, clip: true } = lookup(children.first());",
            "if let NodeKind::Group { children, clip: true } = lookup(children.first()) { children.last(); }",
            "let NodeKind::Group { children, clip: true } = &n.kind else { return };\nlet children = other.children()?;\nchildren.first();",
            "match &n.kind {\nNodeKind::Group { children, clip: true } => match &art.kind {\nNodeKind::Group { children, .. } => children.first(),\n_ => None,\n},\n_ => None,\n}",
            "match &n.kind {\nNodeKind::Group { children, clip: true } => { for children in batches { children.first(); } }\n_ => None,\n}",
            "if n.clips() { mesh.children()?.first(); } else { children.first(); }",
            "if n.clips() { children.get(10); children.iter().any(shown); children.len(); }",
            "children.iter().take(if shown { 1 } else { usize::MAX })",
            "labels.iter().take(if n.clips() { 1 } else { usize::MAX })",
            "other.children().iter().take(if n.clips() { 1 } else { usize::MAX })",
            "if n.clips() { let [a, b] = choose(children) else { return }; }",
            "if n.clips() { let [a, b] = children.last()? else { return }; }",
            "match (&children[..], clip) {\n([only], true) => only,\n([a, b], false) => a,\n_ => return,\n}",
            "match (&rows[..], clip) {\n([a, b], true) => a,\n_ => return,\n}",
            "match (&grandchildren[..], clip) {\n([a, b], true) => a,\n_ => return,\n}",
            "match (&children[..], true) {\n([a, b], true) => a,\n_ => return,\n}",
        ] {
            assert_eq!(lines(body), [0_usize; 0], "{body}");
        }
    }

    const PLAIN: &str = "fn f(n: &Node, children: &[Arc<Node>]) {\n    if n.clips() {\n        children.first();\n    }\n}\n";

    #[test]
    fn importers_and_tests_are_not_read() {
        assert_eq!(hits_in(FILE, PLAIN).iter().map(|h| h.line).collect::<Vec<_>>(), [3]);
        for path in [
            super::FINDERS,
            "crates/pdf/src/import/builder.rs",
            "crates/pdf/src/import_shading.rs",
            "crates/import/src/cdr.rs",
            "crates/svg/src/tests.rs",
        ] {
            assert_eq!(hits_in(path, PLAIN), [], "{path}");
        }
        assert_eq!(hits_in(FILE, &format!("#[cfg(test)]\nmod tests {{\n{PLAIN}}}\n")), []);
    }

    #[test]
    fn the_hit_takes_a_reason() {
        let found = hits_in(FILE, PLAIN);
        assert!(touches(&found[0], Some(&[3].into())) && !touches(&found[0], Some(&[2].into())));
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("clip-by-place") && failed.contains("clipping_path_index"), "{failed}");
        let allowed = PLAIN.replace("        children", "        // test-lint: allow clip-by-place the group was built above\n        children");
        assert_ne!(allowed, PLAIN);
        assert_eq!(hits_in(FILE, &allowed), []);
    }
}
