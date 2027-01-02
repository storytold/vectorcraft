//! The `inherited-access` rule: a test that compares the whole access list of a file on Windows, which can
//! hold entries that the file inherits from its folder.
//!
//! The entries of the folder that the tests run in differ between computers, and a file that is replaced can
//! inherit them again with the same text. So the result of such a test depends on the folder. A file with a
//! protected list (`D:P` in SDDL, `icacls /inheritance:r`) takes nothing from it.
//!
//! The rule reads the functions of the test's file that read an access list with one of [`READS`] and return
//! it, which is anything but nothing or a `bool`. It reports an assertion that compares what one of them
//! returns, also through locals, when neither the test nor that function has protected a file before it read the
//! list: with one of [`PROTECTS`], or with a function of the file that does so. A protection counts when it runs:
//! one under a condition counts when each branch that goes on has one, one in a loop counts when the loop goes over
//! at least one item that is written out, and one in a named closure counts where the closure is called. One that a
//! `break`, a `continue` or an early `return` of its function can pass by does not count. Code that a `cfg` or an
//! `if cfg!(…)` leaves out on Windows does not count, and neither does a comparison of a part of the list
//! ([`PARTS`]). The rule does not check that the protected file is the one that is compared, and does not find a
//! list that the test reads without a function of its own.

use std::collections::BTreeSet;

use super::flow::{Callable, Span, bare, callables, is_declared, plain_let};
use super::loops::{Loop, is_word, label, label_before, labeled_blocks, loops};
use super::os_paths::{Branches, cfg_branches, closure_bodies, grouping_paren, is_group, listed_items, return_operand_end};
use super::short_limit::arms;
use super::{
    File, Hit, Rule, Target, WINDOWS_TARGET, annotation_start, assignment_reaches, blank, block_close, block_tail, block_tail_start, calls_at,
    cfg_spans_of, cfg_value_in_build, closure_body_start, conditional_body, contains, enclosing_open, guard_arg_count, in_regions, in_sibling_arm,
    is_assert_macro, is_assignment, is_ident, let_binding, macro_calls, matching, skip_turbofish, skip_ws, statement_end, statement_start, words,
};

/// What reads the access list of a file.
const READS: &[&str] =
    &["\"icacls\"", "Get-Acl", "ConvertSecurityDescriptorToStringSecurityDescriptor", "GetNamedSecurityInfo", "GetFileSecurity", "GetSecurityInfo"];

/// What makes a list that takes nothing from the folder.
const PROTECTS: &[&str] = &["/inheritance:r", "/inheritance:d", "D:P", "D:AIP", "SetAccessRuleProtection", "PROTECTED_DACL_SECURITY_INFORMATION"];

/// Methods that choose entries of a list, or look for one.
const PARTS: &[&[u8]] = &[b"all", b"any", b"contains", b"ends_with", b"filter", b"filter_map", b"find", b"matches", b"starts_with"];

/// What ends a branch without the code after it.
const LEAVES: &[&[u8]] = &[b"break", b"continue", b"panic", b"return", b"todo", b"unimplemented", b"unreachable"];

/// Macros that only put a text or a list together, for the command that gets it.
const MAKES_VALUE: &[&[u8]] = &[b"concat!", b"format!", b"vec!"];

/// What leaves a loop, or only the pass.
const LOOP_EXITS: &[&[u8]] = &[b"break", b"continue"];

/// A local that holds a list, or a closure that returns one.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct List<'a> {
    name: &'a str,
    /// Its `let`, or the value that an assignment gives it.
    since: usize,
    /// Where the test reads the list.
    read: usize,
}

/// The hits in `file`, whose module the `module_cfgs` predicates gate.
pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !READS.iter().any(|name| contains(file.src, name.trim_matches('"').as_bytes())) {
        return vec![];
    }
    let targets = [WINDOWS_TARGET, Target { arch: "aarch64", ..WINDOWS_TARGET }];
    let mut hits: Vec<Hit> = targets.iter().flat_map(|target| hits_on(target, file, module_cfgs)).collect();
    hits.sort();
    hits.dedup();
    hits
}

/// The hits in what a test build for `target` has of `file`.
fn hits_on(target: &Target, file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    let is_off = |pred: &str| cfg_value_in_build(pred, target, true) == Some(false);
    if module_cfgs.iter().any(|pred| is_off(pred)) {
        return vec![];
    }
    // The source as the target builds it, with the other code blank.
    let mut src = file.src.to_vec();
    for cfg in cfg_spans_of(&file.m, file.src, true).into_iter().filter(|cfg| is_off(&cfg.pred)) {
        // The braces of a module stay when the attribute is inside it.
        let (from, to) = cfg.span;
        let span = if file.m.get(from) == Some(&b'{') { (from + 1, to) } else { (from, to + 1) };
        blank(&mut src, span.0, span.1);
    }
    let branches = cfg_branches(file, target);
    for &(open, close) in &branches.excluded {
        blank(&mut src, open + 1, close);
    }
    let src = String::from_utf8_lossy(&src);
    let file = &File::new(file.path, &src);
    let m = &file.m;
    let all = callables(m);
    let functions = all.iter().filter(|own| own.scope.is_none()).map(|own| own.body);
    let bodies = functions.chain(closure_bodies(m, 0)).collect();
    let code = Code { file, all, bodies, loops: loops(m), blocks: labeled_blocks(m), branches };
    let known = &code.branches.taken;
    let is_helper =
        |own: &&Callable| own.scope.is_none() && in_regions(&file.regions, own.body.0) && !file.tests.iter().any(|test| test.open == own.body.0);
    let helpers: Vec<&Callable> = code.all.iter().filter(is_helper).collect();
    let protecting = code.protecting(&helpers);
    let protections = |span: Span| code.protections(span, &protecting);
    // A function that protects the file before it reads the list that it returns gives a protected one.
    let gives_open_list = |own: &&&Callable| gives_text(m, own) && code.returns_open_list(own.body, &protections(own.body));
    let readers: BTreeSet<&str> = helpers.iter().filter(gives_open_list).map(|own| own.name.as_str()).collect();
    let mut hits = vec![];
    for test in &file.tests {
        let mut reads = calls_of(m, (test.open, test.close), &readers);
        reads.retain(|&at| is_whole(m, at));
        if reads.is_empty() {
            continue;
        }
        let lists = lists(m, (test.open, test.close), &reads, known);
        let protections = protections((test.open, test.close));
        let is_open = |read: &usize| !code.is_protected(&protections, test.open, (*read, *read));
        for call in macro_calls(m, test.open, test.close).into_iter().filter(|call| is_assert_macro(&call.name)) {
            let operands = call.args.get(..guard_arg_count(&call.name)).unwrap_or_default();
            let (Some(&(from, _)), Some(&(_, to))) = (operands.first(), operands.last()) else { continue };
            // One operand compares only with a `==` or a `!=` in it.
            if operands.len() == 1 && !m[from..to].windows(2).any(|sign| matches!(sign, b"==" | b"!=")) {
                continue;
            }
            // Where the test reads the lists that the assertion compares.
            let direct = reads.iter().copied().filter(|&at| from <= at && at < to);
            let through = lists.iter().flat_map(|&list| list_uses(m, list, (from, to), known).map(move |at| read_at(m, list, at)));
            if direct.chain(through).any(|at| code.last_runs(test.open, at, to).iter().any(is_open)) {
                let note = format!("{}! compares an access list that can hold entries of the folder", call.name);
                hits.push(file.hit(call.at, Rule::InheritedAccess, &test.name, note));
            }
        }
    }
    hits
}

