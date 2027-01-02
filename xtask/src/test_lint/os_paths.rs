//! The test-lint rules for paths written as text, which differ between systems: Windows writes `\`
//! between names, and `std::fs::canonicalize` there returns paths that start with `\\?\`.

use std::borrow::Cow;
use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::flow::{Callable, callables, closure_around, runs, value_runs};
use super::loops::loops;
use super::shared_process::{Scope, scope_at, type_head};
use super::short_limit::arms;
use super::{
    BindingFlow, File, Hit, Rule, Target, WINDOWS_TARGET, after_let, angle_end, annotation_start, assignment_reaches, async_move_copy_end, blank,
    block_close, block_tail, calls_at, cfg_spans_of, cfg_value_in_build, cfgs_at, closure_body_end, closure_body_start, closure_call_sites,
    closure_params_end, conditional_body, contains, enclosing_open, exits_before, expression_call, find, guard_arg_count, ident_char, in_regions,
    inner_binding, is_assert_macro, is_assignment, is_ident, is_test_file, item_at, let_binding_for, let_pattern_end, macro_calls, matching,
    move_closure_copy_end, name_at, norm, norm_words, parenthesized_closure_binding_head, pattern_names, runs_with_assertion_within, skip_turbofish,
    skip_ws, split_args, statement_end, statement_start, strip_closure_keywords, tuple_elements, unescape, value_bindings_for, words,
};

/// The engine's and the app's code that reads, writes and grants access to files. The
/// `verbatim-path` and `path-format` rules check it as they check tests, and `path-text` checks
/// the `==` and `!=` in it.
const FILE_ACCESS: &[&str] = &[
    "crates/engine-base/src/file_access.rs",
    "crates/engine-base/src/paths.rs",
    "crates/engine/src/file_access.rs",
    "crates/engine/src/cmd/fileio/",
    "crates/engine/src/cmd/fileio.rs",
    "crates/engine/src/cmd/findfiles/",
    "crates/engine/src/cmd/fontfiles.rs",
    "crates/engine/src/cmd/linkfiles.rs",
    "crates/engine/src/cmd/links.rs",
    "crates/engine/src/cmd/package.rs",
    "crates/engine/src/cmd/scripts.rs",
    "crates/engine/src/script/dom/images.rs",
    "crates/engine/src/script/dom/raster_capture.rs",
    "crates/engine/src/script/dom/save_open.rs",
    "crates/script/src/files.rs",
    "crates/script/src/folder.rs",
    "crates/script/src/include.rs",
    "crates/ui-dialogs/src/io/",
    "crates/ui-egui/src/io/",
];

/// Methods that turn a path into text.
const TO_TEXT: &[&[u8]] = &[b"to_string_lossy", b"display", b"to_str"];

/// Methods that return one name of a path.
const ONE_NAME: &[&[u8]] = &[b"file_name", b"file_stem", b"extension"];

/// Methods whose result keeps what is known about the path or text they are called on.
const KEPT: &[&[u8]] = &[
    b"as_deref",
    b"as_os_str",
    b"as_path",
    b"as_ref",
    b"as_str",
    b"borrow",
    b"clone",
    b"cloned",
    b"contains",
    b"ends_with",
    b"eq",
    b"expect",
    b"into",
    b"into_owned",
    b"into_path_buf",
    b"map_err",
    b"ok",
    b"parent",
    b"starts_with",
    b"to_owned",
    b"to_path_buf",
    b"to_string",
    b"unwrap",
    b"unwrap_or",
    b"unwrap_or_default",
    b"unwrap_or_else",
    b"with_extension",
    b"with_file_name",
];

/// Methods whose result holds the items of the list they are called on.
const LISTED: &[&[u8]] = &[
    b"as_slice",
    b"collect",
    b"copied",
    b"filter",
    b"inspect",
    b"into_iter",
    b"into_keys",
    b"iter",
    b"keys",
    b"peekable",
    b"rev",
    b"skip",
    b"take",
    b"to_vec",
];

/// Methods that give one item of the list they are called on.
const ONE_ITEM: &[&[u8]] = &[b"first", b"last", b"next"];

/// Methods whose result has the same items in the same places.
const SAME_ITEMS: &[&[u8]] = &[b"as_ref", b"as_slice", b"borrow", b"clone", b"to_owned", b"to_vec"];

/// Other methods that leave a list as it is.
const LOOKS: &[&[u8]] = &[b"get", b"is_empty", b"join", b"len"];

/// Methods that give each item of a list, or the value of an `Option`, to a closure.
const PER_ITEM: &[&[u8]] = &[
    b"all",
    b"and_then",
    b"any",
    b"filter",
    b"filter_map",
    b"find",
    b"find_map",
    b"flat_map",
    b"for_each",
    b"is_none_or",
    b"is_some_and",
    b"map",
    b"position",
];

/// The function of `vectorcraft-testkit-core` that gives the text of a path with `/` between its names.
const SHARED: &[u8] = b"portable_path";

/// Calls that take the `\\?\` prefix off the path they are given.
const PLAIN: &[&[u8]] = &[b"plain", b"plain_path", b"unprefixed", b"without_verbatim"];

/// Calls whose arguments an assertion compares with the rest of its operand.
const COMPARED_CALLS: &[&[u8]] = &[b"contains", b"ends_with", b"eq", b"json!", b"starts_with", b"vec!"];

/// Functions that make a list without items.
const EMPTY_LISTS: &[&[u8]] = &[b"Vec::new", b"Vec::with_capacity", b"BTreeSet::new", b"HashSet::new"];

/// What an expression is known to be.
#[derive(Clone, Default)]
struct Value {
    /// A known path.
    path: bool,
    /// A path that a `join` or a `push` of several names separated by `/` built.
    slash: bool,
    /// A path straight from `canonicalize`.
    raw: bool,
    /// The text of a path.
    text: bool,
    /// One name of a path.
    name: bool,
    /// A path that a `join` or a `push` built with a value that can hold several names.
    mixed: bool,
    /// A text, or a list of texts, that is known to hold no separator, or a path made from one.
    plain: bool,
    /// A text that is written out with a separator, or a `format!` that can write one.
    several: bool,
    /// A value out of a reply (`reply["files"]`), which can hold several names.
    given: bool,
    /// The text of a path from [`SHARED`].
    shared: bool,
    /// A text that is from [`SHARED`] in one case, or for one item of a list, and not in another.
    partly: bool,
    /// A list that the code writes out, whose facts are those of its items.
    list: bool,
    /// Such a list without items so far.
    empty: bool,
    /// What is known about each item of a tuple or a list that the code writes out, in their order. There are none
    /// when no item is or has a text of a path or of a reply, and when the places of the items are not known.
    items: Vec<Value>,
    /// The bindings the value comes from.
    bound: Vec<(usize, usize)>,
}

impl Value {
    /// Facts that can reach a use from either alternative. A list without items adds none to those of the other.
    fn either(mut self, mut other: Self) -> Self {
        if self.empty {
            std::mem::swap(&mut self, &mut other);
        }
        if other.empty {
            self.comes_from(other.bound);
            return self;
        }
        self.partly |= other.partly || (self.shared && other.is_not_shared()) || (other.shared && self.is_not_shared());
        self.list &= other.list;
        self.plain = self.single() && other.single();
        self.mixed |= other.mixed;
        self.several |= other.several;
        self.given |= other.given;
        self.shared |= other.shared;
        self.path |= other.path;
        self.slash |= other.slash;
        self.raw |= other.raw;
        self.text |= other.text;
        self.name &= other.name;
        let paired = self.items.len() == other.items.len();
        self.items = if paired { self.items.into_iter().zip(other.items).map(|(one, other)| one.either(other)).collect() } else { vec![] };
        self.comes_from(other.bound);
        self
    }

    /// Adds `bound` to the bindings the value comes from, each of them once.
    fn comes_from(&mut self, bound: Vec<(usize, usize)>) {
        self.bound.extend(bound);
        self.bound.sort_unstable();
        self.bound.dedup();
    }

    /// What is known about an item of the list.
    fn item(self) -> Self {
        Self { list: false, empty: false, items: vec![], ..self }
    }

    /// Whether it is the text of a path or of a reply without [`SHARED`].
    fn is_not_shared(&self) -> bool {
        (self.text || self.given) && !self.shared
    }

    /// Whether a `join` with this value adds one name.
    fn single(&self) -> bool {
        self.name || self.plain
    }

    /// Whether the path can hold `/` between two names on Windows.
    fn two_separators(&self) -> bool {
        self.slash || self.mixed
    }

    /// Whether anything is known.
    fn known(&self) -> bool {
        let of_path = self.path || self.slash || self.raw || self.text || self.mixed;
        of_path || self.name || self.plain || self.several || self.given || self.shared || self.list || !self.items.is_empty()
    }
}

/// A local of the function whose braces are at `body`, visible in `from..to`.
#[derive(Clone)]
struct Local {
    name: String,
    body: (usize, usize),
    /// Where the local is declared, also for the value that a later assignment gives it. The parameters of a
    /// function have the `{` of its body.
    decl: usize,
    from: usize,
    to: usize,
    /// The places in `from..to` that the value does not reach: the other branches beside the one of a `push`.
    except: Vec<(usize, usize)>,
    value: Value,
}

impl Local {
    /// Whether the local has this value at `at`.
    fn holds_at(&self, at: usize) -> bool {
        self.from <= at && at < self.to && !in_regions(&self.except, at)
    }
}

/// What the parameter of a closure or the pattern of a `for` loop takes from a list.
struct Element {
    /// The names, and the place of each in a tuple pattern.
    names: Vec<(String, Option<usize>)>,
    /// The list.
    list: (usize, usize),
    /// Where the closure or the loop starts, and where the names are visible.
    decl: usize,
    from: usize,
    to: usize,
}

/// A call `name.push(…)` or `name.insert(…)`.
struct Addition<'a> {
    name: &'a str,
    /// From the name through the call.
    span: (usize, usize),
    /// The parentheses of its arguments.
    args: (usize, usize),
}

/// A `push` to the path or the list in the local `name`, or an `insert` into it.
struct Push<'a> {
    name: &'a str,
    /// The parentheses of its arguments.
    args: (usize, usize),
    /// From the name through the call.
    span: (usize, usize),
    /// Where the `push` runs: the call of the closure it is in, or the `push` itself.
    call: usize,
    /// The calls of the closures it is in, and the conditions around them.
    calls: Vec<(usize, usize)>,
    /// From here on the path has the names, up to `scope`.
    done: usize,
    scope: usize,
}

/// An expression: a name, a path or a call, and the methods called on it.
struct Chain {
    at: usize,
    end: usize,
    value: Value,
    /// Where a path of it turns into text, and the path that does.
    text_at: Option<(usize, Value)>,
}

/// What an assertion compares with something else.
#[derive(Clone, Copy)]
enum Side<'a> {
    /// An operand, or an item that is written out in it.
    Code((usize, usize)),
    /// An item of the list or the tuple in a local, and the value of that local.
    Item { value: &'a Value, local: &'a Value },
}

struct Source<'a> {
    file: &'a File<'a>,
    /// The masked source without failure messages and printed text.
    m: Vec<u8>,
    /// The functions' first byte and body braces.
    functions: Vec<(usize, usize, usize)>,
    cfgs: &'a [super::CfgSpan],
    test_build: bool,
    target: Target,
    excluded: Vec<(usize, usize)>,
    branches: Vec<Branch>,
    constants: OnceCell<Constants>,
    /// What is known about the initializers followed so far, by where each starts. It is `None` while one is followed.
    initializers: RefCell<HashMap<usize, Option<Value>>>,
    /// The functions and the named closures of the file.
    callables: OnceCell<Vec<Callable>>,
}

struct Constants {
    scope: Scope,
    /// What is known about each constant, by its path from the crate. One with several definitions that a
    /// condition chooses from can have any of them.
    values: HashMap<Vec<String>, Value>,
    /// The constants of each `impl` and `trait`: its head up to the `{`, the name and the value.
    associated: Vec<((usize, usize), String, Value)>,
    /// Where the initializer of each declaration starts. It ends with the declaration.
    initializers: HashMap<(usize, usize), usize>,
}

/// A branch and the conditions selecting it, including preceding else-if tests.
struct Branch {
    /// The first `if` of the branches it belongs to.
    chain: usize,
    body: usize,
    taken: bool,
    gates: Vec<(usize, usize)>,
}

/// Whether the code `m` turns a path into text or resolves one.
fn reads_path(m: &[u8]) -> bool {
    TO_TEXT.iter().any(|w| !words(m, w, 0, m.len()).is_empty()) || contains(m, b"canonicalize") || contains(m, SHARED)
}

/// The hits of the rules on paths in `file`, whose module the `module_cfgs` predicates gate.
pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    let file_access = !is_test_file(file.path) && FILE_ACCESS.iter().any(|p| file.path.starts_with(p));
    if (!file_access && file.regions.is_empty()) || !reads_path(&file.m) {
        return vec![];
    }
    let functions: Vec<_> = words(&file.m, b"fn", 0, file.m.len())
        .into_iter()
        .filter_map(|at| item_at(&file.m, at).map(|(_, _, open, close)| (at, open, close)))
        .collect();
    let cfgs = cfg_spans_of(&file.m, file.src, true);
    let in_test = |at: usize| in_regions(&file.regions, at);
    let mut hits = vec![];
    // Keep binding values separate: an assignment can exist in only one Windows build mode.
    for (target, test_build) in [WINDOWS_TARGET, Target { arch: "aarch64", ..WINDOWS_TARGET }]
        .into_iter()
        .flat_map(|target| [true, false].into_iter().filter(move |&test| test || file_access).map(move |test| (target, test)))
    {
        let (excluded, branches) = windows_branches(file, test_build, &target);
        let source = Source {
            file,
            m: without_shown_text(&file.m),
            functions: functions.clone(),
            cfgs: &cfgs,
            test_build,
            target,
            excluded,
            branches,
            constants: OnceCell::new(),
            initializers: RefCell::default(),
            callables: OnceCell::new(),
        };
        let runs_on_windows = |at: usize| {
            let off = |p: &str| cfg_value_in_build(p, &target, test_build) == Some(false);
            (test_build || !in_test(at)) && source.active(at) && !module_cfgs.iter().any(|p| off(p))
        };
        let chains = source.chains(&|at| file_access || in_test(at));
        let mut found = source.compared_text(&chains, &in_test);
        found.extend(source.verbatim_text(&chains));
        found.extend(source.verbatim_results(&in_test));
        found.extend(source.formatted(&|at| file_access || in_test(at)));
        found.extend(source.text_equality(&chains, &|at, value| if in_test(at) { value.two_separators() } else { file_access }));
        hits.extend(found.into_iter().filter(|&(at, _)| runs_on_windows(at)));
    }
    let mut merged: BTreeMap<_, Hit> = BTreeMap::new();
    for (_, hit) in hits {
        merged
            .entry((hit.line, hit.rule))
            .and_modify(|previous| {
                previous.first = previous.first.min(hit.first);
                previous.last = previous.last.max(hit.last);
                previous.gates.extend(hit.gates.iter().copied());
            })
            .or_insert(hit);
    }
    merged.into_values().collect()
}

/// What a test build for one target runs of the branches of a file.
pub(super) struct Branches {
    /// The bodies that a `cfg!` keeps from running, each from its `{` to its `}`.
    pub(super) excluded: Vec<(usize, usize)>,
    /// The `{` of the branches that a `cfg!` makes sure to run.
    pub(super) taken: Vec<usize>,
    /// The `{` of the branches of each `if` that has an `else` at its end, without the excluded ones: one of them
    /// runs.
    pub(super) complete: Vec<Vec<usize>>,
}

/// The [`Branches`] of `file` in a test build for `target`.
pub(super) fn cfg_branches(file: &File, target: &Target) -> Branches {
    let (excluded, branches) = windows_branches(file, true, target);
    let taken = branches.iter().filter(|branch| branch.taken).map(|branch| branch.body).collect();
    let is_else = |branch: &Branch| file.m[..branch.body].trim_ascii_end().ends_with(b"else");
    let whole = branches.chunk_by(|one, next| one.chain == next.chain).filter(|chain| chain.last().is_some_and(is_else));
    let runs = |body: &usize| !excluded.iter().any(|(open, _)| open == body);
    let complete = whole.map(|chain| chain.iter().map(|branch| branch.body).filter(runs).collect()).collect();
    Branches { excluded, taken, complete }
}

/// The items of the tuple or the array that is the whole of `from..to`, else none.
pub(super) fn listed_items(m: &[u8], (from, to): (usize, usize)) -> Vec<(usize, usize)> {
    let start = skip_ws(m, from).min(to);
    let end = start + m[start..to].trim_ascii_end().len();
    if m[start..end].starts_with(b"[") && matching(m, start) == Some(end - 1) {
        split_args(m, start + 1, end - 1)
    } else {
        tuple_elements(m, from, to)
    }
}

/// Excluded branch bodies and the dependencies of every branch, for one target and build mode.
/// Unknown runtime conditions keep every following branch conditional.
fn windows_branches(file: &File, test: bool, target: &Target) -> (Vec<(usize, usize)>, Vec<Branch>) {
    let m = &file.m;
    let (mut excluded, mut known) = (vec![], vec![]);
    for at in words(m, b"if", 0, m.len()) {
        if m[..at].trim_ascii_end().ends_with(b"else") {
            continue;
        }
        let mut branch = at;
        let mut reachable = Some(true);
        let mut gates = vec![];
        loop {
            let (body, holds) = if m[branch..].starts_with(b"if") {
                let Some(body) = conditional_body(m, branch + 2) else { break };
                gates.push((branch, body));
                let condition = m[branch + 2..body].trim_ascii();
                let (negated, condition) = condition.strip_prefix(b"!").map_or((false, condition), |rest| (true, rest.trim_ascii_start()));
                let holds = condition.strip_prefix(b"cfg!(").and_then(|rest| rest.strip_suffix(b")")).and_then(|_| {
                    let cfg = find(m, b"cfg!(", branch + 2)?;
                    let end = matching(m, cfg + 4)?;
                    if skip_ws(m, end + 1) != body {
                        return None;
                    }
                    cfg_value_in_build(&file.src_norm((cfg + 5, end)), target, test).map(|value| value != negated)
                });
                (body, holds)
            } else {
                (branch, Some(true))
            };
            let Some(end) = matching(m, body).filter(|_| m.get(body) == Some(&b'{')) else { break };
            if reachable == Some(false) || holds == Some(false) {
                excluded.push((body, end));
            }
            known.push(Branch { chain: at, body, taken: reachable == Some(true) && holds == Some(true), gates: gates.clone() });
            reachable = match (reachable, holds) {
                (Some(false), _) | (_, Some(true)) => Some(false),
                (reach, Some(false)) => reach,
                _ => None,
            };
            let next = skip_ws(m, end + 1);
            if !m[next..].starts_with(b"else") {
                break;
            }
            branch = skip_ws(m, next + 4);
        }
    }
    (excluded, known)
}

/// `m` without the failure messages of assertions and the arguments of macros that print or panic.
fn without_shown_text(m: &[u8]) -> Vec<u8> {
    let mut out = m.to_vec();
    for call in macro_calls(m, 0, m.len()) {
        let checked = match call.name.as_str() {
            name if is_assert_macro(name) => guard_arg_count(name),
            "panic" | "print" | "println" | "eprint" | "eprintln" | "unreachable" => 0,
            _ => continue,
        };
        if let (Some(&(from, _)), Some(&(_, to))) = (call.args.get(checked), call.args.last()) {
            blank(&mut out, from, to);
        }
    }
    out
}

/// What a hit is found at, and the hit.
type Found = (usize, Hit);

