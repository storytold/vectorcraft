//! What the `assert!`s of the test code check, for the rules that read a condition in its parts.

use super::flow::Span;
use super::{File, in_regions, macro_calls, matching, skip_ws, top_level_at};

/// The macros that take a condition and an optional message.
const PLAIN: [&str; 3] = ["assert", "debug_assert", "prop_assert"];

/// An `assert!` with its condition read.
pub(super) struct Asserted {
    pub(super) at: usize,
    /// The parts of its condition that all have to hold: the operands of its outer `&&`s.
    pub(super) parts: Vec<Span>,
    /// The format string of its message and what follows it.
    pub(super) message: Vec<Span>,
    /// The end of its last argument.
    pub(super) end: usize,
}

/// Every `assert!`, `debug_assert!` and `prop_assert!` in the test code of `file`.
pub(super) fn asserted(file: &File) -> Vec<Asserted> {
    let all = asserted_in(&file.m, (0, file.m.len()));
    all.into_iter().filter(|a| in_regions(&file.regions, a.at)).collect()
}

/// Every `assert!`, `debug_assert!` and `prop_assert!` in the part `from..to` of the masked source `m`.
pub(super) fn asserted_in(m: &[u8], (from, to): Span) -> Vec<Asserted> {
    let calls = macro_calls(m, from, to).into_iter();
    calls
        .filter(|call| PLAIN.contains(&call.name.as_str()))
        .filter_map(|call| {
            let (&condition, message) = call.args.split_first()?;
            let end = call.args.last()?.1;
            Some(Asserted { at: call.at, parts: parts(m, condition), message: message.to_vec(), end })
        })
        .collect()
}

/// The operands of the `&&`s of a condition, without the parentheses around them. A condition with an outer `||` is one part.
pub(super) fn parts(m: &[u8], span: Span) -> Vec<Span> {
    let span = bare(m, span);
    if !operands(m, span, "||").is_empty() {
        return vec![span];
    }
    let both = operands(m, span, "&&");
    if both.is_empty() { vec![span] } else { both.into_iter().flat_map(|part| parts(m, part)).collect() }
}

/// What the operator `op` joins at the outer level of the expression. Empty when it holds no such operator.
pub(super) fn operands(m: &[u8], (from, to): Span, op: &str) -> Vec<Span> {
    let ends = std::str::from_utf8(&m[from..to]).map_or(vec![], |text| top_level_at(text, op));
    if ends.is_empty() {
        return vec![];
    }
    let starts = std::iter::once(from).chain(ends.iter().map(|end| from + end + op.len()));
    let ends = ends.iter().map(|end| from + end).chain([to]);
    starts.zip(ends).map(|span| bare(m, span)).collect()
}

/// The expression without the space and the parentheses around it.
pub(super) fn bare(m: &[u8], (from, to): Span) -> Span {
    let (mut from, mut to) = (skip_ws(m, from).min(to), to);
    loop {
        to = from + m[from..to].trim_ascii_end().len();
        if m.get(from) != Some(&b'(') || matching(m, from).map(|close| close + 1) != Some(to) {
            return (from, to);
        }
        (from, to) = (skip_ws(m, from + 1).min(to - 1), to - 1);
    }
}

#[cfg(test)]
mod tests {
    use super::super::File;
    use super::asserted;

    /// The parts of each condition of `src`.
    fn conditions(src: &str) -> Vec<Vec<&str>> {
        let file = File::new("crates/x/src/lib.rs", src);
        asserted(&file).into_iter().map(|a| a.parts.into_iter().map(|(from, to)| &src[from..to]).collect()).collect()
    }

    #[test]
    fn a_condition_is_read_in_the_parts_that_all_have_to_hold() {
        let src = "fn ships() {\n    assert!(outside);\n}\n#[test]\nfn t() {\n    assert!(a.is_ok());\n    assert!((a && (b && !c)) && f(d && e), \"{a}\");\n    \
                   prop_assert!((a || b && c));\n    debug_assert!( ( a ) );\n    assert_eq!(a, b);\n}\n";
        let read = conditions(src);
        assert_eq!(read, [vec!["a.is_ok()"], vec!["a", "b", "!c", "f(d && e)"], vec!["a || b && c"], vec!["a"]]);
    }
}
