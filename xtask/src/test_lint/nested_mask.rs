//! The `nested-mask` rule: an object loses its opacity mask because something inside the art that takes its place
//! has a mask.
//!
//! ```text
//! let mut masked = false;
//! look.walk(&mut |n| masked |= n.extras().mask.is_some());
//! let mask = whole.extras().mask.clone().filter(|_| !masked);
//! ```
//!
//! The mask of one object in `look` hides only that object. The mask of `whole` hides all of it, so the look
//! needs it too unless the masks in the look cover all of its pieces.
//!
//! In code that ships, the rule reads each `walk` whose closure only adds up in a local whether an object has a
//! mask. It reports the walk when a later statement of the function has that local together with
//!
//! - the mask of another object: `whole.extras().mask.clone()`, or
//! - an assignment of a mask to the art that was walked: `look.extras_mut().mask = Some(mask)`.
//!
//! It does not follow the result out of the function or into another local, and it does not read a function that
//! calls itself to find a mask.

use super::flow::{Span, binding, callables, receiver};
use super::loops::shipped;
use super::name_scopes::{Closure, binders};
use super::os_paths::is_group;
use super::{
    File, Hit, Rule, annotation_start, block_close, block_like_close, contains, enclosing_open, is_assignment, is_ident, matching, norm, skip_ws,
    split_args, statement_end, statement_start, unparenthesized, words,
};

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !contains(&file.m, b"mask") || !contains(&file.m, b"walk") {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    let binders = binders(m);
    let walks: Vec<Walk> = binders.closures().iter().filter_map(|closure| walk(m, closure)).collect();
    if walks.is_empty() {
        return vec![];
    }
    let all = callables(m);
    let functions = || all.iter().filter(|c| c.scope.is_none()).map(|c| c.body);
    let mut hits = vec![];
    for walk in walks {
        let Some((_, to)) = functions().filter(|&(from, to)| from < walk.at && walk.at < to).max() else { continue };
        let bound_at = |at: usize| binding(m, &all, &walk.flag, at).map(|(from, _)| from);
        let of_walk = bound_at(walk.at);
        // The local has the result of the walk up to its next value, and another local can have its name.
        let gets = |at: usize| is_assignment(m, skip_ws(m, at + walk.flag.len()));
        let own = words(m, walk.flag.as_bytes(), walk.end, to).into_iter().filter(|&at| bound_at(at) == of_walk);
        let Some(used) = own.take_while(|&at| !gets(at)).find(|&at| decides(m, at, &walk)) else { continue };
        let note = format!("line {} leaves out the mask of a whole object when one object in `{}` has a mask", file.lines.of(used), walk.art);
        let mut hit = file.hit(walk.at, Rule::NestedMask, "", note);
        hit.gates.push(file.lines.of(used));
        hits.push(hit);
    }
    hits
}

/// A walk over some art that only looks for a mask.
struct Walk {
    /// Where the closure sets the local.
    at: usize,
    end: usize,
    /// The local that tells whether an object has a mask.
    flag: String,
    /// The art, without whitespace.
    art: String,
}

/// The walk that `closure` is for: `art.walk(&mut |n| flag |= n.extras().mask.is_some())`.
fn walk(m: &[u8], closure: &Closure) -> Option<Walk> {
    let end = closure.end?;
    let [(from, to)] = split_args(m, closure.open + 1, closure.close)[..] else { return None };
    let node = norm(&m[from..annotation_start(m, from, to)]);
    let body = norm(&m[closure.close + 1..end]);
    let body = body.strip_prefix('{').unwrap_or(&body);
    let (flag, found) = body.trim_end_matches(['}', ';']).split_once("|=")?;
    if flag.is_empty() || !flag.bytes().all(is_ident) || found != format!("{node}.extras().mask.is_some()") {
        return None;
    }
    let open = enclosing_open(m, closure.open)?;
    let method = m[..open].trim_ascii_end().strip_suffix(b"walk").filter(|before| before.ends_with(b"."))?.len();
    let (from, to) = receiver(m, method);
    let at = words(m, flag.as_bytes(), closure.close, end).first().copied()?;
    (from < to).then(|| Walk { at, end, flag: flag.to_owned(), art: norm(&m[from..to]) })
}