impl Source<'_> {
    fn found(&self, at: usize, rule: Rule, note: &str, bound: &[(usize, usize)]) -> Found {
        let mut hit = self.file.hit(at, rule, self.file.test_at(at), note.to_owned());
        for (from, to) in bound.iter().copied().chain(self.branch_gates(at)) {
            hit.gates.extend(self.file.lines.of(from)..=self.file.lines.of(to));
        }
        (at, hit)
    }

    /// Conditions controlling a value or hit, including branches that are only possibly reachable.
    fn branch_gates(&self, at: usize) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.branches
            .iter()
            .filter(move |branch| branch.body < at && matching(&self.m, branch.body).is_some_and(|end| at < end))
            .flat_map(|branch| branch.gates.iter().copied())
            .chain(cfgs_at(self.cfgs, at).into_iter().map(|(_, from, to)| (from, to)))
    }

    /// Whether this Windows build can include the code at `at`.
    fn active(&self, at: usize) -> bool {
        !in_regions(&self.excluded, at)
            && !self
                .cfgs
                .iter()
                .any(|cfg| cfg.span.0 <= at && at <= cfg.span.1 && cfg_value_in_build(&cfg.pred, &self.target, self.test_build) == Some(false))
    }

    /// `hit` with its span through the last line of the argument `last`.
    fn through(&self, mut hit: Hit, last: (usize, usize)) -> Hit {
        let end = last.0 + self.m[last.0..last.1].trim_ascii_end().len();
        hit.last = hit.last.max(self.file.lines.of(end.saturating_sub(1)));
        hit
    }

    /// The text between the quotes of the string literal at `at`, which may be raw, and the offset
    /// after the literal.
    fn literal(&self, at: usize) -> Option<(&str, usize)> {
        let hashes = self.m.get(at..)?.strip_prefix(b"r").map(|m| m.iter().take_while(|&&c| c == b'#').count());
        let quote = at + hashes.map_or(0, |n| n + 1);
        let close = find(&self.m, b"\"", quote + 1).filter(|_| self.m.get(quote) == Some(&b'"'))?;
        let end = close + 1 + hashes.unwrap_or(0);
        Some((std::str::from_utf8(&self.file.src[quote + 1..close]).ok()?, end))
    }

    /// [`Self::literal`] with the escapes of an ordinary string decoded.
    fn literal_text(&self, at: usize) -> Option<(Cow<'_, str>, usize)> {
        let (text, end) = self.literal(at)?;
        let text = if self.m[at] == b'r' || !text.contains('\\') { Cow::Borrowed(text) } else { Cow::Owned(unescape(text)) };
        Some((text, end))
    }

    /// The end of a literal operand, possibly grouped or wrapped in `Some`.
    fn literal_operand(&self, at: usize) -> Option<usize> {
        if let Some((_, end)) = self.literal(at) {
            return Some(end);
        }
        let m = &self.m;
        let open = if m[at..].starts_with(b"Some") { skip_ws(m, at + 4) } else { at };
        let close = matching(m, open).filter(|_| m.get(open) == Some(&b'('))?;
        let end = self.literal_operand(skip_ws(m, open + 1))?;
        (skip_ws(m, end) == close).then_some(close + 1)
    }

    /// Whether the operand at `at` starts with a literal, including groups and `Some`.
    fn literal_after(&self, at: usize) -> bool {
        self.literal_operand(at).is_some()
    }

    /// Whether the operand before `at` ends with a literal, including groups and `Some`.
    fn literal_before(&self, at: usize) -> bool {
        let left = self.m[..at].trim_ascii_end();
        if left.last() == Some(&b')') {
            let Some(open) = (0..left.len()).rev().find(|&i| left[i] == b'(' && matching(left, i) == Some(left.len() - 1)) else { return false };
            let head = left[..open].trim_ascii_end();
            let start = if let Some(before) = head.strip_suffix(b"Some").filter(|head| head.last().is_none_or(|&c| !is_ident(c) && c < 0x80)) {
                before.len()
            } else if grouping_paren(&self.m, open) {
                open
            } else {
                return false;
            };
            return self.literal_operand(start) == Some(left.len());
        }
        let hashes = left.iter().rev().take_while(|&&c| c == b'#').count();
        left.len().checked_sub(hashes + 1).is_some_and(|i| left[i] == b'"')
    }

    /// Whether the only argument in the parentheses that open at `open` is a literal of one name.
    fn single_name_argument(&self, open: usize) -> bool {
        let Some((text, end)) = self.literal_text(skip_ws(&self.m, open + 1)) else { return false };
        self.m.get(skip_ws(&self.m, end)) == Some(&b')') && !text.contains(['/', '\\'])
    }

    /// Whether the arguments that open at `open` start with a literal that names a file in a folder.
    fn slash_argument(&self, open: usize) -> bool {
        let mut at = skip_ws(&self.m, open + 1);
        if self.m.get(at) == Some(&b'&') {
            at = skip_ws(&self.m, at + 1);
        }
        if self.m[at..].starts_with(b"format!(") {
            at = skip_ws(&self.m, at + "format!(".len());
        }
        self.literal_text(at).is_some_and(|(text, _)| several_names(&text))
    }

    /// The value of the local `name` at `at`, unless a loop, match arm or closure there binds the
    /// name too.
    fn local(&self, name: &[u8], at: usize, locals: &[Local]) -> Value {
        let Some(own) = locals.iter().rposition(|l| l.name.as_bytes() == name && l.holds_at(at)) else { return Value::default() };
        let l = &locals[own];
        if !l.value.known() || self.is_shadowed(l, at) {
            return Value::default();
        }
        let mut value = value_at(locals, own, at);
        if !value.items.is_empty() {
            let changes = self.item_changes(l, at);
            if !changes.is_empty() {
                value.items.clear();
                value.comes_from(changes);
            }
        }
        value
    }

    /// Whether the name of `local` is that of another local at `at`, which got its value after this one did.
    fn is_shadowed(&self, local: &Local, at: usize) -> bool {
        let start = local.body.0;
        let body = &self.m[start..=local.body.1];
        let active = |offset| self.active(start + offset);
        let inner = let_binding_for(body, local.name.as_bytes(), at - start, &active).max(inner_binding(body, &local.name, at - start));
        inner.is_some_and(|inner| start + inner > local.from)
    }

    /// The code before `until` that can put other items in the places of the list in `local`, with what it depends on
    /// to run: a method that is not known to only read the list, as `reverse` or `get_mut`, `name[0] = text;`, or a
    /// `&mut name`.
    fn item_changes(&self, local: &Local, until: usize) -> Vec<(usize, usize)> {
        let (m, name) = (&self.m, local.name.as_bytes());
        let only_reads = |method: &[u8]| [SAME_ITEMS, LISTED, ONE_ITEM, KEPT, PER_ITEM, LOOKS].iter().any(|known| known.contains(&method));
        let is_change = |&at: &usize| {
            let next = skip_ws(m, at + name.len());
            let is_changed = match m.get(next) {
                Some(b'.') => {
                    let (start, end) = name_at(m, skip_ws(m, next + 1));
                    !only_reads(&m[start..end])
                }
                Some(b'[') => skip_ws(m, statement_start(m, local.from, at)) == at,
                _ => false,
            };
            is_changed || m[..at].trim_ascii_end().ends_with(b"&mut")
        };
        // Not a field of the name, nor a local of a function in the body. The body can be that of a closure.
        let around = self.function(local.body.0 + 1);
        let is_own = |&at: &usize| {
            let head = m[..at].trim_ascii_end();
            let is_field = head.ends_with(b".") && !head.ends_with(b"..");
            !is_field && self.function(at) == around && !self.is_shadowed(local, at)
        };
        let changes = words(m, name, local.from, until).into_iter().filter(is_change).filter(is_own);
        changes.flat_map(|at| self.runs_until(at, until, local.decl, &mut BTreeSet::new())).collect()
    }

    /// The code at `at` and the conditions around it when it can run before `until`, and for code in a closure also
    /// what runs the closure. There is none when nothing runs it before, or only in another branch than that of
    /// `until`. `decl` is where the local is declared that the code changes, and `seen` has the code looked at.
    fn runs_until(&self, at: usize, until: usize, decl: usize, seen: &mut BTreeSet<usize>) -> Vec<(usize, usize)> {
        let m = &self.m;
        if !self.active(at) || !seen.insert(at) || in_regions(&self.other_branches(at, decl), until) {
            return vec![];
        }
        let all = self.callables.get_or_init(|| callables(m));
        let mut found = vec![];
        match closure_around(m, all, at).filter(|(span, _)| !(span.0 <= until && until <= span.1)) {
            None if until <= at => return vec![],
            None => {}
            Some((span, own)) => {
                let calls = own.map_or_else(|| value_runs(self.file, all, span, 0), |own| runs(self.file, all, own));
                found.extend(calls.into_iter().flat_map(|call| self.runs_until(call, until, decl, seen)));
                if found.is_empty() {
                    return vec![];
                }
            }
        }
        found.push((at, at + m[at..return_operand_end(m, at)].trim_ascii_end().len()));
        found.extend(self.branch_gates(at));
        found
    }

    /// The string literals in the code of `from..to` that this Windows build can run: where each starts, and its text.
    fn literals(&self, from: usize, to: usize) -> Vec<(usize, Cow<'_, str>)> {
        let (mut out, mut i) = (vec![], from);
        while let Some(quote) = find(&self.m[..to], b"\"", i) {
            // Start at the raw prefix so its backslashes stay literal.
            let hashes = self.m[..quote].iter().rev().take_while(|&&c| c == b'#').count();
            let at = quote.checked_sub(hashes + 1).filter(|&at| self.m[at] == b'r').unwrap_or(quote);
            let Some((text, end)) = self.literal_text(at) else { break };
            if self.active(at) {
                out.push((at, text));
            }
            i = end;
        }
        out
    }

    /// The constants and statics that can be used by name in this build.
    fn constants(&self) -> Constants {
        let m = &self.m;
        let declarations = [b"const".as_slice(), b"static"]
            .into_iter()
            .flat_map(|keyword| words(m, keyword, 0, m.len()).into_iter().map(move |at| (at, at + keyword.len())));
        let items = declarations.filter_map(|(start, after)| {
            let (from, to) = name_at(m, after);
            let colon = skip_ws(m, to);
            // The `const N: usize` of a generic parameter has no value of its own.
            let is_parameter = matches!(m[..start].trim_ascii_end().last(), Some(b'<' | b','));
            if is_parameter || !is_constant(&m[from..to]) || m.get(colon) != Some(&b':') || !self.active(start) {
                return None;
            }
            let eq = let_pattern_end(m, colon + 1);
            if !is_assignment(m, eq) {
                return None;
            }
            let end = statement_end(m, eq + 1);
            let name = String::from_utf8_lossy(&m[from..to]).into_owned();
            let several = self.literals(eq + 1, end).iter().any(|(_, text)| text.contains(['/', '\\']));
            let bound = std::iter::once((start, end)).chain(self.branch_gates(start)).collect();
            Some(((start, end), eq + 1, name, Value { plain: !several, several, bound, ..Value::default() }))
        });
        let (mut values, mut associated, mut initializers) = (HashMap::<Vec<String>, Value>::new(), vec![], HashMap::new());
        for ((start, end), initializer, name, value) in items {
            initializers.insert((start, end), initializer);
            if let Some(head) = type_head(m, start) {
                associated.push((head, name, value));
                continue;
            }
            let mut path = scope_at(&self.file.m, start);
            path.push(name);
            let value = match values.remove(&path) {
                Some(other) => other.either(value),
                None => value,
            };
            values.insert(path, value);
        }
        let scope = Scope::of_items(self.file, values.keys().cloned().collect(), |at| self.active(at));
        let values = values.into_iter().map(|(path, value)| (scope.crate_path(&path), value)).collect();
        Constants { scope, values, associated, initializers }
    }

    /// The `value` of a constant with what other constants bring that its declarations name, as `STEM` in
    /// `const ALIAS: &str = STEM;`.
    fn with_named_constants(&self, mut value: Value, initializers: &HashMap<(usize, usize), usize>) -> Value {
        let own: Vec<_> = value.bound.iter().filter_map(|declared| Some((*initializers.get(declared)?, declared.1))).collect();
        for (from, to) in own {
            let named = self.initializer(from, to);
            value.several |= named.several;
            value.plain &= !named.several;
            value.comes_from(named.bound);
        }
        value
    }

    /// What is known about the initializer in `from..to`. One that leads back to itself adds nothing.
    fn initializer(&self, from: usize, to: usize) -> Value {
        let known = self.initializers.borrow().get(&from).cloned();
        if let Some(known) = known {
            return known.unwrap_or_default();
        }
        self.initializers.borrow_mut().insert(from, None);
        let value = self.value(from, to, &[]);
        self.initializers.borrow_mut().insert(from, Some(value.clone()));
        value
    }

    /// The constant that `path`, as `Case::NAME` or `Self::NAME`, names at `at` in an `impl` or a `trait` of this file.
    fn associated(&self, path: &str, at: usize, constants: &[((usize, usize), String, Value)]) -> Option<Value> {
        let (owner, name) = path.rsplit_once("::")?;
        let owner = owner.rsplit("::").next()?;
        let of_owner = |&(from, open): &(usize, usize)| match owner {
            "Self" => matching(&self.m, open).is_some_and(|close| open < at && at < close),
            _ => !words(&self.m, owner.as_bytes(), from, open).is_empty(),
        };
        constants.iter().filter(|(head, own, _)| own == name && of_owner(head)).map(|(_, _, value)| value.clone()).reduce(Value::either)
    }

    /// The initializer of the constant that `path` names at `at`.
    fn constant(&self, path: &[u8], at: usize) -> Value {
        let path = String::from_utf8_lossy(path);
        let Constants { scope, values, associated, initializers } = self.constants.get_or_init(|| self.constants());
        let Some(value) = scope.leads_to(self.file, &path, at).and_then(|name| values.get(&name)).cloned() else {
            let value = self.associated(&path, at, associated).unwrap_or(Value { plain: true, ..Value::default() });
            return self.with_named_constants(value, initializers);
        };
        let mut value = self.with_named_constants(value, initializers);
        for span in scope.led_by(self.file, &path, at) {
            value.bound.push(span);
            value.bound.extend(self.branch_gates(span.0));
        }
        value
    }

    /// The items of the list, the tuple or the arguments in the brackets at `open` and `close`. A text of a path
    /// among them stands for all of them, and so does a path in a list.
    fn parts(&self, open: usize, close: usize, locals: &[Local]) -> Value {
        let items = split_args(&self.m[..close], open + 1, close);
        // A comma makes `(value,)` a tuple, and changes nothing after the argument of a call.
        let head = self.m[..open].trim_ascii_end();
        let is_tuple = self.m[open + 1..close].trim_ascii_end().ends_with(b",") && (grouping_paren(&self.m, open) || head.ends_with(b"=>"));
        if let ([(from, to)], b'(', false) = (items.as_slice(), self.m[open], is_tuple) {
            return self.value(*from, *to, locals);
        }
        let values: Vec<_> = items.into_iter().map(|(from, to)| self.value(from, to, locals)).collect();
        let plain = !values.is_empty() && values.iter().all(Value::single);
        let list = self.m[open] == b'[';
        let empty = list && values.is_empty();
        // The items of a tuple or of the arguments are different things: each has to be from one source itself. In
        // `json!`, a list can be a row with a path and other values of a reply.
        let has = |is: &dyn Fn(&Value) -> bool| values.iter().any(is);
        let mixed = list && has(&|value| value.shared) && has(&Value::is_not_shared);
        let partly = has(&|value| value.partly) || mixed && (has(&|value| value.text && !value.shared) || !self.in_json(open));
        // An item can be a tuple that has such a text among its own items.
        let items = if has(&|value| value.shared || value.is_not_shared() || !value.items.is_empty()) { values.clone() } else { vec![] };
        let (texts, others): (Vec<_>, Vec<_>) = values.into_iter().partition(|value| value.text || value.shared);
        let all = texts.into_iter().reduce(Value::either).or_else(|| others.into_iter().filter(|_| list).reduce(Value::either));
        let all = all.unwrap_or_default();
        Value { plain, name: false, raw: false, list, empty, partly, items, ..all }
    }

    /// Whether the bracket at `open` is in a `json!`, or is its own.
    fn in_json(&self, open: usize) -> bool {
        let m = &self.m;
        std::iter::successors(Some(open), |&at| enclosing_open(m, at))
            .take_while(|&at| m[at] != b'{' || matches!(m[..at].trim_ascii_end().last(), Some(b'(' | b'[' | b',' | b':')))
            .any(|at| m[..at].ends_with(b"json!"))
    }

    /// The text that the `format!` with its arguments in `open..=close` writes. It is one name when its template
    /// holds no separator, and no value out of a reply, path or text with a separator is written into it.
    fn formatted_text(&self, open: usize, close: usize, locals: &[Local]) -> Value {
        let m = &self.m[..close];
        let args = split_args(m, open + 1, close);
        let Some((template, _)) = args.first().and_then(|&(from, _)| self.literal_text(skip_ws(m, from))) else {
            return Value { several: true, ..Value::default() };
        };
        let args: Vec<_> = args[1..].iter().map(|&(from, to)| format_argument(m, from, to)).collect();
        // `{{` writes a brace.
        let shown = template.replace("{{", "");
        let names = shown.split('{').skip(1).filter_map(|rest| rest.split([':', '}']).next()).map(|name| name.trim().as_bytes());
        // A name that is no argument is that of a local or a constant.
        let captured = names.filter(|name| !name.is_empty() && !args.iter().any(|(own, _, _)| own == name));
        let captured = captured.map(|name| if is_constant(name) { self.constant(name, open) } else { self.local(name, open, locals) });
        let mut text = Value { several: template.contains(['/', '\\']), ..Value::default() };
        for value in captured.chain(args.iter().map(|&(_, from, to)| self.value(from, to, locals))) {
            text.several |= value.several || value.given || value.text || value.shared || value.path;
            text.comes_from(value.bound);
        }
        Value { plain: !text.several, ..text }
    }

    /// What the call of the function `path`, whose last name is `name`, returns for the arguments in `open..=close`.
    fn called(&self, path: &[u8], name: &[u8], (open, close): (usize, usize), locals: &[Local]) -> Value {
        let argument = || split_args(&self.m[..close], open + 1, close).first().map(|&(f, t)| self.value(f, t, locals)).unwrap_or_default();
        let is = |ctor: &[u8]| path.strip_suffix(ctor).is_some_and(|prefix| prefix.is_empty() || prefix.ends_with(b"::"));
        if name == b"canonicalize" {
            Value { raw: true, ..Value::default() }
        } else if name == SHARED {
            Value { shared: true, ..Value::default() }
        } else if is(b"Path::new") || is(b"PathBuf::from") {
            let argument = argument();
            Value { path: true, plain: argument.single(), text: false, name: false, given: false, ..argument }
        } else if is(b"OsStr::new") || is(b"OsString::from") || name[0].is_ascii_uppercase() {
            argument()
        } else if EMPTY_LISTS.iter().any(|&list| is(list)) {
            Value { list: true, empty: true, ..Value::default() }
        } else {
            Value::default()
        }
    }

    /// The literal, the name, the bracket or the call at `i`, without the methods called on it, and where it ends.
    fn first(&self, mut i: usize, to: usize, locals: &[Local]) -> Option<(Value, usize)> {
        let m = &self.m[..to];
        if let Some((text, end)) = self.literal_text(i).filter(|(_, end)| *end <= to) {
            let several = text.contains(['/', '\\']);
            return Some((Value { name: !several, several, ..Value::default() }, end));
        }
        if matches!(m.get(i), Some(b'(' | b'[')) {
            let close = matching(m, i)?;
            return Some((self.parts(i, close, locals), close + 1));
        }
        let start = i;
        let mut last = i;
        let mut path = false;
        loop {
            last = if i > start { i } else { last };
            i += m[i..].iter().take_while(|&&c| is_ident(c) || c >= 0x80).count();
            if i == last || !m[i..].starts_with(b"::") {
                break;
            }
            path = true;
            i += 2;
        }
        let name = &m[last..i];
        let &initial = name.first()?;
        Some(match m.get(i) {
            Some(b'(') => {
                let close = matching(m, i)?;
                (self.called(&m[start..i], name, (i, close), locals), close + 1)
            }
            Some(b'!') if matches!(m.get(i + 1), Some(b'(' | b'[' | b'{')) => {
                let Some(close) = matching(m, i + 1) else { return Some((Value::default(), m.len())) };
                let value = match name {
                    b"vec" | b"json" => self.parts(i + 1, close, locals),
                    b"format" => self.formatted_text(i + 1, close, locals),
                    _ => Value::default(),
                };
                (value, close + 1)
            }
            _ if initial.is_ascii_digit() => (Value { plain: true, ..Value::default() }, i),
            _ if is_constant(name) => (self.constant(&m[start..i], start), i),
            _ if !path => (self.local(name, start, locals), i),
            _ => (Value::default(), i),
        })
    }

    /// The path `value` after `join` with the argument in the parentheses at `open`. A list of texts that
    /// `join` puts together stays a text.
    fn joined(&self, mut value: Value, open: usize, locals: &[Local]) -> Value {
        value.slash |= self.slash_argument(open);
        let start = skip_ws(&self.m, open + 1);
        if let Some(close) = matching(&self.m, open).filter(|&close| start < close && !value.text && !self.literal_after(start)) {
            let argument = self.value(open + 1, close, locals);
            if !argument.single() && !self.slash_argument(open) {
                value.mixed = true;
                value.slash |= argument.slash;
                value.comes_from(argument.bound);
            }
        }
        Value { name: false, plain: false, several: false, given: false, ..value.item() }
    }

    /// What the method with the argument at `open` returns for `value` when that argument is no closure
    /// that can be followed, as the name of a function.
    fn mapped_by_name(&self, open: usize, value: &Value) -> Value {
        let argument = matching(&self.m, open).map_or(&b""[..], |close| self.m[open + 1..close].trim_ascii());
        if argument.contains(&b'|') {
            return Value::default();
        }
        let shared = argument.strip_suffix(SHARED).is_some_and(|head| head.is_empty() || head.ends_with(b"::"));
        Value { shared, given: value.given && !shared, plain: value.single() && !shared, ..Value::default() }
    }

    /// The item of `value` at the index in the brackets at `open`.
    fn indexed(&self, value: Value, open: usize) -> Value {
        match self.m.get(skip_ws(&self.m, open + 1)) {
            _ if value.given => value.item(),
            Some(b'"') => Value { given: true, ..Value::default() },
            Some(c) if c.is_ascii_digit() => value.item(),
            _ => Value::default(),
        }
    }

    /// The expression at `at`, read up to `to`.
    fn chain(&self, at: usize, to: usize, locals: &[Local]) -> Chain {
        let m = &self.m[..to];
        let mut i = skip_ws(m, at);
        while matches!(m.get(i), Some(b'&' | b'*')) || m[i..].starts_with(b"mut ") {
            i = skip_ws(m, i + if m[i] == b'm' { 4 } else { 1 });
        }
        let Some((mut value, end)) = self.first(i, to, locals) else { return Chain { at, end: i, value: Value::default(), text_at: None } };
        i = end;
        let mut text_at = None;
        loop {
            let next = skip_ws(m, i);
            match m.get(next) {
                Some(b'?') => i = next + 1,
                Some(b'[') if next == i => {
                    value = self.indexed(value, i);
                    i = matching(m, i).map_or(m.len(), |close| close + 1);
                }
                Some(b'.') if m.get(next + 1) != Some(&b'.') => {
                    let name_at = skip_ws(m, next + 1);
                    let end = name_at + m[name_at..].iter().take_while(|&&c| is_ident(c) || c >= 0x80).count();
                    if end == name_at {
                        break;
                    }
                    let name = &m[name_at..end];
                    let open = skip_turbofish(m, skip_ws(m, end));
                    if m.get(open) != Some(&b'(') {
                        // A field.
                        value = Value::default();
                        i = end;
                        continue;
                    }
                    if !SAME_ITEMS.contains(&name) {
                        value.items.clear();
                    }
                    match name {
                        b"canonicalize" => value = Value { raw: true, ..Value::default() },
                        b"join" => value = self.joined(value, open, locals),
                        _ if TO_TEXT.contains(&name) => {
                            if !value.name && (name != b"to_str" || value.path || value.two_separators() || value.raw) {
                                text_at = Some((name_at, value.clone()));
                                value = Value { path: false, text: true, plain: false, given: false, ..value };
                            }
                        }
                        // What a closure returns for the path in an `Option` or a `Result`, or for each item of a list.
                        b"map" | b"and_then" | b"filter_map" | b"flat_map" => {
                            let inner = matching(m, open).and_then(|close| self.closure(open, close, value.clone(), locals));
                            value = inner.as_ref().map_or_else(|| self.mapped_by_name(open, &value), |c| c.value.clone());
                            text_at = text_at.or(inner.and_then(|c| c.text_at));
                        }
                        // A text or a list of a reply. `String::as_str` returns no `Option`.
                        b"as_array" => value = Value { given: true, ..Value::default() },
                        b"as_str" if self.unwrapped(open) => value.given = true,
                        // Bytes to hash name the file; they are not shown or used as a path.
                        b"as_bytes" => (text_at, value) = (None, Value::default()),
                        _ if ONE_NAME.contains(&name) => value = Value { name: true, ..Value::default() },
                        // A yes or no about one name, which is the same on every system.
                        b"contains" | b"ends_with" | b"eq" | b"starts_with" if value.text && self.single_name_argument(open) => {
                            value = Value::default();
                        }
                        b"unwrap_or" | b"unwrap_or_else" | b"chain" => {
                            if let Some(close) = matching(m, open) {
                                let fallback = if name == b"unwrap_or_else" {
                                    self.closure(open, close, Value::default(), locals).map(|c| c.value).unwrap_or_default()
                                } else {
                                    self.value(open + 1, close, locals)
                                };
                                value = value.either(fallback);
                            }
                        }
                        _ if ONE_ITEM.contains(&name) => value = value.item(),
                        _ if KEPT.contains(&name) || LISTED.contains(&name) => {}
                        _ => value = Value::default(),
                    }
                    i = matching(m, open).map_or(m.len(), |close| close + 1);
                }
                _ => break,
            }
        }
        Chain { at, end: i, value, text_at }
    }

    /// Whether the value of the call with the parentheses at `open` is unwrapped at once.
    fn unwrapped(&self, open: usize) -> bool {
        let Some(after) = matching(&self.m, open).map(|close| &self.m[skip_ws(&self.m, close + 1)..]) else { return false };
        after.starts_with(b"?") || after.strip_prefix(b".").is_some_and(|after| after.starts_with(b"unwrap") || after.starts_with(b"expect("))
    }

    /// The expression that the closure `[move] |name| …` in `open..=close` returns for an
    /// argument that is `value`. The name can have a `&` before it and a type after it.
    fn closure(&self, open: usize, close: usize, value: Value, outer: &[Local]) -> Option<Chain> {
        let m = &self.m;
        let mut bar = skip_ws(m, open + 1);
        let (start, end) = name_at(&m[..close], bar);
        if &m[start..end] == b"move" {
            bar = skip_ws(m, end);
        }
        let end = bar + 1 + m[bar..close].strip_prefix(b"|")?.iter().position(|&c| c == b'|')?;
        let name = plain_name(&m[bar + 1..end])?;
        let mut locals = outer.to_vec();
        if !name.is_empty() {
            locals.push(Local {
                name: String::from_utf8_lossy(name).into_owned(),
                body: (open, close),
                decl: end,
                from: end,
                to: close,
                except: vec![],
                value: value.item(),
            });
        }
        let body = skip_ws(m, end + 1);
        let locals = if m.get(body) == Some(&b'{') { self.binding_values(body, matching(m, body)?, locals, vec![]) } else { locals };
        let (from, to) = block_tail(m, end + 1, close);
        let chain = self.chain(from, to, &locals);
        (skip_ws(&m[..to], chain.end) >= to).then_some(chain)
    }

    /// The value of the whole expression in `from..to`.
    fn value(&self, from: usize, to: usize, locals: &[Local]) -> Value {
        self.whole(from, to, locals).unwrap_or_default()
    }

    /// [`Self::value`], or `None` when more than one expression is in `from..to`. A range has numbers.
    fn whole(&self, from: usize, to: usize, locals: &[Local]) -> Option<Value> {
        if let Some(value) = self.either_branch(from, to, locals) {
            return Some(value);
        }
        let chain = self.chain(from, to, locals);
        let end = skip_ws(&self.m[..to], chain.end);
        if end >= to {
            return Some(chain.value);
        }
        self.m[end..to].starts_with(b"..").then(|| Value { plain: true, ..Value::default() })
    }

    /// What is known about any value of the `if … { } else { }` that is the whole of `from..to`. A branch that
    /// does not run on Windows gives no value.
    fn either_branch(&self, from: usize, to: usize, locals: &[Local]) -> Option<Value> {
        let m = &self.m[..to];
        let mut at = skip_ws(m, from);
        if !m.get(at..)?.starts_with(b"if ") {
            return None;
        }
        let mut branches = vec![];
        loop {
            let conditional = m.get(at..)?.starts_with(b"if ");
            let body = if conditional { conditional_body(m, at + 2)? } else { at };
            let close = matching(m, body).filter(|_| m[body] == b'{')?;
            branches.push((body, close));
            let next = skip_ws(m, close + 1);
            if !conditional {
                if next < to {
                    return None;
                }
                break;
            }
            at = skip_ws(m, next + m.get(next..)?.starts_with(b"else").then_some(4)?);
        }
        let runs = branches.into_iter().filter(|branch| !self.excluded.contains(branch));
        let values = runs.map(|(open, close)| {
            let (from, to) = block_tail(m, open, close + 1);
            self.value(from, to, locals)
        });
        Some(values.reduce(Value::either).unwrap_or_default())
    }

    /// The names that the closures and `for` loops in `open..close` take from a list, in the order of the lists.
    fn elements(&self, open: usize, close: usize) -> Vec<Element> {
        let m = &self.m;
        let loops = words(m, b"for", open + 1, close).into_iter().filter_map(|at| {
            let body = conditional_body(&m[..close], at + 3)?;
            let within = *words(m, b"in", at + 3, body).first()?;
            Some(Element { names: element_names(&m[at + 3..within]), list: (within + 2, body), decl: at, from: body, to: matching(m, body)? })
        });
        let closures = closure_spans(&m[..close], open + 1).into_iter().filter_map(|(pipe, body, end)| {
            let head = m[..pipe].trim_ascii_end();
            let before = head.strip_suffix(b"move").unwrap_or(head).trim_ascii_end().strip_suffix(b"(")?.trim_ascii_end();
            let start = before.iter().rposition(|&c| !is_ident(c)).map_or(0, |i| i + 1);
            let list = before[..start].trim_ascii_end().strip_suffix(b".").filter(|_| PER_ITEM.contains(&&before[start..]))?.len();
            let params = closure_params_end(m, pipe, close)?;
            Some(Element {
                names: element_names(&m[pipe + 1..params]),
                list: (operand_boundary(m, list, true), list),
                decl: pipe,
                from: body,
                to: end,
            })
        });
        let mut out: Vec<_> = loops.chain(closures).filter(|element| !element.names.is_empty()).collect();
        out.sort_by_key(|element| (element.list.1, element.decl));
        out
    }

    /// Adds to `locals` what is known about the names of `element` in the function with the braces `body`.
    fn add_element(&self, element: &Element, body: (usize, usize), locals: &mut Vec<Local>) {
        let (from, to) = element.list;
        // The list of a closure can follow `let name =` or `return`.
        let mut starts = (from..to).filter(|&i| {
            let first = is_ident(self.m[i]) || self.m[i] >= 0x80;
            matches!(self.m[i], b'[' | b'(' | b'"') || first && !i.checked_sub(1).is_some_and(|j| is_ident(self.m[j]) || self.m[j] >= 0x80)
        });
        let Some((start, list)) = starts.find_map(|start| Some((start, self.whole(start, to, locals)?))) else { return };
        for (name, place) in &element.names {
            let mut value = match place {
                Some(place) if !list.plain && !list.given => self.column(start, to, *place, locals),
                _ => list.clone().item(),
            };
            if value.known() {
                value.bound.push((element.decl, element.from));
                locals.push(Local { name: name.clone(), body, decl: element.decl, from: element.from, to: element.to, except: vec![], value });
            }
        }
    }

    /// What is known about the values at `place` of the tuples in the list literal that starts at `start`.
    fn column(&self, start: usize, to: usize, place: usize, locals: &[Local]) -> Value {
        let m = &self.m[..to];
        let open = if m[start..].starts_with(b"vec!") { skip_ws(m, start + 4) } else { start };
        let Some(close) = matching(m, open).filter(|_| m[open] == b'[') else { return Value::default() };
        if contains(&m[close..], b"enumerate") || contains(&m[close..], b"zip") || contains(&m[close..], b"map") {
            return Value::default();
        }
        let cells = split_args(m, open + 1, close).into_iter().map(|(from, to)| tuple_elements(m, from, to).get(place).copied());
        let values = cells.map(|cell| cell.map(|(from, to)| self.value(from, to, locals)).unwrap_or_default());
        values.reduce(Value::either).unwrap_or_default()
    }

    /// The path parameters of the function at `at` whose body is `open..=close`.
    fn path_parameters(&self, at: usize, open: usize, close: usize) -> Vec<Local> {
        let signature = &self.m[..open];
        let name = skip_ws(signature, at + "fn".len());
        let end = name + signature[name..].iter().take_while(|&&c| is_ident(c) || c >= 0x80).count();
        let mut params = skip_ws(signature, end);
        if signature.get(params) == Some(&b'<') {
            params = skip_ws(signature, angle_end(signature, params));
        }
        let Some(end) = matching(signature, params).filter(|_| signature[params] == b'(') else { return vec![] };
        split_args(signature, params + 1, end)
            .into_iter()
            .filter_map(|(from, to)| {
                let start = skip_ws(signature, from);
                let colon = find(&signature[..to], b":", start)?;
                let name = norm_words(&signature[start..colon]);
                let name = name.strip_prefix("mut ").unwrap_or(&name);
                if name.is_empty() || !name.bytes().all(|c| is_ident(c) || c >= 0x80) || !path_parameter_type(&signature[colon + 1..to]) {
                    return None;
                }
                let last = start + signature[start..to].trim_ascii_end().len() - 1;
                let value = Value { path: true, bound: vec![(start, last)], ..Value::default() };
                Some(Local { name: name.to_owned(), body: (open, close), decl: open, from: open, to: close, except: vec![], value })
            })
            .collect()
    }

    /// The parameters and locals of the function, in the order their values complete. In a test, also the names
    /// that take the items of a list.
    fn locals(&self, at: usize, open: usize, close: usize) -> Vec<Local> {
        let elements = if in_regions(&self.file.regions, at) { self.elements(open, close) } else { vec![] };
        self.binding_values(open, close, self.path_parameters(at, open, close), elements)
    }

    /// When a captured write takes effect outside its deferred body. Each crossed closure
    /// needs a definite call, and the write must reach the end of that closure's body.
    fn assignment_completion(
        &self,
        at: usize,
        open: usize,
        to: usize,
        known: &[usize],
        deferred: (&[(usize, usize, usize)], &[u8]),
    ) -> Option<(usize, usize)> {
        let m = &self.m;
        let (closures, execution) = deferred;
        if let Some(&(pipe, body, end)) =
            closures.iter().filter(|&&(_, body, end)| body <= at && at < end && end < to).min_by_key(|&&(_, body, _)| body)
        {
            self.assignment_completion(at, body, end, known, deferred)?;
            if m[body] == b'{' && exits_before(execution, body, at, false, false) {
                return None;
            }
            let text = String::from_utf8_lossy(&m[..pipe]);
            let (head, asynchronous) = strip_closure_keywords(&text);
            let literal = skip_ws(m, head.len());
            let head = parenthesized_closure_binding_head(m, 0, body, head).unwrap_or(head);
            let binding = head.strip_suffix('=').and_then(after_let).and_then(|binding| pattern_names(binding).last());
            let calls = if let Some(name) = binding {
                let bound = words(m, b"let", open, pipe).last().copied()?;
                closure_call_sites(execution, &name, bound, end, to, asynchronous)
                    .into_iter()
                    .filter_map(|site| site.gates.into_iter().find(|&gate| m[gate] == b'('))
                    .collect::<Vec<_>>()
            } else if !asynchronous {
                expression_call(m, literal, end + 1).map(|(_, call, _)| vec![call]).unwrap_or_default()
            } else {
                vec![]
            };
            // Execution is relative to entry into the scope containing the read. This
            // lets an invoked write affect reads within a conditional body without escaping it.
            let scope = enclosing_open(m, to).map_or(open, |scope| if m[scope] == b'{' { scope } else { open });
            return calls
                .into_iter()
                .filter(|&call| assignment_reaches(m, call, to, known) && runs_with_assertion_within(execution, scope, to, call, &[], false))
                .filter_map(|call| matching(m, call).filter(|&close| close < to).map(|close| (call, close + 1)))
                .min_by_key(|&(_, completion)| completion);
        }
        assignment_reaches(m, at, to, known).then_some((at, at))
    }

    /// What the write at `at` in a closure depends on to run: the call `completion` and the conditions around it,
    /// and the same for the calls of the closures between the two.
    fn calls_to(&self, at: usize, completion: (usize, usize), known: &[usize], deferred: (&[(usize, usize, usize)], &[u8])) -> Vec<(usize, usize)> {
        let between = deferred.0.iter().filter(|&&(_, body, until)| body <= at && at < until && until < completion.0);
        let inner =
            between.filter_map(|&(_, body, until)| self.assignment_completion(at, body, until, known, deferred)).filter(|&(call, _)| at < call);
        let mut bound = vec![];
        for (call, end) in std::iter::once(completion).chain(inner) {
            bound.push((call, end - 1));
            bound.extend(self.branch_gates(call));
        }
        bound
    }

    /// Extend parameter values with active declarations and assignments in the body.
    /// `elements` are the names that closures and loops in the body take from a list.
    fn binding_values(&self, open: usize, close: usize, mut out: Vec<Local>, elements: Vec<Element>) -> Vec<Local> {
        let m = &self.m;
        let body = &m[open..=close];
        let active = |at| self.active(at);
        let cfg_blocks: Vec<_> = self
            .cfgs
            .iter()
            .filter_map(|cfg| {
                let mut body = skip_ws(m, cfg.end + 1);
                while m[body..].starts_with(b"#[") {
                    body = skip_ws(m, matching(m, body + 1)? + 1);
                }
                (m.get(body) == Some(&b'{') && matching(m, body) == Some(cfg.span.1)).then_some(body)
            })
            .collect();
        let known: Vec<_> = self.branches.iter().filter(|branch| branch.taken).map(|branch| branch.body).chain(cfg_blocks.iter().copied()).collect();
        let flow = BindingFlow { active: &active, known: &known };
        let closures = closure_spans(&m[..close], open + 1);
        // Optional or disabled calls cannot establish a definite captured write.
        let mut execution = m.clone();
        for &(from, to) in &self.excluded {
            blank(&mut execution, from, to + 1);
        }
        for cfg in self.cfgs.iter().filter(|cfg| cfg_value_in_build(&cfg.pred, &self.target, self.test_build) != Some(true)) {
            blank(&mut execution, cfg.span.0, cfg.span.1 + 1);
        }
        // Collect inside deferred scopes too: their writes can become visible both locally
        // and at a later invocation, even when the function-wide execution scan omits them.
        // Build-specific branches already proven to run must not look optional to the
        // generic execution checker. Preserve their operands and brace positions.
        for branch in self.branches.iter().filter(|branch| branch.taken) {
            for &(from, _) in &branch.gates {
                if m[from..].starts_with(b"if") {
                    blank(&mut execution, from, from + 2);
                }
                let before = m[..from].trim_ascii_end();
                if before.ends_with(b"else") {
                    blank(&mut execution, before.len() - 4, before.len());
                }
            }
            let before = m[..branch.body].trim_ascii_end();
            if before.ends_with(b"else") {
                blank(&mut execution, before.len() - 4, before.len());
            }
        }
        let mut candidates = value_bindings_for(m, open, close, close, &flow);
        let mut scopes = vec![close];
        for branch in (open + 1..close).filter(|&at| m[at] == b'{') {
            let Some(branch_close) = matching(m, branch) else { continue };
            scopes.push(branch_close);
            candidates.extend(value_bindings_for(m, open, branch_close, branch_close, &flow).into_iter().filter(|((at, ..), decl, _)| at != decl));
        }
        candidates.sort_by_key(|((at, ..), _, _)| *at);
        candidates.dedup_by_key(|((at, ..), _, _)| *at);
        scopes.sort_unstable_by(|a, b| b.cmp(a));
        let mut bindings = vec![];
        for binding in candidates {
            let ((at, ref names, _, end), decl, _) = binding;
            if at == decl {
                bindings.push((binding, close, (end, end)));
                continue;
            }
            for &scope in &scopes {
                if scope <= at
                    || names.iter().any(|(name, _)| {
                        move_closure_copy_end(m, decl, close, at, name).is_some_and(|until| until < scope)
                            || async_move_copy_end(m, decl, at, name).is_some_and(|until| until < scope)
                    })
                {
                    continue;
                }
                let Some((call, completion)) = self.assignment_completion(at, open, scope, &known, (&closures, &execution)) else { continue };
                let completion = completion.max(end);
                if !bindings.iter().any(|(((other, ..), _, _), _, other_completion)| *other == at && other_completion.1 == completion) {
                    bindings.push((binding.clone(), scope, (call, completion)));
                }
            }
        }
        // Excluded writes still carry dependencies: changing their gates can expose an older
        // value. Record those gates with the prior active value, never the excluded RHS.
        let all_branches: Vec<_> = self.branches.iter().map(|branch| branch.body).chain(cfg_blocks).collect();
        let all_flow = BindingFlow { active: &|_| true, known: &all_branches };
        let dependencies = value_bindings_for(m, open, close, close, &all_flow)
            .into_iter()
            .filter(|((at, ..), decl, _)| at != decl && !active(*at))
            .filter(|((at, ..), _, _)| !bindings.iter().any(|(((other, ..), _, _), _, _)| at == other))
            .map(|binding| {
                let completion = (binding.0.3, binding.0.3);
                (binding, close, completion)
            });
        let dependencies: Vec<_> = dependencies.collect();
        bindings.extend(dependencies);
        bindings.sort_by_key(|(_, _, completion)| completion.1);
        let mut pushes: Vec<Push> = vec![];
        for Addition { name, span: (at, end), args } in self.pushes(open, close).into_iter().filter(|addition| active(addition.span.0)) {
            for &scope in scopes.iter().filter(|&&scope| scope > at) {
                // A `push` under a condition can have run when the block is over. One in a closure counts when
                // the closure is sure to run, as an assignment there does.
                let deferred = closures.iter().any(|&(_, body, until)| body <= at && at < until && until < scope);
                let completion =
                    if deferred { self.assignment_completion(at, open, scope, &known, (&closures, &execution)) } else { Some((at, end)) };
                let Some((call, done)) = completion else { continue };
                if !pushes.iter().any(|other| other.span.0 == at && other.done == done) {
                    let calls = if deferred { self.calls_to(at, (call, done), &known, (&closures, &execution)) } else { vec![] };
                    pushes.push(Push { name, args, span: (at, end), call, calls, done, scope });
                }
            }
        }
        pushes.sort_by_key(|push| (push.done, push.span.0));
        let mut pushes = pushes.into_iter().peekable();
        let mut elements = elements.into_iter().peekable();
        // The names and the writes before `until`, in the order in which they get their values.
        let mut before = |until: (usize, usize), out: &mut Vec<Local>| {
            loop {
                let next = pushes.peek().map(|push| (push.done, push.span.0)).filter(|&next| next < until);
                let limit = next.unwrap_or(until);
                if let Some(element) = elements.next_if(|element| (element.list.1, element.decl) < limit) {
                    self.add_element(&element, (open, close), out);
                } else if let Some(push) = pushes.next_if(|_| next.is_some()) {
                    self.push_names(&push, out);
                } else {
                    break;
                }
            }
        };
        for (((at, names, from, end), decl, _), scope, completion) in bindings {
            before((completion.1, at), &mut out);
            let scope_end = (open + block_close(body, decl - open)).min(scope);
            let tuple = if names.iter().any(|(_, pos)| pos.is_some()) { tuple_elements(m, from, end) } else { vec![] };
            for (name, pos) in names {
                let (from, to) = pos.and_then(|pos| pos.element(tuple.len())).and_then(|i| tuple.get(i).copied()).unwrap_or((from, end));
                let previous = out.iter().rev().find(|l| l.name == name && l.holds_at(at));
                let mut value = if active(at) { self.value(from, to, &out) } else { previous.map(|l| l.value.clone()).unwrap_or_default() };
                // An enclosing gated block cannot leave an older declaration visible inside
                // its shadow's scope. Only a gate on the declaration itself can omit that shadow.
                // Without a prior binding, omission supplies no alternative value.
                if let Some(previous) = previous
                    && self.cfgs.iter().any(|cfg| {
                        open < cfg.at
                            && cfg.span.0 <= at
                            && at <= cfg.span.1
                            && (decl < cfg.at || (at == decl && cfg.span.1 == end))
                            && cfg_value_in_build(&cfg.pred, &self.target, self.test_build).is_none()
                    })
                {
                    value = value.either(previous.value.clone());
                }
                if active(at) {
                    value.bound.push((at, end));
                }
                value.bound.extend(self.branch_gates(at));
                if end < completion.0 {
                    value.bound.extend(self.calls_to(at, completion, &known, (&closures, &execution)));
                }
                let to = if active(at) { scope_end } else { previous.map_or(scope_end, |l| l.to.min(scope)) };
                out.push(Local { name, body: (open, close), decl, from: completion.1, to, except: vec![], value });
            }
        }
        before((usize::MAX, 0), &mut out);
        out
    }

    /// The calls `name.push(…)` and `name.insert(…)` in the body, in their order.
    fn pushes(&self, open: usize, close: usize) -> Vec<Addition<'_>> {
        let m = &self.m;
        let calls = calls_at(m, open + 1, close).into_iter().filter(|(_, name, method)| *method && matches!(name.as_str(), "push" | "insert"));
        let pushes = calls.filter_map(|(at, method, _)| {
            let args = skip_ws(m, at + method.len());
            let end = matching(m, args)? + 1;
            let before = m[..at].trim_ascii_end().strip_suffix(b".")?.trim_ascii_end();
            let start = before.iter().rposition(|&c| !is_ident(c)).map_or(0, |i| i + 1);
            // `self.path.push` changes a field, which has no local.
            let whole = start < before.len() && !before[..start].trim_ascii_end().ends_with(b".");
            let name = std::str::from_utf8(&before[start..]).ok().filter(|_| whole)?;
            Some(Addition { name, span: (start, end), args: (args, end - 1) })
        });
        pushes.collect()
    }

    /// Adds to `locals` what the path or the list in a local is after `push`. One name changes nothing that is known
    /// about a path.
    fn push_names(&self, push: &Push, locals: &mut Vec<Local>) {
        let seen = |at: usize| locals.iter().rposition(|own| own.name == push.name && own.holds_at(at));
        let (Some(pushed), Some(own)) = (seen(push.span.0), seen(push.call)) else { return };
        // At the call of a closure, the name can be that of another local.
        if locals[pushed].decl != locals[own].decl || self.makes_os_string(locals[own].decl) {
            return;
        }
        let (mut value, own) = (value_at(locals, pushed, push.span.0), locals[own].clone());
        let added = self.parts(push.args.0, push.args.1, locals);
        if value.list {
            value = value.either(Value { plain: added.single(), name: false, raw: false, list: true, empty: false, ..added });
        } else {
            let is_path = (value.path || value.two_separators()) && !value.text;
            if self.slash_argument(push.args.0) {
                value.slash = true;
            } else if added.text && added.two_separators() {
                value = Value { path: false, ..value.either(added) };
            } else if is_path && !added.single() {
                value.mixed = true;
                value.slash |= added.slash;
                value.comes_from(added.bound);
            } else if !is_path && (added.shared || value.shared && added.is_not_shared()) {
                value = value.either(added);
            } else {
                return;
            }
            (value.plain, value.name, value.several) = (false, false, false);
        }
        value.items.clear();
        value.bound.push(push.span);
        value.bound.extend(self.branch_gates(push.span.0));
        value.bound.extend(&push.calls);
        let except = self.other_branches(push.call, own.decl);
        locals.push(Local { from: push.done, to: own.to.min(push.scope), except, value, ..own });
    }

    /// The branches of each `if` and the arms of each `match` around `at` that do not run when the code at `at`
    /// does, each from its condition or pattern. In a loop that starts after `decl`, they can run in a later pass.
    fn other_branches(&self, at: usize, decl: usize) -> Vec<(usize, usize)> {
        let m = &self.m;
        let Some((_, open, _)) = self.function(at) else { return vec![] };
        // Where the condition, the body and the end of each branch are.
        let mut groups: Vec<Vec<(usize, usize, usize)>> = vec![];
        for own in self.branches.iter().filter(|own| open < own.body && own.body < at) {
            if matching(m, own.body).is_some_and(|end| at < end) {
                let chain = self.branches.iter().filter(|branch| branch.chain == own.chain);
                let parts = chain.filter_map(|branch| {
                    let condition = branch.gates.last().filter(|gate| gate.1 == branch.body).map_or(branch.body, |gate| gate.0);
                    Some((condition, branch.body, matching(m, branch.body)?))
                });
                groups.push(parts.collect());
            }
        }
        for keyword in words(m, b"match", open, at) {
            let Some(body) = conditional_body(m, keyword + "match".len()).filter(|&body| body < at) else { continue };
            groups.push(arms(m, body).into_iter().map(|((pattern, _), (body, end))| (pattern, body, end)).collect());
        }
        let around = |&(_, body, end): &(usize, usize, usize)| body <= at && at < end;
        groups.retain(|group| group.len() > 1 && group.iter().any(around));
        if groups.is_empty() {
            return vec![];
        }
        let passes: Vec<_> = loops(m).into_iter().filter(|pass| decl < pass.start && pass.repeats(at)).collect();
        groups.retain(|group| !passes.iter().any(|pass| pass.repeats(group[0].1)));
        groups.into_iter().flatten().filter(|branch| !around(branch)).map(|(from, _, end)| (from, end)).collect()
    }

    /// Whether the `let` at `decl` makes an `OsString`: its `push` adds the text as it is, without a separator.
    fn makes_os_string(&self, decl: usize) -> bool {
        let m = &self.m;
        // A parameter has the `{` of the body, and is a path.
        if !m[decl..].starts_with(b"let") {
            return false;
        }
        let pattern = decl + "let".len();
        let end = statement_end(m, decl);
        let eq = let_pattern_end(m, pattern).min(end);
        let annotation = annotation_start(m, pattern, eq);
        if annotation < eq {
            return norm(&m[annotation..eq]).ends_with("OsString");
        }
        let made = norm(&m[(eq + 1).min(end)..end]);
        made.split('(').next().is_some_and(|call| call.contains("OsString::"))
            || ["into_os_string()", "to_os_string()", "as_os_str().to_owned()"].iter().any(|call| made.ends_with(call))
    }

    /// The innermost function that holds `at`.
    fn function(&self, at: usize) -> Option<(usize, usize, usize)> {
        self.functions.iter().copied().filter(|&(_, open, close)| open < at && at < close).max_by_key(|&(_, open, _)| open)
    }

    /// The expressions that start where `checked` holds.
    fn chains(&self, checked: &dyn Fn(usize) -> bool) -> Vec<Chain> {
        let m = &self.m;
        let mut locals: HashMap<usize, Vec<Local>> = HashMap::new();
        let mut out = vec![];
        let read: HashMap<usize, bool> = self.functions.iter().map(|&(_, open, close)| (open, reads_path(&m[open..close]))).collect();
        for i in 0..m.len() {
            let starts =
                (m[i].is_ascii_alphabetic() || m[i] == b'_' || m[i] >= 0x80) && !i.checked_sub(1).is_some_and(|j| is_ident(m[j]) || m[j] >= 0x80);
            if !starts || !checked(i) {
                continue;
            }
            let before = m[..i].trim_ascii_end();
            if before.ends_with(b"::") || (before.ends_with(b".") && !before.ends_with(b"..")) {
                continue;
            }
            let Some((at, open, close)) = self.function(i).filter(|(_, open, _)| read[open]) else { continue };
            let chain = self.chain(i, close, locals.entry(open).or_insert_with(|| self.locals(at, open, close)));
            let value = &chain.value;
            if value.text || value.shared || value.given || !value.items.is_empty() || chain.text_at.is_some() {
                out.push(chain);
            }
        }
        out
    }

    /// Whether the value of the expression at `at` is compared by the operand that starts at
    /// `from`, rather than passed to the code under test.
    fn exposed(&self, from: usize, at: usize) -> bool {
        let mut open = vec![];
        for (i, &c) in self.m.iter().enumerate().take(at).skip(from) {
            match c {
                b'(' | b'[' | b'{' => open.push(i),
                b')' | b']' | b'}' => {
                    open.pop();
                }
                _ => {}
            }
        }
        open.into_iter().all(|i| {
            let before = self.m[from..i].trim_ascii_end();
            let bang = before.ends_with(b"!") && before.len() > 1;
            let name = &before[..before.len() - usize::from(bang)];
            let start = name.len() - name.iter().rev().take_while(|&&c| is_ident(c) || c >= 0x80).count();
            let callee = &before[start..];
            match self.m[i] {
                b'{' => matches!(before.last(), Some(b'(' | b'[' | b',' | b':')) || self.is_branch_value(i, at),
                _ if callee.is_empty() || callee == b"!" => true,
                _ => COMPARED_CALLS.contains(&callee) || callee[0].is_ascii_uppercase(),
            }
        })
    }

    /// Whether the value of the `if` or `else` branch with the `{` at `open` starts at `at`, and this Windows build
    /// can run the branch.
    fn is_branch_value(&self, open: usize, at: usize) -> bool {
        let m = &self.m;
        let Some(close) = matching(m, open).filter(|_| self.branches.iter().any(|branch| branch.body == open)) else { return false };
        let (from, _) = block_tail(m, open, close + 1);
        from <= at && self.active(at) && m[from..at].iter().all(|&c| c == b'&' || c == b'*' || c.is_ascii_whitespace())
    }

    /// Assertions on the text of a path whose names `/` separates.
    fn compared_text(&self, chains: &[Chain], in_test: &dyn Fn(usize) -> bool) -> Vec<Found> {
        let mut out = vec![];
        for call in macro_calls(&self.m, 0, self.m.len()).into_iter().filter(|c| is_assert_macro(&c.name) && in_test(c.at)) {
            let args = call.args.get(..guard_arg_count(&call.name)).unwrap_or_default();
            let Some(&last) = args.last() else { continue };
            let clauses;
            let operands = if let [(from, to)] = args {
                clauses = condition_clauses(&self.m, *from, *to);
                clauses.as_slice()
            } else {
                args
            };
            // The texts of paths and the operand of each, and the operands that hold a literal.
            let (mut texts, mut literals) = (vec![], vec![]);
            for (n, &(from, to)) in operands.iter().enumerate() {
                let compared = chains.iter().filter(|c| from <= c.at && c.at < to && c.value.text && self.exposed(from, c.at));
                texts.extend(compared.map(|c| (n, &c.value)));
                literals.extend(self.literals(from, to).iter().filter(|(at, text)| several_names(text) && self.exposed(from, *at)).map(|_| n));
            }
            let beside = |n: usize| literals.iter().any(|&l| if args.len() == 1 { l == n } else { l != n });
            let separated = texts.iter().any(|&(n, v)| v.slash || beside(n));
            let offending: Vec<_> = texts.into_iter().filter(|&(n, v)| v.two_separators() || beside(n)).map(|(_, value)| value).collect();
            let one_side = self.one_side(chains, args);
            let (values, what) = match (offending.is_empty(), separated) {
                (false, true) => (offending, "the text of a path whose names `/` separates"),
                (false, false) => (offending, "the text of a path joined with a value that can hold `/`"),
                (true, _) if !one_side.is_empty() => (one_side, "a text from `portable_path` with a text that is not from it"),
                _ => continue,
            };
            let bound: Vec<_> = values.iter().flat_map(|value| value.bound.iter().copied()).collect();
            let note = format!("{}! compares {what}", call.name);
            let (at, hit) = self.found(call.at, Rule::PathText, &note, &bound);
            out.push((at, self.through(hit, last)));
        }
        out
    }

    /// The texts of an `assert_eq!` or `assert_ne!` with the operands `args` that one operand has from [`SHARED`]
    /// while the other has, or can have, the text of a path or of a reply without it. Two tuples or arrays are
    /// compared item by item, also through a local that has one which is written out.
    fn one_side<'a>(&self, chains: &'a [Chain], args: &[(usize, usize)]) -> Vec<&'a Value> {
        let &[left, right] = args else { return vec![] };
        self.one_side_of(chains, Side::Code(left), Side::Code(right))
    }

    fn one_side_of<'a>(&self, chains: &'a [Chain], left: Side<'a>, right: Side<'a>) -> Vec<&'a Value> {
        let (of_left, of_right) = (self.items(chains, left), self.items(chains, right));
        if !of_left.is_empty() && of_left.len() == of_right.len() {
            return of_left.into_iter().zip(of_right).flat_map(|(left, right)| self.one_side_of(chains, left, right)).collect();
        }
        let compared = |side: Side<'a>| match side {
            Side::Code((from, to)) => {
                let texts: Vec<_> = chains.iter().filter(|c| from <= c.at && c.at < to && self.exposed(from, c.at)).collect();
                let partly = self.partly_shared(&texts, from);
                (texts.into_iter().map(|c| (&c.value, &c.value)).collect::<Vec<_>>(), partly)
            }
            Side::Item { value, local } => (vec![(value, local)], value.partly),
        };
        let ((in_left, left_partly), (in_right, right_partly)) = (compared(left), compared(right));
        let shared = |texts: &[(&Value, &Value)]| texts.iter().any(|(value, _)| value.shared);
        let other = |texts: &[(&Value, &Value)], partly: bool| partly || !shared(texts) && texts.iter().any(|(value, _)| value.is_not_shared());
        let one = shared(&in_left) && other(&in_right, right_partly) || shared(&in_right) && other(&in_left, left_partly);
        if one { in_left.into_iter().chain(in_right).map(|(_, local)| local).collect() } else { vec![] }
    }

    /// The items of the tuple or the array that is the whole of `side`, or that the local there has, else none.
    fn items<'a>(&self, chains: &'a [Chain], side: Side<'a>) -> Vec<Side<'a>> {
        let (value, local) = match side {
            Side::Item { value, local } => (value, local),
            Side::Code((from, to)) => {
                let m = &self.m;
                let start = from + m[from..to].iter().take_while(|&&c| matches!(c, b'&' | b'*') || c.is_ascii_whitespace()).count();
                let written = match m[start..to].iter().position(|&c| c == b'!').map(|len| &m[start..start + len]) {
                    Some(b"vec") => listed_items(m, (start + "vec!".len(), to)),
                    Some(b"json") => return self.items(chains, Side::Code(block_tail(m, start + "json!".len(), to))),
                    _ => listed_items(m, (start, to)),
                };
                if !written.is_empty() {
                    return written.into_iter().map(Side::Code).collect();
                }
                let is_whole = |c: &&Chain| c.at == start && skip_ws(&m[..to], c.end) >= to && !m[c.at..c.end].contains(&b'!');
                let Some(own) = chains.iter().find(is_whole) else { return vec![] };
                (&own.value, &own.value)
            }
        };
        value.items.iter().map(|value| Side::Item { value, local }).collect()
    }

    /// Whether one of `texts`, those of the operand at `from`, is only in part from [`SHARED`], or the operand is an
    /// array or an `if` with an item or a branch from it and another one that is not.
    fn partly_shared(&self, texts: &[&Chain], from: usize) -> bool {
        let m = &self.m;
        let start = from + m[from..].iter().take_while(|&&c| c == b'&' || c.is_ascii_whitespace()).count();
        let is_item = |c: &&&Chain| {
            let around = enclosing_open(m, c.at);
            let in_branch = self.branches.iter().any(|branch| branch.chain == start && around == Some(branch.body));
            in_branch || m.get(start) == Some(&b'[') && around == Some(start)
        };
        let items: Vec<&Value> = texts.iter().filter(is_item).map(|c| &c.value).collect();
        let mixed = items.iter().any(|item| item.shared) && items.iter().any(|item| item.is_not_shared());
        mixed || texts.iter().any(|c| c.value.partly)
    }

    /// `==` and `!=` on the text of a path `checked` accepts there, unless the other side is a
    /// literal.
    fn text_equality(&self, chains: &[Chain], checked: &dyn Fn(usize, &Value) -> bool) -> Vec<Found> {
        let m = &self.m;
        let mut out = vec![];
        for at in (0..m.len().saturating_sub(1)).filter(|&i| matches!(m[i], b'=' | b'!') && m[i + 1] == b'=') {
            if m[at + 1..].starts_with(b"==") || (at > 0 && matches!(m[at - 1], b'=' | b'<' | b'>')) {
                continue;
            }
            let right = skip_ws(m, at + 2);
            let reads = |c: &&Chain| {
                let (start, end) = grouped_operand(m, c.at, c.end);
                skip_ws(m, end) == at || (right <= start && m[right..start].iter().all(|&b| b.is_ascii_whitespace() || matches!(b, b'&' | b'*')))
            };
            let texts: Vec<_> = chains.iter().filter(|c| c.value.text).filter(reads).collect();
            let Some(c) = texts.iter().find(|c| checked(at, &c.value)) else { continue };
            if self.literal_after(right) || self.literal_before(at) {
                continue;
            }
            let (from, to) =
                if c.at < at { (c.at, operand_boundary(m, right, false)) } else { (skip_ws(&m[..at], operand_boundary(m, at, true)), c.end) };
            let bound: Vec<_> = texts.iter().flat_map(|c| c.value.bound.iter().copied()).collect();
            let (at, mut hit) = self.found(at, Rule::PathText, "compares the text of two paths", &bound);
            hit.first = hit.first.min(self.file.lines.of(from));
            out.push((at, self.through(hit, (from, to))));
        }
        out
    }

    /// The text of a path straight from `canonicalize`.
    fn verbatim_text(&self, chains: &[Chain]) -> Vec<Found> {
        chains
            .iter()
            .filter_map(|c| {
                let (at, value) = c.text_at.as_ref()?;
                if !value.raw || self.made_plain(*at) {
                    return None;
                }
                let (at, mut hit) = self.found(*at, Rule::VerbatimPath, "uses the text of a path from `canonicalize`", &value.bound);
                hit.first = self.file.lines.of(c.at);
                Some((at, hit))
            })
            .collect()
    }

    /// Whether the innermost call around `at` is one of [`PLAIN`].
    fn made_plain(&self, at: usize) -> bool {
        let mut depth = 0usize;
        let Some(open) = (0..at).rev().find(|&i| match self.m[i] {
            b')' | b']' | b'}' => {
                depth += 1;
                false
            }
            b'(' | b'[' | b'{' if depth > 0 => {
                depth -= 1;
                false
            }
            b'(' | b'[' | b'{' => true,
            _ => false,
        }) else {
            return false;
        };
        let before = &self.m[..open];
        let start = before.len() - before.iter().rev().take_while(|&&c| is_ident(c) || c >= 0x80).count();
        PLAIN.contains(&&before[start..])
    }

    /// Test functions that return a path straight from `canonicalize`.
    fn verbatim_results(&self, in_test: &dyn Fn(usize) -> bool) -> Vec<Found> {
        let m = &self.m;
        let mut out = vec![];
        for &(at, open, close) in self.functions.iter().filter(|&&(at, _, _)| in_test(at)) {
            let signature = &m[at..open];
            if !contains(signature, b"->") || signature.trim_ascii_end().ends_with(b"bool") || !contains(&m[open..close], b"canonicalize") {
                continue;
            }
            let locals = self.locals(at, open, close);
            let results = std::iter::once((open, close + 1)).chain(self.explicit_returns(open, close));
            for (from, to) in results.map(|(from, to)| block_tail(m, from, to)) {
                let value = self.value(from, to, &locals);
                if value.raw && !value.text {
                    out.push(self.found(from, Rule::VerbatimPath, "returns a path from `canonicalize`", &value.bound));
                }
            }
        }
        out
    }

    /// The operands of each `return` of the function whose braces are at `open` and `close`.
    fn explicit_returns(&self, open: usize, close: usize) -> Vec<(usize, usize)> {
        let m = &self.m[..close];
        let returns = words(m, b"return", open + 1, close);
        let mut closures = if returns.is_empty() { vec![] } else { closure_bodies(m, open + 1) };
        for at in words(m, b"async", open + 1, close) {
            let mut body = skip_ws(m, at + 5);
            if m[body..].starts_with(b"move") {
                body = skip_ws(m, body + 4);
            }
            if m.get(body) == Some(&b'{') {
                closures.extend(matching(m, body).map(|end| (body, end)));
            }
        }
        let own = |at: usize| self.function(at).is_some_and(|(_, body, _)| body == open) && !in_regions(&closures, at);
        let operand = |at: usize| (skip_ws(m, at + "return".len()), return_operand_end(m, at + "return".len()));
        returns.into_iter().filter(|&at| own(at)).map(operand).filter(|(from, to)| from < to).collect()
    }

    /// `format!` with the text of a path before a separator.
    fn formatted(&self, checked: &dyn Fn(usize) -> bool) -> Vec<Found> {
        let m = &self.m;
        let mut locals: HashMap<usize, Vec<Local>> = HashMap::new();
        let mut out = vec![];
        for call in macro_calls(m, 0, m.len()).into_iter().filter(|c| c.name == "format" && checked(c.at)) {
            let Some(&first) = call.args.first() else { continue };
            let Some((template, _)) = self.literal_text(skip_ws(m, first.0)) else { continue };
            let places = before_separator(&template);
            let used = |&(_, open, close): &(usize, usize, usize)| !places.is_empty() && reads_path(&m[open..close]);
            let Some((at, open, close)) = self.function(call.at).filter(used) else { continue };
            let locals = &*locals.entry(open).or_insert_with(|| self.locals(at, open, close));
            let args: Vec<_> = call.args[1..].iter().map(|&(from, to)| format_argument(m, from, to)).collect();
            for (place, name) in places {
                let value = match name.parse::<usize>().ok().or(name.is_empty().then_some(place)) {
                    Some(index) => args.get(index).map(|&(_, from, to)| self.value(from, to, locals)).unwrap_or_default(),
                    None => args
                        .iter()
                        .find(|&&(arg, _, _)| arg == name.as_bytes())
                        .map_or_else(|| self.local(name.as_bytes(), call.at, locals), |&(_, from, to)| self.value(from, to, locals)),
                };
                if value.text {
                    let (at, hit) = self.found(call.at, Rule::PathFormat, "format! writes a separator after the text of a path", &value.bound);
                    out.push((at, self.through(hit, *call.args.last().unwrap_or(&first))));
                }
            }
        }
        out
    }
}