/// The source of the tests as one target builds it, and what is known about the way it runs.
struct Code<'a> {
    file: &'a File<'a>,
    all: Vec<Callable>,
    /// The bodies of the functions and of the closures, also of those without a name.
    bodies: Vec<Span>,
    loops: Vec<Loop>,
    /// The blocks with a label, which a `break` with that label leaves.
    blocks: Vec<Span>,
    branches: Branches,
}

impl Code<'_> {
    /// Where the code or a literal in the span has one of `names`, in their order.
    fn marks(&self, (from, to): Span, names: &[&str]) -> Vec<usize> {
        let is_name = |at: usize, name: &str| self.file.src[at..to].starts_with(name.as_bytes());
        // The text of a comment is not in the normalized source.
        let is_code = |at: usize, name: &str| self.file.src_norm((from, at + name.len())).ends_with(name);
        (from..to).filter(|&at| names.iter().any(|name| is_name(at, name) && is_code(at, name))).collect()
    }

    /// Where the code in the span has one of [`PROTECTS`] or calls one of the functions `protecting`.
    fn protections(&self, span: Span, protecting: &BTreeSet<&str>) -> Vec<usize> {
        [self.marks(span, PROTECTS), calls_of(&self.file.m, span, protecting)].concat()
    }

    /// The names of those of `helpers` that protect the file on each way through them, also by a call of another one
    /// of them.
    fn protecting<'h>(&self, helpers: &[&'h Callable]) -> BTreeSet<&'h str> {
        let mut found: BTreeSet<&'h str> = BTreeSet::new();
        loop {
            let is_new = |own: &&&Callable| !found.contains(own.name.as_str()) && self.protects(own.body, &self.protections(own.body, &found));
            let more: Vec<&'h str> = helpers.iter().filter(is_new).map(|own| own.name.as_str()).collect();
            if more.is_empty() {
                return found;
            }
            found.extend(more);
        }
    }

    /// Whether one of the protections at `marks` runs for sure after `from` and before the code at `read`, which ends
    /// at `until`. A call that has this code in its arguments runs only after it.
    fn is_protected(&self, marks: &[usize], from: usize, (read, until): Span) -> bool {
        let m = &self.file.m;
        let call = call_around(m, read);
        let takes_read = |at: usize| call_around(m, at).is_some_and(|own| Some(own) != call && own.0 < read && read < own.1);
        let before = marks.iter().filter(|&&at| from < at && at < until);
        let run: Vec<usize> = before.flat_map(|&at| self.runs((from, at), until, Some(marks))).collect();
        run.iter().any(|&at| !takes_read(at) && self.runs_before(&run, at, until))
    }

    /// Whether one of the protections at `marks` runs in the function or the closure with the body before each
    /// `return` of it and before its end.
    fn protects(&self, body: Span, marks: &[usize]) -> bool {
        let m = &self.file.m;
        let start = if m[body.0] == b'{' { body.0 } else { closure_body_start(m, body.0, body.1) };
        // The body of a closure without braces ends after its last byte.
        let end = body.1 + usize::from(matching(m, start) != Some(body.1));
        self.exits(body).into_iter().map(|(_, end)| end).chain([end]).all(|end| self.is_protected(marks, body.0, (end, end)))
    }

    /// The body of the loop, of the block with a label, of the closure or of the function that the word of [`LEAVES`]
    /// at `at` leaves.
    fn left_by(&self, at: usize) -> Span {
        let m = &self.file.m;
        if let Some(word) = LOOP_EXITS.iter().find(|word| is_word(m, at, word)) {
            let name = label(m, skip_ws(m, at + word.len()));
            let loops = self.loops.iter().filter(|own| name.is_none_or(|name| own.label(m) == Some(name))).map(|own| (own.open, own.close));
            // A `break` without a label leaves the loop around such a block.
            let blocks = self.blocks.iter().copied().filter(|&(open, _)| label_before(m, open) == name);
            let around = loops.chain(blocks).filter(|&(open, close)| open < at && at < close);
            if let Some(left) = around.max_by_key(|&(open, _)| open) {
                return left;
            }
        }
        self.body_around(at)
    }

    /// The body of the innermost function or closure that has the code at `at`.
    fn body_around(&self, at: usize) -> Span {
        let around = self.bodies.iter().copied().filter(|&(from, to)| from <= at && at <= to);
        around.max_by_key(|&(from, _)| from).unwrap_or((0, self.file.m.len()))
    }

    /// Each `break`, `continue` and `return` that leaves the loop, the block with a label, the closure or the function
    /// with the body, with its value. A `continue` does not leave a `loop`, which only starts its next pass.
    fn exits(&self, body: Span) -> Vec<Span> {
        let m = &self.file.m;
        let goes_on = self.loops.iter().any(|own| own.open == body.0 && is_word(m, own.start, b"loop"));
        let found = LOOP_EXITS.iter().copied().chain([&b"return"[..]]).flat_map(|word| words(m, word, body.0, body.1));
        let leaves = found.filter(|&at| self.left_by(at).1 == body.1 && !(goes_on && is_word(m, at, b"continue")));
        // The value in a closure without braces ends with the body, also when a `;` comes only after it.
        leaves.map(|at| (at, return_operand_end(m, at).min(body.1))).collect()
    }

    /// Whether a loop, a block with a label or a closure around `at` that ends before `until` can be left before the
    /// code at `at` and each of `marks` runs.
    fn is_skipped(&self, marks: &[usize], at: usize, until: usize) -> bool {
        let bodies = self.loops.iter().map(|own| (own.open, own.close)).chain(self.blocks.iter().chain(&self.bodies).copied());
        let ended = bodies.filter(|&(from, to)| from <= at && at <= to && to < until);
        let is_run = |end: usize| marks.iter().chain([&at]).any(|&mark| mark < end && self.runs_before(marks, mark, end));
        ended.flat_map(|body| self.exits(body)).any(|(_, end)| !is_run(end))
    }

    /// Whether the function with the body returns a list that it reads with one of [`READS`] before one of
    /// `protections` runs.
    fn returns_open_list(&self, body: Span, protections: &[usize]) -> bool {
        let m = &self.file.m;
        let (reads, known) = (self.marks(body, READS), &self.branches.taken);
        // Which of the values at `places` the code in the span has, itself or through a local.
        let used = |places: &[usize], (from, to): Span| -> Vec<usize> {
            let lists = lists(m, body, places, known);
            let through = lists.iter().flat_map(|&list| list_uses(m, list, (from, to), known).map(move |at| read_at(m, list, at)));
            places.iter().copied().filter(|&at| from <= at && at < to).chain(through).collect()
        };
        // A `break` out of a block with a label gives a result when the block does, and not out of one in a closure.
        let blocks: Vec<Span> = self.blocks.iter().copied().filter(|&(open, _)| self.body_around(open) == body).collect();
        let (mut given, mut followed) = (vec![], BTreeSet::new());
        let mut results = self.exits(body);
        results.push((body.0, body.1 + 1));
        while let Some((from, to)) = results.pop() {
            let (from, to) = block_tail(m, from, to);
            let is_label = m.get(from) == Some(&b'\'');
            if let Some(&block) = blocks.iter().find(|&&(open, close)| is_label && from < open && close + 1 == to) {
                // The whole result is this block, which gives its last expression and the values of its `break`s.
                results.push((block.0, to));
                if followed.insert(block) {
                    results.extend(self.exits(block));
                }
                continue;
            }
            given.extend(used(&reads, (from, to)));
            for &block in &blocks {
                if !followed.contains(&block) && !used(&[block.0], (from, to)).is_empty() {
                    followed.insert(block);
                    results.extend(self.exits(block));
                }
            }
        }
        if given.is_empty() {
            // The result comes from the list in a way that is not followed, also out of a block with a label.
            given.extend(reads.last());
            given.extend(blocks.iter().flat_map(|&block| self.exits(block)).flat_map(|span| used(&reads, span)));
        }
        let runs = given.into_iter().flat_map(|at| self.last_runs(body.0, at, body.1));
        runs.into_iter().any(|at| !self.is_protected(protections, body.0, (at, command_end(m, at))))
    }

    /// Where the code at `at` runs before `until`, in their order: there, or where the function or the named closure
    /// in the block at `from` runs that it is in. With the protections `marks`, such a body counts only when the code
    /// or one of them runs in it for sure.
    fn runs(&self, (from, at): Span, until: usize, marks: Option<&[usize]>) -> Vec<usize> {
        let (mut found, mut left, mut seen) = (BTreeSet::new(), vec![at], BTreeSet::new());
        while let Some(at) = left.pop() {
            let around = self.all.iter().filter(|own| from < own.body.0 && own.body.0 <= at && at < own.body.1 && own.body.1 < until);
            let Some(own) = around.max_by_key(|own| own.body.0) else {
                found.insert(at);
                continue;
            };
            if marks.is_some_and(|marks| !self.protects(own.body, &[marks, &[at]].concat())) {
                continue;
            }
            let binding = own.scope.map(|_| own.span.0);
            let span = own.scope.map_or((from, until), |scope| (scope.0, until.min(scope.1)));
            let uses = runs_of(&self.file.m, &own.name, binding, span).into_iter();
            left.extend(uses.filter(|&at| !(own.body.0..own.body.1).contains(&at) && seen.insert(at)));
        }
        found.into_iter().collect()
    }

    /// Where the code at `at` can run for the last time before `until`: the last place that runs for sure and those
    /// after it, or `at` itself when nothing runs it.
    fn last_runs(&self, from: usize, at: usize, until: usize) -> Vec<usize> {
        let mut runs = self.runs((from, at), until, None);
        if runs.is_empty() {
            return vec![at];
        }
        let sure = runs.iter().rposition(|&at| self.runs_before(&[at], at, until)).unwrap_or(0);
        runs.split_off(sure)
    }

    /// Whether the code at `at` runs before the code at `until` under no condition. Under one, each of the other
    /// branches has to have one of `marks` or to leave the code. The same holds for the code before each exit of a
    /// loop, a block with a label or a closure that ends between the two.
    fn runs_before(&self, marks: &[usize], mut at: usize, until: usize) -> bool {
        let m = &self.file.m;
        if in_sibling_arm(m, 0, at, until, false) || self.is_skipped(marks, at, until) {
            return false;
        }
        let leaves = |word: &[u8], from: usize, to: usize| {
            // A `break` in a loop of the branch leaves only that loop, and a `return` in a closure only the closure.
            words(m, word, from, to).into_iter().any(|at| self.left_by(at).0 < from && self.runs_before(&[], at, to - 1))
        };
        let is_sure = |&(from, to): &Span| {
            LEAVES.iter().any(|word| leaves(word, from, to))
                || marks.iter().any(|&mark| from <= mark && mark < to && self.runs_before(marks, mark, to - 1))
        };
        let has_end = |&(from, to): &Span| from <= until && until < to;
        while let Some(open) = enclosing_open(m, at) {
            if matching(m, open).is_none_or(|close| until <= close) {
                return true;
            }
            // Code in one branch does not run before that in another one.
            if self.alternatives(open).is_some_and(|parts| parts.is_empty() || parts.iter().any(has_end) || !parts.iter().all(is_sure)) {
                return false;
            }
            at = open;
        }
        true
    }

    /// The branches of an `if` or the arms of a `match` when the block at `open` is one of them or holds them. There
    /// are none when it is possible that no branch runs, and for a loop that can have no pass. `None` for a block that
    /// is under no condition of its own, as that of a `for` over at least one item that is written out.
    fn alternatives(&self, open: usize) -> Option<Vec<Span>> {
        let m = &self.file.m;
        let head = statement_start(m, 0, open);
        // The block of an arm is looked at with its `match`.
        if m[open] != b'{' || self.branches.taken.contains(&open) || m[head..open].trim_ascii_end().ends_with(b"=>") {
            return None;
        }
        if let Some(own) = self.loops.iter().find(|own| own.open == open) {
            return (!own.has_pass(m)).then(Vec::new);
        }
        let has = |word: &[u8]| !words(m, word, head, open).is_empty();
        if has(b"match") {
            return Some(arms(m, open).into_iter().map(|(_, body)| body).collect());
        }
        let chain = || self.branches.complete.iter().find(|chain| chain.contains(&open));
        let bodies = |chain: &Vec<usize>| chain.iter().filter_map(|&body| Some((body, matching(m, body)?))).collect();
        (has(b"if") || has(b"else")).then(|| chain().map(bodies).unwrap_or_default())
    }
}