/// Whether the statement with the local at `at` decides about the mask of an object.
fn decides(m: &[u8], at: usize, walk: &Walk) -> bool {
    // `masked |= other` only adds to the result.
    let after = skip_ws(m, at + walk.flag.len());
    if m[after..].starts_with(b"|=") {
        return false;
    }
    // In `masked || whole.extras().mask.is_some()` it tells with the other mask whether there is one.
    if asks_for_any_mask(m, at) {
        return false;
    }
    // `(masked)` is the local itself, so what counts is the code around the parentheses.
    let (mut head, mut next) = (m[..at].trim_ascii_end(), after);
    while m.get(next) == Some(&b')') && head.ends_with(b"(") && is_group(m, head.len() - 1) {
        (head, next) = (head[..head.len() - 1].trim_ascii_end(), skip_ws(m, next + 1));
    }
    // In `(masked, mask)`, `log(masked)` or `Look { masked, mask }` the local is only a value.
    let is_value = head.last().is_some_and(|c| b"([{,:".contains(c));
    if is_value && m.get(next).is_some_and(|c| b")]},".contains(c)) {
        return false;
    }
    let (from, to) = statement(m, at);
    words(m, b"mask", from, to).into_iter().any(|mask| {
        let (first, last) = receiver(m, mask);
        let holder = norm(&m[first..last]);
        let after = skip_ws(m, mask + b"mask".len());
        match (holder.strip_suffix(".extras()"), holder.strip_suffix(".extras_mut()")) {
            (Some(object), _) => object != walk.art,
            (_, Some(object)) => object == walk.art && is_assignment(m, after),
            _ => false,
        }
    })
}

/// Whether the `||` around the local at `at` has another operand that tells whether an object has a mask, and does
/// nothing else: `whole.extras().mask.is_some()`, but not `force`.
fn asks_for_any_mask(m: &[u8], at: usize) -> bool {
    let mut inside = at;
    loop {
        let open = enclosing_open(m, inside);
        let span = match open {
            Some(open) if m[open] != b'{' => (open + 1, matching(m, open).unwrap_or(m.len())),
            _ => statement(m, inside),
        };
        // The condition of an `if` ends where its block opens.
        let heads = ["if", "while"].iter().flat_map(|word| words(m, word.as_bytes(), span.0, inside).into_iter().map(|at| at + word.len()));
        let from = heads.max().unwrap_or(span.0);
        let to = (inside..span.1).find(|&end| m[end] == b'{' && enclosing_open(m, end) == open).unwrap_or(span.1);
        let operands = operands_of_or(m, (from, to));
        if operands.len() > 1 {
            let other = |&(from, to): &Span| !(from..to).contains(&at) && is_mask_test(&norm(&m[from..to]));
            return operands.iter().any(other);
        }
        // `(masked) || whole.extras().mask.is_some()`
        match open.filter(|&open| is_group(m, open)) {
            Some(open) => inside = open,
            None => return false,
        }
    }
}

/// Whether the condition tells that an object has a mask. A `let any =` or a `|_|` can be in front of it.
fn is_mask_test(text: &str) -> bool {
    let object = unparenthesized(text.rsplit(['=', '|']).next().unwrap_or(text)).strip_suffix(".extras().mask.is_some()");
    object.is_some_and(|object| object.bytes().all(|c| is_ident(c) || b".()[]".contains(&c)))
}

/// The operands of the `||` outside brackets in the code, or all of the code when it has none.
fn operands_of_or(m: &[u8], (from, to): Span) -> Vec<Span> {
    let mut found = vec![];
    let (mut start, mut at) = (from, from);
    while at < to {
        if let Some(close) = matching(m, at) {
            at = close + 1;
        } else if m[at..to].starts_with(b"||") {
            found.push((start, at));
            at += 2;
            start = at;
        } else {
            at += 1;
        }
    }
    found.push((start, to));
    found
}

