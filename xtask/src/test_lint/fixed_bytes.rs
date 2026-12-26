//! The `fixed-bytes` rule: an upper bound in fixed bytes on the memory a document keeps.
//!
//! `Document::retained_bytes` adds up the sizes of `Document`, `Node` and the lists they hold. An
//! assertion such as `kept < 2048` passes until someone adds a field to one of them, in a change that
//! has nothing to do with the test. Compute the bound from `size_of`, or compare with what an
//! unchanged copy keeps.
//!
//! The rule reads the result of `retained_bytes` and `retained_bytes_each`, and the `bytes` of a step
//! of the undo history, directly or through a local. It reports an assertion that such a count is less
//! than, or equal to, a number written in digits, or in a range that ends with one. It does not report
//! a lower bound, a count compared with 0, a difference of two counts, or a count divided by a `size_of`.

use super::flow::Span;
use super::tag_count::{comparisons, conditions};
use super::{File, Hit, Rule, contains, is_assert_macro, is_ident, let_binding, let_pattern_end, macro_calls, norm, statement_end, top_level_at};

/// How many locals the rule follows from an operand.
const DEPTH: usize = 6;

pub(super) fn hits(file: &File) -> Vec<Hit> {
    if !contains(&file.m, b"retained_bytes") && !contains(&file.m, b".bytes") {
        return vec![];
    }
    let m = &file.m;
    let mut hits = vec![];
    for t in &file.tests {
        for a in macro_calls(&file.exec, t.open, t.close).into_iter().filter(|a| is_assert_macro(&a.name)) {
            let compared = comparisons(m, &a).into_iter().filter_map(|(op, left, right)| match op {
                "<" | "<=" => Some((left, right)),
                ">" | ">=" => Some((right, left)),
                "==" if fixed(m, left) => Some((right, left)),
                "==" => Some((left, right)),
                _ => None,
            });
            let ranges = conditions(m, &a).into_iter().filter_map(|condition| range(m, condition));
            let mut lets = vec![];
            let Some((count, bound)) = compared.chain(ranges).find(|&(count, bound)| {
                lets.clear();
                fixed(m, bound) && counts(m, t.open, count, &mut lets)
            }) else {
                continue;
            };
            let limit = String::from_utf8_lossy(m[bound.0..bound.1].trim_ascii()).into_owned();
            let mut hit = file.hit(a.at, Rule::FixedBytes, &t.name, format!("bounds a count of retained memory with the fixed `{limit}`"));
            hit.last = file.lines.of(count.1.max(bound.1));
            hit.gates.extend(lets.iter().flat_map(|&(from, to)| file.lines.of(from)..=file.lines.of(to)));
            hits.push(hit);
        }
    }
    hits
}

/// The value and the end of the range of a condition such as `(400..1200).contains(&per)`.
fn range(m: &[u8], (from, to): Span) -> Option<(Span, Span)> {
    let text = std::str::from_utf8(&m[from..to]).ok()?;
    let call = *top_level_at(text, ".contains").first()?;
    let (head, arg) = (&text[..call], &text[call + ".contains".len()..]);
    let open = head.find('(')?;
    let dots = open + head[open..].find("..")? + "..".len();
    let end = dots + usize::from(head[dots..].starts_with('='));
    let close = head.rfind(')').filter(|&close| close > end)?;
    let value = (to - arg.len() + arg.find('(')? + 1, from + text.rfind(')')?);
    Some((value, (from + end, from + close)))
}

/// Whether the expression is made of digits only (`4096`, `4 * 1024`), and is not 0.
fn fixed(m: &[u8], (from, to): Span) -> bool {
    let text = &m[from..to];
    let mut words = text.split(|&c| !is_ident(c)).filter(|word| !word.is_empty()).peekable();
    words.peek().is_some() && words.all(|word| word[0].is_ascii_digit()) && !matches!(norm(text).as_str(), "0" | "0usize")
}