/// Where the command or the call with the name or the literal at `at` ends, with the methods that give a command its
/// other arguments: a command that protects the file does so before it gives its result. The next item of a tuple or
/// of a list, and the next argument of a function, are not part of it.
fn command_end(m: &[u8], mut at: usize) -> usize {
    while let Some(open) = enclosing_open(m, at) {
        let head = m[..open].trim_ascii_end();
        let callee = head.iter().rposition(|&c| !is_ident(c)).map_or(0, |last| last + 1);
        let is_argument = match m[open] {
            b'(' => head[..callee].ends_with(b".") || &head[callee..] == b"new",
            // The list in `.args(["/c", "icacls"])`.
            b'[' => matches!(head.last(), Some(b'(' | b'&')),
            _ => false,
        };
        let Some(close) = matching(m, open).filter(|_| is_argument) else { break };
        at = close + 1;
    }
    while let Some(&c) = m.get(at) {
        match c {
            b',' | b';' | b')' | b']' | b'}' => break,
            b'(' | b'[' | b'{' => at = matching(m, at).map_or(m.len(), |close| close + 1),
            _ => at += 1,
        }
    }
    at
}

/// Whether the function returns something else than nothing or a `bool`.
fn gives_text(m: &[u8], own: &Callable) -> bool {
    let head = &m[own.span.0..own.body.0];
    let Some(arrow) = head.windows(2).rposition(|sign| sign == b"->") else { return false };
    head[arrow + 2..].trim_ascii() != b"bool"
}

/// Where the functions `names` are called in the span. The name that a `fn` declares is no call.
fn calls_of(m: &[u8], (from, to): (usize, usize), names: &BTreeSet<&str>) -> Vec<usize> {
    let calls = calls_at(m, from, to).into_iter().filter(|(_, name, method)| !method && names.contains(name.as_str()));
    calls.map(|(at, ..)| at).filter(|&at| !is_declared(m, at)).collect()
}

/// The parentheses of the call that the code at `at` belongs to: those after the name of a called function, or those
/// of the function or the macro that gets the name or the literal as an argument. One of [`MAKES_VALUE`] is passed over.
fn call_around(m: &[u8], at: usize) -> Option<Span> {
    let end = at + m[at..].iter().take_while(|&&c| is_ident(c)).count();
    let own = skip_turbofish(m, skip_ws(m, end));
    let open = if at < end && m.get(own) == Some(&b'(') {
        own
    } else {
        let around = std::iter::successors(enclosing_open(m, at), |&outer| enclosing_open(m, outer));
        let makes_value = |open: usize| MAKES_VALUE.iter().any(|name| m[..open].trim_ascii_end().ends_with(name));
        let is_call = |open: usize| m[open] == b'(' && !is_group(m, open) && !makes_value(open);
        around.take_while(|&open| m[open] != b'{').find(|&open| is_call(open))?
    };
    Some((open, matching(m, open)?))
}