/// The statement around `at`: up to its `;`, the end of an `if` with its `else`, or the end of the block.
fn statement(m: &[u8], at: usize) -> Span {
    let mut outer = at;
    // Out of the brackets of calls: `filter(|_| !masked)`.
    let open = loop {
        match enclosing_open(m, outer) {
            Some(open) if m[open] != b'{' => outer = open,
            block => break block.map_or(0, |open| open + 1),
        }
    };
    let from = skip_ws(m, statement_start(m, open, outer));
    let to = block_like_close(m, from).filter(|&close| at < close).unwrap_or_else(|| statement_end(m, outer).min(block_close(m, outer)));
    (from, to)
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file};
    use super::Hit;

    const FILE: &str = "crates/x/src/looks.rs";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "nested-mask").collect()
    }

    /// The lines of the hits in a function that walks `look` and then has `rest`.
    fn lines_with(rest: &str) -> Vec<usize> {
        let walk = "let mut masked = false;\n    look.walk(&mut |n| masked |= n.extras().mask.is_some());";
        let src = format!("fn take(look: &mut Node, whole: &Node) -> Option<Box<OpacityMask>> {{\n    {walk}\n    {rest}\n}}\n");
        hits_in(FILE, &src).iter().map(|h| h.line).collect()
    }

    #[test]
    fn a_mask_that_a_nested_one_replaces_is_reported() {
        for rest in [
            "whole.extras().mask.clone().filter(|_| !masked)",
            "whole.extras().mask.clone().filter(|_| !masked || force)",
            "whole.extras().mask.clone().filter(|_| force || !(masked))",
            "if ((masked)) { None } else { whole.extras().mask.clone() }",
            "if masked || force { None } else { whole.extras().mask.clone() }",
            "let mask = whole.extras().mask.clone().filter(|_| !masked);\n    mask",
            "(!masked).then(|| whole.extras().mask.clone()).flatten()",
            "if masked { None } else { whole.extras().mask.clone() }",
            "if !masked {\n        look.extras_mut().mask = Some(mask);\n    }\n    None",
            "whole.extras().mask.clone().filter(|_| !masked || !whole.extras().mask.is_some())",
            "log(masked);\n    if !masked && let Some(mask) = &whole.extras().mask {\n        put(look, mask);\n    }\n    None",
        ] {
            assert_eq!(lines_with(rest), [3], "{rest}");
        }
        let src = "fn take(look: &Node, whole: &Node) -> bool {\n    let mut masked = false;\n    look.walk(&mut |n: &Node| {\n        \
             masked |= n.extras().mask.is_some();\n    });\n    whole.extras().mask.is_some() && !masked\n}\n";
        assert_eq!(hits_in(FILE, src).iter().map(|h| h.line).collect::<Vec<_>>(), [4]);
    }

    #[test]
    fn a_walk_that_decides_about_something_else_is_not_reported() {
        for rest in [
            "if !masked {\n        return None;\n    }\n    whole.extras().mask.clone()",
            "if masked { look.extras().mask.clone() } else { None }",
            "whole.extras().mask.clone()",
            "(masked, whole.extras().mask.clone())",
            "((masked), whole.extras().mask.clone())",
            "(whole.extras().mask.clone(), ((masked)))",
            "if masked || whole.extras().mask.is_some() {\n        return None;\n    }\n    None",
            "if masked || (whole).extras().mask.is_some() {\n        return None;\n    }\n    None",
            "if n.locked || whole.extras().mask.is_some() || masked {\n        return None;\n    }\n    None",
            "if (masked || whole.extras().mask.is_some()) && ready {\n        return None;\n    }\n    None",
            "let any = (whole.extras().mask.is_some()) || (masked);\n    any.then(OpacityMask::new)",
            "Look { masked, mask: whole.extras().mask.clone() }",
            "masked = off;\n    whole.extras().mask.clone().filter(|_| !masked)",
            "let masked = off;\n    whole.extras().mask.clone().filter(|_| !masked)",
            "masked |= whole.extras().mask.is_some();\n    masked.then(OpacityMask::new)",
            "let count = usize::from(masked);\n    whole.extras().mask.clone().filter(|_| count > 0)",
        ] {
            assert_eq!(lines_with(rest).len(), 0, "{rest}");
        }
        // The local tells more than whether there is a mask, or the art is not walked.
        for other in
            ["look.walk(&mut |n| masked |= n.visible || n.extras().mask.is_some());", "look.each(&mut |n| masked |= n.extras().mask.is_some());"]
        {
            let src = format!("fn take() {{\n    {other}\n    whole.extras().mask.clone().filter(|_| !masked)\n}}\n");
            assert_eq!(hits_in(FILE, &src).len(), 0, "{other}");
        }
    }

    #[test]
    fn a_walk_takes_a_reason_and_tests_are_not_read() {
        let src = |above: &str| {
            format!(
                "fn take() {{\n{above}    look.walk(&mut |n| masked |= n.extras().mask.is_some());\n    whole.extras().mask.clone().filter(|_| !masked)\n}}\n"
            )
        };
        let found = hits_in(FILE, &src(""));
        assert_eq!(found.iter().map(|h| (h.line, h.gates.as_slice())).collect::<Vec<_>>(), [(2, &[3][..])]);
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("nested-mask"), "{failed}");
        assert_eq!(hits_in(FILE, &src("    // test-lint: allow nested-mask the look is one object\n")).len(), 0);
        assert_eq!(hits_in("crates/x/src/tests.rs", &src("")).len(), 0);
    }
}