/// Whether the expression is a count of retained memory, in the test body opened at `open`. The
/// statements of the locals it follows go to `lets`.
fn counts(m: &[u8], open: usize, (from, to): Span, lets: &mut Vec<Span>) -> bool {
    let text = norm(&m[from..to]);
    // A difference leaves out what both counts hold, and a count divided by a size follows it.
    if lets.len() > DEPTH || ["-", "saturating_sub", "abs_diff", "size_of"].iter().any(|word| text.contains(word)) {
        return false;
    }
    let text = text.trim_start_matches(['&', '*']);
    if text.contains(".retained_bytes(") || text.contains(".retained_bytes_each(") {
        return true;
    }
    // `redo.bytes`, where `redo` is a step of `history.redo`.
    let step = |text: &str| text.contains("history.undo") || text.contains("history.redo");
    let (name, field) = text.strip_suffix(".bytes").map_or((text, false), |name| (name, true));
    if field && step(name) {
        return true;
    }
    if name.is_empty() || !name.bytes().all(is_ident) {
        // An amount for each object: `retained / n`.
        let parts = std::str::from_utf8(&m[from..to]).ok().and_then(|text| top_level_at(text, "/").first().copied());
        return parts.is_some_and(|at| counts(m, open, (from, from + at), lets));
    }
    let Some(at) = let_binding(&m[open..], name.as_bytes(), from - open).map(|at| open + at) else { return false };
    let equals = let_pattern_end(m, at);
    let value = (equals + 1, statement_end(m, at));
    if m.get(equals) != Some(&b'=') || value.0 >= value.1 {
        return false;
    }
    lets.push((at, value.1));
    if field { step(&norm(&m[value.0..value.1])) } else { counts(m, open, value, lets) }
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    fn hits(src: &str) -> Vec<super::Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "fixed-bytes").collect()
    }

    fn in_test(body: &str) -> usize {
        hits(&format!("#[test]\nfn t() {{\n{body}\n}}\n")).len()
    }

    #[test]
    fn a_fixed_upper_bound_on_retained_memory_is_reported() {
        for body in [
            "assert!(d.retained_bytes(&copy) < 2048);",
            "let bytes = before.retained_bytes(&after);\nassert!(bytes < 8192, \"{bytes}\");",
            "let bytes = before.retained_bytes(&after);\nassert!(8192 >= bytes);",
            "let bytes = before.retained_bytes(&after);\nassert!(bytes <= 8 * 1024);",
            "let bytes = before.retained_bytes(&after);\nassert_eq!(bytes, 2_310);",
            "let bytes = before.retained_bytes(&after);\nassert_eq!(2_310, bytes);",
            "let (kept, added) = before.retained_bytes_each(&after);\nassert!(added > kept && kept < 4096, \"{kept}\");",
            "let per = before.retained_bytes(&after) / n;\nassert!((400..1200).contains(&per));",
            "let per = before.retained_bytes(&after) / n;\nassert!((400..=1200).contains(&per), \"{per} bytes\");",
            "let bytes = before.retained_bytes(&after);\nassert!(bytes / n < 1200);",
            "let redo = st.history.redo.last().unwrap();\nassert!(redo.bytes < 4096);",
            "assert!(st.history.undo[0].bytes < 4096);",
        ] {
            assert_eq!(in_test(body), 1, "{body}");
        }
    }

    #[test]
    fn a_bound_that_follows_the_types_or_a_lower_bound_is_not_reported() {
        for body in [
            "let bytes = before.retained_bytes(&after);\nassert!(bytes < 2 * size_of::<Node>());",
            "let bytes = before.retained_bytes(&after);\nassert!(bytes < own + 100);",
            "let bytes = before.retained_bytes(&after);\nassert!((400..most).contains(&bytes));",
            "assert_eq!(d.retained_bytes(&copy), own);",
            "assert_eq!(d.retained_bytes(&d), 0);",
            "assert!(after.retained_bytes(&before) >= 90_000);",
            "assert!(90_000 < after.retained_bytes(&before));",
            "assert!(before.retained_bytes(&after) - own < 4096);",
            "let per = (before.retained_bytes(&after) - own) / n;\nassert!(per < 1200);",
            "assert!(before.retained_bytes(&after).saturating_sub(own) < 4096);",
            "let nodes = before.retained_bytes(&after) / size_of::<Node>();\nassert!(nodes < 10);",
            // Other counts of bytes.
            "let bytes = file.len();\nassert!(bytes < 4096);",
            "let cache = Cache::new();\nassert!(cache.bytes < 100);",
            "let bytes = before.retained_bytes(&after);\nlet bytes = bytes.to_string().len();\nassert!(bytes < 10);",
        ] {
            assert_eq!(in_test(body), 0, "{body}");
        }
    }

    #[test]
    fn the_hit_covers_the_comparison_and_takes_a_reason() {
        let src = "#[test]\nfn t() {\nlet kept = a.retained_bytes(&b);\nassert!(\n    kept < 4096,\n    \"{kept}\"\n);\n}\n";
        let found = hits(src);
        assert_eq!(
            found.iter().map(|h| (h.line, h.note.as_str())).collect::<Vec<_>>(),
            [(4, "bounds a count of retained memory with the fixed `4096`")]
        );
        assert!(touches(&found[0], Some(&[5].into())), "the bound");
        assert!(touches(&found[0], Some(&[3].into())), "the count");
        assert!(!touches(&found[0], Some(&[2].into())), "the line above");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("fixed-bytes") && failed.contains("size_of"), "{failed}");
        let allowed = src.replace("assert!(", "// test-lint: allow fixed-bytes the budget of the file format\nassert!(");
        assert_ne!(src, allowed);
        assert!(hits(&allowed).is_empty());
    }
}