/// Where the function or the closure `name` runs in `from..to`: where it is called, or given to code that can call
/// it. `binding` is the `let` of a closure. A local that takes the closure runs it where that local does, and
/// `drop(name)` does not run it.
fn runs_of(m: &[u8], name: &str, binding: Option<usize>, (from, to): Span) -> Vec<usize> {
    let mut runs = vec![];
    for at in words(m, name.as_bytes(), from, to) {
        let head = m[..at].trim_ascii_end();
        let is_method = head.ends_with(b".") && !head.ends_with(b"..");
        if is_method || is_declared(m, at) || let_binding(m, name.as_bytes(), at) != binding {
            continue;
        }
        let end = at + name.len();
        if m.get(skip_ws(m, end)) == Some(&b'(') {
            runs.push(at);
            continue;
        }
        let start = skip_ws(m, statement_start(m, from, at));
        let given = words(m, b"let", start, at).first().filter(|&&own| own == start).and_then(|_| plain_let(m, start));
        match given {
            Some((_, value)) if at < value.0 => {}
            Some((other, value)) if bare(m, value) == (at, end) => {
                if other != "_" {
                    runs.extend(runs_of(m, &other, Some(start), (value.1.min(to), to)));
                }
            }
            _ if is_dropped(m, at) => {}
            _ => runs.push(at),
        }
    }
    runs
}

/// Whether the value at `at` is given to `drop` or `forget`.
fn is_dropped(m: &[u8], mut at: usize) -> bool {
    while let Some(open) = enclosing_open(m, at).filter(|&open| m[open] == b'(') {
        let head = m[..open].trim_ascii_end();
        let callee = &head[head.iter().rposition(|&c| !is_ident(c)).map_or(0, |last| last + 1)..];
        if !callee.is_empty() {
            return matches!(callee, b"drop" | b"forget");
        }
        at = open;
    }
    false
}

/// Whether the name or the call at `at` gives the whole list: no method of [`PARTS`] is called on it.
fn is_whole(m: &[u8], at: usize) -> bool {
    // After the name at `at`, and the arguments of a call.
    let after = |at: usize| {
        let end = at + m[at..].iter().take_while(|&&c| is_ident(c)).count();
        let open = skip_turbofish(m, skip_ws(m, end));
        if m.get(open) == Some(&b'(') { matching(m, open).map_or(m.len(), |close| close + 1) } else { end }
    };
    let mut end = after(at);
    loop {
        let next = skip_ws(m, end);
        end = match m.get(next) {
            Some(b'?') => next + 1,
            Some(b'.') => {
                let name = skip_ws(m, next + 1);
                let len = m[name..].iter().take_while(|&&c| is_ident(c)).count();
                if PARTS.contains(&&m[name..name + len]) {
                    return false;
                }
                // A `..` has no name after its first dot.
                if len == 0 {
                    return true;
                }
                after(name)
            }
            // The methods after `(&list)` are called on the list too.
            Some(b')') if enclosing_open(m, next).is_some_and(|open| grouping_paren(m, open)) => next + 1,
            _ => return true,
        };
    }
}

/// The uses of a whole list in `from..to` through the local of `list`, up to the assignment that gives the local
/// another value. One that may not run, as under a condition, leaves the list in it, and so does one that makes
/// the value from the local itself. The blocks at `known` run for sure.
fn list_uses<'a>(
    m: &'a [u8],
    List { name, since, .. }: List<'a>,
    (from, to): (usize, usize),
    known: &'a [usize],
) -> impl Iterator<Item = usize> + 'a {
    let bound = move |at: usize| let_binding(m, name.as_bytes(), at);
    // For an assignment, the binding is already in scope at the source of the value.
    let binding = words(m, b"let", since, since + 3).first().copied().or_else(|| bound(since));
    let named = move |from: usize| words(m, name.as_bytes(), from, to).into_iter().filter(move |&at| bound(at) == binding);
    let replaces = |&(_, eq, end): &(usize, usize, usize)| words(m, name.as_bytes(), eq, end).is_empty();
    let writes: Vec<_> = named(since + 1).filter_map(|at| assignment(m, at)).filter(replaces).map(|(start, _, end)| (start, end)).collect();
    let is_replaced = move |at: usize| writes.iter().any(|&(start, end)| end <= at && assignment_reaches(m, start, at, known));
    named(from.max(since + 1)).filter(move |&at| is_whole(m, at) && !is_replaced(at))
}

/// The statement that assigns to the local named at `at`, as `own = …;` or `(own, size) = …;`: its start, its `=` and
/// its end.
fn assignment(m: &[u8], at: usize) -> Option<(usize, usize, usize)> {
    let start = skip_ws(m, statement_start(m, 0, at));
    let in_target = |c: &u8| is_ident(*c) || c.is_ascii_whitespace() || matches!(c, b',' | b'(' | b')');
    let eq = at + m[at..].iter().position(|c| !in_target(c))?;
    let assigns = is_assignment(m, eq) && m[start..at].iter().all(in_target) && words(m, b"let", start, at).is_empty();
    assigns.then(|| (start, eq, statement_end(m, eq).min(block_close(m, start))))
}

/// Where the test reads the list that the use at `at` of `list` gives: there when it calls a closure.
fn read_at(m: &[u8], list: List, at: usize) -> usize {
    if m.get(skip_ws(m, at + list.name.len())) == Some(&b'(') { at } else { list.read }
}

/// Where the statement around `at` starts in the block at `open`. An `else` is part of the statement of its `if`.
fn whole_statement(m: &[u8], open: usize, at: usize) -> usize {
    let mut from = skip_ws(m, statement_start(m, open, at));
    while !words(m, b"else", from, from + "else".len()).is_empty() {
        let before = m[..from].trim_ascii_end();
        let Some(start) = before.strip_suffix(b"}").and_then(|head| enclosing_open(m, head.len())).filter(|&start| open < start) else { break };
        from = skip_ws(m, statement_start(m, open, start));
    }
    from
}

/// Whether the block at `open`, in the statement that starts at `from`, has code, and not the fields of a struct.
fn holds_code(m: &[u8], from: usize, open: usize) -> bool {
    let has = |word: &&[u8]| !words(m, word, from, open).is_empty();
    let is_named = m[from..open].trim_ascii_end().last().is_some_and(|&c| is_ident(c));
    let keywords = [&b"if"[..], b"else", b"match", b"loop", b"while", b"for", b"unsafe", b"move", b"const"];
    !is_named || contains(&m[from..open], b"->") || keywords.iter().any(has)
}

