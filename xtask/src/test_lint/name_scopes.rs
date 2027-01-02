//! The places in a body of masked code that bind names: `let` statements, `for` loops, match arms
//! and closures, with the range each one's names are in scope.
//!
//! The rules look names up many times in one body, and the places do not depend on the name, so
//! [`binders`] keeps them for the bodies of the last few lookups.

use super::memo::Recent;
use super::{
    arm_end, block_arm_end, bracket_depth, closure_body_start, conditional_let, enclosing_open, is_ident, let_body, let_pattern_end, loop_body,
    matching, pattern_binds, pattern_places, skip_turbofish, skip_ws, split_args, statement_end, words,
};
use std::cell::OnceCell;
use std::collections::HashMap;
use std::rc::Rc;

thread_local! {
    static RECENT: Recent<Binders> = const { Recent::new() };
}

#[cfg(test)]
thread_local! {
    /// How many binders this thread has read out of a body.
    static READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn count_read() {
    #[cfg(test)]
    READ.set(READ.get() + 1);
}

/// A pattern at `pattern.0..pattern.1` whose names are in scope strictly between `scope.0` and
/// `scope.1`.
pub(super) struct Bound {
    pub(super) at: usize,
    pub(super) pattern: (usize, usize),
    pub(super) scope: (usize, usize),
}

/// A match arm: its pattern runs from `start` to its guard or its `=>`, and its body to `end`.
pub(super) struct Arm {
    pub(super) start: usize,
    /// The `if` of the guard, or the `=>` of an arm without one.
    pub(super) guard: usize,
    /// The `=>`.
    pub(super) arrow: usize,
    pub(super) end: usize,
    /// The bracket around the arm, and the one that closes it or the end of the body.
    pub(super) owner: Option<(usize, usize)>,
}

/// A closure: its parameters lie between the `|` at `open` and the one at `close`, and its body
/// runs to `end`.
pub(super) struct Closure {
    pub(super) open: usize,
    pub(super) close: usize,
    pub(super) end: Option<usize>,
}

/// The binders of one body, each kind read out of it at the first lookup that needs it.
pub(super) struct Binders {
    body: Vec<u8>,
    /// The place of each condition `let` in the guard of a match arm, in their order, with the arm's `=>`
    /// and its end.
    guards: OnceCell<Vec<(usize, (usize, usize))>>,
    lets: OnceCell<Vec<Bound>>,
    fors: OnceCell<Vec<Bound>>,
    arms: OnceCell<Vec<Arm>>,
    closures: OnceCell<Vec<Closure>>,
}

/// The binders of `body`, from an earlier lookup when one was in the same text.
pub(super) fn binders(body: &[u8]) -> Rc<Binders> {
    let new = || Binders {
        body: body.to_vec(),
        guards: OnceCell::new(),
        lets: OnceCell::new(),
        fors: OnceCell::new(),
        arms: OnceCell::new(),
        closures: OnceCell::new(),
    };
    RECENT.with(|recent| recent.get(|known| known.body == body, new))
}

impl Binders {
    /// What the names of the `let` at `at`, a condition ([`conditional_let`]), are in scope strictly between:
    /// the braces of its `if` or `while`, or the `=>` and the end of the match arm that has it in its guard.
    pub(super) fn condition_scope(&self, at: usize) -> Option<(usize, usize)> {
        let guards = self.guards.get_or_init(|| guards(&self.body, self.arms()));
        match guards.binary_search_by_key(&at, |&(at, _)| at) {
            Ok(found) => Some(guards[found].1),
            Err(_) => let_body(&self.body, at + "let".len()).map(|(_, open, close)| (open, close)),
        }
    }

    /// Where the names of the condition `let` at `at` are in scope: [`Self::condition_scope`], with the conditions that
    /// follow its value in the chain, as `ready(n)` in `if let Some(n) = next() && ready(n)`.
    pub(super) fn condition_names(&self, at: usize) -> Option<(usize, usize)> {
        let (open, close) = self.condition_scope(at)?;
        let value = let_pattern_end(&self.body, at + "let".len()) + 1;
        Some((chain_and(&self.body, value, open).unwrap_or(open), close))
    }

    fn lets(&self) -> &[Bound] {
        self.lets.get_or_init(|| lets(&self.body, &|at| self.condition_names(at)))
    }

    /// The last `let` before `pos` that binds `name`, is in scope there and is `active`.
    pub(super) fn let_at(&self, name: &[u8], pos: usize, active: &dyn Fn(usize) -> bool) -> Option<usize> {
        let binds = |b: &&Bound| {
            b.at + 3 <= pos && b.scope.0 < pos && pos < b.scope.1 && pattern_binds(&self.body, name, b.pattern.0, b.pattern.1) && active(b.at)
        };
        self.lets().iter().rev().find(binds).map(|b| b.at)
    }

    /// Whether the `name` at `at` is one that the pattern of a `let` binds there.
    pub(super) fn let_declares(&self, name: &[u8], at: usize) -> bool {
        self.lets().iter().any(|b| {
            let (from, to) = b.pattern;
            from <= at && at < to && pattern_places(&self.body, name, from, to).contains(&at)
        })
    }

    /// The innermost `for` whose pattern binds `name` at `before`, the pattern itself included.
    pub(super) fn for_at(&self, name: &[u8], before: usize) -> Option<usize> {
        let binds = |b: &&Bound| {
            b.at + 3 <= before
                && (before < b.pattern.1 || b.scope.0 < before)
                && before < b.scope.1
                && pattern_binds(&self.body, name, b.pattern.0, b.pattern.1)
        };
        self.loops().iter().rev().find(binds).map(|b| b.at)
    }

    /// The `for` loops, in their order. The `in` of each is at the end of its pattern.
    pub(super) fn loops(&self) -> &[Bound] {
        self.fors.get_or_init(|| fors(&self.body))
    }

    /// The match arms, in the order of their `=>`.
    pub(super) fn arms(&self) -> &[Arm] {
        self.arms.get_or_init(|| arms(&self.body))
    }

    /// The pattern, guard or `=>` of the last match arm that binds `name` at `before`.
    pub(super) fn arm_at(&self, name: &[u8], before: usize) -> Option<usize> {
        self.arms().iter().rev().find_map(|arm| {
            let in_pattern = before <= arm.guard;
            // The binding starts at the guard, so a `let` inside the guard or the body is later.
            let (from, reaches) = if in_pattern { (arm.start, arm.start <= before) } else { (arm.guard, before < arm.end) };
            (reaches && pattern_binds(&self.body, name, arm.start, arm.guard)).then_some(from)
        })
    }

    /// The parameter list of the innermost closure that binds `name` at `before`.
    pub(super) fn closure_at(&self, name: &[u8], before: usize) -> Option<usize> {
        let binds = |c: &&Closure| {
            c.open < before
                && c.end.is_some_and(|end| before < end)
                // A parameter's type (`|_: helper|`) binds nothing.
                && split_args(&self.body, c.open + 1, c.close).into_iter().any(|(f, t)| pattern_binds(&self.body, name, f, t))
        };
        self.closures().iter().rev().find(binds).map(|c| c.open)
    }

    /// Whether the `name` at `at` is one that the parameters of a closure bind there.
    pub(super) fn closure_declares(&self, name: &[u8], at: usize) -> bool {
        self.closures().iter().filter(|c| c.open < at && at < c.close).any(|c| {
            split_args(&self.body, c.open + 1, c.close).into_iter().any(|(from, to)| pattern_places(&self.body, name, from, to).contains(&at))
        })
    }

    /// The closures with parameters, in their order.
    pub(super) fn closures(&self) -> &[Closure] {
        self.closures.get_or_init(|| closures(&self.body))
    }
}

/// The condition `let`s of [`Binders::guards`]. One in a block or a closure of the guard is not a condition of the arm.
fn guards(body: &[u8], arms: &[Arm]) -> Vec<(usize, (usize, usize))> {
    let of_arm = |arm: &Arm| {
        let (guard, scope) = (arm.guard, (arm.arrow, arm.end));
        let own = move |at: &usize| conditional_let(body, *at) && bracket_depth(&body[guard..*at]) == 0;
        words(body, b"let", guard, arm.arrow).into_iter().filter(own).map(move |at| (at, scope))
    };
    let mut found: Vec<(usize, (usize, usize))> = arms.iter().flat_map(of_arm).collect();
    found.sort_unstable();
    found
}

/// The `&&` that ends the value of a condition `let` in `body[from..to]`: the first one outside brackets with a value
/// before it, so not that of a `&&x`, also after a comparison (`a > &&x`).
fn chain_and(body: &[u8], from: usize, to: usize) -> Option<usize> {
    let mut at = from;
    while at < to {
        if matches!(body[at], b'(' | b'[' | b'{') {
            at = matching(body, at)? + 1;
            continue;
        }
        if !body[at..to].starts_with(b"&&") {
            at += 1;
            continue;
        }
        let value = body[from..at].trim_ascii_end();
        // A name can have letters outside ASCII.
        let in_word = |c: u8| is_ident(c) || !c.is_ascii();
        let word = value.len() - value.iter().rev().take_while(|&&c| in_word(c)).count();
        let ends = value.last().is_some_and(|&c| in_word(c) || matches!(c, b')' | b']' | b'}' | b'?' | b'"' | b'\''));
        if ends && !matches!(&value[word..], b"match" | b"mut") {
            return Some(at);
        }
        at += 2;
    }
    None
}

/// The `let`s of `body`. `condition_names` is for [`Binders::condition_names`].
fn lets(body: &[u8], condition_names: &dyn Fn(usize) -> Option<(usize, usize)>) -> Vec<Bound> {
    let found = words(body, b"let", 0, body.len());
    let closes = block_closes(body, &found);
    found
        .into_iter()
        .zip(closes)
        .filter_map(|(at, close)| {
            count_read();
            let start = at + 3;
            let scope = if conditional_let(body, at) { condition_names(at)? } else { (statement_end(body, at), close) };
            Some(Bound { at, pattern: (start, let_pattern_end(body, start)), scope })
        })
        .collect()
}

/// The end of the innermost `{ … }` around each offset of `at`, which ascend: its `}`, or the end
/// of `body` where there is none.
fn block_closes(body: &[u8], at: &[usize]) -> Vec<usize> {
    let mut closes: Vec<usize> = vec![];
    let mut open: Vec<usize> = vec![];
    let mut around = Vec::with_capacity(at.len());
    for (i, &c) in body.iter().enumerate() {
        if at.get(around.len()) == Some(&i) {
            around.push(open.last().copied());
        }
        match c {
            b'{' => {
                open.push(closes.len());
                closes.push(body.len());
            }
            b'}' => {
                if let Some(block) = open.pop() {
                    closes[block] = i;
                }
            }
            _ => {}
        }
    }
    around.into_iter().map(|block| block.map_or(body.len(), |block| closes[block])).collect()
}

fn fors(body: &[u8]) -> Vec<Bound> {
    let found = words(body, b"for", 0, body.len());
    if found.is_empty() {
        return vec![];
    }
    // `in` is a word outside the pattern's brackets, so a line break around it still ends the
    // pattern, and the braces of `for Row { n } in …` are not the loop body.
    let ins = words(body, b"in", 0, body.len());
    let mut by_depth: HashMap<isize, Vec<usize>> = HashMap::new();
    let mut starts = Vec::with_capacity(found.len());
    let (mut depth, mut next_in) = (0isize, 0);
    for i in 0..=body.len() {
        if found.get(starts.len()).is_some_and(|at| at + 3 == i) {
            starts.push(depth);
        }
        if ins.get(next_in) == Some(&i) {
            by_depth.entry(depth).or_default().push(i);
            next_in += 1;
        }
        match body.get(i) {
            Some(b'(' | b'[' | b'{') => depth += 1,
            Some(b')' | b']' | b'}') => depth -= 1,
            _ => {}
        }
    }
    found
        .into_iter()
        .zip(starts)
        .filter_map(|(at, depth)| {
            count_read();
            let same = by_depth.get(&depth)?;
            let kw = *same.get(same.partition_point(|&kw| kw < at + 3))?;
            Some(Bound { at, pattern: (at + 3, kw), scope: loop_body(body, skip_ws(body, kw + 2))? })
        })
        .collect()
}

fn arms(body: &[u8]) -> Vec<Arm> {
    let mut open: Vec<usize> = vec![];
    // The last arm of each match so far, by the bracket around it.
    let mut last: HashMap<Option<usize>, usize> = HashMap::new();
    let mut out = vec![];
    for (i, &c) in body.iter().enumerate() {
        match c {
            b'(' | b'[' | b'{' => open.push(i),
            b')' | b']' | b'}' => {
                open.pop();
            }
            b'=' if body.get(i + 1) == Some(&b'>') => {
                let owner = open.last().copied();
                out.push(arm(body, i, owner, last.insert(owner, i)));
            }
            _ => {}
        }
    }
    out
}

/// The arm whose `=>` is at `arrow`, inside the bracket at `owner` and after the arm at `previous`.
fn arm(body: &[u8], arrow: usize, owner: Option<usize>, previous: Option<usize>) -> Arm {
    count_read();
    // The pattern runs back to the `{` or `,` that opens the arm, or to the `}` that ends the
    // block body of the arm before it, which needs no comma.
    let floor = previous.and_then(|at| block_arm_end(body, skip_ws(body, at + 2))).unwrap_or(0);
    let mut depth = 0usize;
    let mut start = arrow;
    while start > floor {
        match body[start - 1] {
            b'}' if depth == 0
                && enclosing_open(body, start - 1)
                    .is_some_and(|open| matching(body, open) == Some(start - 1) && body[..open].trim_ascii_end().ends_with(b"=>")) =>
            {
                break;
            }
            b')' | b']' | b'}' => depth += 1,
            b'(' | b'[' | b'{' if depth == 0 => break,
            b'(' | b'[' | b'{' => depth -= 1,
            b',' if depth == 0 => break,
            _ => {}
        }
        start -= 1;
    }
    // A guard (`Some(x) if x == n`) reads names; it does not bind them.
    let guard = words(body, b"if", start, arrow).first().copied().unwrap_or(arrow);
    // The arm's body: a block, or an expression up to the `,` or brace that ends the arm.
    let from = skip_ws(body, arrow + 2);
    let owner = owner.map(|open| (open, matching(body, open).unwrap_or(body.len())));
    let end = block_arm_end(body, from).unwrap_or_else(|| arm_end(body, from).min(owner.map_or(body.len(), |(_, close)| close)));
    Arm { start, guard, arrow, end, owner }
}

fn closures(body: &[u8]) -> Vec<Closure> {
    let mut out = vec![];
    let mut i = 0;
    while i < body.len() {
        if body[i] != b'|' {
            i += 1;
            continue;
        }
        // A closure's `|` follows an opening bracket, a separator, `=`, `move`, `&` or `&mut`; `a | b`
        // and `a || b` follow an operand.
        let lead = body[..i].trim_ascii_end();
        let opens = lead.last().is_none_or(|&c| matches!(c, b'(' | b'[' | b'{' | b',' | b'=' | b';' | b'&'))
            || lead.ends_with(b"move")
            || lead.strip_suffix(b"mut").is_some_and(|lead| lead.trim_ascii_end().ends_with(b"&"));
        let Some(close) = body[i + 1..].iter().position(|&c| c == b'|').map(|p| p + i + 1) else { break };
        if !opens || close == i + 1 {
            i = if opens { close + 1 } else { i + 1 };
            continue;
        }
        count_read();
        // A `,` of the return type (`|n| -> Result<u8, E> { … }`) does not end the closure.
        let from = closure_body_start(body, close, body.len());
        let end = match body.get(from) {
            Some(b'{') => matching(body, from),
            _ => expression_end(body, from),
        };
        out.push(Closure { open: i, close, end });
        i = close + 1;
    }
    out
}

/// The first `,`, `;` or closing bracket after `from` outside the expression's own brackets; a
/// turbofish (`forward::<u8, u16>(body)`) is skipped whole.
fn expression_end(body: &[u8], from: usize) -> Option<usize> {
    let (mut depth, mut k) = (0usize, from);
    while k < body.len() {
        let next = skip_turbofish(body, k);
        if next != k {
            k = next;
            continue;
        }
        match body[k] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' | b',' | b';' if depth == 0 => return Some(k),
            b')' | b']' | b'}' => depth -= 1,
            _ => {}
        }
        k += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::super::memo::KEPT;
    use super::super::{inner_binding, let_binding, reaching_init};
    use super::READ;

    /// Ten names, each bound by a `let`, a `for`, a match arm and a closure of its own function,
    /// looked up at every place that reads one.
    #[test]
    fn a_body_is_read_once_for_all_the_names_looked_up_in_it() {
        let one = |n: usize| {
            format!(
                "fn f{n}() {{ let a{n} = 1; use_it(a{n}); for b{n} in 0..3 {{ use_it(b{n}); }} \
                 match x {{ Some(c{n}) => use_it(c{n}), _ => {{}} }} each(|d{n}| use_it(d{n})); }}\n"
            )
        };
        let src: String = (0..10).map(one).collect();
        let body = src.as_bytes();
        READ.set(0);
        for n in 0..10 {
            let place = |name: &str| src.find(&format!("use_it({name}{n})")).unwrap() + "use_it(".len();
            let bound = |text: String| Some(src.find(&text).unwrap());
            assert_eq!(let_binding(body, format!("a{n}").as_bytes(), place("a")), bound(format!("let a{n}")));
            assert_eq!(inner_binding(body, &format!("b{n}"), place("b")), bound(format!("for b{n}")));
            assert_eq!(inner_binding(body, &format!("c{n}"), place("c")), bound(format!("=> use_it(c{n})")));
            assert_eq!(inner_binding(body, &format!("d{n}"), place("d")), bound(format!("|d{n}|")));
        }
        assert_eq!(READ.get(), 10 * 5, "a `let`, a `for`, two arms and a closure in each function, once each");
    }

    #[test]
    fn a_parameter_reaches_the_body_after_a_return_type() {
        for returns in ["", " -> u8", " -> Result<u8, E>", " -> Row<{ 3 }>"] {
            let body = format!("each(|n|{returns} {{ use_it(n) }}, n);");
            let place = |text: &str| body.find(text).unwrap() + text.len();
            assert_eq!(inner_binding(body.as_bytes(), "n", place("use_it(")), Some("each(".len()), "{returns}");
            assert_eq!(inner_binding(body.as_bytes(), "n", place("}, ")), None, "{returns}");
        }
    }

    #[test]
    fn a_let_after_the_condition_of_a_chain_ends_with_its_block() {
        let body = "let n = 1; if ready && let Some(n) = next() { use_it(n); } later(); last(n);";
        let place = |text: &str| body.find(text).unwrap() + text.len();
        let bound = |at: usize| let_binding(body.as_bytes(), b"n", at);
        assert_eq!([bound(place("use_it(")), bound(place("last("))], [body.find("let Some"), Some(0)]);
        let init = |at: usize| reaching_init(body.as_bytes(), "n", at).flatten().map(|(_, at)| at);
        assert_eq!([init(place("use_it(")), init(place("last("))], [None, Some(0)]);
    }

    /// A `let` in a condition gives its names to the conditions after its value, and not to the value itself or to the
    /// `else`.
    #[test]
    fn a_let_in_a_chain_reaches_the_conditions_after_it() {
        for (value, before) in [
            ("next(n)", "next("),
            ("&&next(n)", "next("),
            ("a > &&next(n)", "next("),
            ("match n { _ if a && b => c }", "match "),
            ("(a && n)", "(a && "),
            ("n + entrée", "Some(n) = "),
        ] {
            for body in [
                format!("let n = 1; if let Some(n) = {value} && ready(n) && let Some(m) = n {{ use_it(n); }} else {{ other(n); }}"),
                format!("let n = 1; match x {{ _ if let Some(n) = {value} && ready(n) => use_it(n), _ => other(n) }}"),
            ] {
                let place = |text: &str| body.find(text).unwrap() + text.len();
                let own = body.find("let Some(n)");
                let places = [place(before), place("ready("), place("use_it("), place("other(")];
                assert_eq!(places.map(|at| let_binding(body.as_bytes(), b"n", at)), [Some(0), own, own, Some(0)], "{body}");
                let init = |at: usize| reaching_init(body.as_bytes(), "n", at).flatten().map(|(_, at)| at);
                assert_eq!(places.map(init), [Some(0), None, None, Some(0)], "{body}");
            }
        }
    }

    /// The names of the guard's `let` hide the outer ones in the body of the arm, and not in the next arm or
    /// after the `match`.
    #[test]
    fn a_let_in_a_match_guard_reaches_the_body_of_its_arm() {
        for (arm, bound) in [
            ("_ if let Some(n) = next() => use_it(n), Row { n: _ } => { last(n); }", "let Some(n)"),
            ("Some(a) if ready(a) && let Some(n) = next() => { use_it(n) } Row { .. } => { last(n); }", "let Some(n)"),
            // The arms of a `match` in the guard, and a `let` in one of its blocks.
            ("_ if let Some(n) = match a { 0 => b, _ => c } => use_it(n), _ => { last(n); }", "let Some(n)"),
            ("_ if { if let Some(n) = a { b(n) } else { c } } => use_it(n), _ => { last(n); }", "let n = 1"),
        ] {
            let body = format!("let n = 1; match x {{ {arm} }} after(n);");
            let place = |text: &str| body.find(text).unwrap() + text.len();
            let of_let = |at: usize| let_binding(body.as_bytes(), b"n", at);
            assert_eq!(of_let(place("use_it(")), body.find(bound), "{arm}");
            assert_eq!([of_let(place("last(")), of_let(place("after("))], [Some(0); 2], "{arm}");
            let init = |at: usize| reaching_init(body.as_bytes(), "n", at).flatten().map(|(_, at)| at);
            let own = (bound == "let n = 1").then_some(0);
            assert_eq!([init(place("use_it(")), init(place("last(")), init(place("after("))], [own, Some(0), Some(0)], "{arm}");
        }
    }

    #[test]
    fn a_borrowed_closure_binds_its_parameters() {
        for borrow in ["", "move ", "&", "&mut ", "&mut move "] {
            let body = format!("let n = 1; art.walk({borrow}|n| use_it(n)); last(n);");
            let place = |text: &str| body.find(text).unwrap() + text.len();
            let closure = body.find('|');
            assert_eq!([place("use_it("), place("last(")].map(|at| inner_binding(body.as_bytes(), "n", at)), [closure, None], "{borrow}");
        }
        let operands = "let n = a & b | c | d; last(n);";
        assert_eq!(inner_binding(operands.as_bytes(), "b", operands.find("| d").unwrap() + 2), None);
    }

    /// A lookup in another text of the same length does not find the binders of the first one, also
    /// after more texts than are kept.
    #[test]
    fn each_text_has_its_own_binders() {
        for round in 0..2 {
            for n in 0..=KEPT {
                let name = char::from(b'a' + u8::try_from(n).unwrap());
                let body = format!("let {name} = 1; f({name});");
                assert_eq!(let_binding(body.as_bytes(), &[name as u8], body.len() - 3), Some(0), "{name}, round {round}");
                assert_eq!(let_binding(body.as_bytes(), b"z", body.len() - 3), None, "{name}, round {round}");
            }
        }
    }
}