/// The name that the parameter or pattern `param` binds, without a `&` or `mut` before it and a type after it. It is
/// empty for a closure without parameters.
fn plain_name(param: &[u8]) -> Option<&[u8]> {
    let mut name = param.split(|&c| c == b':').next()?.trim_ascii();
    while let Some(rest) = name.strip_prefix(b"&").or_else(|| name.strip_prefix(b"mut ")) {
        name = rest.trim_ascii_start();
    }
    name.iter().all(|&c| is_ident(c) || c >= 0x80).then_some(name)
}

/// The names that the `pattern` of a loop or a closure binds, and the place of each in a tuple. Other patterns
/// give none.
fn element_names(pattern: &[u8]) -> Vec<(String, Option<usize>)> {
    let text = |name: &[u8]| String::from_utf8_lossy(name).into_owned();
    let pattern = pattern.trim_ascii();
    let bare = pattern.strip_prefix(b"&").unwrap_or(pattern);
    if let Some(inner) = bare.strip_prefix(b"(").and_then(|inner| inner.strip_suffix(b")")) {
        let places = split_args(inner, 0, inner.len()).into_iter().enumerate();
        return places.filter_map(|(i, (from, to))| Some((text(plain_name(&inner[from..to])?), Some(i)))).collect();
    }
    plain_name(pattern).filter(|name| !name.is_empty()).map(|name| (text(name), None)).into_iter().collect()
}