/// The start and the `=` of the statement in the block at `open` that gives a local the value at `at`, also when that
/// is the value of a block in the statement, as in `own = { access(&path) };`.
fn giving_statement(m: &[u8], open: usize, mut at: usize) -> Option<(usize, usize)> {
    loop {
        let from = whole_statement(m, open, at);
        // The `=` of an `if let` or a `while let` gives the value of the condition, and not that of the body.
        let is_over = |eq: usize| {
            let in_condition = [&b"if"[..], b"while"].iter().any(|word| !words(m, word, from, eq).is_empty());
            in_condition && conditional_body(m, eq + 1).is_some_and(|body| body <= at)
        };
        let mut next = from;
        while next < at {
            if is_assignment(m, next) && !is_over(next) {
                return Some((from, next));
            }
            // A bracket that closes before the value does not have it.
            let inner = matches!(m[next], b'(' | b'[' | b'{').then(|| matching(m, next)).flatten();
            next = inner.filter(|&close| close < at).unwrap_or(next) + 1;
        }
        let around = std::iter::successors(enclosing_open(m, at), |&outer| enclosing_open(m, outer));
        let block = around.take_while(|&outer| open < outer).find(|&outer| m[outer] == b'{')?;
        let is_value = matching(m, block).is_some_and(|close| block_tail_start(m, block + 1, close) <= at);
        if !is_value || !holds_code(m, skip_ws(m, statement_start(m, open, block)), block) {
            return None;
        }
        at = block;
    }
}

/// The block in the value `from..to`, outside its other brackets, that has the code at `at`.
fn block_around(m: &[u8], from: usize, at: usize) -> Option<Span> {
    let around = std::iter::successors(enclosing_open(m, at), |&outer| enclosing_open(m, outer));
    let open = around.take_while(|&outer| from <= outer).last().filter(|&open| m[open] == b'{')?;
    Some((open, matching(m, open)? + 1))
}

/// The part of the pattern in `from..eq` that gets the value at `at` after the `=` at `eq`, and where the value of
/// that part starts: `own` and `access(&path)` in `let (own, size) = (access(&path), 3)`, also when a block gives the
/// values. It is the whole pattern when its parts do not match those of the value, and `None` when a `..` leaves the
/// value out.
fn target_of(m: &[u8], (from, eq): (usize, usize), at: usize) -> Option<((usize, usize), usize)> {
    let of_let = words(m, b"let", from, eq).first().copied();
    let start = of_let.map_or(from, |at| at + "let".len());
    let mut names = (start, annotation_start(m, start, eq));
    // The value in the condition of an `if` or a `while` ends at the body.
    let body = of_let.filter(|&at| from < at).and_then(|_| conditional_body(m, eq + 1));
    let mut value = (eq + 1, body.unwrap_or_else(|| statement_end(m, eq + 1).min(block_close(m, from))));
    loop {
        value = block_tail(m, value.0, value.1);
        if !(value.0..value.1).contains(&at) {
            return None;
        }
        let (targets, values) = (listed_items(m, names), listed_items(m, value));
        let Some(own) = values.iter().position(|&(from, to)| from <= at && at < to) else {
            let Some(block) = block_around(m, value.0, at) else { break };
            value = block;
            continue;
        };
        let after = values.len() - own;
        names = match targets.iter().position(|&(from, to)| m[from..to].trim_ascii() == b"..") {
            None if targets.len() == values.len() => targets[own],
            None => break,
            Some(rest) if own < rest => targets[own],
            Some(rest) if after < targets.len() - rest => targets[targets.len() - after],
            Some(_) => return None,
        };
        value = values[own];
    }
    Some((names, value.0))
}