/// The bodies of the closures in `m` from `from`.
pub(super) fn closure_bodies(m: &[u8], from: usize) -> Vec<(usize, usize)> {
    closure_spans(m, from).into_iter().map(|(_, body, close)| (body, close)).collect()
}

fn closure_spans(m: &[u8], mut from: usize) -> Vec<(usize, usize, usize)> {
    let mut out = vec![];
    while let Some(pipe) = find(m, b"|", from) {
        from = pipe + 1;
        let head = m[..pipe].trim_ascii_end();
        let word = head.len() - head.iter().rev().take_while(|&&c| is_ident(c) || c >= 0x80).count();
        let starts = head.last().is_some_and(|c| b"([{=,:;!&*+-/%^<>}".contains(c))
            || matches!(&head[word..], b"async" | b"move" | b"return" | b"break" | b"static");
        let Some(end) = closure_params_end(m, pipe, m.len()).filter(|_| starts) else { continue };
        from = end + 1;
        let body = closure_body_start(m, end, m.len());
        let close = if m.get(body) == Some(&b'{') { matching(m, body) } else { closure_body_end(m, pipe, m.len()) };
        out.extend(close.map(|close| (pipe, body, close)));
    }
    out
}

/// Whether the type names a path or uses `impl AsRef<Path>`.
fn path_parameter_type(ty: &[u8]) -> bool {
    let ty = norm_words(ty);
    let (ty, names) = if let Some(inner) = ty.strip_prefix("impl AsRef<").and_then(|ty| ty.strip_suffix('>')) {
        (inner, &["Path"][..])
    } else if let Some(inner) = ty.strip_prefix('&') {
        let inner = inner.trim_start();
        let inner = if let Some(rest) = inner.strip_prefix('\'') {
            let end = rest.find(|c: char| !ident_char(c)).unwrap_or(rest.len());
            rest[end..].trim_start()
        } else {
            inner
        };
        (inner.strip_prefix("mut ").unwrap_or(inner), &["Path", "PathBuf"][..])
    } else {
        (ty.as_str(), &["PathBuf"][..])
    };
    let ty = ty.strip_prefix("::").unwrap_or(ty);
    names.contains(&ty.strip_prefix("std::path::").unwrap_or(ty))
}

/// Whether the `(` opens a group rather than a call or macro argument list.
pub(super) fn grouping_paren(m: &[u8], open: usize) -> bool {
    let head = m[..open].trim_ascii_end();
    let word = head.len() - head.iter().rev().take_while(|&&c| is_ident(c) || c >= 0x80).count();
    matches!(&head[word..], b"return" | b"break" | b"if" | b"in" | b"while" | b"match" | b"yield")
        || !head.last().is_some_and(|&c| is_ident(c) || c >= 0x80 || matches!(c, b')' | b']' | b'!' | b'>'))
}

/// Whether the bracket at `open` only groups a condition, also a negated one. The `!` of a macro follows its name.
pub(super) fn is_group(m: &[u8], open: usize) -> bool {
    let negated = m[..open].trim_ascii_end().strip_suffix(b"!").map(|before| (before, before.trim_ascii_end()));
    let is_macro = |(before, name): (&[u8], &[u8])| before.len() == name.len() && name.last().is_some_and(|&c| is_ident(c));
    m[open] == b'(' && negated.map_or_else(|| grouping_paren(m, open), |head| !is_macro(head))
}

/// Extend a chain through balanced grouping parentheses, without entering call arguments.
fn grouped_operand(m: &[u8], mut start: usize, mut end: usize) -> (usize, usize) {
    loop {
        let before = m[..start].trim_ascii_end();
        let Some(open) = before.len().checked_sub(1).filter(|&i| m[i] == b'(') else { break };
        if !grouping_paren(m, open) {
            break;
        }
        let close = skip_ws(m, end);
        if m.get(close) != Some(&b')') || matching(m, open) != Some(close) {
            break;
        }
        start = open;
        end = close + 1;
    }
    (start, end)
}

/// The start or exclusive end of the operand next to the comparison.
fn operand_boundary(m: &[u8], from: usize, backward: bool) -> usize {
    let (open, close) = if backward { (b")]}", b"([{") } else { (b"([{", b")]}") };
    let len = if backward { from } else { m.len() - from };
    let mut brackets = vec![];
    for offset in 0..len {
        let i = if backward { from - 1 - offset } else { from + offset };
        let c = m[i];
        let next = if backward { i.checked_sub(1) } else { Some(i + 1) };
        let boolean = matches!(c, b'&' | b'|') && next.and_then(|j| m.get(j)) == Some(&c);
        if brackets.is_empty() && (matches!(c, b';' | b'{' | b'}' | b',') || boolean) {
            return i + usize::from(backward);
        }
        if let Some(j) = open.iter().position(|&b| b == c) {
            brackets.push(close[j]);
        } else if close.contains(&c) && brackets.pop() != Some(c) {
            return i + usize::from(backward);
        }
    }
    if backward { 0 } else { m.len() }
}

/// The exclusive end of a return operand, including balanced block expressions.
pub(super) fn return_operand_end(m: &[u8], mut at: usize) -> usize {
    while let Some(&c) = m.get(at) {
        match c {
            b';' | b',' | b')' | b']' | b'}' => return at,
            b'(' | b'[' | b'{' => match matching(m, at) {
                Some(close) => at = close + 1,
                None => return m.len(),
            },
            _ => at += 1,
        }
    }
    at
}

/// The clauses separated by top-level Boolean operators.
fn condition_clauses(m: &[u8], from: usize, to: usize) -> Vec<(usize, usize)> {
    let m = &m[..to];
    let (mut clauses, mut depth, mut start) = (vec![], 0i32, from);
    for (at, &byte) in m.iter().enumerate().skip(from) {
        match byte {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b'&' | b'|' if depth == 0 && start <= at && m.get(at + 1) == Some(&byte) => {
                clauses.push((start, at));
                start = at + 2;
            }
            _ => {}
        }
    }
    clauses.push((start, to));
    clauses
}

/// The optional name and the value range of a format argument.
fn format_argument(m: &[u8], from: usize, to: usize) -> (&[u8], usize, usize) {
    let start = skip_ws(&m[..to], from);
    let start = if m[start..to].starts_with(b"r#") { start + 2 } else { start };
    let end = start + m[start..to].iter().take_while(|&&c| is_ident(c) || c >= 0x80).count();
    let eq = skip_ws(&m[..to], end);
    if start < end && is_assignment(&m[..to], eq) { (&m[start..end], eq + 1, to) } else { (b"", from, to) }
}

/// Whether `name` is written as the name of a constant, as `STEM` or `N`.
fn is_constant(name: &[u8]) -> bool {
    name.first().is_some_and(u8::is_ascii_uppercase) && !name.iter().any(u8::is_ascii_lowercase)
}

/// What `locals[own]` is at `at`. After the branches of an `if` or a `match`, that includes what a `push` in
/// another of them made of it.
fn value_at(locals: &[Local], own: usize, at: usize) -> Value {
    let local = &locals[own];
    let same = |other: &&Local| other.name == local.name && other.decl == local.decl;
    let beside = locals[..own].iter().filter(same).filter(|other| other.holds_at(at) && in_regions(&other.except, local.from));
    beside.fold(local.value.clone(), |value, other| Value { path: value.path, ..value.either(other.value.clone()) })
}

/// Whether the literal `text` names a file in a folder: a `/` between two names, and neither a URL
/// nor markup.
fn several_names(text: &str) -> bool {
    !text.contains("://") && !text.contains(['<', '>', ';', '"', '=']) && text.trim_matches('/').contains('/')
}

/// The placeholders of the format string `template` that a `/` follows: how many placeholders
/// without a name come before each, and its name or index.
fn before_separator(template: &str) -> Vec<(usize, &str)> {
    let mut out = vec![];
    let (mut rest, mut place) = (template, 0);
    while let Some(open) = rest.find('{') {
        rest = &rest[open + 1..];
        if let Some(after) = rest.strip_prefix('{') {
            rest = after;
            continue;
        }
        let Some(close) = rest.find('}') else { break };
        let name = rest[..close].split(':').next().unwrap_or_default().trim();
        if rest[..close].split_once(':').is_some_and(|(_, spec)| spec.contains(".*")) {
            place += 1;
        }
        rest = &rest[close + 1..];
        if rest.starts_with('/') {
            out.push((place, name));
        }
        place += usize::from(name.is_empty());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::*;

    /// The rules on paths that `src`, the file at `path`, breaks: the line and rule of each hit.
    fn hits_in(path: &str, src: &str) -> Vec<(usize, &'static str)> {
        let rules = [Rule::PathText, Rule::PathFormat, Rule::VerbatimPath];
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| rules.contains(&h.rule)).map(|h| (h.line, h.rule.id())).collect()
    }

    /// [`hits_in`] for a test with `body` from line 3.
    fn in_test(body: &str) -> Vec<(usize, &'static str)> {
        hits_in("crates/x/src/tests.rs", &format!("#[test]\nfn t() {{\n    {body}\n}}\n"))
    }

    /// The lines from 3 to 11 whose change counts as a change of the `path-text` hit in a test with `body` from line 3.
    fn counted(body: &str) -> Vec<usize> {
        let hits = lint_file("crates/x/src/tests.rs", &format!("#[test]\nfn t() {{\n    {body}\n}}\n"), &Ctx::default());
        let hit = hits.iter().find(|hit| hit.rule == Rule::PathText).unwrap();
        (3..12).filter(|&line| touches(hit, Some(&[line].into()))).collect()
    }

    #[test]
    fn path_text_reports_the_text_of_a_path_one_join_built() {
        let hit = [(3, "path-text")];
        assert_eq!(in_test("assert_eq!(link(&s), base.join(\"main/b.png\").to_string_lossy());"), hit);
        assert_eq!(in_test("assert_eq!(link(&s), base.join(r\"main/b.png\").to_string_lossy());"), hit, "a raw string");
        assert_eq!(in_test("assert_eq!(link(&s), dir.0.join(format!(\"main/{n}.png\")).display().to_string());"), hit);
        assert_eq!(in_test("assert!(message.contains(&root.join(\"in/doc.txt\").display().to_string()), \"{message}\");"), hit);
        assert_eq!(
            in_test("let b = base.join(\"main/b.png\");\n    assert_eq!(images(&s), vec![(id, Some(b.to_string_lossy().into_owned()))]);"),
            [(4, "path-text")]
        );
        let tuple = "let (a, b) = (base.join(\"a.png\"), base.join(\"main/b.png\"));\n    assert_eq!(link(&s), b.to_str());\n    assert_eq!(link(&s), a.to_str());";
        assert_eq!(in_test(tuple), [(4, "path-text")], "only the second path has two names in one join");
        let text = "let file = base.join(\"out/a.svg\");\n    let shown = file.to_string_lossy().into_owned();\n    assert_eq!(out[0], json!([\"a.svg\", shown]));";
        assert_eq!(in_test(text), [(5, "path-text")], "a local that holds the text");
        assert_eq!(
            in_test(
                "let want = base.join(\"main/b.png\");\n    let n = reads.iter().filter(|p| **p == want.to_string_lossy()).count();\n    assert_eq!(n, 1);"
            ),
            [(4, "path-text")]
        );
    }

    #[test]
    fn path_text_reports_the_text_of_a_path_one_push_built() {
        let text = "assert_eq!(link(&s), p.to_string_lossy());";
        assert_eq!(in_test(&format!("let mut p = root.clone();\n    p.push(\"main/b.png\");\n    {text}")), [(5, "path-text")]);
        assert_eq!(in_test(&format!("let mut p = root.clone();\n    p.push(format!(\"main/{{n}}.png\"));\n    {text}")), [(5, "path-text")]);
        let later =
            "let mut p = root.clone();\n    p.push(\"main/b.png\");\n    let shown = p.display().to_string();\n    assert_eq!(link(&s), shown);";
        assert_eq!(in_test(later), [(6, "path-text")], "a local that holds the text");
        assert_eq!(in_test(&format!("let mut p = root.clone();\n    {text}\n    p.push(\"main/b.png\");")), [], "read before the push");
        assert_eq!(
            in_test(&format!("let mut p = root.clone();\n    p.push(\"main\");\n    p.push(\"b.png\");\n    {text}")),
            [],
            "one name at a time"
        );
        assert_eq!(
            in_test(&format!("let mut p = root.clone();\n    p.push(\"main/b.png\");\n    p = root.join(\"b.png\");\n    {text}")),
            [],
            "set again"
        );
        assert_eq!(in_test(&format!("let p = root.clone();\n    s.p.push(\"main/b.png\");\n    {text}")), [], "the field of another value");
        let inner = "let p = root.clone();\n    {\n        let mut p = root.clone();\n        p.push(\"main/b.png\");\n    }\n    ";
        assert_eq!(in_test(&format!("{inner}{text}")), [], "another path of that name");
        assert_eq!(in_test("let mut names = vec![];\n    names.push(\"main/b.png\");\n    assert_eq!(names, [\"main/b.png\"]);"), [], "a list");
    }

    /// The `push` of an `OsString` adds the text as it is, with the same slash on every system.
    #[test]
    fn path_text_leaves_out_a_push_to_an_os_string() {
        let pushed = |made: &str| in_test(&format!("let mut p{made};\n    p.push(\"main/b.png\");\n    assert_eq!(link(&s), p.to_string_lossy());"));
        for made in [
            " = OsString::new()",
            " = std::ffi::OsString::from(\"card\")",
            ": OsString = start()",
            " = root.clone().into_os_string()",
            " = name.to_os_string()",
            " = root.as_os_str().to_owned()",
        ] {
            assert_eq!(pushed(made), [], "{made}");
        }
        for made in [
            " = PathBuf::from(OsString::from(\"card\"))",
            ": PathBuf = start()",
            ": PathBuf = \"card\".into()",
            ": PathBuf = OsString::from(\"card\").into()",
            " = root.join(name.to_os_string())",
        ] {
            assert_eq!(pushed(made), [(5, "path-text")], "{made}");
        }
    }

    #[test]
    fn path_text_follows_a_push_in_a_closure_that_runs() {
        let text = "assert_eq!(link(&s), p.to_string_lossy());";
        let after = |code: &str| in_test(&format!("let mut p = root.clone();\n    {code}\n    {text}"));
        assert_eq!(after("let mut add = || p.push(\"main/b.png\");\n    add();"), [(6, "path-text")], "the closure runs");
        assert_eq!(after("let _later = || p.push(\"main/b.png\");"), [], "the closure does not run");
        assert_eq!(after("let _later = || { p.push(\"main/b.png\"); };"), [], "nor does one with braces");
        assert_eq!(after("if deep { p.push(\"main/b.png\"); }"), [(5, "path-text")], "a push that can have run");
        let set = "p = root.join(\"c.png\");";
        let in_order = |first: &str, second: &str| after(&format!("let mut change = || {{ {first} {second} }};\n    change();"));
        assert_eq!(in_order(set, "p.push(\"main/b.png\");"), [(6, "path-text")], "set, then pushed");
        assert_eq!(in_order("p.push(\"main/b.png\");", set), [], "pushed, then set");
        assert_eq!(in_order("let mut p = root.clone();", "p.push(\"main/b.png\");"), [], "a path of the closure");
    }

    /// A change of the `push` or of any call that runs it counts as a change of the hit.
    #[test]
    fn a_hit_depends_on_each_call_that_runs_the_push() {
        let src = "#[test]\nfn t() {\n    let mut p = root.clone();\n    let mut outer = || {\n        let mut inner = ||\n            p.push(\"main/b.png\");\n        inner();\n    };\n    outer();\n    keep();\n    assert_eq!(link(&s), p.to_string_lossy());\n}\n";
        let hits = lint_file("crates/x/src/tests.rs", src, &Ctx::default());
        let hit = hits.iter().find(|hit| hit.rule == Rule::PathText).unwrap();
        let counted: Vec<usize> = (4..12).filter(|&line| touches(hit, Some(&[line].into()))).collect();
        assert_eq!(counted, [6, 7, 9, 11]);
    }

    /// Two paths of one `let`, and the text of the one with two names inside a longer condition.
    #[test]
    fn path_text_reports_a_path_of_a_tuple_in_a_status() {
        let body = "let (document, image) = (root.join(\"card.vectorcraft\"), root.join(\"Links/pic.png\"));\n    \
                    assert!(status.contains(refusal) && status.contains(&*image.to_string_lossy()), \"{status}\");\n    \
                    assert!(status.contains(&*document.to_string_lossy()), \"{status}\");";
        assert_eq!(in_test(body), [(4, "path-text")]);
    }

    #[test]
    fn path_text_leaves_out_paths_and_names_joined_one_at_a_time() {
        assert_eq!(in_test("assert_eq!(link(&s), base.join(\"main\").join(\"b.png\").to_string_lossy());"), []);
        assert_eq!(in_test("assert_eq!(found, base.join(\"main/b.png\"));"), [], "two paths");
        assert_eq!(in_test("assert_eq!(Path::new(&found), base.join(\"main/b.png\"));"), [], "two paths");
        assert_eq!(in_test("assert_eq!(run(&base.join(\"main/b.png\").to_string_lossy()), 1);"), [], "input to the code under test");
        assert_eq!(in_test("assert!(ok, \"{}\", base.join(\"main/b.png\").display());"), [], "a failure message");
        assert_eq!(in_test("assert_eq!(base.join(\"main/b.png\").file_name().unwrap().to_string_lossy(), \"b.png\");"), [], "one name");
        assert_eq!(in_test("assert_eq!(names.join(\"/\"), shown.to_string_lossy());"), [], "a list joined into text");
        let shadowed = "let p = base.join(\"main/b.png\");\n    let seen: Vec<String> = all.iter().map(|p| p.to_string_lossy().into_owned()).collect();\n    assert_eq!(seen.len(), 1);";
        assert_eq!(in_test(shadowed), []);
    }

    /// A list and a map of the texts of the files that a reply names, compared with what was written.
    #[test]
    fn path_text_reports_the_files_of_a_reply_compared_as_text() {
        let list = "let want: Vec<(String, Vec<u8>)> = at_once[\"files\"]\n        .as_array()\n        .unwrap()\n        .iter()\n        \
                    .map(|f| root.join(f.as_str().unwrap()))\n        .map(|p| (p.to_string_lossy().into_owned(), std::fs::read(&p).unwrap()))\n        \
                    .collect();\n    assert_eq!(want.len(), 3, \"{at_once}\");\n    assert_eq!(*files.lock().unwrap(), want);";
        assert_eq!(in_test(list), [(11, "path-text")]);
        let map = "let on_disk: BTreeMap<String, Vec<u8>> = want[\"files\"]\n        .as_array()\n        .unwrap()\n        .iter()\n        \
                   .map(|f| root.join(f.as_str().unwrap()))\n        .map(|f| (f.to_string_lossy().into_owned(), std::fs::read(&f).unwrap()))\n        \
                   .collect();\n    assert_eq!(on_disk.len(), 4, \"{want}\");\n    \
                   assert_eq!(files.keys().collect::<Vec<_>>(), on_disk.keys().collect::<Vec<_>>());\n    \
                   for (path, bytes) in &on_disk {\n        assert!(files[path] == *bytes, \"{path} differs\");\n    }";
        assert_eq!(in_test(map), [(11, "path-text")]);
        let paths = list.replace("p.to_string_lossy().into_owned()", "p.clone()");
        assert_eq!(in_test(&paths), [], "a list of paths");
        let shared = list.replace("p.to_string_lossy().into_owned()", "portable_path(&p)");
        assert_eq!(in_test(&shared), [], "the shared function");
    }

    #[test]
    fn path_text_reports_a_path_joined_with_a_value_of_several_names() {
        let compared = "assert_eq!(shown, p.to_string_lossy());";
        for value in [
            "reply[\"path\"].as_str().unwrap()",
            "reply[\"files\"][0].as_str().unwrap()",
            "&row.path",
            "name_of(3)",
            "if web { \"a.svg\" } else { \"sub/a.svg\" }",
            "format!(\"{}.bak\", reply[\"path\"].as_str().unwrap())",
            "if cfg!(unix) { \"a.svg\" } else { \"sub/a.svg\" }",
        ] {
            assert_eq!(in_test(&format!("let p = root.join({value});\n    {compared}")), [(4, "path-text")], "{value}");
        }
        for name in [
            "if web { \"a.svg\" } else if pdf { \"a.pdf\" } else { \"b.pdf\" }",
            "if cfg!(windows) { \"a.svg\" } else { \"sub/a.svg\" }",
            "if cfg!(windows) { \"a.svg\" } else if pdf { \"sub/a.pdf\" } else { \"sub/b.pdf\" }",
            "\"a.svg\"",
            "FILE_NAME",
            "arrowheads::FILE_NAME",
            "format!(\"{i}.svg\")",
            "other.file_name().unwrap()",
            "\"\"",
        ] {
            assert_eq!(in_test(&format!("let p = root.join({name});\n    {compared}")), [], "{name}");
        }
        for (name, value) in [("PLACE", "PLACE"), ("N", "N"), ("N", "format!(\"{N}.bak\")")] {
            let constant = |text: &str| {
                let test = format!("#[test]\nfn t() {{\n    assert_eq!(shown, root.join({value}).to_string_lossy());\n}}\n");
                hits_in("crates/x/src/tests.rs", &format!("const {name}: &str = \"{text}\";\n{test}"))
            };
            assert_eq!(constant("sub/a.png"), [(4, "path-text")], "{value}");
            assert_eq!(constant("a.png"), [], "{value}");
        }
        // A generic parameter of the name does not take the value of the item after its function.
        let generic = "const N: &str = \"a.svg\";\nfn of<const N: usize>(row: [u8; N]) {}\nstatic OTHER: &str = \"sub/a.svg\";\n";
        let test = "#[test]\nfn t() {\n    assert_eq!(shown, root.join(N).to_string_lossy());\n}\n";
        assert_eq!(hits_in("crates/x/src/tests.rs", &format!("{generic}{test}")), []);
        for (value, hits) in [
            ("if cfg!(windows) { \"a\" } else { \"sub/a\" }", vec![]),
            ("if cfg!(windows) { \"sub/a\" } else { \"a\" }", vec![(4, "path-text")]),
            ("if cfg!(debug_assertions) { \"sub/a\" } else { \"a\" }", vec![(4, "path-text")]),
        ] {
            let src = format!("const STEM: &str = {value};\n#[test]\nfn t() {{\n    assert_eq!(shown, root.join(STEM).to_string_lossy());\n}}\n");
            assert_eq!(hits_in("crates/x/src/tests.rs", &src), hits, "{value}");
        }
        let pushed = "let mut p = PathBuf::from(&root);\n    p.push(reply[\"path\"].as_str().unwrap());\n    ";
        assert_eq!(in_test(&format!("{pushed}{compared}")), [(5, "path-text")], "a push");
        let given = "let p = root.join(reply[\"path\"].as_str().unwrap());\n    ";
        assert_eq!(in_test(&format!("{given}assert!(p.to_str().unwrap() == shown);")), [(4, "path-text")], "beside ==");
        for fine in [
            "assert_eq!(Path::new(&shown), p);",
            "assert_eq!(a, b, \"{}\", p.display());",
            "let out = run(json!({\"path\": p.to_string_lossy()}));\n    assert_eq!(out[\"n\"], 1);",
            "assert_eq!(p.file_name().unwrap().to_string_lossy(), \"a.svg\");",
            "let all = vec![p.display().to_string()];\n    assert_eq!(all.len(), 1);",
        ] {
            assert_eq!(in_test(&format!("{given}{fine}")), [], "{fine}");
        }
    }

    #[test]
    fn path_text_follows_loops_and_lists() {
        let each = |list: &str| in_test(&format!("for name in {list} {{\n        assert_eq!(shown, root.join(name).to_string_lossy());\n    }}"));
        assert_eq!(each("reply[\"files\"].as_array().unwrap().iter().filter_map(|f| f.as_str())"), [(4, "path-text")]);
        assert_eq!(each("[\"a.svg\", \"sub/b.svg\"]"), [(4, "path-text")], "one of the literals has two names");
        for list in ["[\"a.svg\", \"b.svg\"]", "NAMES", "[\"a.svg\"].iter()"] {
            assert_eq!(each(list), [], "{list}");
        }
        let pair = |first: &str| {
            in_test(&format!(
                "for (name, size) in [(\"{first}\", size(1)), (\"b.svg\", size(2))] {{\n        assert_eq!(shown, root.join(name).to_string_lossy());\n    }}"
            ))
        };
        assert_eq!(pair("sub/a.svg"), [(4, "path-text")]);
        assert_eq!(pair("a.svg"), []);
        let filled = |name: &str| {
            in_test(&format!(
                "let mut want = vec![];\n    for f in reply[\"files\"].as_array().unwrap() {{\n        want.push(root.join({name}).display().to_string());\n    }}\n    assert_eq!(written, want);"
            ))
        };
        assert_eq!(filled("f.as_str().unwrap()"), [(7, "path-text")], "a list filled in a loop");
        assert_eq!(filled("\"a.svg\""), []);
        // The names that a test adds to a list one by one.
        let added = |start: &str, adds: &str| {
            in_test(&format!(
                "let mut names = {start}; {adds}\n    for n in names {{\n        assert_eq!(shown, root.join(n).to_string_lossy());\n    }}"
            ))
        };
        let hit = [(5, "path-text")];
        for start in ["vec![]", "Vec::new()", "vec![\"b.svg\"]"] {
            assert_eq!(added(start, "names.push(\"a.svg\");"), [], "{start}");
            assert_eq!(added(start, "names.insert(0, \"a.svg\");"), [], "{start}");
            assert_eq!(added(start, "if web { names.push(\"a.svg\"); }"), [], "{start}");
            assert_eq!(added(start, "names.push(\"a.svg\"); names.push(\"sub/a.svg\");"), hit, "{start}");
            assert_eq!(added(start, "names.push(\"a.svg\"); names.push(reply[\"path\"].as_str().unwrap());"), hit, "{start}");
            assert_eq!(added(start, "names.push(name_of(3)); names.push(\"a.svg\");"), hit, "{start}");
        }
        assert_eq!(added("names_of(3)", "names.push(\"a.svg\");"), hit, "a list with other names");
        let any = |list: &str| in_test(&format!("assert!({list}.iter().any(|n| root.join(n).to_string_lossy() == shown));"));
        assert_eq!(any("reply[\"files\"].as_array().unwrap()"), [(3, "path-text")]);
        assert_eq!(any("[\"a.svg\", \"b.svg\"]"), []);
    }

    /// A `push` reaches what runs after it, and no other branch of the same `if` or `match`.
    #[test]
    fn path_text_keeps_a_push_out_of_the_other_branches() {
        let compared = "assert_eq!(shown, p.to_string_lossy());";
        let after = |code: &str| in_test(&format!("let mut p = PathBuf::from(&root);\n    {code}"));
        for name in ["\"sub/a.png\"", "reply[\"path\"].as_str().unwrap()"] {
            let other = format!("if web {{\n        p.push({name});\n    }} else {{\n        {compared}\n    }}");
            assert_eq!(after(&other), [], "{name} in the other branch");
            let arm = format!("match web {{\n        true => p.push({name}),\n        false => {{ {compared} }}\n    }}");
            assert_eq!(after(&arm), [], "{name} in the other arm");
            let condition = format!("if web {{\n        p.push({name});\n    }} else if p.to_string_lossy() == shown {{\n        keep();\n    }}");
            assert_eq!(after(&condition), [], "{name} before a later condition");
            let later = format!("if web {{\n        p.push({name});\n    }} else {{\n        p.push(\"a.png\");\n    }}\n    {compared}");
            assert_eq!(after(&later), [(9, "path-text")], "{name} before the comparison");
            let own = format!("if web {{\n        p.push(\"a.png\");\n    }} else {{\n        p.push({name});\n        {compared}\n    }}");
            assert_eq!(after(&own), [(8, "path-text")], "{name} in the same branch");
            let pass = format!(
                "for web in [true, false] {{\n        if web {{\n            p.push({name});\n        }} else {{\n            {compared}\n        }}\n    }}"
            );
            assert_eq!(after(&pass), [(8, "path-text")], "{name} in an earlier pass");
        }
    }

    /// The literal that gives a path its names counts as a part of the hit, and so does each `push` that can.
    #[test]
    fn a_hit_depends_on_the_names_that_a_path_is_joined_with() {
        let compared = "assert_eq!(shown, p.to_string_lossy());";
        let pushed = format!("let suffix = \"sub/a.png\";\n    keep();\n    let mut p = PathBuf::from(&root);\n    p.push(suffix);\n    {compared}");
        assert_eq!(counted(&pushed), [3, 5, 6, 7]);
        let joined = format!("let suffix = \"sub/a.png\";\n    keep();\n    let p = root.join(suffix);\n    {compared}");
        assert_eq!(counted(&joined), [3, 5, 6]);
        let written = format!("let stem = \"sub/a\";\n    keep();\n    let p = root.join(format!(\"{{stem}}.png\"));\n    {compared}");
        assert_eq!(counted(&written), [3, 5, 6]);
        let pushes = "let mut p = PathBuf::from(&root);\n    if web {\n        p.push(first);\n    } else {\n        p.push(second);\n";
        let after = counted(&format!("{pushes}    }}\n    {compared}"));
        assert!(after.contains(&5) && after.contains(&7), "{after:?}");
        let within = counted(&format!("{pushes}        {compared}\n    }}"));
        assert!(!within.contains(&5) && within.contains(&7), "{within:?}");
    }

    /// A path joined with itself comes from each binding once.
    #[test]
    fn a_path_joined_with_itself_names_each_binding_once() {
        let joins = "    let p = p.join(&p);\n".repeat(8);
        let src = format!("#[test]\nfn t() {{\n    let p = root.join(first);\n{joins}    assert_eq!(shown, p.to_string_lossy());\n}}\n");
        let hits = lint_file("crates/x/src/tests.rs", &src, &Ctx::default());
        let hit = hits.iter().find(|hit| hit.rule == Rule::PathText).unwrap();
        assert!(hit.gates.len() < 64, "{} lines for 9 bindings", hit.gates.len());
    }

    /// A text with a separator keeps it in a `format!`.
    #[test]
    fn path_text_follows_a_separator_through_a_format() {
        let named = |stem: &str| {
            in_test(&format!("let stem = {stem};\n    let p = root.join(format!(\"{{stem}}.png\"));\n    assert_eq!(shown, p.to_string_lossy());"))
        };
        for stem in ["\"sub/a\"", "format!(\"sub/{i}\")"] {
            assert_eq!(named(stem), [(5, "path-text")], "{stem}");
        }
        for stem in ["\"a\"", "format!(\"a{i}\")"] {
            assert_eq!(named(stem), [], "{stem}");
        }
        let written = |text: &str| {
            in_test(&format!("let stem = \"sub/a\";\n    let p = root.join(format!({text}));\n    assert_eq!(shown, p.to_string_lossy());"))
        };
        assert_eq!(written("\"{stem:?}.png\""), [(5, "path-text")]);
        assert_eq!(written("\"{{stem}}.png\""), [], "braces that are written");
        assert_eq!(written("\"{stem}.png\", stem = \"b\""), [], "an argument of that name");
    }

    #[test]
    fn path_text_uses_constants_from_the_windows_build() {
        for name in [r#"format!("{STEM}.png")"#, r#"format!("{name}.png", name = STEM)"#, "STEM"] {
            let compared = format!("#[test]\nfn t() {{\n    let p = root.join({name});\n    assert_eq!(shown, p.to_string_lossy());\n}}\n");
            for (off, on) in [("unix", "windows"), ("not(test)", "test")] {
                let check = |disabled, active| {
                    let src =
                        format!("#[cfg({off})]\nconst STEM: &str = \"{disabled}\";\n#[cfg({on})]\nconst STEM: &str = \"{active}\";\n{compared}");
                    hits_in("crates/x/src/tests.rs", &src)
                };
                assert_eq!(check("sub/a", "a"), [], "{off}, {name}");
                assert_eq!(check("a", "sub/a"), [(8, "path-text")], "{on}, {name}");
            }
        }
    }

    #[test]
    fn path_text_uses_the_constant_in_scope_at_the_join() {
        let check = |src: &str| hits_in("crates/x/src/tests.rs", src);
        let declarations = r#"#[cfg(unix)]
const STEM: &str = "a";
mod helper { pub(super) const STEM: &str = "sub/a"; }
#[cfg(windows)]
const STEM: &str = "a";
"#;
        for name in [r#"format!("{STEM}.png")"#, r#"format!("{name}.png", name = STEM)"#, "STEM"] {
            let compared = format!("assert_eq!(shown, root.join({name}).to_string_lossy());");
            let tests = format!(
                "#[test]\nfn t() {{\n    {compared}\n    {{\n        {compared}\n        const STEM: &str = \"sub/b\";\n    }}\n    {compared}\n}}\n"
            );
            assert_eq!(check(&format!("{declarations}{tests}")), [(10, "path-text")], "{name}");

            let imports = r#"mod plain { pub(super) const STEM: &str = "a"; }
mod nested { pub(super) static STEM: &str = "sub/a"; }
#[cfg(unix)]
use plain::STEM;
#[cfg(windows)]
use nested::STEM;
"#;
            let test = format!("#[test]\nfn t() {{\n    {compared}\n}}\n");
            assert_eq!(check(&format!("{imports}{test}")), [(9, "path-text")], "{name}");
        }
        for name in [r#"format!("{}.png", helper::STEM)"#, "helper::STEM"] {
            let test = format!("#[test]\nfn t() {{\n    assert_eq!(shown, root.join({name}).to_string_lossy());\n}}\n");
            assert_eq!(check(&format!("{declarations}{test}")), [(8, "path-text")], "{name}");
        }
    }

    #[test]
    fn path_text_knows_the_constants_of_a_type_and_those_that_a_feature_chooses() {
        let test = |name: &str| format!("#[test]\nfn t() {{\n    assert_eq!(shown, root.join({name}).to_string_lossy());\n}}\n");
        let owned = "impl Plain { const STEM: &str = \"a\"; }\nimpl Kit for Case { const STEM: &str = \"sub/a\"; }\n";
        assert_eq!(hits_in("crates/x/src/tests.rs", &format!("{owned}{}", test("Case::STEM"))), [(5, "path-text")]);
        assert_eq!(hits_in("crates/x/src/tests.rs", &format!("{owned}{}", test("Plain::STEM"))), []);
        let chosen = |one: &str, other: &str| {
            let src = format!(
                "#[cfg(feature = \"web\")]\nconst STEM: &str = \"{one}\";\n#[cfg(not(feature = \"web\"))]\nconst STEM: &str = \"{other}\";\n{}",
                test("STEM")
            );
            hits_in("crates/x/src/tests.rs", &src)
        };
        for (one, other) in [("sub/a", "alt/a"), ("sub/a", "a"), ("a", "sub/a")] {
            assert_eq!(chosen(one, other), [(7, "path-text")], "{one}, {other}");
        }
        assert_eq!(chosen("a", "b"), []);
    }

    #[test]
    fn path_text_follows_a_constant_through_its_aliases() {
        let stem = r#"const STEM: &str = "sub/a.png";"#;
        for (aliases, name, count) in [
            ("const ALIAS: &str = STEM;", "ALIAS", 1),
            ("const N: &str = STEM;", "N", 1),
            ("const ALIAS: &str = OTHER; const OTHER: &str = (STEM);", "ALIAS", 1),
            ("static ALIAS: &&str = &STEM;", "ALIAS", 1),
            ("const FILES: &[&str] = &[\"b.png\", STEM];", "FILES[1]", 1),
            ("mod names { pub(super) const OTHER: &str = super::STEM; } const ALIAS: &str = names::OTHER;", "ALIAS", 1),
            ("impl Case { const OWN: &str = STEM; const ALIAS: &str = Self::OWN; }", "Case::ALIAS", 1),
            ("const ALIAS: &str = STEM;", "format!(\"{ALIAS}.bak\")", 1),
            // A number that comes from the text holds no separator.
            ("const SIZE: usize = STEM.len();", "format!(\"{SIZE}.png\")", 0),
            // Names that lead back to themselves end the search.
            ("const ALIAS: &str = OTHER; const OTHER: &str = ALIAS;", "ALIAS", 0),
        ] {
            let check = |stem: &str| {
                let test = format!("#[test]\nfn t() {{\n    assert_eq!(shown, root.join({name}).to_string_lossy());\n}}\n");
                hits_in("crates/x/src/tests.rs", &format!("{stem} {aliases}\n{test}"))
            };
            assert_eq!(check(stem), vec![(4, "path-text"); count], "{aliases}, {name}");
            assert_eq!(check(&stem.replace("sub/", "")), [], "{aliases}, {name}");
        }
    }

    #[test]
    fn a_hit_depends_on_the_constant_behind_an_alias() {
        let src = "const STEM: &str = \"sub/a.png\";\nconst ALIAS: &str = STEM;\nconst OTHER: &str = \"b\";\n#[test]\nfn t() {\n    assert_eq!(shown, root.join(ALIAS).to_string_lossy());\n}\n";
        let hits = lint_file("crates/x/src/tests.rs", src, &Ctx::default());
        let hit = hits.iter().find(|hit| hit.rule == Rule::PathText).unwrap();
        let counted: Vec<usize> = (1..=3).filter(|&line| touches(hit, Some(&[line].into()))).collect();
        assert_eq!(counted, [1, 2]);
    }

    #[test]
    fn path_text_counts_changes_to_the_constant_that_supplies_a_separator() {
        for name in [r#"format!("{STEM}.png")"#, r#"format!("{name}.png", name = STEM)"#, "STEM"] {
            let src = format!(
                "#[cfg(windows)]\nconst STEM: &str =\n    \"sub/a\";\nconst OTHER: &str = \"unused\";\n#[test]\nfn t() {{\n    let p = root.join({name});\n    assert_eq!(shown, p.to_string_lossy());\n}}\n"
            );
            assert_eq!(hits_in("crates/x/src/tests.rs", &src.replace("sub/a", "a")), [], "{name}");
            let hits = lint_file("crates/x/src/tests.rs", &src, &Ctx::default());
            let hit = hits.iter().find(|hit| hit.rule == Rule::PathText).unwrap();
            for line in [1, 2, 3] {
                assert!(touches(hit, Some(&[line].into())), "{name}, line {line}");
            }
            assert!(!touches(hit, Some(&[4].into())), "{name}");
        }
    }

    #[test]
    fn format_rules_give_raw_named_arguments_precedence_over_captures() {
        assert_eq!(
            in_test(r#"let stem = "sub/a"; let p = root.join(format!("{stem}.png", r#stem = "b")); assert_eq!(shown, p.to_string_lossy());"#),
            []
        );
        assert_eq!(in_test(r#"let stem = dir.display(); format!("{stem}/a.png", r#stem = "b");"#), []);
        assert_eq!(in_test(r#"let stem = "b"; format!("{stem}/a.png", r#stem = dir.display());"#), [(3, "path-format")]);
    }

    /// A name means what the innermost closure, loop or `let` around it gives it, however the closure is written.
    #[test]
    fn path_text_takes_the_name_that_is_in_force() {
        let names = "let names: Vec<&str> = reply[\"files\"].as_array().unwrap().iter().filter_map(|f| f.as_str()).collect();\n    ";
        let hit = [(4, "path-text")];
        for closure in [
            "|n| root.join(n).display().to_string()",
            "|&n| root.join(n).display().to_string()",
            "move |n: &str| { let p = root.join(n); p.display().to_string() }",
        ] {
            assert_eq!(in_test(&format!("{names}assert_eq!(written, names.iter().map({closure}).collect::<Vec<_>>());")), hit, "{closure}");
            assert_eq!(in_test(&format!("{names}assert_eq!(written, [\"a.svg\"].iter().map({closure}).collect::<Vec<_>>());")), [], "{closure}");
        }
        let inner = "for n in &names {\n        for n in [\"a.svg\"] {\n            assert_eq!(shown, root.join(n).to_string_lossy());\n        }\n        assert_eq!(shown, root.join(n).to_string_lossy());\n    }";
        assert_eq!(in_test(&format!("{names}{inner}")), [(8, "path-text")]);
        let bound = "for n in &names {\n        let n = \"a.svg\";\n        assert_eq!(shown, root.join(n).to_string_lossy());\n    }";
        assert_eq!(in_test(&format!("{names}{bound}")), []);
        for list in ["[]", "[\"a.svg\"]", "0..3"] {
            let each = format!("for n in {list} {{\n        assert_eq!(shown, root.join(format!(\"{{n}}\")).to_string_lossy());\n    }}");
            assert_eq!(in_test(&each), [], "{list}");
        }
    }

    /// The code that reads and writes files can compare a text that it was given.
    #[test]
    fn path_text_follows_lists_in_tests_only() {
        let src =
            "fn other(t: &str) -> Option<String> {\n    real(t).map(|real| plain(real).to_string_lossy().into_owned()).filter(|real| real != t)\n}\n";
        assert_eq!(hits_in("crates/engine/src/file_access.rs", src), []);
    }

    /// The text of `portable_path` has `/` on Windows too, so the other side needs it as well.
    #[test]
    fn path_text_reports_a_comparison_with_one_side_from_the_shared_function() {
        for other in ["reply[\"path\"]", "q.to_string_lossy()", "reply[\"path\"].as_str().unwrap()"] {
            assert_eq!(in_test(&format!("assert_eq!({other}, portable_path(&p));")), [(3, "path-text")], "{other}");
            assert_eq!(in_test(&format!("assert_ne!(portable_path(&p), {other});")), [(3, "path-text")], "{other}");
        }
        for other in ["portable_path(reply[\"path\"].as_str().unwrap())", "vectorcraft_testkit::portable_path(q)", "\"sub/a.svg\"", "want"] {
            assert_eq!(in_test(&format!("assert_eq!({other}, portable_path(root.join(reply[\"name\"].as_str().unwrap())));")), [], "{other}");
        }
        let lists = "let want: Vec<String> = paths.iter().map(portable_path).collect();\n    assert_eq!(reply[\"files\"], json!(want));";
        assert_eq!(in_test(lists), [(4, "path-text")], "a list of them");
    }

    #[test]
    fn path_text_follows_the_shared_function_into_a_list_that_a_test_fills() {
        for (list, add) in [
            ("vec![]", "push(portable_path(&p))"),
            ("Vec::new()", "push(portable_path(&p))"),
            ("vec![]", "insert(0, portable_path(&p))"),
            ("BTreeSet::new()", "insert(portable_path(&p))"),
            ("BTreeMap::new()", "insert(portable_path(&p), 3)"),
        ] {
            let filled = |other: &str| in_test(&format!("let mut xs = {list};\n    xs.{add};\n    assert_eq!({other}, json!(xs));"));
            assert_eq!(filled("reply[\"files\"]"), [(5, "path-text")], "{list}, {add}");
            assert_eq!(filled("json!([portable_path(&q)])"), [], "{list}, {add}");
        }
    }

    /// A path that a method takes out of a list changes as a path, and the list that a method gives back does not.
    #[test]
    fn path_text_follows_one_item_of_a_list() {
        let pushed = |item: &str| {
            in_test(&format!("let mut p = [PathBuf::from(\"out\")]{item};\n    p.push(\"sub/a.png\");\n    assert_eq!(shown, p.to_string_lossy());"))
        };
        for item in ["[0]", ".first().unwrap().clone()", ".last().cloned().unwrap()", ".into_iter().next().unwrap()"] {
            assert_eq!(pushed(item), [(5, "path-text")], "{item}");
        }
        let text =
            |item: &str| in_test(&format!("let text = vec![root.join(\"sub/a.png\").display().to_string()]{item};\n    assert_eq!(shown, text);"));
        for item in ["", ".first().unwrap()", ".iter().rev().next().unwrap()"] {
            assert_eq!(text(item), [(4, "path-text")], "{item}");
        }
        let names = |from: &str| {
            in_test(&format!(
                "let mut names = [\"a.svg\"]{from};\n    names.push(\"sub/b.svg\");\n    for n in names {{\n        assert_eq!(shown, root.join(n).to_string_lossy());\n    }}"
            ))
        };
        assert_eq!(names(".to_vec()"), [(6, "path-text")]);
    }

    /// Two lists are compared by the places of their items, also when a local has one of them.
    #[test]
    fn path_text_compares_the_items_of_a_list_in_a_local() {
        let (same, mixed) = ("[portable_path(&p), q.to_string_lossy().into_owned()]", "[portable_path(&p), portable_path(&q)]");
        let other = "[portable_path(&r), s.to_string_lossy().into_owned()]";
        let hit = [(4, "path-text")];
        for (list, compared) in [
            (same.to_owned(), "actual"),
            (same.to_owned(), "&actual"),
            (same.to_owned(), "actual.clone()"),
            (format!("vec!{same}"), "actual"),
            (format!("json!({same})"), "actual"),
            (format!("json!({same})"), "json!(actual)"),
            (format!("if web {{ {same} }} else {{ {other} }}"), "actual"),
        ] {
            let against = |want: &str| in_test(&format!("let actual = {list};\n    assert_eq!({compared}, {want});"));
            assert_eq!(against(other), [], "{list}, {compared}");
            assert_eq!(against(&format!("vec!{other}")), [], "{list}, {compared}");
            assert_eq!(against(mixed), hit, "{list}, {compared}");
        }
        let both = |want: &str| in_test(&format!("let (actual, want) = ({same}, {want});\n    assert_eq!(actual, want);"));
        assert_eq!(both(other), []);
        assert_eq!(both(mixed), hit);
        let pair = |want: &str| in_test(&format!("let actual = (reply[\"path\"].as_str().unwrap(), 3);\n    assert_eq!(actual, {want});"));
        assert_eq!(pair("(portable_path(&q), 3)"), hit);
        assert_eq!(pair("(name, size(&portable_path(&q)))"), []);
        // The places are not known after another item comes in, or in another order.
        for change in ["actual.insert(0, portable_path(&s));", "actual.push(portable_path(&s));"] {
            let changed = format!("let mut actual = vec!{same}; {change}\n    assert_eq!(actual, [portable_path(&q), portable_path(&r)]);");
            assert_eq!(in_test(&changed), hit, "{change}");
        }
        for (change, hits) in [
            ("actual.reverse();", vec![(5, "path-text")]),
            ("if web { actual.swap(0, 1); }", vec![(5, "path-text")]),
            ("actual[1] = portable_path(&s);", vec![(5, "path-text")]),
            ("turn(&mut actual);", vec![(5, "path-text")]),
            ("let first = actual.get_mut(0).unwrap(); *first = s.display().to_string();", vec![(5, "path-text")]),
            ("let mut turn = || actual.reverse(); turn();", vec![(5, "path-text")]),
            ("run(|| actual.reverse());", vec![(5, "path-text")]),
            ("keep(&actual);", vec![]),
            ("keep(actual.len());", vec![]),
            // Code that does not run on Windows or at all, and another value of the name.
            ("if cfg!(unix) { actual.reverse(); }", vec![]),
            ("let _turn = || actual.reverse();", vec![]),
            ("let turn = || actual.reverse(); drop(turn);", vec![]),
            ("{ let mut actual = names(); actual.reverse(); }", vec![]),
            ("fn turn(actual: &mut [String]) { actual.reverse(); }", vec![]),
            ("reply.actual.reverse();", vec![]),
        ] {
            let changed = format!("let mut actual = {same};\n    {change}\n    assert_eq!(actual, {other});");
            assert_eq!(in_test(&changed), hits, "{change}");
        }
        // The list is a local of a closure, which returns it.
        for (change, hits) in [
            ("actual.reverse();", vec![(8, "path-text")]),
            ("actual[1] = portable_path(&s);", vec![(8, "path-text")]),
            ("keep(&actual);", vec![]),
            ("if cfg!(unix) { actual.reverse(); }", vec![]),
            ("{ let mut actual = names(); actual.reverse(); }", vec![]),
            ("fn turn(actual: &mut [String]) { actual.reverse(); }", vec![]),
        ] {
            let list = format!("let mut actual = {same};\n        {change}\n        actual");
            let changed = format!("let got = Some(p).map(|p| {{\n        {list}\n    }});\n    assert_eq!(got, Some({other}));");
            assert_eq!(in_test(&changed), hits, "{change}");
        }
        let turned = format!("let actual: Vec<_> = {same}.into_iter().rev().collect();\n    assert_eq!(actual, {other});");
        assert_eq!(in_test(&turned), hit);
        let beside = format!("let mut actual = {same};\n    if web {{ actual.reverse(); }} else {{ assert_eq!(actual, {other}); }}");
        assert_eq!(in_test(&beside), [], "the change is in the other branch");
    }

    /// The code that changes the places of the items counts as a part of the hit, and so does what runs it.
    #[test]
    fn a_hit_depends_on_the_change_of_a_list() {
        for (change, lines) in [
            ("keep();\n    actual.reverse();\n    keep();", vec![3, 5, 7]),
            ("let mut turn = || actual.reverse();\n    keep();\n    turn();", vec![3, 4, 6, 7]),
            ("if web {\n        actual.reverse();\n    }", vec![3, 4, 5, 7]),
            ("keep();\n    if cfg!(unix) { actual.reverse(); }\n    actual.swap(0, 1);", vec![3, 6, 7]),
        ] {
            let list = "let mut actual = [portable_path(&p), q.to_string_lossy().into_owned()];";
            let compared = "assert_eq!(actual, [portable_path(&r), s.to_string_lossy().into_owned()]);";
            assert_eq!(counted(&format!("{list}\n    {change}\n    {compared}")), lines, "{change}");
        }
    }

    /// A tuple in a tuple or a list is compared item by item, also when a local has the outer one.
    #[test]
    fn path_text_compares_the_items_of_a_tuple_in_a_local() {
        let reply = "reply[\"path\"].as_str().unwrap().to_owned()";
        for (list, want, hits) in [
            (format!("(({reply}, 3), 4)"), "((portable_path(&p), 3), 4)", vec![(4, "path-text")]),
            (format!("(({reply}, 3), 4)"), "((name, 3), size(&portable_path(&p)))", vec![]),
            (format!("(4, (3, ({reply}, 2)))"), "(4, (3, (portable_path(&p), 2)))", vec![(4, "path-text")]),
            (format!("vec![({reply}, 3)]"), "[(portable_path(&p), 3)]", vec![(4, "path-text")]),
            (format!("[({reply}, portable_path(&q))]"), "[(name, portable_path(&p))]", vec![]),
        ] {
            assert_eq!(in_test(&format!("let actual = {list};\n    assert_eq!(actual, {want});")), hits, "{list}, {want}");
        }
    }

    /// The comma in `(value,)` makes a tuple with one item, which `(value)` is not.
    #[test]
    fn path_text_keeps_a_tuple_with_one_item_apart_from_a_group() {
        let raw = "q.to_string_lossy().into_owned()";
        let both = format!("[portable_path(&p), {raw}]");
        for (text, want, hits) in [
            (format!("({both},)"), format!("({both},)"), vec![]),
            (format!("({both})"), both.clone(), vec![]),
            (format!("(({both},), 3)"), format!("(({both},), 3)"), vec![]),
            (format!("({raw},)"), "(portable_path(&p),)".to_owned(), vec![(4, "path-text")]),
            (format!("({raw})"), "portable_path(&p)".to_owned(), vec![(4, "path-text")]),
        ] {
            assert_eq!(in_test(&format!("let actual = {text};\n    assert_eq!(actual, {want});")), hits, "{text}, {want}");
        }
        // The comma after the argument of a call makes no tuple.
        let pushed = "let mut paths = vec![];\n    paths.push(root.join(\"sub/a.png\"),);\n    assert_eq!(shown, paths[0].to_string_lossy());";
        assert_eq!(in_test(pushed), [(5, "path-text")]);
    }

    /// A side that is from `portable_path` in one case only is not the same on every system.
    #[test]
    fn path_text_reports_a_side_that_is_only_in_part_from_the_shared_function() {
        let raw = "q.to_string_lossy().into_owned()";
        for text in [
            format!("if web {{ portable_path(&p) }} else {{ {raw} }}"),
            format!("if web {{ {raw} }} else {{ portable_path(&p) }}"),
            "if web { portable_path(&p) } else { reply[\"path\"].as_str().unwrap().to_owned() }".to_owned(),
            format!("vec![portable_path(&p), {raw}]"),
            "vec![portable_path(&p), reply[\"path\"].as_str().unwrap().to_owned()]".to_owned(),
        ] {
            let compared = format!("let text = {text};\n    assert_eq!(text, portable_path(&q));");
            assert_eq!(in_test(&compared), [(4, "path-text")], "{text}");
        }
        for list in [format!("[portable_path(&p), {raw}]"), format!("&[{raw}, portable_path(&p)]"), format!("vec![{raw}, portable_path(&p)]")] {
            assert_eq!(in_test(&format!("assert_eq!({list}, want.map(portable_path));")), [(3, "path-text")], "{list}");
        }
        for (left, right, hits) in [
            (format!("[portable_path(&p), {raw}]"), "[portable_path(&q), r.to_string_lossy().into_owned()]", vec![]),
            (format!("(portable_path(&p), {raw})"), "(portable_path(&q), reply[\"name\"].as_str().unwrap())", vec![]),
            (format!("vec![{raw}, portable_path(&p)]"), "&[portable_path(&q), portable_path(&r)]", vec![(3, "path-text")]),
            (format!("({raw}, 3)"), "(portable_path(&q), 3)", vec![(3, "path-text")]),
        ] {
            assert_eq!(in_test(&format!("assert_eq!({left}, {right});")), hits, "{left}, {right}");
        }
        let branches = |one: &str, other: &str| in_test(&format!("assert_eq!(if web {{ {one} }} else {{ {other} }}, portable_path(&r));"));
        assert_eq!(branches("portable_path(&p)", raw), [(3, "path-text")], "one branch");
        assert_eq!(branches(raw, raw), [(3, "path-text")], "neither branch");
        assert_eq!(branches("portable_path(&p)", "portable_path(&q)"), [], "both branches");
        let filled = format!("let mut xs = vec![portable_path(&p)];\n    xs.push({raw});\n    assert_eq!(xs, [portable_path(&q)]);");
        assert_eq!(in_test(&filled), [(5, "path-text")], "a list that the test fills");
        // The parts of a tuple are compared each with its own, and both branches can be from the function.
        for text in [
            "(portable_path(&p), reply[\"name\"].as_str().unwrap())",
            "(portable_path(&p), q.to_string_lossy().into_owned())",
            "json!([portable_path(&p), reply[\"name\"]])",
            "json!([{\"row\": {\"cells\": [portable_path(&p), reply[\"name\"]]}}])",
            "if web { portable_path(&p) } else { portable_path(&q) }",
            "if cfg!(windows) { portable_path(&p) } else { q.to_string_lossy().into_owned() }",
        ] {
            let compared = format!("let text = {text};\n    assert_eq!(text, (portable_path(&q), name));");
            assert_eq!(in_test(&compared), [], "{text}");
        }
    }

    #[test]
    fn path_text_leaves_out_predicates_on_one_literal_name() {
        for method in ["contains", "ends_with", "starts_with", "eq"] {
            let assertion = |arg| format!("assert_eq!(expected, base.join(\"sub/a.png\").to_string_lossy().{method}({arg}));");
            assert_eq!(in_test(&assertion("\"a.png\"")), [], "{method}");
            assert_eq!(in_test(&assertion("\"sub/a.png\"")), [(3, "path-text")], "{method}");
            assert_eq!(in_test(&assertion("name")), [(3, "path-text")], "{method}");
        }
    }

    #[test]
    fn path_text_reports_the_text_of_a_path_beside_a_literal_of_several_names() {
        let hit = [(3, "path-text")];
        assert_eq!(in_test("assert_eq!(path.display().to_string(), \"sub/a.png\");"), hit);
        assert_eq!(in_test("assert!(path.to_string_lossy().ends_with(\"sub/a.png\"));"), hit);
        assert_eq!(in_test("assert_eq!(path.display().to_string(), \"a.png\");"), []);
        assert_eq!(in_test("assert!(path.ends_with(\"sub/a.png\"));"), [], "Path::ends_with compares names");
        assert_eq!(in_test("assert_eq!(url, \"https://a.example/b/c\"); assert_eq!(p.to_str(), other);"), []);
        assert_eq!(in_test("assert_eq!(names, [\"/tmp/site/a.css\", png.to_str().unwrap()]);"), [], "another item of the list");
        assert_eq!(in_test("assert!(svg.contains(\"data:image/png;base64,\") && !svg.contains(&photo.display().to_string()));"), [], "not a path");
    }

    #[test]
    fn path_text_pairs_a_literal_with_path_text_in_the_same_clause() {
        assert_eq!(in_test("assert!(path.to_str() == expected && mime == \"image/png\");"), []);
        assert_eq!(in_test("assert!(mime == \"image/png\" || path.to_str() == expected);"), []);
        assert_eq!(in_test("assert!(ready && path.to_string_lossy().ends_with(\"sub/a.png\"));"), [(3, "path-text")]);
        assert_eq!(in_test("assert!(path.to_string_lossy().ends_with((ready && saved, \"sub/a.png\").1));"), [(3, "path-text")]);
    }

    #[test]
    fn to_str_requires_a_known_path() {
        assert_eq!(in_test("assert_eq!(content_type.to_str().unwrap(), \"image/png\");"), []);
        assert_eq!(in_test("run(&format!(\"{}/a.png\", content_type.to_str().unwrap()));"), []);
        assert_eq!(in_test("run(dir.canonicalize().unwrap().to_str());"), [(3, "verbatim-path")]);
    }

    #[test]
    fn as_os_str_preserves_what_is_known_about_a_path_or_name() {
        assert_eq!(in_test("assert_eq!(actual, base.join(\"sub/a.png\").as_os_str().to_string_lossy());"), [(3, "path-text")]);
        assert_eq!(in_test("run(dir.canonicalize().unwrap().as_os_str().to_string_lossy());"), [(3, "verbatim-path")]);
        assert_eq!(in_test("assert_eq!(actual, path.file_name().unwrap().as_os_str().to_string_lossy());"), []);
    }

    #[test]
    fn path_text_reports_equality_of_the_text_of_paths_in_file_code() {
        let same = |op: &str| format!("fn same(a: &Path, b: &Path) -> bool {{\n    {op}\n}}\n");
        let file = "crates/engine/src/file_access.rs";
        assert_eq!(hits_in(file, &same("a.to_string_lossy() == b.to_string_lossy()")), [(2, "path-text")]);
        assert_eq!(hits_in(file, &same("text != &*b.to_string_lossy()")), [(2, "path-text")]);
        assert_eq!(hits_in(file, &same("a == b")), []);
        for literal in ["a.to_str() == Some(\"-\")", "Some(\"-\") == a.to_str()", "\"-\" != a.to_string_lossy()"] {
            assert_eq!(hits_in(file, &same(literal)), [], "{literal}");
        }
        assert_eq!(hits_in(file, &same("run(\"-\") == a.to_string_lossy()")), [(2, "path-text")], "a call");
        assert_eq!(hits_in(file, &same("a.file_name().unwrap().to_string_lossy() == name")), [], "one name");
        for method in ["file_name", "file_stem", "extension"] {
            for fallback in [
                r#"unwrap_or(OsStr::new("unknown"))"#,
                r#"unwrap_or(std::ffi::OsStr::new(r"unknown"))"#,
                r#"unwrap_or_else(|| OsStr::new("unknown"))"#,
                r#"unwrap_or_else(|| { OsStr::new("unknown") })"#,
                r#"unwrap_or_else(|| { let n = OsStr::new("unknown"); n })"#,
                r#"map(|n| n.to_owned()).unwrap_or(OsString::from("unknown"))"#,
                r#"unwrap_or_else(|| b.file_name().unwrap())"#,
            ] {
                let expr = format!("a.{method}().{fallback}.to_string_lossy() == name");
                assert_eq!(hits_in(file, &same(&expr)), [], "{expr}");
            }
            for fallback in [
                r#"unwrap_or(OsStr::new("dir/name"))"#,
                r#"unwrap_or_else(|| OsStr::new("dir\\name"))"#,
                r#"unwrap_or_else(|| OsStr::new("dir\u{2f}name"))"#,
                r#"unwrap_or_else(|| unknown())"#,
                r#"unwrap_or_else(|| b.as_os_str())"#,
            ] {
                let expr = format!("a.{method}().{fallback}.to_string_lossy() == name");
                assert_eq!(hits_in(file, &same(&expr)), [(2, "path-text")], "{expr}");
            }
        }
        for fallback in [r#"unwrap_or("unknown")"#, r#"unwrap_or_else(|| { "unknown" })"#] {
            let expr = format!("a.file_name().unwrap().to_str().{fallback} == name");
            assert_eq!(hits_in(file, &same(&expr)), [], "{expr}");
        }
        for expr in [
            r#"a.unwrap_or(OsStr::new("unknown")).to_string_lossy() == name"#,
            r#"a.file_name().unwrap_or(Path::new("unknown").as_os_str()).to_string_lossy() == name"#,
        ] {
            assert_eq!(hits_in(file, &same(expr)), [(2, "path-text")], "{expr}");
        }
        assert_eq!(hits_in("crates/engine/src/cmd/path.rs", &same("a.to_string_lossy() == b.to_string_lossy()")), [], "other code");
    }

    #[test]
    fn path_text_equality_exempts_raw_string_literals() {
        let file = "crates/engine/src/file_access.rs";
        let same = |expr| format!("fn same(a: &Path) -> bool {{\n    {expr}\n}}\n");
        for expr in [
            r##"a.to_str() == Some(r"-")"##,
            r##"Some(r#"-"#) == a.to_str()"##,
            r##"a.to_string_lossy() != r#"-"#"##,
            r##"r#"-"# != a.to_string_lossy()"##,
        ] {
            assert_eq!(hits_in(file, &same(expr)), [], "{expr}");
        }
        for expr in [r#"run(r"-") == a.to_string_lossy()"#, r#"a.to_string_lossy() == run(r"-")"#] {
            assert_eq!(hits_in(file, &same(expr)), [(2, "path-text")], "{expr}");
        }
    }

    #[test]
    fn path_text_equality_distinguishes_a_local_name_from_a_local_path() {
        let file = "crates/engine/src/file_access.rs";
        let same = |expr| format!("fn same(p: &Path, text: &str) -> bool {{\n    let n = {expr};\n    n.to_string_lossy() == text\n}}\n");
        assert_eq!(hits_in(file, &same("p.file_name().unwrap()")), []);
        assert_eq!(hits_in(file, &same("p")), [(3, "path-text")]);
    }

    #[test]
    fn path_text_equality_counts_changes_to_both_bindings() {
        let src = concat!(
            "fn same() -> bool {\n",
            "    let a = PathBuf::from(\"a\");\n    before();\n",
            "    let b = PathBuf::from(\"b\");\n    before();\n",
            "    a.to_string_lossy() == b.to_string_lossy()\n}\n",
        );
        let found = lint_file("crates/engine/src/file_access.rs", src, &Ctx::default());
        let hit = found.iter().find(|h| h.rule == Rule::PathText).unwrap();
        assert_eq!(hit.line, 6);
        let changed: Vec<_> = (1..=7).filter(|&line| touches(hit, Some(&[line].into_iter().collect()))).collect();
        assert_eq!(changed, [2, 4, 6]);
    }

    #[test]
    fn to_str_reads_declared_path_parameters() {
        let file = "crates/engine/src/file_access.rs";
        assert_eq!(hits_in(file, "fn same(a: &Path, b: &Path) -> bool { a.to_str() == b.to_str() }"), [(1, "path-text")]);
        for prefix in ["", "std::path::"] {
            for (ty, receiver) in [
                (format!("&{prefix}Path"), "a"),
                (format!("{prefix}PathBuf"), "a"),
                (format!("&{prefix}PathBuf"), "a.as_os_str()"),
                (format!("impl AsRef<{prefix}Path>"), "a.as_ref()"),
            ] {
                let src = format!("fn same<T: Fn()>(a: {ty}, text: Option<&str>) -> bool {{\n    {receiver}.to_str() == text\n}}");
                assert_eq!(hits_in(file, &src), [(2, "path-text")], "{ty}");
            }
        }
        for accessor in ["file_name", "file_stem", "extension"] {
            let src = format!("fn same(a: &Path, text: Option<&str>) -> bool {{ a.{accessor}().unwrap().to_str() == text }}");
            assert_eq!(hits_in(file, &src), [], "{accessor}");
        }
    }

    #[test]
    fn to_str_reads_constructed_paths_and_locals() {
        let file = "crates/engine/src/file_access.rs";
        let same = |body| format!("fn same(a: &Path, text: Option<&str>) -> bool {{\n    {body}\n}}");
        assert_eq!(hits_in(file, &same("Path::new(\"input\").to_str() == text")), [(2, "path-text")]);
        let body = "let path = std::path::PathBuf::from(\"input\");\n    let alias = &path;\n    alias.to_str() == text";
        assert_eq!(hits_in(file, &same(body)), [(4, "path-text")]);
        assert_eq!(hits_in(file, &same("let alias = a;\n    alias.to_str() == text")), [(3, "path-text")]);
        assert_eq!(hits_in(file, &same("let a = header();\n    a.to_str() == text")), []);
    }

    #[test]
    fn path_text_equality_covers_the_multiline_operand() {
        let file = "crates/engine/src/file_access.rs";
        for (src, span, changed) in [
            ("fn same(a: &Path) -> bool {\n    a\n        .to_string_lossy()\n        == other\n}\n", (2, 4), 3),
            ("fn same(b: &Path) -> bool {\n    other !=\n        b\n            .to_string_lossy()\n}\n", (2, 4), 4),
        ] {
            let found = lint_file(file, src, &Ctx::default());
            let hit = found.iter().find(|h| h.rule == Rule::PathText).unwrap();
            assert_eq!((hit.first, hit.last), span);
            assert!(touches(hit, Some(&[changed].into_iter().collect())));
        }
    }

    #[test]
    fn path_text_equality_covers_the_other_operand() {
        let file = "crates/engine/src/file_access.rs";
        for (expr, span, changed) in [
            ("a.to_string_lossy() ==\n        other;", (3, 4), 4),
            ("other\n        != b.to_string_lossy();", (3, 4), 3),
            ("run(\n        a.to_string_lossy() ==\n        pick(x,\n            y),\n        ready(),\n    );", (4, 6), 6),
            ("run(\n        ready(),\n        pick(x,\n            y) != b.to_string_lossy()\n    );", (5, 6), 5),
            ("if a.to_string_lossy() ==\n        other\n        && ready()\n    {}", (3, 4), 4),
            ("if ready()\n        || other\n        != b.to_string_lossy()\n    {}", (4, 5), 4),
            ("if a.to_string_lossy() !=\n        other\n    {\n        run();\n    }", (3, 4), 4),
            ("run((a.to_string_lossy() ==\n        other\n    )\n        .then(run));", (3, 4), 4),
        ] {
            let src = format!("fn same() {{\n    before();\n    {expr}\n    after();\n}}\n");
            let found = lint_file(file, &src, &Ctx::default());
            let hit = found.iter().find(|h| h.rule == Rule::PathText).unwrap();
            assert_eq!((hit.first, hit.last), span, "{expr}");
            assert!(touches(hit, Some(&[changed].into_iter().collect())), "{expr}");
        }
    }

    #[test]
    fn path_format_reports_a_separator_written_after_the_text_of_a_path() {
        let hit = [(3, "path-format")];
        assert_eq!(in_test("save(&format!(\"{}/a.png\", dir.display()));"), hit);
        assert_eq!(in_test("save(&format!(\"{0}/sub/{1}\", dir.to_string_lossy(), n));"), hit);
        assert_eq!(in_test("save(&format!(\"{n}: {}/a.png\", dir.display()));"), hit);
        assert_eq!(in_test("let d = dir.display();\n    save(&format!(\"{d}/a.png\"));"), [(4, "path-format")]);
        assert_eq!(in_test("save(&format!(r\"{}/a.png\", dir.display()));"), hit, "a raw string");
        let lines = lint_file(
            "crates/x/src/tests.rs",
            "#[test]\nfn t() {\n    let p = format!(\n        \"{}/a\",\n        d.display(),\n    );\n    run(p);\n}\n",
            &Ctx::default(),
        );
        let format = lines.iter().find(|h| h.rule == Rule::PathFormat).unwrap();
        assert_eq!((format.first, format.last), (3, 5), "a change to an argument counts");
        assert_eq!(in_test("save(&format!(\"{}/{}\", width, dir.display()));"), [], "the path comes last");
        assert_eq!(in_test("save(&format!(\"{}\\r\", dir.display()));"), []);
        assert_eq!(in_test("save(&format!(\"<a href=\\\"{}\\\"/>\", dir.display()));"), [], "markup");
        assert_eq!(in_test("save(&format!(\"{{}}/{}\", dir.display()));"), [], "escaped braces");
        assert_eq!(in_test("save(&dir.join(\"a.png\"));"), []);
        let file = "crates/ui-egui/src/io/save.rs";
        assert_eq!(hits_in(file, "fn at(dir: &Path) -> String {\n    format!(\"{}/a.png\", dir.display())\n}\n"), [(2, "path-format")]);
    }

    #[test]
    fn path_rules_decode_slashes_in_ordinary_literals() {
        for slash in [r"\x2f", r"\u{2f}"] {
            let format = |r| format!(r#"save(&format!({r}"{{}}{slash}a.png", dir.display()));"#);
            assert_eq!(in_test(&format("")), [(3, "path-format")], "{slash}");
            assert_eq!(in_test(&format("r")), [], "{slash}");

            let join = |r| format!(r#"assert_eq!(actual, dir.join({r}"sub{slash}a.png").to_string_lossy());"#);
            assert_eq!(in_test(&join("")), [(3, "path-text")], "{slash}");
            assert_eq!(in_test(&join("r")), [], "{slash}");
        }
    }

    #[test]
    fn path_format_resolves_explicit_named_arguments() {
        let hit = [(3, "path-format")];
        assert_eq!(in_test("save(&format!(\"{root}/a.png\", root = dir.display()));"), hit);
        assert_eq!(in_test("let root = dir.display();\n    save(&format!(\"{root}/a.png\", root = label));"), []);
        assert_eq!(in_test("save(&format!(\"{label}: {}/a.png\", dir.display(), label = name));"), hit);
        assert_eq!(in_test("save(&format!(\"{0}: {1}/a.png\", label, root = dir.display()));"), hit);
    }

    #[test]
    fn verbatim_path_reports_the_text_of_a_path_from_canonicalize() {
        let hit = [(3, "verbatim-path")];
        assert_eq!(in_test("run(&std::fs::canonicalize(&dir).unwrap().to_string_lossy());"), hit);
        let local = |made: &str| format!("let base = {made};\n    let data = base.join(\"data.txt\");\n    let path = data.to_string_lossy();");
        assert_eq!(in_test(&local("std::fs::canonicalize(&dir).unwrap()")), [(5, "verbatim-path")]);
        assert_eq!(in_test(&local("dir.canonicalize().expect(\"a folder\")")), [(5, "verbatim-path")]);
        assert_eq!(in_test(&local("dir.canonicalize().map_err(|e| e.to_string()).unwrap()")), [(5, "verbatim-path")]);
        assert_eq!(in_test(&local("findfiles::plain(std::fs::canonicalize(&dir).unwrap())")), []);
        assert_eq!(in_test(&local("findfiles::real_path(&dir).unwrap()")), []);
        assert_eq!(in_test("run(dir.canonicalize().map(|p| p.to_string_lossy().into_owned()));"), hit, "the path in a Result");
        assert_eq!(in_test("run(dir.canonicalize().map(findfiles::plain).map(|p| p.to_string_lossy().into_owned()));"), []);
        assert_eq!(in_test("assert_eq!(p.canonicalize().unwrap(), dir.canonicalize().unwrap());"), [], "two real paths");
        assert_eq!(in_test("let key = hash(real.canonicalize().unwrap().to_string_lossy().as_bytes());"), [], "bytes to hash");
        assert_eq!(in_test("run(&plain_path(&dir.canonicalize().unwrap().to_string_lossy()));"), []);
    }

    #[test]
    fn verbatim_path_follows_assignments_through_plain_blocks() {
        let body = |binding| {
            format!(
                "let mut p = std::fs::canonicalize(\".\").unwrap();\n    {{ {binding}p = PathBuf::from(\"relative\"); }}\n    p.to_string_lossy();"
            )
        };
        assert_eq!(in_test(&body("")), []);
        assert_eq!(in_test(&body("let ")), [(5, "verbatim-path")]);
    }

    #[test]
    fn verbatim_path_reports_a_canonical_path_with_a_fallback() {
        let hit = [(3, "verbatim-path")];
        assert_eq!(in_test("run(dir.canonicalize().unwrap_or(dir.to_path_buf()).to_string_lossy());"), hit);
        assert_eq!(in_test("run(dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf()).to_string_lossy());"), hit);
    }

    #[test]
    fn verbatim_path_covers_the_chain_up_to_the_conversion() {
        let file = "crates/x/src/tests.rs";
        let test =
            |call: &str, allow: &str| format!("#[test]\nfn t() {{\n    {call}(dir)\n        .unwrap()\n{allow}        .to_string_lossy();\n}}\n");
        assert_eq!(hits_in(file, &test("real_path", "")), []);
        let src = test("std::fs::canonicalize", "");
        let found = lint_file(file, &src, &Ctx::default());
        let hit = found.iter().find(|h| h.rule == Rule::VerbatimPath).unwrap();
        assert_eq!((hit.first, hit.last, hit.line), (3, 5, 5));
        assert!(touches(hit, Some(&[3].into_iter().collect())));
        assert_eq!(hits_in(file, &test("std::fs::canonicalize", "        // test-lint: allow verbatim-path checks the raw path\n")), []);
    }

    #[test]
    fn verbatim_path_reports_a_test_function_that_returns_one() {
        let folder = |tail: &str| format!("fn folder(name: &str) -> PathBuf {{\n    let base = dir(name);\n    {tail}\n}}\n");
        let tests = "crates/x/src/tests.rs";
        assert_eq!(hits_in(tests, &folder("std::fs::canonicalize(&base).unwrap()")), [(3, "verbatim-path")]);
        assert_eq!(hits_in(tests, &folder("Workspace(std::fs::canonicalize(&base).unwrap())")), [(3, "verbatim-path")]);
        assert_eq!(hits_in(tests, &folder("findfiles::plain(std::fs::canonicalize(&base).unwrap())")), []);
        assert_eq!(hits_in("crates/engine/src/file_access.rs", &folder("std::fs::canonicalize(&base).unwrap()")), [], "the code under test");
    }

    #[test]
    fn verbatim_path_checks_explicit_returns_in_their_own_function() {
        let src = concat!(
            "fn folder(ready: bool) -> PathBuf {\n",
            "    let p = std::fs::canonicalize(\".\").unwrap();\n",
            "    fn nested(p: PathBuf) -> PathBuf { return p; }\n",
            "    let _ = || return p.clone();\n",
            "    let _ = || -> PathBuf { return p.clone(); };\n",
            "    if ready { return p; }\n",
            "    if empty { return p.clone() }\n",
            "    return PathBuf::from(\"relative\");\n",
            "}\n",
        );
        let file = "crates/x/src/tests.rs";
        assert_eq!(hits_in(file, src), [(6, "verbatim-path"), (7, "verbatim-path")]);
        let found = lint_file(file, src, &Ctx::default());
        let hit = found.iter().find(|h| h.rule == Rule::VerbatimPath).unwrap();
        assert!(touches(hit, Some(&[2].into_iter().collect())));
    }

    #[test]
    fn code_that_does_not_build_on_windows_is_left_out() {
        let test = |cfg: &str| format!("{cfg}#[test]\nfn t() {{\n    assert_eq!(p.display().to_string(), \"/a/b\");\n}}\n");
        let path = "crates/x/src/tests.rs";
        assert_eq!(hits_in(path, &test("#[cfg(unix)]\n")), []);
        assert_eq!(hits_in(path, &test("#[cfg(not(windows))]\n")), []);
        assert_eq!(hits_in(path, &test("#[cfg(feature = \"gpu\")]\n")), [(4, "path-text")]);
        let branch = |cond: &str| in_test(&format!("if {cond} {{ assert_eq!(p.display().to_string(), \"/a/b\"); }}"));
        assert_eq!((branch("cfg!(target_os = \"macos\")"), branch("!cfg!(windows)")), (vec![], vec![]));
        let other = |cond: &str| in_test(&format!("if {cond} {{ run(); }} else {{ assert_eq!(p.display().to_string(), \"/a/b\"); }}"));
        assert_eq!((other("cfg!(windows)"), other("cfg!(windows) { one(); } else if ready")), (vec![], vec![]));
        assert_eq!((other("cfg!(unix)").len(), other("ready").len()), (1, 1));
        assert_eq!((branch("cfg!(windows)").len(), branch("!cfg!(unix)").len(), branch("ready").len()), (1, 1, 1));
        let ctx = Ctx { module_cfgs: [(path.to_owned(), vec!["target_os=\"macos\"".to_owned()])].into_iter().collect(), ..Ctx::default() };
        assert!(!lint_file(path, &test(""), &ctx).iter().any(|h| h.rule == Rule::PathText), "a module gated where it is declared");
    }

    #[test]
    fn path_rules_check_windows_app_and_test_builds() {
        let file = "crates/engine/src/file_access.rs";
        let src = concat!(
            "#[cfg(not(test))]\n",
            "fn app(dir: &Path) {\n",
            "    let _ = format!(\"{}/app\", dir.display());\n",
            "    if cfg!(test) { format!(\"{}/off\", dir.display()); }\n",
            "    else { format!(\"{}/app\", dir.display()); }\n",
            "}\n",
            "fn shared(dir: &Path) {\n",
            "    if cfg!(not(test)) { format!(\"{}/app\", dir.display()); }\n",
            "    if cfg!(unix) { format!(\"{}/off\", dir.display()); }\n",
            "}\n",
        );
        assert_eq!(hits_in(file, src), [(3, "path-format"), (5, "path-format"), (8, "path-format")]);
        let body =
            concat!("if cfg!(not(test)) { format!(\"{}/off\", dir.display()); }\n", "    if cfg!(test) { format!(\"{}/test\", dir.display()); }",);
        assert_eq!(in_test(body), [(4, "path-format")]);
    }

    #[test]
    fn cfg_on_a_statement_covers_its_initializer() {
        for expr in [r#"format!("{}/a", dir.display())"#, r#"{ before(); format!("{}/a", dir.display()) }"#] {
            let body = |attr| format!("{attr}let _ = {expr};\n    let _ = format!(\"{{}}/b\", dir.display());");
            assert_eq!(in_test(&body("#[cfg(unix)]\n    ")), [(5, "path-format")], "{expr}");
            assert_eq!(in_test(&body("")), [(3, "path-format"), (4, "path-format")], "{expr}");
        }
        let call = "#[cfg(unix)]\n    run(&format!(\"{}/a\", dir.display()));\n    run(&format!(\"{}/b\", dir.display()));";
        assert_eq!(in_test(call), [(5, "path-format")]);
    }

    #[test]
    fn a_hit_fails_the_check_and_an_allow_with_a_reason_exempts_it() {
        let test = |line: &str| format!("#[test]\nfn t() {{\n{line}    assert_eq!(p.display().to_string(), \"a/b\");\n}}\n");
        let checked = |src: &str| finish(&lint_file("crates/x/src/tests.rs", src, &Ctx::default()), 0, 1, "base");
        let message = checked(&test("")).unwrap_err();
        assert!(message.starts_with("1 test-lint hit(s)") && message.contains("[path-text] `t`"), "{message}");
        assert!(checked(&test("    // test-lint: allow path-text\n")).is_err(), "an allow without a reason");
        assert_eq!(checked(&test("    // test-lint: allow path-text a name in an archive\n")), Ok(()));
    }

    #[test]
    fn a_change_to_the_local_a_hit_reads_counts_as_a_change_to_the_hit() {
        let src = "#[test]\nfn t() {\n    let b = base.join(\"main/b.png\");\n    run();\n    assert_eq!(\n        link(),\n        b.to_str(),\n    );\n}\n";
        let found = lint_file("crates/x/src/tests.rs", src, &Ctx::default());
        let hit = found.iter().find(|h| h.rule == Rule::PathText).unwrap();
        let changed: Vec<usize> = (1..=9).filter(|&l| touches(hit, Some(&[l].into_iter().collect()))).collect();
        assert_eq!(changed, [3, 5, 6, 7]);
        let through = "#[test]\nfn t() {\n    let b = base.join(\"main/b.png\");\n    run();\n    let text = b.to_string_lossy();\n    run();\n    assert_eq!(link(), text);\n}\n";
        let found = lint_file("crates/x/src/tests.rs", through, &Ctx::default());
        let hit = found.iter().find(|h| h.rule == Rule::PathText).unwrap();
        let changed: Vec<usize> = (1..=8).filter(|&l| touches(hit, Some(&[l].into_iter().collect()))).collect();
        assert_eq!(changed, [3, 5, 7], "each local the text comes through");
    }

    #[test]
    fn a_change_to_either_offending_binding_counts_as_a_change_to_the_assertion() {
        let src = "#[test]\nfn t() {\n    let a = base.join(\"main/a.png\");\n    let b = base.join(\"main/b.png\");\n    run();\n    assert_eq!(a.to_str(), b.to_str());\n}\n";
        let found = lint_file("crates/x/src/tests.rs", src, &Ctx::default());
        let hit = found.iter().find(|h| h.rule == Rule::PathText).unwrap();
        let changed: Vec<usize> = (1..=7).filter(|&l| touches(hit, Some(&[l].into_iter().collect()))).collect();
        assert_eq!(changed, [3, 4, 6]);
    }

    #[test]
    fn path_review_predicates_require_a_separator_free_name() {
        for method in ["contains", "ends_with", "starts_with", "eq"] {
            for arg in [r#""/""#, r#""\\""#, r#""/a.png""#, r#""a.png/""#, r#""\x2f""#] {
                let src = format!(r#"assert!(base.join("sub/a.png").to_string_lossy().{method}({arg}));"#);
                assert_eq!(in_test(&src), [(3, "path-text")], "{src}");
            }
            let src = format!(r#"assert!(base.join("sub/a.png").to_string_lossy().{method}("a.png"));"#);
            assert_eq!(in_test(&src), []);
        }
    }

    #[test]
    fn path_review_assertions_decode_complete_literal_tokens() {
        for slash in [r"\x2f", r"\u{2f}", "/"] {
            for (prefix, hit) in [("", true), ("r", slash == "/"), ("r##", slash == "/")] {
                let suffix = if prefix == "r##" { "##" } else { "" };
                for operand in [format!(r#"{prefix}"sub{slash}a.png"{suffix}"#), format!(r#"Some({prefix}"sub{slash}a.png"{suffix})"#)] {
                    let src = format!("assert_eq!(path.display().to_string(), {operand});");
                    assert_eq!(in_test(&src), if hit { vec![(3, "path-text")] } else { vec![] }, "{src}");
                }
            }
        }
        assert_eq!(in_test(r#"assert_eq!(path.display().to_string(), "sub\"\x2fa.png");"#), []);
        assert_eq!(in_test(r###"assert_eq!(path.display().to_string(), r##"sub"/a.png"##);"###), []);
        assert_eq!(in_test(r#"assert_eq!(run("sub\x2fa.png"), path.display().to_string());"#), []);
    }

    #[test]
    fn path_review_cfg_covers_complete_else_chains() {
        for ending in ["", ";"] {
            for expr in [
                r#"if ready { run(); } else { run(&format!("{}/a", dir.display())); }"#,
                r#"if ready { run(); } else if other { run(); } else { run(&format!("{}/a", dir.display())); }"#,
                r#"{ run(&format!("{}/a", dir.display())); }"#,
            ] {
                for (attr, excluded) in [("#[cfg(unix)]", true), ("#[cfg(windows)]", false), ("", false)] {
                    let src = format!("{attr}{expr}{ending}\n    run(&format!(\"{{}}/b\", dir.display()));");
                    let expected = if excluded { vec![(4, "path-format")] } else { vec![(3, "path-format"), (4, "path-format")] };
                    assert_eq!(in_test(&src), expected, "{src}");
                }
            }
        }
    }

    #[test]
    fn path_review_tracks_attributed_declarations_and_assignments() {
        for attr in ["", "#[cfg(windows)]", "#[cfg(windows)] #[cfg(test)]"] {
            let src = format!(r#"let mut p = std::fs::canonicalize(".").unwrap(); {attr} p = PathBuf::from("relative"); p.to_string_lossy();"#);
            assert_eq!(in_test(&src), [], "{src}");
            let src = format!(r#"{attr} let p = std::fs::canonicalize(".").unwrap(); p.to_string_lossy();"#);
            assert_eq!(in_test(&src), [(3, "verbatim-path")], "{src}");
        }
        assert_eq!(
            in_test(r#"let p = std::fs::canonicalize(".").unwrap(); run(#[cfg(windows)] p = PathBuf::from("relative")); p.to_string_lossy();"#),
            [(3, "verbatim-path")]
        );
    }

    #[test]
    fn path_review_excluded_assignments_keep_the_windows_value() {
        for attr in ["#[cfg(unix)]", "#[cfg(not(test))]"] {
            let src = format!(r#"let mut p = std::fs::canonicalize(".").unwrap(); {attr} p = PathBuf::from("relative"); p.to_string_lossy();"#);
            assert_eq!(in_test(&src), [(3, "verbatim-path")], "{src}");
        }
        for (attr, raw) in [("#[cfg(not(test))]", true), ("#[cfg(test)]", true), ("#[cfg(unix)]", true), ("#[cfg(windows)]", false), ("", false)] {
            let src = format!(
                r#"fn folder() {{ let mut p = std::fs::canonicalize(".").unwrap(); {attr} p = PathBuf::from("relative"); p.to_string_lossy(); }}"#
            );
            assert_eq!(hits_in("crates/engine/src/file_access.rs", &src), if raw { vec![(1, "verbatim-path")] } else { vec![] }, "{src}");
        }
    }

    #[test]
    fn path_review_changed_bindings_count_in_both_windows_builds() {
        let src = concat!(
            "fn same(a: &Path, b: &Path) -> bool {\n",
            "    let mut p = a;\n",
            "    #[cfg(not(test))]\n",
            "    p = b;\n",
            "    p.to_string_lossy() == other\n",
            "}\n",
        );
        let found = lint_file("crates/engine/src/file_access.rs", src, &Ctx::default());
        let hits: Vec<_> = found.iter().filter(|h| h.rule == Rule::PathText).collect();
        assert_eq!(hits.len(), 1);
        let changed: Vec<_> = (2..=5).filter(|&line| touches(hits[0], Some(&[line].into_iter().collect()))).collect();
        assert_eq!(changed, [2, 3, 4, 5]);
        assert!(!touches(hits[0], Some(&[6].into_iter().collect())));
    }

    #[test]
    fn path_review_returns_include_balanced_blocks() {
        let file = "crates/x/src/tests.rs";
        for operand in [
            r#"{ std::fs::canonicalize(".").unwrap() }"#,
            r#"({ std::fs::canonicalize(".").unwrap() })"#,
            r#"{ before(); { std::fs::canonicalize(".").unwrap() } }"#,
            r#"(std::fs::canonicalize(".").unwrap())"#,
        ] {
            for end in [";", ""] {
                let src = format!("fn folder() -> PathBuf {{ return {operand}{end} }}");
                assert_eq!(hits_in(file, &src), [(1, "verbatim-path")], "{src}");
            }
        }
        for operand in [r#"{ PathBuf::from("relative") }"#, r#"{ std::fs::canonicalize(".").unwrap(); PathBuf::from("relative") }"#, "()"] {
            let src = format!("fn folder() -> PathBuf {{ return {operand}; }}");
            assert_eq!(hits_in(file, &src), [], "{src}");
        }
    }
    #[test]
    fn review_condition_blocks_keep_the_whole_cfg_statement() {
        for condition in ["{ ready() }", "ready({ probe() })", "{ ready() } && other()"] {
            let src = format!(
                r#"#[cfg(unix)] if {condition} {{ run(&format!("{{}}/a", dir.display())); }} else {{ run(); }}
format!("{{}}/b", dir.display());"#
            );
            assert_eq!(in_test(&src), [(4, "path-format")]);
        }
        assert_eq!(in_test(r#"if { ready() } { run(&format!("{}/a", dir.display())); }"#), [(3, "path-format")]);
    }

    #[test]
    fn review_cfg_conditionals_end_before_independent_blocks() {
        for condition in ["ready()", "{ ready() }", "ready() && { other() }", "!{ ready() }", "let Some(ready) = probe()"] {
            for tail in ["", " else if other() {}", " else {}"] {
                let src = format!(
                    r#"#[cfg(unix)] if {condition} {{}}{tail}
{{ format!("{{}}/a", dir.display()); }}"#
                );
                assert_eq!(in_test(&src), [(4, "path-format")], "{src}");
            }
        }
    }

    #[test]
    fn review_unicode_conditions_end_before_independent_blocks() {
        for condition in ["选", "!选", "选 && 就绪", "let Some(选) = probe()", "选 == { other() }"] {
            for tail in ["", " else if 就绪 {}", " else {}"] {
                let src = format!(
                    r#"#[cfg(unix)] if {condition} {{ format!("{{}}/hidden", dir.display()); }}{tail}
{{ format!("{{}}/a", dir.display()); }}"#
                );
                assert_eq!(in_test(&src), [(4, "path-format")], "{src}");
            }
        }
        assert_eq!(in_test(r#"if 选 { format!("{}/a", dir.display()); }"#), [(3, "path-format")]);
        assert_eq!(in_test(r#"#[cfg(unix)] if 选("#), []);
    }

    #[test]
    fn review_unicode_path_bindings_keep_their_values() {
        for body in [
            "let 路径 = dir.canonicalize().unwrap(); 路径.to_string_lossy();",
            "let mut 路径 = PathBuf::from(\"relative\"); 路径 = dir.canonicalize().unwrap(); 路径.to_string_lossy();",
            "dir.canonicalize().map(|路径| 路径.to_string_lossy());",
        ] {
            assert_eq!(in_test(body), [(3, "verbatim-path")], "{body}");
        }
        for (outer, inner) in [("p", "p名"), ("路", "路径")] {
            let body =
                format!("let {outer} = dir.canonicalize().unwrap(); {{ let {inner} = PathBuf::from(\"relative\"); {outer}.to_string_lossy(); }}");
            assert_eq!(in_test(&body), [(3, "verbatim-path")], "{body}");
        }
        assert_eq!(in_test(r#"let 路径 = dir.canonicalize().unwrap(); { let 路径 = PathBuf::from("relative"); 路径.to_string_lossy(); }"#), []);
        assert_eq!(in_test(r#"let 名 = dir.file_name().unwrap(); assert_eq!(名.to_string_lossy(), "a.png");"#), []);
        assert_eq!(hits_in("crates/engine/src/file_access.rs", "fn same(路径: &Path) -> bool { 路径.to_str() == other }"), [(1, "path-text")]);
        assert_eq!(hits_in("crates/engine/src/file_access.rs", "fn same(路径: &Other) -> bool { 路径.to_str() == other }"), []);
        assert_eq!(in_test("let 路径 ="), []);
    }

    #[test]
    fn review_unicode_argument_calls_do_not_expose_their_inputs() {
        for name in ["名", "consume名", "consume"] {
            let body = format!(r#"assert_eq!({name}(dir.to_string_lossy()), "sub/a.png");"#);
            assert_eq!(in_test(&body), [], "{body}");
        }
        assert_eq!(in_test(r#"assert_eq!(dir.to_string_lossy(), "sub/a.png");"#), [(3, "path-text")]);
        assert_eq!(in_test("assert_eq!(consume名("), []);
    }

    #[test]
    fn review_unicode_normalization_calls_need_a_complete_name() {
        for name in ["名plain", "plain名", "other"] {
            let body = format!(r#"{name}(dir.canonicalize().unwrap().to_string_lossy());"#);
            assert_eq!(in_test(&body), [(3, "verbatim-path")], "{body}");
        }
        assert_eq!(in_test("plain(dir.canonicalize().unwrap().to_string_lossy());"), []);
        assert_eq!(in_test("名plain("), []);
    }

    #[test]
    fn review_cfg_branch_conditions_are_changed_line_dependencies() {
        for branch in ["if cfg!(windows) {", "if !cfg!(windows) {} else {", "if cfg!(unix) {} else if cfg!(windows) {", "if cfg!(unix) {} else {"] {
            let src = format!(
                "#[test] fn t() {{\nlet mut p = PathBuf::from(\"relative\");\n{branch}\np = dir.canonicalize().unwrap();\n}}\np.to_string_lossy();\nunrelated();\n}}"
            );
            let found = lint_file("crates/x/src/tests.rs", &src, &Ctx::default());
            let hits: Vec<_> = found.iter().filter(|h| h.rule == Rule::VerbatimPath).collect();
            assert_eq!(hits.len(), 1, "{src}");
            assert!(touches(hits[0], Some(&[3].into_iter().collect())), "{src}");
            assert!(!touches(hits[0], Some(&[7].into_iter().collect())), "{src}");
        }
        assert_eq!(in_test(r#"let mut p = PathBuf::from("relative"); if cfg!(unix) { p = dir.canonicalize().unwrap(); } p.to_string_lossy();"#), []);
        assert_eq!(in_test(r#"if cfg!(windows) {"#), []);
    }

    #[test]
    fn review_cfg_branch_dependencies_follow_nested_aliases_and_direct_hits() {
        let src = concat!(
            "#[test] fn t() {\n",
            "let mut p = PathBuf::from(\"relative\");\n",
            "if cfg!(unix) {\n",
            "    unrelated();\n",
            "} else if cfg!(windows) {\n",
            "    if cfg!(test) {\n",
            "        p = dir.canonicalize().unwrap();\n",
            "    }\n",
            "}\n",
            "let q = p;\n",
            "q.to_string_lossy();\n",
            "}\n",
        );
        let found = lint_file("crates/x/src/tests.rs", src, &Ctx::default());
        let hits: Vec<_> = found.iter().filter(|h| h.rule == Rule::VerbatimPath).collect();
        assert_eq!(hits.len(), 1);
        for line in [3, 5, 6] {
            assert!(touches(hits[0], Some(&[line].into_iter().collect())));
        }
        assert!(!touches(hits[0], Some(&[4].into_iter().collect())));
        let src = "#[test] fn t() {\nif cfg!(windows) {\nformat!(\"{}/a\", dir.display());\n}\n}";
        let found = lint_file("crates/x/src/tests.rs", src, &Ctx::default());
        let hits: Vec<_> = found.iter().filter(|h| h.rule == Rule::PathFormat).collect();
        assert_eq!(hits.len(), 1);
        assert!(touches(hits[0], Some(&[2].into_iter().collect())));
    }

    #[test]
    fn review_literal_conditions_end_before_independent_blocks() {
        for literal in [r#""yes""#, "'y'", r##"r#"yes"#"##, r#"b"yes""#, "b'y'", r#"c"yes""#] {
            for condition in [format!("mode == {literal}"), format!("mode != {literal}")] {
                for tail in ["", " else if mode == \"no\" {}", " else {}"] {
                    let src = format!(
                        r#"#[cfg(unix)] if {condition} {{}}{tail}
{{ format!("{{}}/a", dir.display()); }}"#
                    );
                    assert_eq!(in_test(&src), [(4, "path-format")], "{src}");
                }
            }
        }
    }

    #[test]
    fn review_runtime_cfg_branches_end_before_independent_blocks() {
        for condition in ["cfg!(unix)", "cfg!(windows)"] {
            let src = format!(
                r#"if {condition} {{}}
{{ format!("{{}}/a", dir.display()); }}"#
            );
            assert_eq!(in_test(&src), [(4, "path-format")], "{src}");
        }
        for condition in ["{ ready() } == true", "ready() && { other() }", "unsafe { ready() }", "let Some(Ready { value }) = probe()"] {
            let src = format!(
                r#"#[cfg(unix)] if {condition} {{ format!("{{}}/a", dir.display()); }}
format!("{{}}/b", dir.display());"#
            );
            assert_eq!(in_test(&src), [(4, "path-format")], "{src}");
        }
        let src = r#"let mut p = PathBuf::from("relative");
if cfg!(windows) { p = std::fs::canonicalize(".").unwrap(); }
{ p.to_string_lossy(); }"#;
        assert_eq!(in_test(src), [(5, "verbatim-path")]);
        // Unbalanced condition syntax must not consume the rest of the function.
        assert_eq!(in_test(r#"#[cfg(unix)] if ready( { }"#), []);
    }

    #[test]
    fn review_else_conditions_skip_balanced_groups() {
        for condition in ["ready({ probe() })", "{ ready() }"] {
            let src = format!(
                r#"if cfg!(windows) {{ run(); }} else if {condition} {{ run(&format!("{{}}/a", dir.display())); }} else {{ run(&format!("{{}}/b", dir.display())); }}
format!("{{}}/c", dir.display());"#
            );
            assert_eq!(in_test(&src), [(4, "path-format")]);
        }
        assert_eq!(in_test(r#"if cfg!(unix) { run(); } else if ready({ probe() }) { run(&format!("{}/a", dir.display())); }"#), [(3, "path-format")]);
        assert_eq!(in_test(r#"if cfg!(unix) || ready() { run(&format!("{}/a", dir.display())); }"#), [(3, "path-format")]);
    }

    #[test]
    fn review_windows_architectures_have_separate_bindings() {
        let src = r#"fn app(dir: &Path) {
#[cfg(target_arch = "aarch64")] let p = dir.canonicalize().unwrap();
#[cfg(target_arch = "x86_64")] let p = PathBuf::from("relative");
p.to_string_lossy();
}"#;
        assert_eq!(hits_in("crates/engine/src/cmd/fileio.rs", src), [(4, "verbatim-path")]);
        assert_eq!(in_test(r#"#[cfg(target_arch = "aarch64")] let p = format!("{}/a", dir.display());"#), [(3, "path-format")]);
        assert_eq!(in_test(r#"#[cfg(target_arch = "riscv64")] let p = format!("{}/a", dir.display());"#), []);
    }

    #[test]
    fn review_map_closure_block_tails_keep_the_parameter() {
        for body in ["p.to_string_lossy().into_owned()", "{ p.to_string_lossy().into_owned() }", "{ run(); p.to_string_lossy().into_owned() }"] {
            assert_eq!(in_test(&format!("dir.canonicalize().map(|p| {body});")), [(3, "verbatim-path")]);
        }
        assert_eq!(in_test(r#"dir.canonicalize().map(|p| { p.file_name().unwrap().to_string_lossy().into_owned() });"#), []);
        assert_eq!(in_test(r#"dir.canonicalize().map(|p| { run(); });"#), []);
        assert_eq!(in_test(r#"dir.canonicalize().map(|p| { let p = PathBuf::from("relative"); p.to_string_lossy().into_owned() });"#), []);
        assert_eq!(in_test(r#"dir.canonicalize().map(|p| { let q = p; q.to_string_lossy().into_owned() });"#), [(3, "verbatim-path")]);
    }

    #[test]
    fn review_map_closure_destructuring_respects_active_shadows() {
        assert_eq!(
            in_test(r#"dir.canonicalize().map(|p| { let Some(p) = load() else { return fallback(); }; p.to_string_lossy().into_owned() });"#),
            []
        );
        assert_eq!(
            in_test(
                r#"dir.canonicalize().map(|p| { #[cfg(unix)] let Some(p) = load() else { return fallback(); }; p.to_string_lossy().into_owned() });"#
            ),
            [(3, "verbatim-path")]
        );
    }

    #[test]
    fn review_known_branches_propagate_only_live_assignments() {
        for branch in
            ["if cfg!(windows) { p = dir.canonicalize().unwrap(); }", "if !cfg!(windows) { run(); } else { p = dir.canonicalize().unwrap(); }"]
        {
            assert_eq!(in_test(&format!(r#"let mut p = PathBuf::from("relative"); {branch} p.to_string_lossy();"#)), [(3, "verbatim-path")]);
        }
        for branch in [
            "if ready() { p = dir.canonicalize().unwrap(); }",
            "if cfg!(unix) { p = dir.canonicalize().unwrap(); }",
            "if ready() { run(); } else if cfg!(windows) { p = dir.canonicalize().unwrap(); }",
            "if cfg!(windows) && ready() { p = dir.canonicalize().unwrap(); }",
        ] {
            assert_eq!(in_test(&format!(r#"let mut p = PathBuf::from("relative"); {branch} p.to_string_lossy();"#)), []);
        }
    }

    #[test]
    fn review_conditional_path_writes_stay_in_their_scope() {
        for (prefix, suffix) in [
            ("if ready() {", "}"),
            ("if ready() {} else {", "}"),
            ("if ready() { if again() {", "} }"),
            ("for _ in items {", "}"),
            ("while ready() {", "}"),
            ("match choice { Some(_) => {", "}, _ => {} }"),
            ("let clear = || {", "};"),
        ] {
            for (initial, assigned, inside, outside) in [
                (r#"dir.canonicalize().unwrap()"#, r#"PathBuf::from("relative")"#, false, true),
                (r#"PathBuf::from("relative")"#, r#"dir.canonicalize().unwrap()"#, true, false),
            ] {
                let src = format!("let mut p = {initial}; {prefix} p = {assigned}; p.to_string_lossy(); {suffix}");
                assert_eq!(!in_test(&src).is_empty(), inside, "inside: {src}");
                let src = format!("let mut p = {initial}; {prefix} p = {assigned}; {suffix} p.to_string_lossy();");
                assert_eq!(!in_test(&src).is_empty(), outside, "outside: {src}");
            }
        }
    }

    #[test]
    fn review_invoked_closures_propagate_captured_path_writes() {
        for (head, tail) in [
            ("let mut set = || {", "}; set();"),
            ("let mut set = |_: ()| {", "}; set(());"),
            ("let mut set = || {", "}; (&mut (set))();"),
            ("let mut set = || {", "}; (&mut(set))();"),
            ("let mut set = || {", "}; if cfg!(windows) { set(); }"),
            ("let mut set = || {", "}; if cfg!(unix) {} else { set(); }"),
            ("let mut set = async || {", "}; set().await;"),
            ("(|| {", "})();"),
            ("let mut set = || if cfg!(windows) {", "}; set();"),
            ("let mut set = || { let mut inner = || {", "}; inner(); }; set();"),
        ] {
            for (initial, assigned, expected) in [
                (r#"PathBuf::from("relative")"#, "dir.canonicalize().unwrap()", true),
                ("dir.canonicalize().unwrap()", r#"PathBuf::from("relative")"#, false),
            ] {
                let src = format!("let mut p = {initial}; {head} p = {assigned}; {tail} p.to_string_lossy();");
                assert_eq!(!in_test(&src).is_empty(), expected, "{src}");
            }
        }
    }

    #[test]
    fn review_path_calls_inside_conditional_scopes_stay_local() {
        for (prefix, suffix) in [("if ready() {", "}"), ("for _ in items {", "}"), ("match choice { Some(_) => {", "}, _ => {} }")] {
            let src = format!(
                r#"let mut p = PathBuf::from("relative"); let mut set = || {{ p = dir.canonicalize().unwrap(); }};
{prefix} set(); p.to_string_lossy(); {suffix}
p.to_string_lossy();"#
            );
            assert_eq!(in_test(&src), [(4, "verbatim-path")], "{src}");
        }
    }

    #[test]
    fn review_captured_path_writes_require_a_prior_definite_call() {
        for (body, call) in [
            ("p = dir.canonicalize().unwrap();", ""),
            ("p = dir.canonicalize().unwrap();", "if ready() { set(); }"),
            ("p = dir.canonicalize().unwrap();", "if false { set(); }"),
            ("p = dir.canonicalize().unwrap();", "#[cfg(unix)] set();"),
            ("if ready() { p = dir.canonicalize().unwrap(); }", "set();"),
            ("return; p = dir.canonicalize().unwrap();", "set();"),
            ("if ready() { return; } p = dir.canonicalize().unwrap();", "set();"),
            ("p = dir.canonicalize().unwrap();", "#[cfg(unix)] set(); unrelated();"),
            ("p = dir.canonicalize().unwrap();", "let set = || {}; set();"),
            ("p = dir.canonicalize().unwrap();", "other.set();"),
            ("p = dir.canonicalize().unwrap();", "accept(set); unrelated();"),
            ("p = dir.canonicalize().unwrap();", "other_mut(set); unrelated();"),
            ("p = dir.canonicalize().unwrap();", "#[cfg(feature = \"optional\")] set(); unrelated();"),
        ] {
            let src = format!(r#"let mut p = PathBuf::from("relative"); let mut set = || {{ {body} }}; {call} p.to_string_lossy();"#);
            assert_eq!(in_test(&src), [], "{src}");
        }
        for initial in [r#"PathBuf::from("relative")"#, "dir.canonicalize().unwrap()"] {
            let src = format!(
                r#"let mut p = {initial}; let mut set = || {{ p = dir.canonicalize().unwrap(); }};
p.to_string_lossy();
set();
p.to_string_lossy();"#
            );
            let expected = if initial.starts_with("dir") { vec![(4, "verbatim-path"), (6, "verbatim-path")] } else { vec![(6, "verbatim-path")] };
            assert_eq!(in_test(&src), expected, "{src}");
        }
        assert_eq!(
            in_test(
                r#"let mut p = dir.canonicalize().unwrap(); let mut set = || { p = PathBuf::from("relative"); };
p.to_string_lossy();
set();
p.to_string_lossy();"#
            ),
            [(4, "verbatim-path")]
        );
        assert_eq!(
            in_test(
                r#"let mut p = PathBuf::from("relative"); let mut set = async || { p = dir.canonicalize().unwrap(); }; set(); p.to_string_lossy();"#
            ),
            []
        );
        assert_eq!(
            in_test(
                r#"let mut p = PathBuf::from("relative"); let mut set = move || { p = dir.canonicalize().unwrap(); }; set(); p.to_string_lossy();"#
            ),
            []
        );
        assert_eq!(
            in_test(
                r#"let mut p = PathBuf::from("relative"); let mut set = || { p = dir.canonicalize().unwrap(); }; set(); p = PathBuf::from("relative"); p.to_string_lossy();"#
            ),
            []
        );
    }

    #[test]
    fn review_captured_path_invocations_contribute_changed_lines() {
        let src = concat!(
            "#[test] fn t() {\n",
            "let mut p = PathBuf::from(\"relative\");\n",
            "let mut set = || { p = dir.canonicalize().unwrap(); };\n",
            "unrelated();\n",
            "set();\n",
            "p.to_string_lossy();\n}\n",
        );
        let found = lint_file("crates/x/src/tests.rs", src, &Ctx::default());
        let hit = found.iter().find(|h| h.rule == Rule::VerbatimPath).unwrap();
        assert!(touches(hit, Some(&[5].into_iter().collect())));
        assert!(!touches(hit, Some(&[4].into_iter().collect())));
        let nested = "#[test] fn t() {\nlet mut p = PathBuf::from(\"relative\");\nlet mut set = || {\nlet mut inner = || { p = dir.canonicalize().unwrap(); };\nunrelated();\ninner();\n};\nunrelated();\nset();\np.to_string_lossy();\n}";
        let found = lint_file("crates/x/src/tests.rs", nested, &Ctx::default());
        let hit = found.iter().find(|h| h.rule == Rule::VerbatimPath).unwrap();
        for line in [6, 9] {
            assert!(touches(hit, Some(&[line].into_iter().collect())));
        }
        for line in [5, 8] {
            assert!(!touches(hit, Some(&[line].into_iter().collect())));
        }
    }

    #[test]
    fn review_known_branches_preserve_expression_closure_boundaries() {
        for params in ["||", "|_: ()|", "move ||", "async ||", "async move ||"] {
            for branch in [
                r#"if cfg!(windows) { p = PathBuf::from("relative"); }"#,
                r#"if cfg!(unix) {} else { p = PathBuf::from("relative"); }"#,
                r#"if cfg!(unix) {} else if cfg!(windows) { p = PathBuf::from("relative"); }"#,
                r#"if cfg!(windows) { { p = PathBuf::from("relative"); } }"#,
            ] {
                let src = format!("let mut p = dir.canonicalize().unwrap(); let clear = {params} {branch}; p.to_string_lossy();");
                assert_eq!(in_test(&src), [(3, "verbatim-path")], "{src}");
                let src = src
                    .replace("dir.canonicalize().unwrap()", "INITIAL")
                    .replace(r#"PathBuf::from("relative")"#, "dir.canonicalize().unwrap()")
                    .replace("INITIAL", r#"PathBuf::from("relative")"#);
                assert_eq!(in_test(&src), [], "a deferred assignment cannot introduce provenance: {src}");
            }
        }
        assert_eq!(
            in_test(
                r#"let mut p = dir.canonicalize().unwrap(); let clear = || if cfg!(windows) { p = PathBuf::from("relative"); p.to_string_lossy(); };"#
            ),
            []
        );
        assert_eq!(
            in_test(
                r#"let mut p = dir.canonicalize().unwrap(); let clear = || if cfg!(windows) {}; if cfg!(windows) { p = PathBuf::from("relative"); } p.to_string_lossy();"#
            ),
            []
        );
    }

    #[test]
    fn review_assignment_targets_ignore_inactive_shadows() {
        for attr in ["#[cfg(unix)]", "#[cfg(any())]"] {
            let src = format!(
                r#"let mut p = PathBuf::from("relative"); {{ {attr} let mut p = PathBuf::from("relative"); p = dir.canonicalize().unwrap(); }} p.to_string_lossy();"#
            );
            assert_eq!(in_test(&src), [(3, "verbatim-path")]);
        }
        assert_eq!(
            in_test(
                r#"let mut p = PathBuf::from("relative"); { #[cfg(windows)] let mut p = PathBuf::from("relative"); p = dir.canonicalize().unwrap(); } p.to_string_lossy();"#
            ),
            []
        );
    }

    #[test]
    fn review_assignment_targets_preserve_destructuring_shadows() {
        assert_eq!(
            in_test(
                r#"let mut p = PathBuf::from("relative"); { let Some(mut p) = load() else { return; }; p = dir.canonicalize().unwrap(); } p.to_string_lossy();"#
            ),
            []
        );
        assert_eq!(
            in_test(
                r#"let mut p = PathBuf::from("relative"); { #[cfg(unix)] let Some(mut p) = load() else { return; }; p = dir.canonicalize().unwrap(); } p.to_string_lossy();"#
            ),
            [(3, "verbatim-path")]
        );
    }

    #[test]
    fn review_async_blocks_own_their_returns() {
        for block in ["async", "async move"] {
            let src = format!(
                r#"fn folder() -> PathBuf {{ let _future = {block} {{ return std::fs::canonicalize(".").unwrap(); }}; PathBuf::from("relative") }}"#
            );
            assert_eq!(hits_in("crates/x/src/tests.rs", &src), []);
        }
        assert_eq!(
            hits_in("crates/x/src/tests.rs", r#"fn folder() -> PathBuf { return std::fs::canonicalize(".").unwrap(); }"#),
            [(1, "verbatim-path")]
        );
    }

    #[test]
    fn review_path_reference_lifetimes_and_mutability() {
        for ty in ["&'a Path", "&'a mut PathBuf", "&Path", "&mut std::path::Path"] {
            let src = format!("fn same<'a>(a: {ty}, b: {ty}) -> bool {{ a.to_str() == b.to_str() }}");
            assert_eq!(hits_in("crates/engine/src/cmd/fileio.rs", &src), [(1, "path-text")]);
        }
        assert_eq!(hits_in("crates/engine/src/cmd/fileio.rs", "fn same<'a>(a: &'a Other, b: &'a Other) -> bool { a.to_str() == b.to_str() }"), []);
    }

    #[test]
    fn review_dynamic_precision_advances_the_implicit_argument() {
        assert_eq!(in_test(r#"format!("{:.*} {}/a.png", 3, "label", dir.display());"#), [(3, "path-format")]);
        assert_eq!(in_test(r#"format!("{1:.*} {}/a.png", 3, "label", dir.display());"#), []);
        assert_eq!(in_test(r#"format!("{:.*}/a.png", 3, dir.display());"#), [(3, "path-format")]);
        assert_eq!(in_test(r#"format!("{:.*} {}/a.png", 3, dir.display(), "label");"#), []);
        assert_eq!(in_test(r#"format!("{0:.1$} {2}/a.png", "label", 3, dir.display());"#), [(3, "path-format")]);
    }
    #[test]
    fn review_incomplete_syntax_does_not_invent_path_values() {
        for src in [
            "#[test] fn t() { #[cfg(unix)] if ready(",
            "#[test] fn t() { dir.canonicalize().map(|p| {",
            "#[test] fn t() { format!(",
            "#[test] fn t() { if cfg!(windows) {",
            "fn same(a: &'a Other) { a.to_str() == b.to_str() }",
        ] {
            assert_eq!(hits_in("crates/x/src/tests.rs", src), [], "{src}");
        }
    }

    #[test]
    fn round_unicode_whitespace_preserves_test_keywords() {
        for gap in ["\t", "\n", "\u{000b}", "\u{000c}", "\r", " ", "\u{0085}", "\u{200e}", "\u{200f}", "\u{2028}", "\u{2029}"] {
            let src = format!("#[test] fn{gap}t() {{ run(); }}");
            let found = lint_file("crates/x/src/tests.rs", &src, &Ctx::default());
            assert!(found.iter().any(|h| h.rule.id() == "no-assertion"), "{src}");
        }
        for gap in ["\u{2003}", "\u{00a0}"] {
            let src = format!("#[test] fn{gap}t() {{ run(); }}");
            let found = lint_file("crates/x/src/tests.rs", &src, &Ctx::default());
            assert!(!found.iter().any(|h| h.rule.id() == "no-assertion"), "{src}");
        }
        let found = lint_file("crates/x/src/tests.rs", "#[test] fn名 t() { run(); }", &Ctx::default());
        assert!(!found.iter().any(|h| h.rule.id() == "no-assertion"));
    }

    #[test]
    fn round_unicode_patterns_feed_behavior_loops() {
        for name in ["café", "选", "cafe\u{0301}"] {
            let src = format!("#[test] fn t() {{ for {name} in COLORS {{ assert!({name}.is_some()); app.run({name}); }} }}");
            let found = lint_file("crates/x/src/tests.rs", &src, &Ctx::default());
            assert!(!found.iter().any(|h| h.rule.id() == "census"), "{src}");
            let src = src.replace(&format!("app.run({name});"), "");
            let found = lint_file("crates/x/src/tests.rs", &src, &Ctx::default());
            assert!(found.iter().any(|h| h.rule.id() == "census"), "{src}");
        }
    }

    #[test]
    fn round_match_conditions_keep_the_complete_cfg_body() {
        for condition in [
            "match ready() { true => true, false => false }",
            "match match x { _ => ready() } { x => x }",
            "match ready() { _ => { true } } && ready()",
        ] {
            let src = format!(
                r#"#[cfg(unix)] if {condition} {{ format!("{{}}/hidden", dir.display()); }}
{{ format!("{{}}/visible", dir.display()); }}"#
            );
            assert_eq!(in_test(&src), [(4, "path-format")], "{src}");
        }
        assert_eq!(in_test("#[cfg(unix)] if match x {"), []);
    }

    #[test]
    fn review_raw_condition_identifiers_keep_the_cfg_body() {
        for name in ["match", "let", "unsafe", "async", "move", "const"] {
            for condition in [format!("r#{name}()"), format!("r#{name}"), format!("!r#{name} && {{ ready() }}")] {
                for tail in ["", " else if r#match() {}", " else {}"] {
                    let src = format!(
                        r#"#[cfg(unix)] if {condition} {{ format!("{{}}/hidden", dir.display()); }}{tail}
{{ format!("{{}}/visible", dir.display()); }}"#
                    );
                    assert_eq!(in_test(&src), [(4, "path-format")], "{src}");
                }
            }
        }
        let src = r#"#[cfg(unix)] if match r#match() { _ => true } {}
{ format!("{}/visible", dir.display()); }"#;
        assert_eq!(in_test(src), [(4, "path-format")]);
        assert_eq!(in_test("#[cfg(unix)] if r#match("), []);
    }

    #[test]
    fn review_move_closures_preserve_path_values() {
        let file = "crates/engine/src/file_access.rs";
        for capture in ["", "move", "move ", "move/* capture */", "move\u{0085}"] {
            for method in ["file_name", "file_stem", "extension"] {
                for fallback in [
                    format!(r#"unwrap_or_else({capture}|| OsStr::new("unknown"))"#),
                    format!(r#"unwrap_or_else({capture}|| {{ let n = OsStr::new("unknown"); n }})"#),
                    format!(r#"map({capture}|n| n.to_owned()).unwrap_or(OsString::from("unknown"))"#),
                    format!(r#"and_then({capture}|n| Some(n)).unwrap_or(OsStr::new("unknown"))"#),
                ] {
                    let src = format!("fn same(a: &Path) {{ a.{method}().{fallback}.to_string_lossy() == name }}");
                    assert_eq!(hits_in(file, &src), [], "{src}");
                }
            }
            for expr in [
                format!("maybe.unwrap_or_else({capture}|| dir.canonicalize().unwrap())"),
                format!(r#"dir.canonicalize().unwrap_or_else({capture}|_| PathBuf::from("relative"))"#),
                format!("maybe.unwrap_or_else({capture}|| {{ let p = dir.canonicalize().unwrap(); p }})"),
                format!("dir.canonicalize().map({capture}|p| p)"),
                format!("dir.canonicalize().and_then({capture}|p| Ok(p))"),
            ] {
                assert_eq!(in_test(&format!("{expr}.to_string_lossy();")), [(3, "verbatim-path")], "{expr}");
            }
            for fallback in [r#"OsStr::new("dir/name")"#, "unknown()", "b.as_os_str()"] {
                let src = format!("fn same(a: &Path) {{ a.file_name().unwrap_or_else({capture}|| {fallback}).to_string_lossy() == name }}");
                assert_eq!(hits_in(file, &src), [(1, "path-text")], "{src}");
            }
        }
        for closure in ["move || {", "move", "move_name || dir.canonicalize().unwrap()", "move名 || dir.canonicalize().unwrap()"] {
            assert_eq!(in_test(&format!("maybe.unwrap_or_else({closure}).to_string_lossy();")), [], "{closure}");
        }
    }

    #[test]
    fn round_possible_branches_keep_gates_without_propagating_writes() {
        let src = "#[test] fn t() {\nif ready() {} else if cfg!(windows) {\nformat!(\"{}/a\", dir.display());\n}\n}";
        let found = lint_file("crates/x/src/tests.rs", src, &Ctx::default());
        let hit = found.iter().find(|h| h.rule == Rule::PathFormat).unwrap();
        assert!(touches(hit, Some(&[2].into_iter().collect())));
        assert!(!touches(hit, Some(&[5].into_iter().collect())));
        assert_eq!(
            in_test(
                r#"let mut p = PathBuf::from("relative"); if ready() {} else if cfg!(windows) { p = dir.canonicalize().unwrap(); } p.to_string_lossy();"#
            ),
            []
        );
    }

    #[test]
    fn round_enclosing_attributes_are_dependencies_only() {
        for attr in ["#[cfg(windows)]", "#[cfg(feature = \"gpu\")]", "#![cfg(windows)]"] {
            let src = format!("{attr}\n#[test] fn t() {{\nformat!(\"{{}}/a\", dir.display());\n}}\n");
            let found = lint_file("crates/x/src/tests.rs", &src, &Ctx::default());
            let hit = found.iter().find(|h| h.rule == Rule::PathFormat).unwrap();
            assert!(touches(hit, Some(&[1].into_iter().collect())), "{src}");
            let allowed = format!("// test-lint: allow path-format test attribute is not an exemption\n{src}");
            assert_eq!(hits_in("crates/x/src/tests.rs", &allowed), [(4, "path-format")]);
        }
    }

    #[test]
    fn round_fallbacks_keep_either_canonical_source() {
        for expr in [
            r#"maybe.unwrap_or_else(|| dir.canonicalize().unwrap())"#,
            r#"maybe.unwrap_or_else(|| { dir.canonicalize().unwrap() })"#,
            r#"maybe.unwrap_or(dir.canonicalize().unwrap())"#,
            r#"dir.canonicalize().unwrap_or_else(|_| PathBuf::from("relative"))"#,
        ] {
            assert_eq!(in_test(&format!("{expr}.to_string_lossy();")), [(3, "verbatim-path")], "{expr}");
        }
        assert_eq!(in_test(r#"maybe.unwrap_or_else(|| PathBuf::from("relative")).to_string_lossy();"#), []);
        assert_eq!(in_test(r#"let p = dir.canonicalize().unwrap(); maybe.unwrap_or_else(|| p).to_string_lossy();"#), [(3, "verbatim-path")]);
        assert_eq!(in_test("maybe.unwrap_or_else(|| {"), []);
    }

    #[test]
    fn round_unknown_cfg_overwrites_preserve_possible_values() {
        let repeated = "#[cfg(feature = \"gpu\")] p = p.clone();".repeat(40);
        assert_eq!(in_test(&format!("let mut p = dir.canonicalize().unwrap(); {repeated} p.to_string_lossy();")), [(3, "verbatim-path")]);
        for attr in ["#[cfg(feature = \"gpu\")]", "#[cfg(unix)]", "#[cfg(any())]"] {
            assert_eq!(
                in_test(&format!(r#"let mut p = dir.canonicalize().unwrap(); {attr} p = PathBuf::from("relative"); p.to_string_lossy();"#)),
                [(3, "verbatim-path")],
                "{attr}"
            );
        }
        assert_eq!(in_test(r#"let mut p = dir.canonicalize().unwrap(); #[cfg(windows)] p = PathBuf::from("relative"); p.to_string_lossy();"#), []);
        assert_eq!(
            in_test(r#"let mut p = PathBuf::from("relative"); #[cfg(feature = "gpu")] p = dir.canonicalize().unwrap(); p.to_string_lossy();"#),
            [(3, "verbatim-path")]
        );
    }

    #[test]
    fn review_cfg_block_shadows_replace_outer_path_values() {
        for declaration in [
            r#"let p = PathBuf::from("relative");"#,
            r#"let (p, _) = (PathBuf::from("relative"), 0);"#,
            r#"let mut p = dir.canonicalize().unwrap(); p = PathBuf::from("relative");"#,
        ] {
            for block in [
                format!(r#"#[cfg(feature = "gpu")] {{ {declaration} p.to_string_lossy(); }}"#),
                format!(r#"#[cfg(feature = "gpu")] {{ {{ {declaration} p.to_string_lossy(); }} }}"#),
                format!(r#"#[cfg_attr(feature = "gpu", cfg(feature = "other"))] {{ {declaration} p.to_string_lossy(); }}"#),
            ] {
                let src = format!("let p = dir.canonicalize().unwrap(); {block}");
                assert_eq!(in_test(&src), [], "{src}");
                assert_eq!(in_test(&format!("{src}\np.to_string_lossy();")), [(4, "verbatim-path")], "outer binding: {src}");
            }
        }
        let src = r#"let p = PathBuf::from("relative"); #[cfg(feature = "gpu")] { let p = dir.canonicalize().unwrap(); p.to_string_lossy(); }"#;
        assert_eq!(in_test(src), [(3, "verbatim-path")]);
    }

    #[test]
    fn review_cfg_block_shadows_preserve_single_names() {
        let src = r#"fn same(p: &Path) {
            let name = p;
            #[cfg(feature = "gpu")] {
                let name = p.file_name().unwrap();
                name.to_str() == name.to_str();
            }
        }"#;
        assert_eq!(hits_in("crates/engine/src/file_access.rs", src), []);
    }

    #[test]
    fn review_cfg_first_declarations_preserve_single_names() {
        let file = "crates/engine/src/file_access.rs";
        for attr in [r#"#[cfg(feature = "gpu")]"#, r#"#[cfg_attr(feature = "gpu", cfg(feature = "other"))]"#] {
            for accessor in ["file_name", "file_stem", "extension"] {
                for declaration in [
                    format!("let name = p.{accessor}().unwrap();"),
                    format!("let (name, _) = (p.{accessor}().unwrap(), 0);"),
                    format!("let mut name = p.{accessor}().unwrap(); {attr} name = p.{accessor}().unwrap();"),
                ] {
                    for usage in ["name.to_string_lossy() == other_name;", "{ name.to_string_lossy() == other_name; }"] {
                        let src = format!("fn same(p: &Path) {{ {attr} {declaration} {attr} {usage} }}");
                        assert_eq!(hits_in(file, &src), [], "{src}");
                    }
                }
            }
            // A real prior value still reaches an ungated use when the shadow is absent.
            for before in ["let name = p;", "let name = unknown();"] {
                let src = format!("fn same(p: &Path) {{ {before} {attr} let name = p.file_name().unwrap(); name.to_string_lossy() == other_name; }}");
                assert_eq!(hits_in(file, &src), [(1, "path-text")], "{src}");
            }
            let src = format!("fn same(p: &Path) {{ {attr} let name = p; {attr} {{ name.to_string_lossy() == other_name; }} }}");
            assert_eq!(hits_in(file, &src), [(1, "path-text")], "{src}");
        }
    }

    #[test]
    fn review_cfg_first_declarations_report_only_whole_paths() {
        for attr in [r#"#[cfg(feature = "gpu")]"#, r#"#[cfg_attr(feature = "gpu", cfg(feature = "other"))]"#] {
            for declaration in ["let name = p.file_name().unwrap();", "let (name, _) = (p.file_name().unwrap(), 0);"] {
                let src = format!(
                    "fn same(p: &Path) {{\n{attr} {declaration}\n{attr} let path = p;\n{attr} {{ name.to_string_lossy() == other_name; }}\n{attr} {{ path.to_string_lossy() == other_path; }}\n}}"
                );
                assert_eq!(hits_in("crates/engine/src/file_access.rs", &src), [(5, "path-text")], "{src}");
            }
        }
    }

    #[test]
    fn review_direct_cfg_declarations_keep_alternative_values() {
        for scope in ["", r#"#[cfg(feature = "outer")]"#] {
            for (before, after) in [
                (r#"dir.canonicalize().unwrap()"#, r#"PathBuf::from("relative")"#),
                (r#"PathBuf::from("relative")"#, r#"dir.canonicalize().unwrap()"#),
            ] {
                let src = format!(r#"{scope} {{ let p = {before}; #[cfg(feature = "gpu")] let p = {after}; p.to_string_lossy(); }}"#);
                assert_eq!(in_test(&src), [(3, "verbatim-path")], "{src}");
            }
        }
    }

    #[test]
    fn round_disabled_overwrite_conditions_remain_dependencies() {
        for branch in ["if cfg!(unix) {", "#[cfg(unix)] {", "#[cfg(any())] {"] {
            let src = format!(
                "#[test] fn t() {{\nlet mut p = dir.canonicalize().unwrap();\n{branch}\np = PathBuf::from(\"relative\");\n}}\np.to_string_lossy();\nunrelated();\n}}"
            );
            let found = lint_file("crates/x/src/tests.rs", &src, &Ctx::default());
            let hit = found.iter().find(|h| h.rule == Rule::VerbatimPath).unwrap();
            assert!(touches(hit, Some(&[3].into_iter().collect())), "{src}");
            assert!(!touches(hit, Some(&[7].into_iter().collect())), "{src}");
        }
        assert_eq!(
            in_test(r#"let mut p = dir.canonicalize().unwrap(); if cfg!(windows) { p = PathBuf::from("relative"); } p.to_string_lossy();"#),
            []
        );
    }

    #[test]
    fn round_grouped_path_text_is_an_operand_not_a_call_argument() {
        let file = "crates/engine/src/file_access.rs";
        for expr in
            ["(a.to_str()) == (b.to_str())", "((a.to_str())) != b.to_str()", "a.to_str() == ((b.to_str()))", "return (a.to_str()) == (b.to_str())"]
        {
            assert_eq!(hits_in(file, &format!("fn same(a: &Path, b: &Path) {{ {expr}; }}")), [(1, "path-text")], "{expr}");
        }
        assert_eq!(hits_in(file, "fn same(a: &Path, b: &Path) { count(a.to_str()) == count(b.to_str()); }"), []);
        assert_eq!(hits_in(file, "fn same(a: &Path) { (a.to_str("), []);
        for literal in [r#"("name")"#, r#"((Some(r"-")))"#] {
            for expr in [format!("(a.to_str()) == {literal}"), format!("{literal} == (a.to_str())")] {
                assert_eq!(hits_in(file, &format!("fn same(a: &Path) {{ {expr}; }}")), [], "{expr}");
            }
        }
        assert_eq!(hits_in(file, r#"fn same(a: &Path) { (a.to_str()) == count("name"); }"#), [(1, "path-text")]);
        assert_eq!(hits_in(file, r#"fn same(a: &Path) { count("name") == (a.to_str()); }"#), [(1, "path-text")]);
    }

    #[test]
    fn round_unicode_lifetimes_keep_type_boundaries() {
        let file = "crates/engine/src/file_access.rs";
        for lifetime in ["寿", "café", "cafe\u{0301}"] {
            let src = format!("fn same<'{lifetime}>(a: &'{lifetime} Path, b: &'{lifetime} Path) {{ a.to_str() == b.to_str(); }}");
            assert_eq!(hits_in(file, &src), [(1, "path-text")], "{src}");
            assert_eq!(hits_in(file, &src.replace(" Path", " Other")), []);
        }
    }

    #[test]
    fn round_cfg_blocks_propagate_only_possible_writes() {
        for attr in ["#[cfg(windows)]", "#[cfg(feature = \"gpu\")]", "#[cfg(unix)]"] {
            let src = format!(r#"let mut p = dir.canonicalize().unwrap(); {attr} {{ p = PathBuf::from("relative"); }} p.to_string_lossy();"#);
            assert_eq!(in_test(&src), if attr == "#[cfg(windows)]" { vec![] } else { vec![(3, "verbatim-path")] }, "{src}");
        }
        let src = r#"#[cfg(feature = "gpu")] #[test] fn t() { let mut p = dir.canonicalize().unwrap(); p = PathBuf::from("relative"); p.to_string_lossy(); }"#;
        assert_eq!(hits_in("crates/x/src/tests.rs", src), []);
        assert_eq!(
            in_test(
                r#"let mut p = dir.canonicalize().unwrap(); #[cfg(feature = "gpu")] { p = PathBuf::from("first"); p = PathBuf::from("second"); } p.to_string_lossy();"#
            ),
            [(3, "verbatim-path")]
        );
        assert_eq!(in_test("#[cfg(feature = \"gpu\")] { p ="), []);
    }

    #[test]
    fn round_unicode_whitespace_separates_path_tokens() {
        for gap in ["\u{000b}", "\u{0085}", "\u{200e}", "\u{200f}", "\u{2028}", "\u{2029}"] {
            let src = format!("let{gap}p{gap}={gap}dir.canonicalize().unwrap();{gap}p.to_string_lossy();");
            assert_eq!(in_test(&src), [(3, "verbatim-path")], "{src}");
            let src = format!("fn same<'寿>(a:{gap}&'寿{gap}Path, b:{gap}&'寿{gap}Path) {{ a.to_str() == b.to_str() }}");
            assert_eq!(hits_in("crates/engine/src/file_access.rs", &src), [(1, "path-text")], "{src}");
        }
        assert_eq!(in_test(r#"let p = PathBuf::from("relative"); p.to_string_lossy();"#), []);
        assert_eq!(in_test("let\u{0085}p = dir.canonicalize("), []);
    }
}