/// The locals that hold a list in the span: the names before the `=` of a statement with one of the calls
/// `reads`, and those that get the value of such a local.
fn lists<'a>(m: &'a [u8], (open, close): (usize, usize), reads: &[usize], known: &[usize]) -> BTreeSet<List<'a>> {
    let mut found = BTreeSet::new();
    // Each place that gives a list, and where the test reads that list.
    let mut uses: Vec<(usize, usize)> = reads.iter().map(|&at| (at, at)).collect();
    while let Some((at, read)) = uses.pop() {
        let Some((from, end)) = giving_statement(m, open, at) else { continue };
        let Some((target, value)) = target_of(m, (from, end), at) else { continue };
        // Another local only gets the value itself. What a function makes of a list is not followed.
        if !reads.contains(&at) && !m[value..at].iter().all(|&c| c.is_ascii_whitespace() || matches!(c, b'&' | b'(')) {
            continue;
        }
        let since = words(m, b"let", from, end).first().copied().unwrap_or(at);
        let names = m[target.0..target.1].split(|&c| !is_ident(c)).filter_map(|name| std::str::from_utf8(name).ok());
        for name in names.filter(|name| name.starts_with(|c: char| c.is_ascii_lowercase()) && !matches!(*name, "mut" | "ref")) {
            let list = List { name, since, read };
            if found.insert(list) {
                uses.extend(list_uses(m, list, (at + 1, close), known).map(|at| (at, read_at(m, list, at))));
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, Origin, base_hits, counts_unchanged, finish, lint_file, was_reported};
    use super::Hit;

    const FILE: &str = "crates/format/src/replace.rs";

    /// The functions that the tests call.
    const HELPERS: &str = r#"
    fn access(file: &Path) -> String {
        String::from_utf8(Command::new("icacls").arg(file).output().unwrap().stdout).unwrap()
    }
    fn protected(file: &Path) -> bool {
        Command::new("powershell").args(["-Command", "(Get-Acl .).AreAccessRulesProtected"]).output().unwrap().status.success()
    }
    fn change(file: &Path, args: &[&str]) {
        Command::new("icacls").arg(file).args(args).output().unwrap();
    }
    fn make_private(file: &Path) {
        change(file, &["/inheritance:r"]);
    }
"#;

    /// A file with a test that has `body`.
    fn with_test(body: &str) -> String {
        format!("#[cfg(test)]\nmod tests {{{HELPERS}\n    #[test]\n    fn a_save_keeps_the_list() {{\n{body}\n    }}\n}}\n")
    }

    /// The hits in the source `src` of a module under the `cfg` predicates `gates`.
    fn hits_under(src: &str, gates: &[&str]) -> Vec<Hit> {
        let module_cfgs = [(FILE.to_owned(), gates.iter().map(|&gate| gate.to_owned()).collect())].into();
        let hits = lint_file(FILE, src, &Ctx { module_cfgs, ..Ctx::default() });
        hits.into_iter().filter(|hit| hit.rule.id() == "inherited-access").collect()
    }

    fn hits_in(body: &str) -> Vec<Hit> {
        hits_under(&with_test(body), &[])
    }

    #[test]
    fn a_list_that_can_hold_entries_of_the_folder_is_reported() {
        for body in [
            "        let own = access(&path);\n        save(&path);\n        assert_eq!(access(&path), own);",
            "        let (own, size) = (access(&path), 3);\n        let now = read(&path);\n        assert_eq!((now, 3), (own, size));",
            "        let mut own = String::new();\n        save(|| own = access(&path));\n        assert!(own == before);",
            "        change(&path, &[\"/deny\", \"me:(WD)\"]);\n        assert_ne!(access(&path), before);",
            // Protected only after the comparison, and only on another system.
            "        assert_eq!(access(&path), before);\n        make_private(&path);",
            "        #[cfg(unix)]\n        make_private(&path);\n        assert_eq!(access(&path), before);",
            "        #[cfg(unix)]\n        set_list(&path, \"D:P(A;;FA;;;OW)\");\n        assert_eq!(access(&path), before);",
            "        if cfg!(unix) {\n            make_private(&path);\n        }\n        assert_eq!(access(&path), before);",
            "        if cfg!(windows) {\n            keep(&path);\n        } else {\n            make_private(&path);\n        }\n        assert_eq!(access(&path), before);",
            // Protected only after the test read one of the lists.
            "        let own = access(&path);\n        make_private(&path);\n        assert_eq!(access(&path), own);",
            "        let read = || access(&path);\n        let own = read();\n        make_private(&path);\n        assert_eq!(read(), own);",
            // Nothing runs what protects the file.
            "        let _later = || make_private(&path);\n        assert_eq!(access(&path), before);",
            "        let _later = move || { set_list(&path, \"D:P(A;;FA;;;OW)\"); };\n        assert_eq!(access(&path), before);",
            "        fn later(path: &Path) {\n            make_private(path);\n        }\n        assert_eq!(access(&path), before);",
            // The list is read for an argument of the call that protects the file.
            "        fn lock(path: &Path, list: String) -> String {\n            make_private(path);\n            list\n        }\n        let own = lock(&path, access(&path));\n        assert_eq!(own, before);",
            "        let lock = |list: String| {\n            make_private(&path);\n            list\n        };\n        let own = lock(access(&path));\n        assert_eq!(own, before);",
            "        let own = set_list(&path, \"D:P(A;;FA;;;OW)\", access(&path));\n        assert_eq!(own, before);",
            "        assert_eq!(\"D:P(A;;FA;;;OW)\", access(&path));",
            // The list goes through a second local.
            "        let own = access(&path);\n        let expected = &own;\n        assert_eq!(now, *expected);",
            "        assert_eq!(access(&path).trim().to_owned(), before);",
            "        assert_eq!((&access(&path)).trim(), before);",
            // The folder adds to the number of entries too.
            "        assert_eq!(access(&path).lines().count(), 1);",
            "        #[cfg(all(windows, target_arch = \"aarch64\"))]\n        assert_eq!(access(&path), before);",
            // The protection runs in one case only.
            "        if web {\n            make_private(&path);\n        }\n        assert_eq!(access(&path), before);",
            "        match kind {\n            Kind::Web => make_private(&path),\n            _ => keep(&path),\n        }\n        assert_eq!(access(&path), before);",
            "        let protect = || make_private(&path);\n        if web {\n            protect();\n        }\n        assert_eq!(access(&path), before);",
            "        let protect = |on: bool| {\n            if on {\n                make_private(&path);\n            }\n        };\n        protect(false);\n        assert_eq!(access(&path), before);",
            // A closure that the test drops does not run there.
            "        let protect = || make_private(&path);\n        drop(protect);\n        assert_eq!(access(&path), before);",
            "        let mut own = String::new();\n        let mut read = || { own = access(&path); };\n        read();\n        make_private(&path);\n        drop(read);\n        assert_eq!(own, before);",
            "        let mut own = String::new();\n        let mut read = || { own = access(&path); };\n        read();\n        make_private(&path);\n        std::mem::drop((read, 3));\n        assert_eq!(own, before);",
            "        let mut own = String::new();\n        let mut read = || { own = access(&path); };\n        read();\n        make_private(&path);\n        let _ = read;\n        assert_eq!(own, before);",
            // The list of the first call stays when the second one does not run.
            "        let mut own = String::new();\n        let mut read = || { own = access(&path); };\n        read();\n        make_private(&path);\n        if web {\n            read();\n        }\n        assert_eq!(own, before);",
        ] {
            let hits = hits_in(body);
            assert_eq!(hits.len(), 1, "{body}: {hits:?}");
            assert_eq!(hits[0].test, "a_save_keeps_the_list");
        }
    }

    #[test]
    fn a_protected_list_and_other_checks_are_not_reported() {
        for body in [
            "        make_private(&path);\n        let own = access(&path);\n        save(&path);\n        assert_eq!(access(&path), own);",
            "        set_list(&path, \"D:P(A;;FA;;;OW)\");\n        assert_eq!(access(&path), before);",
            "        let protect = || make_private(&path);\n        protect();\n        assert_eq!(access(&path), before);",
            "        with_folder(|| make_private(&path));\n        assert_eq!(access(&path), before);",
            "        fn protect(path: &Path) {\n            make_private(path);\n        }\n        protect(&path);\n        assert_eq!(access(&path), before);",
            "        if cfg!(windows) {\n            make_private(&path);\n        }\n        assert_eq!(access(&path), before);",
            "        if cfg!(unix) {\n            assert_eq!(access(&path), before);\n        }",
            "        fn private_list(path: &Path) -> String {\n            set_list(path, \"D:P(A;;FA;;;OW)\");\n            shown(Command::new(\"icacls\").arg(path))\n        }\n        let own = private_list(&path);\n        assert_eq!(own, before);",
            // The file is protected before the call that gets the list.
            "        fn lock(path: &Path, list: String) -> String {\n            make_private(path);\n            list\n        }\n        make_private(&path);\n        let own = lock(&path, access(&path));\n        assert_eq!(own, before);",
            // A closure reads the list where the test calls it.
            "        let read = || access(&path);\n        make_private(&path);\n        assert_eq!(read(), before);",
            "        let mut own = String::new();\n        let mut read = || { own = access(&path); };\n        make_private(&path);\n        read();\n        assert_eq!(own, before);",
            "        let mut own = String::new();\n        let mut read = || { own = access(&path); };\n        make_private(&path);\n        assert_eq!({ read(); own.clone() }, before);",
            // One entry, and whether the list is protected.
            "        assert!(access(&path).contains(\"me:(F)\"));",
            "        assert_eq!(access(&path).contains(\"me:(F)\"), true);",
            "        assert_eq!((&access(&path)).contains(\"me:(F)\"), true);",
            "        assert!(access(&path).lines().all(|line| line != explicit_deny));",
            // Another local of the name, before the one with the list.
            "        let expected = 3;\n        assert_eq!(size, expected);\n        let own = access(&path);\n        let expected = own;\n        keep(expected);",
            "        let own = access(&path);\n        assert_eq!(own.lines().filter(|line| line.contains(\"me\")).count(), 1);",
            "        let listed = access(&path).contains(\"me:(F)\");\n        assert_eq!(listed, true);",
            "        let own = access(&path);\n        let size = bytes(&own);\n        assert_eq!(size, 3);",
            "        assert_eq!(protected(&path), true);",
            "        #[cfg(not(windows))]\n        assert_eq!(access(&path), before);",
            "        let own = access(&path);\n        assert_eq!(size(&path), 3, \"{own}\");",
            // Each branch that goes on protects the file.
            "        if web {\n            make_private(&path);\n        } else {\n            set_list(&path, \"D:P(A;;FA;;;OW)\");\n        }\n        assert_eq!(access(&path), before);",
            "        match kind {\n            Kind::Web => make_private(&path),\n            Kind::Print => { make_private(&path); }\n            _ => panic!(\"no such kind\"),\n        }\n        assert_eq!(access(&path), before);",
            "        for path in [&path, &other] {\n            make_private(path);\n        }\n        assert_eq!(access(&path), before);",
            // The closure reads the list through another name, and where the test gives it to a function.
            "        let mut own = String::new();\n        let mut read = || { own = access(&path); };\n        make_private(&path);\n        let mut again = &mut read;\n        again();\n        assert_eq!(own, before);",
            "        let mut own = String::new();\n        let read = || { own = access(&path); };\n        make_private(&path);\n        run(read);\n        assert_eq!(own, before);",
        ] {
            assert_eq!(hits_in(body), [], "{body}");
        }
    }

    /// A function that reads the list and protects the file gives a protected list only when the protection runs
    /// before the read that the result comes from.
    #[test]
    fn a_function_gives_a_protected_list_when_it_protects_the_file_first() {
        let read = "Command::new(\"icacls\").arg(file).output().unwrap()";
        let protect = "change(file, &[\"/inheritance:r\"]);";
        for (body, count) in [
            (format!("{protect} text({read})"), 0),
            (format!("make_private(file); text({read})"), 0),
            (format!("let old = {read}; keep(old); {protect} text({read})"), 0),
            (format!("{protect} let out = {read}; text(out)"), 0),
            (format!("if on {{ {protect} }} text({read})"), 1),
            (format!("if on {{ {protect} }} else {{ make_private(file); }} text({read})"), 0),
            (format!("if on {{ {protect} return text({read}); }} text({read})"), 1),
            (format!("if !on {{ return text({read}); }} {protect} text({read})"), 1),
            (format!("let _later = || {{ {protect} }}; text({read})"), 1),
            (format!("let now = || {{ {protect} }}; now(); text({read})"), 0),
            (format!("let out = {read}; {protect} text(out)"), 1),
            (format!("let out = {read}; {protect} out.stdout"), 1),
            // The protection is in the other branch, and a branch without one goes on in one case.
            (format!("if on {{ {protect} String::new() }} else {{ return text({read}); }}"), 1),
            (format!("if on {{ {protect} }} else {{ if skip {{ return String::new(); }} }} text({read})"), 1),
            (format!("if on {{ {protect} }} else {{ return String::new(); }} text({read})"), 0),
            (format!("if on {{ {protect} }} else {{ for n in names {{ break; }} }} text({read})"), 1),
            // A loop over a list that can be empty, and one that has no pass.
            (format!("for file in files {{ {protect} }} text({read})"), 1),
            (format!("for file in &[file] {{ {protect} }} text({read})"), 0),
            (format!("for file in [] {{ {protect} }} text({read})"), 1),
            (format!("while again() {{ {protect} }} text({read})"), 1),
            // The read is the first of two items, and one command protects the file itself.
            (format!("(text({read}), make_private(file)).0"), 1),
            (format!("first(text({read}), make_private(file))"), 1),
            (format!("(make_private(file), text({read})).1"), 0),
            // The `return` of a closure gives nothing back from the function.
            (format!("let old = || {{ return text({read}); }}; keep(old()); {protect} text({read})"), 0),
            // A `break` gives the value of a block with a label.
            (format!("let out = 'shown: {{ if on {{ break 'shown text({read}); }} {protect} text({read}) }}; out"), 1),
            (format!("{protect} let out = 'shown: {{ if on {{ break 'shown text({read}); }} text({read}) }}; out"), 0),
            (format!("let old = || 'old: {{ if on {{ break 'old text({read}); }} String::new() }}; keep(old()); {protect} text({read})"), 0),
            // The value of a block that the function does not return gives no result.
            (format!("let old = 'old: {{ if on {{ break 'old text({read}); }} String::new() }}; keep(old); {protect} text({read})"), 0),
            (format!("let out = 'out: {{ let now = 'now: {{ if on {{ break 'now text({read}); }} String::new() }}; {protect} now }}; out"), 1),
            // What the function makes of the value of the block is not followed.
            (format!("let out = 'out: {{ if on {{ break 'out text({read}); }} {protect} text({read}) }}; let all = Some(out); all.unwrap()"), 1),
            // The block is the result of the function itself.
            (format!("'all: {{ let old = {read}; keep(old); {protect} text({read}) }}"), 0),
            (format!("'all: {{ if on {{ break 'all text({read}); }} {protect} text({read}) }}"), 1),
            // The arguments of the call that protects the file run before it, and one command can do both.
            (format!("make_private(file, text({read}))"), 1),
            (format!("change(file, &[\"/inheritance:r\"], text({read}))"), 1),
            (format!("first(lock!(file, \"/inheritance:r\"), text({read}))"), 0),
            ("powershell(\"$list.SetAccessRuleProtection($true); (Get-Acl .).Sddl\")".to_owned(), 0),
            ("run(&[\"D:P\", &format!(\"(Get-Acl {}).Sddl\", 3)])".to_owned(), 0),
            ("text(Command::new(\"icacls\").arg(file).args([\"/inheritance:r\"]).output().unwrap())".to_owned(), 0),
            ("text(Command::new(\"powershell\").args([\"(Get-Acl .).Sddl\", \"D:P\"]).output().unwrap())".to_owned(), 0),
        ] {
            let helper = format!("    fn shown(file: &Path, on: bool) -> String {{ {body} }}\n");
            let src = with_test("        assert_eq!(shown(&path, false), before);").replace("\n    #[test]", &format!("\n{helper}    #[test]"));
            assert!(src.contains(&helper), "{src}");
            let hits = hits_under(&src, &[]);
            assert_eq!(hits.len(), count, "{body}: {hits:?}");
        }
    }

    /// A function that protects the file in one case only does not protect it for the test.
    #[test]
    fn a_function_protects_the_file_when_it_does_so_before_each_return() {
        for (body, count) in [
            ("if on { make_private(file); }", 1),
            ("if on { make_private(file); } else { change(file, &[\"/inheritance:r\"]); }", 0),
            ("if on { return; } make_private(file);", 1),
            ("match on { true => return, false => {} } make_private(file);", 1),
            ("make_private(file); if on { return; }", 0),
            ("if on { make_private(file); return; } make_private(file);", 0),
            ("let size = |on: bool| { if on { return 3; } 4 }; keep(size(on)); make_private(file);", 0),
            // `shut` calls a function that protects the file, and a function that only calls itself protects nothing.
            ("shut(file);", 0),
            ("if on { shut(file); } else { make_private(file); }", 0),
            ("if on { shut(file); }", 1),
            ("lock(file, on);", 1),
        ] {
            let helper = format!("    fn lock(file: &Path, on: bool) {{ {body} }}\n    fn shut(file: &Path) {{ make_private(file); }}\n");
            let src = with_test("        lock(&path, false);\n        assert_eq!(access(&path), before);");
            let hits = hits_under(&src.replace("\n    #[test]", &format!("\n{helper}    #[test]")), &[]);
            assert_eq!(hits.len(), count, "{body}: {hits:?}");
        }
    }

    /// A `break`, a `continue` or the `return` of a closure leads to the comparison without the code after it, and the
    /// `return` of the test does not.
    #[test]
    fn a_protection_that_an_exit_can_pass_by_does_not_count() {
        for (code, count) in [
            ("for _ in [1] { if skip { break; } make_private(&path); }", 1),
            ("for file in [&path, &other] { if skip { continue; } make_private(file); }", 1),
            ("for file in [&path, &other] { if skip { return; } make_private(file); }", 0),
            ("for file in [&path, &other] { make_private(file); if skip { break; } }", 0),
            ("for file in [&path, &other] { if skip { make_private(file); continue; } make_private(file); }", 0),
            ("for file in [&path] { for name in names { if skip { break; } } make_private(file); }", 0),
            ("'files: for file in [&path] { for name in [1] { if skip { continue 'files; } } make_private(file); }", 1),
            ("loop { if ready() { break; } make_private(&path); }", 1),
            ("loop { make_private(&path); if ready() { break; } }", 0),
            ("loop { if !ready() { continue; } make_private(&path); break; }", 0),
            ("let protect = || return make_private(&path); protect();", 0),
            ("let protect = |on: bool| if on { return } else { make_private(&path) }; protect(true);", 1),
            ("for _ in [0; 0] { make_private(&path); }", 1),
            ("for _ in [0; 2] { make_private(&path); }", 0),
            ("for _ in &mut [()] { make_private(&path); }", 0),
            // A `break` with the label of a block leaves that block, and one without a label leaves the loop.
            ("'setup: { if skip { break 'setup; } make_private(&path); }", 1),
            ("'setup: { for name in names { if skip { break 'setup; } } make_private(&path); }", 1),
            ("'setup: { for name in names { if skip { break; } } make_private(&path); }", 0),
            ("'setup: { 'name: { if skip { break 'name; } } make_private(&path); }", 0),
            ("'setup: { make_private(&path); if skip { break 'setup; } }", 0),
            ("'setup: { if skip { make_private(&path); break 'setup; } make_private(&path); }", 0),
            ("if on { make_private(&path); } else { 'name: { break 'name; } }", 1),
            // A `return` or a `panic!` in a closure does not leave the branch that the closure is in.
            ("if on { make_private(&path); } else { let done = || { return; }; done(); }", 1),
            ("if on { make_private(&path); } else { let size = of(3).unwrap_or_else(|| panic!(\"no size\")); keep(size); }", 1),
            ("if on { make_private(&path); } else { let done = || { return; }; done(); return; }", 0),
            // A closure protects the file when it does so on every way through it.
            ("let protect = |on: bool| { if on { return; } make_private(&path); }; protect(true);", 1),
            ("with_folder(|| { if on { return; } make_private(&path); });", 1),
            ("let protect = || if on { make_private(&path) }; protect();", 1),
            ("let protect = || if on { make_private(&path) } else { set_list(&path, \"D:P(A;;FA;;;OW)\") }; protect();", 0),
        ] {
            let hits = hits_in(&format!("{code} assert_eq!(access(&path), before);"));
            assert_eq!(hits.len(), count, "{code}: {hits:?}");
        }
    }

    #[test]
    fn a_list_is_followed_only_through_its_binding() {
        for (body, count) in [
            ("let own = access(&path); keep(&own); let own = 3; assert_eq!(own, 3);", 0),
            ("let own = access(&path); let own = 3; let alias = own; assert_eq!(alias, 3);", 0),
            ("let own = access(&path); { let own = 3; assert_eq!(own, 3); } assert_eq!(own, before);", 1),
            ("let own = 3; { let own = access(&path); keep(&own); } assert_eq!(own, 3);", 0),
            ("let own = access(&path); let own = 3; let own = access(&path); assert_eq!(own, before);", 1),
            ("let own = access(&path); let own = own; assert_eq!(own, before);", 1),
            // An assignment replaces the list, unless it may not run or keeps the value.
            ("let mut own = access(&path); own = String::new(); assert_eq!(own, String::new());", 0),
            ("let (mut own, mut size) = (access(&path), 3); (own, size) = (String::new(), 4); assert_eq!(own, String::new());", 0),
            ("let mut own = access(&path); let kept = own; own = String::new(); assert_eq!(kept, before);", 1),
            ("let mut own = access(&path); if web { own = String::new(); } assert_eq!(own, before);", 1),
            ("let mut own = access(&path); own = own.trim().to_owned(); assert_eq!(own, before);", 1),
            ("let mut own = access(&path); if cfg!(windows) { own = String::new(); } assert_eq!(own, String::new());", 0),
            ("let mut own = access(&path); own = { own.trim().to_owned() }; assert_eq!(own, before);", 1),
            ("let mut own = access(&path); make_private(&path); own = access(&path); assert_eq!(own, before);", 0),
            ("let mut own = access(&path); assert_eq!(own, before); own = String::new();", 1),
            // Each name of a pattern has its own value.
            ("let (own, size) = (access(&path), 3); assert_eq!(size, 3);", 0),
            ("let (own, size) = (access(&path), 3); assert_eq!(own, before);", 1),
            ("let (size, own): (usize, String) = (3, access(&path)); assert_eq!(size, 3);", 0),
            ("let ((size, own), count) = ((3, access(&path)), 4); assert_eq!((size, count), (3, 4));", 0),
            ("let ((size, own), count) = ((3, access(&path)), 4); assert_eq!(own, before);", 1),
            ("let (size, .., own) = (3, 4, 5, access(&path)); assert_eq!(size, 3);", 0),
            ("let (size, .., own) = (3, 4, 5, access(&path)); assert_eq!(own, before);", 1),
            ("let (size, ..) = (3, access(&path)); assert_eq!(size, 3);", 0),
            ("let [own, want] = [access(&path), expected()]; assert_eq!(want, before);", 0),
            ("let own = access(&path); let (size, now) = (3, own); assert_eq!(now, before);", 1),
            ("if let (own, size) = (access(&path), 3) { assert_eq!(size, 3); }", 0),
            // A block gives the value of its last expression.
            ("let mut own = access(&path); own = { access(&path) }; assert_eq!(own, before);", 1),
            ("let own = { keep(3); access(&path) }; assert_eq!(own, before);", 1),
            ("let own = { let now = access(&path); now }; assert_eq!(own, before);", 1),
            ("let own = { keep(access(&path)); 3 }; assert_eq!(own, 3);", 0),
            ("let own = if web { String::new() } else { access(&path) }; assert_eq!(own, before);", 1),
            ("let own = if let Some(size) = of(3) { access(&path) } else { String::new() }; assert_eq!(own, before);", 1),
            ("let own = match size { 3 => { access(&path) } _ => String::new() }; assert_eq!(own, before);", 1),
            ("let (own, size) = { (access(&path), 3) }; assert_eq!(size, 3);", 0),
            ("let (own, size) = if web { (access(&path), 3) } else { (String::new(), 4) }; assert_eq!(own, before);", 1),
            ("let read = || { access(&path) }; assert_eq!(read(), before);", 1),
            ("let file = File { size: 3, own: access(&path) }; assert_eq!(file.size, 3);", 0),
            ("if let Some(size) = of(3) { access(&path) } else { String::new() }; assert_eq!(size, 3);", 0),
            ("make_private(&path); let mut own = String::new(); own = { access(&path) }; assert_eq!(own, before);", 0),
        ] {
            let hits = hits_in(body);
            assert_eq!(hits.len(), count, "{body}: {hits:?}");
        }
    }

    #[test]
    fn a_module_that_windows_does_not_build_is_left_out() {
        let src = with_test("        assert_eq!(access(&path), before);");
        assert_eq!(hits_under(&src, &["windows"]).len(), 1);
        assert_eq!(hits_under(&src, &["unix"]), []);
        // The attribute is inside the module, whose braces stay.
        let inner = src.replace("mod tests {", "mod tests {\n    #![cfg(unix)]");
        assert_ne!(inner, src);
        assert_eq!(hits_under(&inner, &[]), []);
        assert_eq!(hits_under(&inner.replace("cfg(unix)", "cfg(windows)"), &[]).len(), 1);
    }

    #[test]
    fn a_comparison_counts_when_the_test_stops_protecting_the_file() {
        let body = "        make_private(&path);\n        assert_eq!(access(&path), before);";
        let (base, now) = (with_test(body), with_test(&body.replace("make_private(&path);", "")));
        let hits = hits_under(&now, &[]);
        let [hit] = hits.as_slice() else { panic!("{hits:?}") };
        let origin = Origin { path: FILE.to_owned(), lines: (hit.line, hit.line), moved: false };
        for (before, known) in [(&base, false), (&now, true)] {
            let at_base = base_hits([FILE].into(), &|_| Some(before.clone()), &Ctx::default());
            assert_eq!(was_reported(hit, Some(&origin), &at_base), known);
        }
        assert!(counts_unchanged(hit));
    }

    #[test]
    fn the_hit_says_how_to_protect_the_file_and_takes_a_reason() {
        let body = "        assert_eq!(access(&path), before);";
        let failed = finish(&hits_in(body), 0, 1, "main").unwrap_err();
        assert!(failed.contains("inherited-access") && failed.contains("/inheritance:r"), "{failed}");
        assert_eq!(hits_in(&format!("        // test-lint: allow inherited-access the folder is protected\n{body}")), []);
    }
}
