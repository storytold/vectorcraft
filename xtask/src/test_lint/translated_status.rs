//! The `translated-status` rule: a status message that is stored in the language of the interface, and the OK of a dialog
//! that is refused with a reason in that language.
//!
//! The status bar keeps its message in English, translates it with `i18n::msg` when it draws, and gives the same
//! text to agents and scripts. `app.status(tl!("No document"))` stores the translation instead, so an agent reads
//! another text in each language, and the message stays in the old language after the language is changed.
//!
//! In the code of the interface and the apps that ships, the rule reports a `tl!`, an `i18n::msg(…)` and the other
//! functions of [`TRANSLATORS`] in the argument of `.status(…)` and the other [`SETTERS`] of the app, or in the value of
//! `ui.status`. It follows a local that is the whole argument into its `let` or its `let Some(…)`, a parameter that is
//! the whole argument into the calls of its function in the same file, and a call of a function of the same file into
//! the texts that the function returns.
//!
//! A dialog shows the translation of the reason that refuses its OK, and the reply to the agent that pressed OK has the
//! English text. The rule reports the same functions in such a reason. It starts at the callback of `open_held` and
//! `open_held_with`, at the callback that a function returns as a `HeldOk`, at the reason of `app.refusal(id, why)`, and
//! at the value whose error a closure, a `match` arm or an `if let` calls `why`. From there it goes through the functions
//! and the methods of the same file that are called and return a `Result`, and it reads the errors that they make: the
//! argument of each `Err(…)`, `ok_or(…)`, `ok_or_else(…)` and `map_err(…)`. A parameter in such an error has the
//! arguments of the calls on this way alone, and not those of another caller.
//!
//! The rule does not report:
//!
//! - a `tl_later!` or an `i18n::msg_n(…)`, which keep the English text;
//! - a `.status(…)` of another value than `app`, such as a badge that draws its text itself;
//! - a field with another path than `ui.status`, because the code that draws it can expect the translation;
//! - a status message from a method, from a function in another file, or from a function that returns a `Result`;
//! - a reason from a function in another file, from a method whose name two types of the file have, or from a call whose
//!   error is left out, as in `check(app).is_ok()`, also through a local that holds the result, or only shown, as in `if let Err(why) = check(app) { app.show(why); }`.

use std::collections::BTreeMap;

use super::flow::{
    Callable, Source, Span, arguments, bare, binding, callables, called, calls_of, code_of, holder, in_async_block, is_method, path_start, plain_let,
    receiver, std_drop, unborrowed, unnamed,
};
use super::loops::{is_word, shipped};
use super::name_scopes::binders;
use super::{
    File, Hit, Rule, block_tail_start, calls_at, closure_body_start, closure_params_end, conditional_let, contains, enclosing_open, is_assignment,
    is_ident, let_body, let_pattern_end, loop_body, matching, norm, plain_local, skip_turbofish, skip_ws, statement_end, statement_start,
    top_level_at, words,
};

/// The methods of the app that store a status message.
const SETTERS: &[&str] = &["status", "status_first", "status_with_command_warnings", "status_with_sentences"];

/// The methods that give a `Result` the error that their argument makes.
const ERROR_METHODS: &[&str] = &["map_err", "ok_or", "ok_or_else"];

/// The methods that leave the error of their `Result` out.
const ERROR_DROPPED: &[&str] = &["is_err", "is_ok", "is_ok_and", "map_or", "ok", "or", "unwrap_or", "unwrap_or_default"];

/// The methods that give the error of their `Result` to a closure, which can leave it out: `|_| "Busy"`.
const ERROR_GIVEN: &[&str] = &["map_err", "map_or_else", "or_else", "unwrap_or_else"];

/// How many locals the value of a reason is followed through.
const LOCALS: usize = 8;

/// The functions of `i18n` that translate, into the language of the interface or into the one that they are given.
const TRANSLATORS: &[&str] = &[
    "colon",
    "effect_menu_label",
    "effect_name",
    "label_or_name",
    "message",
    "message_keeping",
    "message_keeping_script_name",
    "msg",
    "msg_font_error",
    "msg_job",
    "msg_keeping",
    "msg_keeping_script_name",
    "msg_list",
    "msg_print_parts",
    "msg_sentences",
    "msg_with_reveal_error",
    "note",
    "numbered_label",
    "page_box_name",
    "reason",
    "status_tool_name",
    "t",
    "t_id",
    "t_name",
    "tn",
    "toast_text",
    "tool_name",
    "tr",
    "tr_ctx",
    "tr_ctx_row",
    "tr_id",
    "trn",
];

/// What is followed on the way to a text, for the function or the closure at the index: the texts that it returns, or
/// what its callers give the parameter at the second index. A step is taken once on a way, so each way ends.
type Step = (usize, Option<usize>);

/// A call: where its name starts, the name, and whether it is a method.
type Call = (usize, String, bool);

/// Code that the OK of a dialog runs, and the function or the closure of [`Code::all`] that holds it.
type Run = (Span, Option<usize>);

/// A call from one run to another: its place, and the indexes of the run that it is in and of the run that it starts.
type Way = (usize, usize, usize);

/// The code that the OK of a dialog runs, and the calls that lead from one part of it to another.
#[derive(Clone, Copy)]
struct Reached<'a> {
    runs: &'a [Run],
    ways: &'a [Way],
}

/// The code of a file that ships, and its functions.
struct Code<'a> {
    file: &'a File<'a>,
    m: &'a [u8],
    all: Vec<Callable>,
}

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    let interface = file.path.starts_with("crates/ui-") || file.path.starts_with("apps/");
    let translates = contains(&file.m, b"tl!") || contains(&file.m, b"i18n::");
    let refuses = [&b"open_held"[..], b"HeldOk", b".refusal"].into_iter().any(|name| contains(&file.m, name));
    if !interface || !translates || !refuses && !contains(&file.m, b"status") {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let calls = calls_at(&m, 0, m.len());
    let set = calls.iter().filter(|(at, name, method)| *method && SETTERS.contains(&name.as_str()) && is_app(&m, *at));
    let given = set.filter_map(|(at, ..)| match arguments(&m, *at)[..] {
        [message] => Some((*at, message)),
        _ => None,
    });
    let messages: Vec<(usize, Span)> =
        given.chain(words(&m, b"status", 0, m.len()).into_iter().filter_map(|at| Some((at, stored(&m, at)?)))).collect();
    if messages.is_empty() && !refuses {
        return vec![];
    }
    let code = Code { file, all: callables(&m), m: &m };
    let mut hits: Vec<Hit> = messages.into_iter().flat_map(|(at, message)| code.hits(at, message)).collect();
    if refuses {
        hits.extend(code.refusals(&calls));
    }
    hits
}

impl Code<'_> {
    /// A hit for each translated text that the message stored at `at` can be.
    fn hits(&self, at: usize, message: Span) -> Vec<Hit> {
        let set = self.file.lines.of(at);
        let hit = |places: Vec<usize>| {
            let lines: Vec<usize> = places.iter().map(|&place| self.file.lines.of(place)).collect();
            let note = if lines[0] == set { String::new() } else { format!(", set on line {set},") };
            let note = format!("the status bar's message{note} is stored in the language of the interface");
            let hit = self.file.hit(places[0], Rule::TranslatedStatus, "", note);
            // A change of any of the places counts.
            Hit { gates: lines.into_iter().chain([set]).collect(), ..hit }
        };
        self.translated(message, at, &[]).into_iter().map(hit).collect()
    }

    /// A hit for each translated text that the OK of a dialog can be refused with. Two dialogs that share the text
    /// share its hit.
    fn refusals(&self, calls: &[Call]) -> Vec<Hit> {
        let mut hits: BTreeMap<usize, Hit> = BTreeMap::new();
        for (at, name, method) in calls {
            for places in self.refused_with(*at, name, *method) {
                let lines: Vec<usize> = places.iter().map(|&place| self.file.lines.of(place)).collect();
                let hit = hits.entry(places[0]).or_insert_with(|| {
                    let asked = self.file.lines.of(*at);
                    let on = if lines[0] == asked { String::new() } else { format!(" on line {asked}") };
                    let note = format!("the OK of the dialog{on} is refused with a reason in the language of the interface");
                    self.file.hit(places[0], Rule::TranslatedStatus, "", note)
                });
                // A change of any of the places counts.
                hit.gates.extend(lines);
            }
        }
        hits.into_values().collect()
    }

    /// The translated texts that the OK of a dialog can be refused with, when the call of `name` at `at` opens the dialog,
    /// boxes its callback or shows the reason. Each has its places, as in [`Code::errors`].
    fn refused_with(&self, at: usize, name: &str, method: bool) -> Vec<Vec<usize>> {
        let argument = |index: usize| arguments(self.m, at).get(index).copied();
        let callback = match name {
            "open_held" | "open_held_with" if !method => argument(2),
            "new" if !method && self.boxes_callback(at) => argument(0),
            "refusal" if method && is_app(self.m, at) => {
                let Some(why) = argument(1) else { return vec![] };
                return [passed_on(self.translated(why, at, &[]), at), self.errors(self.reason(why, at), at)].concat();
            }
            _ => None,
        };
        callback.map_or(vec![], |callback| self.errors(self.callback(callback), at))
    }

    /// Whether the `new` at `at` boxes the callback that its function returns as a `HeldOk`.
    fn boxes_callback(&self, at: usize) -> bool {
        let boxed = self.m[path_start(self.m, at)..at].ends_with(b"Box::");
        boxed && holder(&self.all, at).is_some_and(|own| self.return_type(own).is_some_and(|given| given.contains("HeldOk")))
    }

    /// The code that the callback `span` runs: the closure that it is, or the function or the closure that it names.
    fn callback(&self, span: Span) -> Vec<Run> {
        let (from, to) = unborrowed(self.m, span);
        if let Some(pipe) = closure_pipe(self.m, from) {
            let code = closure_params_end(self.m, pipe, to).map(|end| (closure_body_start(self.m, end, to), to));
            return code.map(|code| (code, holder(&self.all, from))).into_iter().collect();
        }
        let last = to - self.m[from..to].iter().rev().take_while(|&&c| is_ident(c)).count();
        let name = norm(&self.m[last..to]);
        if !plain_local(&name) || path_start(self.m, last) != from {
            return vec![];
        }
        called(self.file, &self.all, &name, last).into_iter().map(|callee| (code_of(self.m, &self.all[callee]), Some(callee))).collect()
    }

    /// The code that makes the reason `why` at `at`. The reason can come from a closure or pattern that names the
    /// error, or from a `match` that returns the error as its value.
    fn reason(&self, why: Span, at: usize) -> Vec<Run> {
        let (from, to) = unborrowed(self.m, why);
        let text = norm(&self.m[from..to]);
        let name = uncopied(&text);
        let bound = plain_local(name).then(|| binding(self.m, &self.all, name, at)).flatten();
        let code = match bound {
            Some((place, None)) => let_value(self.m, place, &format!("Err({name})")).or_else(|| self.handled(place)),
            Some((_, Some(Source::Let(value)))) => self.matched_reason(value),
            _ => self.matched_reason((from, to)),
        };
        let run = |span: Span| (span, holder(&self.all, span.0));
        std::iter::successors(code, |&span| {
            let value = self.first_local(span)?;
            Some(self.matched_reason(value).unwrap_or(value))
        })
        .take(LOCALS)
        .map(run)
        .collect()
    }

    /// The scrutinee of a `match` that gives its error as the reason.
    fn matched_reason(&self, span: Span) -> Option<Span> {
        let (from, to) = bare(self.m, span);
        let m = &self.m[..to];
        let head = from + "match".len();
        let (open, close) = is_word(m, from, b"match").then(|| loop_body(m, head)).flatten()?;
        (close + 1 == to && error_arms(self.m, open).any(|(name, body)| returns_name(self.m, &name, body))).then_some((head, open))
    }

    /// The expression whose error the closure or the `match` arm at `place` gets.
    fn handled(&self, place: usize) -> Option<Span> {
        let open = enclosing_open(self.m, place)?;
        if self.m[open] == b'(' {
            let method = open - self.m[..open].iter().rev().take_while(|&&c| is_ident(c)).count();
            return self.m[..method].trim_ascii_end().ends_with(b".").then(|| receiver(self.m, method));
        }
        let mut heads = words(self.m, b"match", 0, open).into_iter().rev().map(|at| at + "match".len());
        heads.find(|&head| loop_body(self.m, head).is_some_and(|(body, _)| body == open)).map(|head| (head, open))
    }

    /// The value of the local that the expression `span` is or asks something of: that of `done` in `done.map(drop)`.
    fn first_local(&self, span: Span) -> Option<Span> {
        let (from, to) = unborrowed(self.m, span);
        let end = from + self.m[from..to].iter().take_while(|&&c| is_ident(c)).count();
        let name = norm(&self.m[from..end]);
        let asked = || matches!(self.m.get(skip_ws(self.m, end)), Some(b'.' | b'?'));
        match binding(self.m, &self.all, &name, from).filter(|_| plain_local(&name) && (end == to || asked()))? {
            (_, Some(Source::Let(value))) => Some(value),
            (place, None) => let_value(self.m, place, &format!("Some({name})")),
            _ => None,
        }
    }

    /// The translated texts that the code `first` and the functions of the file that it calls can give as an error, each
    /// as its places: where it is translated, where it is passed on and made an error, each call that leads there, and
    /// `at`, where a dialog gets the code.
    fn errors(&self, first: Vec<Run>, at: usize) -> Vec<Vec<usize>> {
        let (mut runs, mut ways, mut made) = (first, vec![], vec![]);
        let mut next = 0;
        while let Some(&(code, own)) = runs.get(next) {
            // A closure with a name runs where it is called.
            let here = |at: usize| holder(&self.all, at) == own && !in_async_block(self.m, code.0, at);
            let calls: Vec<Call> = calls_at(self.m, code.0, code.1).into_iter().filter(|(at, ..)| here(*at)).collect();
            let errors = words(self.m, b"Err", code.0, code.1).into_iter().filter(|&at| here(at) && !is_pattern(self.m, at));
            let changed = calls.iter().filter(|(_, name, method)| *method && ERROR_METHODS.contains(&name.as_str())).map(|(at, ..)| *at);
            let given = errors.chain(changed).filter(|&at| !drops_error(self.file, self.m, &self.all, at));
            made.extend(given.filter_map(|at| Some((next, at, *arguments(self.m, at).first()?))));
            for (at, name, method) in &calls {
                for callee in self.fallible(*at, name, *method) {
                    let run: Run = (code_of(self.m, &self.all[callee]), Some(callee));
                    let started = runs.iter().position(|&known| known == run).unwrap_or_else(|| {
                        runs.push(run);
                        runs.len() - 1
                    });
                    ways.push((*at, next, started));
                }
            }
            next += 1;
        }
        // Only now every call that the dialog's code makes is known.
        let reached = Reached { runs: &runs, ways: &ways };
        let texts = |(run, made, error): (usize, usize, Span)| {
            let places = self.translated_from(error, made, &[], reached).into_iter();
            places.map(|places| [places, vec![made], calls_to(&ways, run), vec![at]].concat()).collect::<Vec<_>>()
        };
        made.into_iter().flat_map(texts).collect()
    }

    /// Whether the code of a dialog makes the call of `callee` at `call`. A function that the code of no dialog runs, or
    /// that only holds a part of that code, takes what each of its callers gives it.
    fn is_reached(&self, callee: usize, call: usize, reached: Reached) -> bool {
        let whole = code_of(self.m, &self.all[callee]);
        let mut runs = reached.runs.iter().filter(|(_, own)| *own == Some(callee)).peekable();
        runs.peek().is_none() || runs.any(|&(code, _)| code != whole) || reached.ways.iter().any(|&(at, ..)| at == call)
    }

    /// The functions of the file that the call of `name` at `at` runs and that return a `Result` whose error the call gives
    /// on.
    fn fallible(&self, at: usize, name: &str, method: bool) -> Vec<usize> {
        let named: Vec<usize> = (0..self.all.len()).filter(|&i| self.all[i].name == name).collect();
        if named.is_empty() || drops_error(self.file, self.m, &self.all, at) {
            return vec![];
        }
        let callees = match named[..] {
            // Nothing tells which type a method is called on.
            [only] if method && is_method(&self.all[only]) => vec![only],
            _ if method => vec![],
            _ => called(self.file, &self.all, name, at),
        };
        callees.into_iter().filter(|&callee| self.gives(callee, |given| given.contains("Result"))).collect()
    }

    /// The translated texts that `span`, used at `at`, can be, each as its places: where it is translated, and then
    /// where it is passed on. `span` is read as the value of the local that it names, as that argument of each call of
    /// the function whose parameter it names, or as an expression. `way` is what has been followed up to here.
    fn translated(&self, span: Span, at: usize, way: &[Step]) -> Vec<Vec<usize>> {
        self.translated_from(span, at, way, Reached { runs: &[], ways: &[] })
    }

    /// [`Code::translated`] in the code of a dialog: a parameter of a function that this code runs is read as the argument
    /// of the calls in `reached` alone.
    fn translated_from(&self, span: Span, at: usize, way: &[Step], reached: Reached) -> Vec<Vec<usize>> {
        let (from, to) = unborrowed(self.m, span);
        let text = norm(&self.m[from..to]);
        let name = uncopied(&text);
        let bound = plain_local(name).then(|| binding(self.m, &self.all, name, at)).flatten();
        let value = match bound {
            Some((_, Some(Source::Let(value)))) => Some(value),
            Some((place, None)) => let_value(self.m, place, &format!("Some({name})")),
            _ => None,
        };
        if let Some(value) = value.filter(|value| value.0 < at) {
            return passed_on(self.translated_from(value, value.0, way, reached), value.0);
        }
        match bound {
            Some((_, Some(Source::Param(callee, index)))) if !way.contains(&(callee, Some(index))) => {
                let way = [way, [(callee, Some(index))].as_slice()].concat();
                let calls = calls_of(self.file, &self.all, callee).into_iter().filter(|(call, _)| self.is_reached(callee, *call, reached));
                let given = calls.filter_map(|(call, arguments)| Some((call, *arguments.get(index)?)));
                given.flat_map(|(call, text)| passed_on(self.translated_from(text, call, &way, reached), call)).collect()
            }
            _ => Some(self.in_expression((from, to), way)).filter(|places| !places.is_empty()).into_iter().collect(),
        }
    }

    /// Where the expression `span` is translated, by itself or in the functions of the file that it calls.
    fn in_expression(&self, span: Span, way: &[Step]) -> Vec<usize> {
        let of_call = |(at, name, method): (usize, String, bool)| {
            let translates = translates(self.m, at, &name);
            if !translates && (method || name.ends_with('!')) || !in_value(self.m, span, at) {
                return vec![];
            }
            if translates {
                return vec![at];
            }
            let mut places: Vec<usize> = called(self.file, &self.all, &name, at).into_iter().flat_map(|callee| self.returned(callee, way)).collect();
            if !places.is_empty() {
                places.push(at);
            }
            places
        };
        calls_at(self.m, span.0, span.1).into_iter().flat_map(of_call).collect()
    }

    /// Where the texts that the function or the closure `callee` returns are translated.
    fn returned(&self, callee: usize, way: &[Step]) -> Vec<usize> {
        if way.contains(&(callee, None)) || !self.gives_text(callee) {
            return vec![];
        }
        let own = &self.all[callee];
        // What the callers give a parameter of `callee` is not the text of this call.
        let steps: Vec<Step> = (0..own.params.len()).map(Some).chain([None]).map(|step| (callee, step)).collect();
        let way = [way, steps.as_slice()].concat();
        let (from, to) = code_of(self.m, own);
        let leaves =
            |&at: &usize| holder(&self.all, at) == Some(callee) && unnamed(self.m, &self.all, at).is_none() && !in_async_block(self.m, from, at);
        let early = words(self.m, b"return", from, to).into_iter().filter(leaves).map(|at| return_value(self.m, at, to));
        early.chain([(block_tail_start(self.m, from, to), to)]).flat_map(|value| self.translated(value, value.0, &way).concat()).collect()
    }

    /// Whether the function or the closure returns a text.
    fn gives_text(&self, callee: usize) -> bool {
        self.gives(callee, |given| ["str", "String"].iter().any(|text| given.contains(text)) && !given.contains("Result"))
    }

    /// Whether the return type of the function or the closure is one that `wanted` takes. A closure that does not name its
    /// return type can return any.
    fn gives(&self, callee: usize, wanted: impl Fn(&str) -> bool) -> bool {
        self.return_type(callee).map_or(self.all[callee].scope.is_some(), |given| wanted(&given))
    }

    /// The return type that the function or the closure names.
    fn return_type(&self, callee: usize) -> Option<String> {
        let own = &self.all[callee];
        // The return type of a closure is between its parameters and its code.
        let (from, to) = if own.scope.is_some() { (own.body.0 + 1, code_of(self.m, own).0) } else { (own.span.0, own.body.0) };
        let to = words(self.m, b"where", from, to).first().copied().unwrap_or(to);
        let signature = norm(&self.m[from..to]);
        top_level_at(&signature, "->").last().map(|&arrow| signature[arrow..].to_owned())
    }
}

/// `texts` with `place`, which passes each of them on.
fn passed_on(mut texts: Vec<Vec<usize>>, place: usize) -> Vec<Vec<usize>> {
    for places in &mut texts {
        places.push(place);
    }
    texts
}

/// `text` without the call at its end that copies it or changes its type: `why` for `why.clone()`.
fn uncopied(text: &str) -> &str {
    let copies = [".clone()", ".into()", ".to_owned()", ".to_string()", ".as_ref()", ".as_deref()"];
    copies.iter().find_map(|end| text.strip_suffix(end)).unwrap_or(text)
}

/// The value that the `let` at `at` reads into `pattern`, up to the `&&`, the block or the `else` after it. A value that
/// holds a block itself, as a `match` does, is not read.
fn let_value(m: &[u8], at: usize, pattern: &str) -> Option<Span> {
    let from = at + "let".len();
    let equals = m[at..].starts_with(b"let").then(|| let_pattern_end(m, from))?;
    if norm(&m[from..equals]) != pattern || !is_assignment(m, equals) {
        return None;
    }
    let mut end = equals + 1;
    while end < m.len() && !matches!(m[end], b'{' | b';') && !m[end..].starts_with(b"&&") {
        end = if matches!(m[end], b'(' | b'[') { matching(m, end)? + 1 } else { end + 1 };
    }
    let value = m[..end].trim_ascii_end();
    let before_else = value.strip_suffix(b"else").filter(|value| !value.last().is_some_and(|&c| is_ident(c)));
    Some((equals + 1, before_else.unwrap_or(value).len()))
}

/// Whether the call of `name` at `at` gives a text in the language of the interface.
fn translates(m: &[u8], at: usize, name: &str) -> bool {
    let of_i18n = || m[path_start(m, at)..at].strip_suffix(b"i18n::").is_some_and(|path| path.is_empty() || path.ends_with(b"::"));
    name == "tl!" || TRANSLATORS.contains(&name) && of_i18n()
}

/// The value of the `return` at `at` in the code up to `to`: it ends at the `;`, at the `,` of a `match` arm or with the
/// block.
fn return_value(m: &[u8], at: usize, to: usize) -> Span {
    let from = at + "return".len();
    let mut end = from;
    while end < to && !b";,)]}".contains(&m[end]) {
        end = match m[end] {
            b'(' | b'[' | b'{' => matching(m, end).map_or(to, |close| close + 1),
            _ => end + 1,
        };
    }
    (from, end.min(to))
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

/// Whether the `Err(…)` at `at` is a pattern: `Err(e) =>`, `Some(Err(e)) if ready =>`, `if let Err(e) = read()`.
fn is_pattern(m: &[u8], at: usize) -> bool {
    let around = |&open: &usize| enclosing_open(m, open).filter(|&outer| m[outer] != b'{');
    let open = skip_turbofish(m, skip_ws(m, at + "Err".len()));
    std::iter::successors(Some(open), around).filter_map(|open| matching(m, open)).any(|close| {
        let next = skip_ws(m, close + 1);
        let rest = &m[next..];
        rest.starts_with(b"=>") || rest.starts_with(b"|") && !rest.starts_with(b"||") || is_word(m, next, b"if") || is_assignment(m, next)
    })
}

/// Whether the code around the call at `at` leaves the error of its `Result` out: a method after it, as in
/// `check(app).is_ok()` and `check(app).map(drop).map_err(|_| "Busy")`, a `drop` around it, or what reads it
/// ([`reads_no_error`], [`stored_without_error`]).
fn drops_error(file: &File, m: &[u8], all: &[Callable], at: usize) -> bool {
    let Some(end) = call_end(m, at) else { return false };
    let from = if m[..at].trim_ascii_end().ends_with(b".") { receiver(m, at).0 } else { path_start(m, at) };
    leaves_error(file, m, all, (from, end))
}

/// Where the call whose name starts at `at` ends.
fn call_end(m: &[u8], at: usize) -> Option<usize> {
    let end = at + m[at..].iter().take_while(|&&c| is_ident(c)).count();
    matching(m, skip_turbofish(m, skip_ws(m, end))).map(|close| close + 1)
}

/// [`drops_error`] for the `Result` at `from..end`: a call, or a local that holds the result of one.
fn leaves_error(file: &File, m: &[u8], all: &[Callable], (from, mut end): Span) -> bool {
    let is_one = |method: usize, names: &[&str]| names.iter().any(|name| is_word(m, method, name.as_bytes()));
    let ignored = |method: usize| arguments(m, method).first().is_some_and(|&closure| replaces_error(file, m, closure));
    loop {
        let next = skip_ws(m, end);
        if m.get(next) != Some(&b'.') {
            let span = (from, end);
            return m.get(next) != Some(&b'?')
                && (is_dropped(file, m, all, span) || reads_no_error(file, m, from) || stored_without_error(file, m, all, span));
        }
        let call = skip_ws(m, next + 1);
        if is_one(call, ERROR_DROPPED) || is_one(call, ERROR_GIVEN) && ignored(call) {
            return true;
        }
        let Some(close) = call_end(m, call) else { return false };
        end = close;
    }
}

/// Whether the closure `span`, which gets an error, gives another value and only shows the error, as in
/// `|why| { app.show(why); "Busy" }`. A closure that assigns the error, gives it to one of the methods of [`KEEPING`] or
/// the calls of [`KEEPING_CALLS`], returns early, also by any `?`, or names it in its value can give the error on.
fn replaces_error(file: &File, m: &[u8], (from, to): Span) -> bool {
    let Some(pipe) = closure_pipe(m, from) else { return false };
    let first = skip_ws(m, pipe + 1);
    if is_word(m, first, b"_") {
        return true;
    }
    let Some(end) = closure_params_end(m, pipe, to) else { return false };
    // `mut` and `ref` are of one length.
    let marked = is_word(m, first, b"mut") || is_word(m, first, b"ref");
    let at = if marked { skip_ws(m, first + "mut".len()) } else { first };
    let after = at + m[at..end].iter().take_while(|&&c| is_ident(c)).count();
    let name = norm(&m[at..after]);
    // Another pattern, such as `Error { why }`, is not read.
    if !plain_local(&name) || !matches!(m[skip_ws(m, after)], b'|' | b':') {
        return false;
    }
    let (from, to) = bare(m, (closure_body_start(m, end, to), to));
    // The text of the file, because a format string can hold the name: `"Busy: {why}"`.
    let uses = words(file.src, name.as_bytes(), from, to);
    if uses.is_empty() {
        return true;
    }
    let block = m.get(from) == Some(&b'{') && matching(m, from) == to.checked_sub(1);
    let leaves = || m[from..to].contains(&b'?') || [&b"let"[..], b"return"].iter().any(|word| !words(m, word, from, to).is_empty());
    let stores = |at: usize| (statement_start(m, from, at)..statement_end(m, at)).any(|at| is_assignment(m, at));
    // By place, because the name can be in a format string: `reasons.push(format!("{why}"))`.
    let kept = |at: usize| {
        calls_at(m, from, at).into_iter().any(|(call, name, method)| {
            let keeps = if method { KEEPING } else { KEEPING_CALLS };
            keeps.contains(&name.as_str()) && holds(m, call, at)
        })
    };
    block && !leaves() && !passes_error(file, m, &name, (from, to)) && {
        let tail = block_tail_start(m, from + 1, to - 1);
        uses.into_iter().all(|at| at < tail && !stores(at) && !kept(at))
    }
}

/// The methods that keep an argument for later, as in `reason.replace(why)`.
const KEEPING: &[&str] = &["extend", "get_or_insert", "insert", "insert_str", "push", "push_back", "push_str", "replace", "send", "set"];

/// The functions and the macros that keep an argument for later, as in `mem::replace(&mut reason, why)`.
const KEEPING_CALLS: &[&str] = &["replace", "write!", "writeln!"];

/// Whether `at` is between the parentheses of the call whose name starts at `call`.
fn holds(m: &[u8], call: usize, at: usize) -> bool {
    let open = m[call..].iter().position(|&c| c == b'(').map(|open| call + open);
    open.is_some_and(|open| open < at && matching(m, open).is_some_and(|close| at < close))
}

/// Whether the `Result` at `from..end` is the whole value of a `let` with one name, and each use of that local leaves the
/// error out: `let result = check(app); let ready = result.is_ok();`.
fn stored_without_error(file: &File, m: &[u8], all: &[Callable], (from, end): Span) -> bool {
    let start = skip_ws(m, statement_start(m, 0, from));
    let Some((name, value)) = is_word(m, start, b"let").then(|| plain_let(m, start)).flatten() else { return false };
    if value.0 != from || m.get(skip_ws(m, end)) != Some(&b';') {
        return false;
    }
    let scope = enclosing_open(m, start).and_then(|open| matching(m, open)).unwrap_or(m.len());
    words(m, name.as_bytes(), end, scope).into_iter().all(|at| {
        let before = m[..at].trim_ascii_end();
        // A field or a method of the name, a new local of the name, and another local are not uses of this one.
        let other = before.ends_with(b".") || before.strip_suffix(b"let").is_some_and(|head| !head.last().is_some_and(|&c| is_ident(c)));
        if other || binding(m, all, &name, at).is_none_or(|(place, _)| place != start) {
            return true;
        }
        let read = before.strip_suffix(b"&").map_or(at, <[u8]>::len);
        // `result.map_err(|why| app.refusal(id, why))` gives the error to the dialog.
        words(m, b"refusal", at, statement_end(m, at)).is_empty() && leaves_error(file, m, all, (read, at + name.len()))
    })
}

/// Whether the value at `from..to` is what a call of the standard library's `drop` takes.
fn is_dropped(file: &File, m: &[u8], all: &[Callable], (from, to): Span) -> bool {
    let Some(head) = m[..from].trim_ascii_end().strip_suffix(b"(").map(<[u8]>::trim_ascii_end) else { return false };
    let Some(at) = head.strip_suffix(b"drop").map(<[u8]>::len) else { return false };
    is_word(m, at, b"drop")
        && !m[..at].trim_ascii_end().ends_with(b".")
        && m.get(skip_ws(m, to)) == Some(&b')')
        && std_drop(file, all, (path_start(m, at), head.len()))
}

/// Whether the `let` or the `match` that reads the `Result` at `from` does not give its error on: `let _ =`,
/// `if let Ok(row) =`, and an `if let Err(why) =` or a `match` that neither makes an error of `why` nor refuses a dialog
/// with it. A `why` that such code stores is not followed.
fn reads_no_error(file: &File, m: &[u8], from: usize) -> bool {
    let before = m[..from].trim_ascii_end();
    if before.strip_suffix(b"match").is_some_and(|before| !before.last().is_some_and(|&c| is_ident(c))) {
        let Some((open, _)) = loop_body(m, from) else { return false };
        let mut arms = error_arms(m, open).peekable();
        return arms.peek().is_some()
            && arms.all(|(name, body)| name == "_" || !(returns_name(m, &name, body) || passes_error(file, m, &name, body)));
    }
    let Some(equals) = before.strip_suffix(b"=").map(<[u8]>::len) else { return false };
    let block = enclosing_open(m, equals).map_or(0, |open| open + 1);
    let Some(at) = words(m, b"let", block, equals).last().copied() else { return false };
    let pattern = at + "let".len();
    let text = norm(&m[pattern..equals]);
    if let_pattern_end(m, pattern) != equals {
        return false;
    }
    text == "_"
        || text == "Err(_)"
        || ["_:", "Ok("].iter().any(|start| text.starts_with(start))
        || text.strip_prefix("Err(").and_then(|text| text.strip_suffix(')')).is_some_and(|name| {
            plain_local(name)
                && conditional_let(m, at)
                && let_body(m, pattern).is_some_and(|(_, open, close)| !passes_error(file, m, name, (open + 1, close)))
        })
}

/// The error bindings and bodies of the `match` arms inside `open`.
fn error_arms(m: &[u8], open: usize) -> impl Iterator<Item = (String, Span)> + '_ {
    let scopes = binders(m);
    (0..scopes.arms().len()).filter_map(move |i| {
        let arm = &scopes.arms()[i];
        if arm.owner?.0 != open {
            return None;
        }
        let pattern = norm(&m[arm.start..arm.guard]);
        let name = pattern.strip_prefix("Result::").unwrap_or(&pattern).strip_prefix("Err(")?.strip_suffix(')')?;
        plain_local(name).then(|| (name.to_owned(), (arm.arrow + 2, arm.end)))
    })
}

/// Whether the body gives the bound error as its value.
fn returns_name(m: &[u8], name: &str, span: Span) -> bool {
    let (from, to) = bare(m, span);
    let value = if m.get(from) == Some(&b'{') && matching(m, from) == to.checked_sub(1) {
        &m[block_tail_start(m, from + 1, to - 1)..to - 1]
    } else {
        &m[from..to]
    };
    name != "_" && uncopied(&norm(value)) == name
}

/// Whether the body uses the bound error to make an error or give a reason to the app, also inside a format string, as in
/// `app.refusal(id, format!("Busy: {why}"))`.
fn passes_error(file: &File, m: &[u8], name: &str, (from, to): Span) -> bool {
    // `{why}` and `{why:?}` between the parentheses of a macro, and not the text `{{why}}`.
    let captured = |at: usize| {
        let braces = file.src[..at].iter().rev().take_while(|&&c| c == b'{').count();
        braces % 2 == 1
            && matches!(file.src.get(at + name.len()), Some(b'}' | b':'))
            && enclosing_open(m, at).is_some_and(|open| m[..open].trim_ascii_end().ends_with(b"!"))
    };
    let named =
        |start, end| !words(m, name.as_bytes(), start, end).is_empty() || words(file.src, name.as_bytes(), start, end).into_iter().any(captured);
    let uses_name = |at| arguments(m, at).into_iter().any(|(start, end)| named(start, end));
    words(m, b"Err", from, to).into_iter().any(|at| !is_pattern(m, at) && uses_name(at))
        || words(m, b"refusal", from, to).into_iter().any(|at| m[..at].trim_ascii_end().ends_with(b".") && is_app(m, at) && uses_name(at))
}

/// The `|` before the parameters of the closure at `at`, which can start with `move`.
fn closure_pipe(m: &[u8], at: usize) -> Option<usize> {
    let from = skip_ws(m, at);
    let pipe = if is_word(m, from, b"move") { skip_ws(m, from + "move".len()) } else { from };
    (m.get(pipe) == Some(&b'|')).then_some(pipe)
}

/// The places of the calls in `ways` that lead to the run at the index `to`, also through other runs.
fn calls_to(ways: &[Way], to: usize) -> Vec<usize> {
    let (mut places, mut runs) = (vec![], vec![to]);
    let mut next = 0;
    while let Some(&run) = runs.get(next) {
        for &(at, from, _) in ways.iter().filter(|&&(.., started)| started == run) {
            places.push(at);
            if !runs.contains(&from) {
                runs.push(from);
            }
        }
        next += 1;
    }
    places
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
            ("app.status_with_sentences(vec![sent,\n    tl!(\"No document\").to_owned()]);", 3),
            ("app.status_with_command_warnings(&[tl!(\"No document\")]);", 2),
            ("app.ui.status = tl!(\"No document\").into();", 2),
            ("let reason = tl!(\"No document\");\nlog(reason);\napp.status(reason);", 2),
            ("let reason = crate::i18n::fmt(tl!(\"{name} is open\"), &[]);\napp.status(reason.clone());", 2),
            ("let reason = tl!(\"No document\");\nlet shown = reason;\napp.status(shown);", 2),
            ("app.status(crate::i18n::msg(&error));", 2),
            ("app.status(crate::i18n::msg_sentences(&parts));", 2),
            ("app.status(crate::i18n::tr_id(lang, id, name));", 2),
            ("app.status(crate::i18n::effect_name(lang, id).unwrap_or_default());", 2),
            ("app.status(crate::i18n::message(crate::i18n::current(), &error));", 2),
            ("app.ui.status = i18n::tn(n, \"1 file\", \"{n} files\");", 2),
            ("if let Some(reason) = first.then(|| tl!(\"No document\")) {\n    app.status(reason);\n}", 2),
            (
                "let refusal = match r {\n    Ok(_) => None,\n    Err(_) => Some(tl!(\"No document\")),\n};\nif first && let Some(reason) = refusal.as_deref() {\n    app.status(reason);\n}",
                4,
            ),
            ("let Some(reason) = first.then(|| tl!(\"No document\")) else { return };\napp.status(reason);", 2),
            ("let refusal = first.then(|| tl!(\"No document\"));\nlet Some(reason) = refusal else { return };\napp.status(reason);", 2),
            (
                "let label = |name: &str| {\n    log(name);\n    crate::i18n::fmt(tl!(\"{name} is open\"), &[(\"name\", name)])\n};\napp.status(label(\"a\"));",
                4,
            ),
        ] {
            assert_eq!(found(body), [line], "{body}");
        }
    }

    /// The lines with a hit in a file of the interface.
    fn lines_in(src: &str) -> Vec<usize> {
        hits_in("crates/ui-egui/src/closed.rs", src).into_iter().map(|h| h.line).collect()
    }

    #[test]
    fn a_translation_that_a_function_of_the_file_returns_is_reported() {
        let stored = "fn close(app: &mut App) {\n    app.status(format!(\"{}…\", label(app)));\n}\n";
        for (function, line) in [
            ("fn label(app: &App) -> &'static str {\n    tl!(\"Tracing the image\")\n}\n", 5),
            (
                "fn label(app: &App) -> String {\n    let n = app.rows();\n    if n == 0 {\n        return tl!(\"No rows\").into();\n    }\n    format!(\"{n}\")\n}\n",
                7,
            ),
            ("fn label(app: &App) -> Cow<'static, str> {\n    let text = crate::i18n::msg(app.reason());\n    text.into()\n}\n", 5),
            (
                "fn label(app: &App) -> String {\n    match app.kind() {\n        None => return tl!(\"No document\").into(),\n        Some(kind) => kind.name(),\n    }\n}\n",
                6,
            ),
            (
                "fn label(app: &App) -> Option<String> {\n    name(app)\n}\nfn name(app: &App) -> Option<String> {\n    Some(tl!(\"Layer\").into())\n}\n",
                8,
            ),
            ("fn label<F>(app: F) -> String\nwhere\n    F: Fn() -> bool,\n{\n    tl!(\"Layer\").into()\n}\n", 8),
        ] {
            assert_eq!(lines_in(&format!("{stored}{function}")), [line], "{function}");
        }
        let optional = "fn close(app: &mut App) {\n    if let Some(reason) = refusal(app) {\n        app.status(reason);\n    }\n}\nfn refusal(app: &App) -> Option<&'static str> {\n    (!app.open()).then_some(tl!(\"No document\"))\n}\n";
        assert_eq!(lines_in(optional), [7]);
        for function in [
            "fn label(app: &App) -> &'static str {\n    tl_later!(\"Tracing the image\")\n}\n",
            "fn label(app: &App) -> String {\n    log(tl!(\"Opening\"));\n    app.name()\n}\n",
            "fn label(app: &App) -> String {\n    label(app)\n}\n",
            "fn label(app: &App) -> Result<String, String> {\n    if app.busy() {\n        return Err(tl!(\"Busy\").into());\n    }\n    Ok(app.name())\n}\n",
            "fn label(app: &App) -> usize {\n    tl!(\"Layer\").len()\n}\n",
            "fn label(app: &App) -> String {\n    let shown = || { return tl!(\"Layer\"); };\n    app.name(shown)\n}\n",
            "fn label(app: &App) -> String {\n    app.each(|row| {\n        if row.first() {\n            return tl!(\"Layer\");\n        }\n        row.name()\n    });\n    app.name()\n}\n",
            "fn label(app: &App) -> &'static str {\n    let future = async { return tl!(\"Busy\"); };\n    let other = async move { if app.busy() { return tl!(\"Busy\"); } \"Ready\" };\n    \"Ready\"\n}\n",
            // The text of another call.
            "fn label(name: &str) -> String {\n    name.to_string()\n}\nfn show(ui: &mut Ui) {\n    ui.label(label(tl!(\"Layer\")));\n}\n",
            // The function is in another file.
            "use super::label;\nfn show(ui: &mut Ui) {\n    ui.label(tl!(\"Layer\"));\n}\n",
        ] {
            assert_eq!(lines_in(&format!("{stored}{function}")), [0; 0], "{function}");
        }
    }

    #[test]
    fn a_translation_given_to_a_function_that_stores_it_is_reported() {
        let stores = "fn announce(app: &mut App, text: &str) {\n    app.announce(text);\n    app.status(text);\n}\n";
        for (calls, lines) in [
            (
                "fn close(app: &mut App) {\n    announce(app, tl!(\"No document\"));\n    announce(app, \"Ready\");\n    announce(app, tl!(\"No variable\"));\n}\n",
                vec![6, 8],
            ),
            ("fn close(app: &mut App) {\n    let text = tl!(\"No document\");\n    announce(app, &text);\n}\n", vec![6]),
            (
                "fn close(app: &mut App) {\n    tell(app, tl!(\"No document\"));\n}\nfn tell(app: &mut App, reason: &str) {\n    announce(app, reason);\n}\n",
                vec![6],
            ),
            (
                "fn tell(app: &mut App, first: &str, then: &str) {\n    announce(app, first);\n    announce(app, then);\n}\nfn close(app: &mut App) {\n    tell(app, \"Ready\", tl!(\"No document\"));\n}\n",
                vec![10],
            ),
            ("fn close(app: &mut App) {\n    announce(app, tl_later!(\"No document\"));\n    log(app, tl!(\"No document\"));\n}\n", vec![]),
            // The translation is in the tests of the file.
            (
                "fn close(app: &mut App) {\n    announce(app, \"Ready\");\n}\n#[cfg(test)]\nmod tests {\n    fn tell(app: &mut App) {\n        super::announce(app, tl!(\"No document\"));\n    }\n}\n",
                vec![],
            ),
        ] {
            assert_eq!(lines_in(&format!("{stores}{calls}")), lines, "{calls}");
        }
    }

    #[test]
    fn an_english_status_and_other_texts_are_not_reported() {
        for body in [
            "app.status(\"No document\");",
            "app.status(crate::i18n::fmt(\"{name} is open\", &[(\"name\", name)]));",
            "app.status(tl_later!(\"No document\"));",
            "app.status(crate::i18n::msg_n(n, \"1 file\", \"{n} files\", &[]));",
            "ui.label(crate::i18n::msg(&error)); app.status(error);",
            "app.status(queue.t(\"Ready\")); app.status(far::msg(&error)); ui.label(i18n::t(\"Ready\"));",
            "app.status(error);",
            "let read = || -> Result<String, String> { Err(tl!(\"Busy\").into()) };\napp.status(read().unwrap_or_else(|_| \"Ready\".into()));",
            "app.status(match label { s if s == tl!(\"Open\") => \"Ready\", _ => \"Waiting\" });",
            "ui.label(tl!(\"No document\")); app.status(\"No document\");",
            "let label = tl!(\"No document\"); let label = message(r); app.status(label); ui.label(label);",
            "if let Some(reason) = refusal(app) && shown == tl!(\"Open\") { app.status(reason); }",
            "let Some(reason) = refusal(app) else { return ui.label(tl!(\"Ready\")) }; app.status(reason);",
            "if let Some(row) = first.then(|| tl!(\"Open\")) { app.status(reason); }",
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
    fn a_change_of_any_place_between_the_translation_and_the_status_counts() {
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
        let functions = concat!(
            "fn close(app: &mut App) {\n",
            "    let text = label();\n",
            "    log(app);\n",
            "    tell(app, &text);\n",
            "}\n",
            "fn tell(app: &mut App, text: &str) {\n",
            "    app.status(text);\n",
            "}\n",
            "fn label() -> String {\n",
            "    named(\"a\")\n",
            "}\n",
            "fn named(name: &str) -> String {\n",
            "    crate::i18n::fmt(tl!(\"{name} is open\"), &[(\"name\", name)])\n",
            "}\n",
        );
        for (src, lines) in
            [(src, vec![2, 4]), (branches, vec![2, 3, 5]), (block, vec![2, 6, 9, 10]), (choices, vec![2, 4, 7]), (functions, vec![2, 4, 7, 10, 13])]
        {
            assert_eq!(counting(src), lines, "{src}");
        }
    }

    /// The lines of `src` whose change counts for its only hit.
    fn counting(src: &str) -> Vec<usize> {
        let hits = hits_in("crates/ui-egui/src/closed.rs", src);
        assert_eq!(hits.len(), 1, "{src}");
        (1..=src.lines().count()).filter(|&line| touches(&hits[0], Some(&[line].into()))).collect()
    }

    #[test]
    fn a_translated_reason_that_refuses_a_dialog_is_reported() {
        let rows: [(&str, usize); _] = [
            (
                "fn open(app: &mut App) {\n    open_held(app, dialog, move |app, answer| {\n        if app.busy() {\n            return Err(tl!(\"Busy\").into());\n        }\n        app.add(answer)\n    });\n}\n",
                4,
            ),
            (
                "fn open(app: &mut App) {\n    let ok = |app: &mut App, name: &Name| app.add(name).ok_or(tl!(\"Type a name\").into());\n    host::open_held_with(app, dialog, ok, options);\n}\n",
                2,
            ),
            // Other spellings of `Err(…)`.
            ("fn open(app: &mut App) {\n    open_held(app, dialog, |app, name| {\n        Result::Err(tl!(\"Busy\").into())\n    });\n}\n", 3),
            ("fn open(app: &mut App) {\n    open_held(app, dialog, |app, name| {\n        Err::<(), String>(tl!(\"Busy\").into())\n    });\n}\n", 3),
            // The functions and the methods that the callback calls.
            (
                "fn open(app: &mut App) {\n    open_held(app, dialog, confirm);\n}\nfn confirm(app: &mut App, name: &Name) -> Result<(), String> {\n    let row = find(app, name)?;\n    app.select(row)\n}\nfn find(app: &App, name: &Name) -> Result<usize, String> {\n    app.row(name).ok_or_else(|| tl!(\"No such row\").to_string())\n}\n",
                9,
            ),
            (
                "fn open(app: &mut App) {\n    open_held(app, dialog, |app, draft| draft.commit(app));\n}\nimpl Draft {\n    fn commit(&self, app: &mut App) -> Result<(), String> {\n        app.add(self).map_err(|e| crate::i18n::msg(&e))\n    }\n}\n",
                6,
            ),
            (
                "fn open(app: &mut App) {\n    open_held(app, dialog, ok);\n}\nfn ok(app: &mut App, name: &Name) -> Result<(), String> {\n    if let Some(why) = refusal(app) {\n        return Err(why.into());\n    }\n    app.add(name)\n}\nfn refusal(app: &App) -> Option<&'static str> {\n    app.busy().then(|| tl!(\"Busy\"))\n}\n",
                11,
            ),
            // A callback for an opener in another file.
            (
                "fn dialog(app: &App) -> (Dialog, HeldOk<Name>) {\n    let ok = |app: &mut App, name: &Name| app.add(name).ok_or(tl!(\"Type a name\").into());\n    (Dialog::new(app), Box::new(ok))\n}\n",
                2,
            ),
            // The callback gives on the error that it names `_why`.
            (
                "fn open(app: &mut App) {\n    open_held(app, dialog, |app, name| check(app).map_err(|_why| _why.to_string()));\n}\nfn check(app: &App) -> Result<(), String> {\n    Err(tl!(\"Busy\").into())\n}\n",
                5,
            ),
            // A dialog that shows the reason itself.
            ("fn refuse(app: &mut App, id: Id) {\n    app.refusal(id, tl!(\"Busy\").into());\n}\n", 2),
            ("fn refuse(app: &mut App, id: Id) {\n    app.refusal (id, tl!(\"Busy\").into());\n}\n", 2),
            (
                "fn answer(app: &mut App, id: Id) {\n    if let Err(why) = check(app) {\n        app.refusal(id, why.clone());\n        app.status(why);\n    }\n}\nfn check(app: &App) -> Result<(), String> {\n    Err(tl!(\"Busy\").into())\n}\n",
                8,
            ),
            (
                "fn answer(app: &mut App, id: Id) {\n    let done = rename(app).map(drop);\n    let shown = done.map_err(|why| Label::from(app.refusal(id, why)));\n    app.show(shown);\n}\nfn rename(app: &mut App) -> Result<usize, String> {\n    Err(crate::i18n::fmt(tl!(\"{name} is taken\"), &[(\"name\", app.name())]))\n}\n",
                7,
            ),
            (
                "fn answer(app: &mut App, id: Id) {\n    let Some(result) = finish(app) else { return };\n    let shown = result.map_err(|why| Label::from(app.refusal(id, why)));\n    app.show(shown);\n}\nfn finish(app: &mut App) -> Option<Result<(), String>> {\n    Some(Err(tl!(\"Busy\").into()))\n}\n",
                7,
            ),
            (
                "fn answer(app: &mut App, id: Id) {\n    let why = match check(app) { Err(why) => why, Ok(()) => return };\n    app.refusal(id, why);\n}\nfn check(app: &App) -> Result<(), String> {\n    Err(tl!(\"Busy\").into())\n}\n",
                6,
            ),
            (
                "fn answer(app: &mut App, id: Id) {\n    let shown = match rename(app) {\n        Ok(_) => Ok(()),\n        Err(why) => Err(Label::from(app.refusal(id, why))),\n    };\n    app.show(shown);\n}\nfn rename(app: &mut App) -> Result<usize, String> {\n    app.free().ok_or(crate::i18n::t(\"The name is taken\").into())\n}\n",
                9,
            ),
        ];
        for (src, line) in rows {
            assert_eq!(lines_in(src), [line], "{src}");
        }
        let check = "fn check(app: &App) -> Result<(), String> { Err(tl!(\"Busy\").into()) }";
        let passed: [&str; _] = [
            "if let Err(why) = check(app) { return Err(why); } Ok(())",
            "if let Err(why) = check(app) { app.refusal(id, why); } Ok(())",
            "if let Err(why) = check(app) { return Err(format!(\"Busy: {why}\")); } Ok(())",
            "match check(app) { Err(why) => { app.refusal(id, format!(\"{why}\")); Ok(()) }, Ok(()) => Ok(()) }",
            "let Err(why) = check(app) else { return Ok(()) }; Err(why)",
            "match check(app) { Err(why) => Err(why), Ok(()) => Ok(()) }",
        ];
        for body in passed {
            let src = format!("fn open(app: &mut App) {{ open_held(app, dialog, |app, name| {{ {body} }}); }}\n{check}");
            assert_eq!(lines_in(&src), [2], "{src}");
        }
    }

    #[test]
    fn a_reason_in_english_and_a_text_that_refuses_no_dialog_are_not_reported() {
        let opened = "fn open(app: &mut App) {\n    open_held(app, dialog, ok);\n}\n";
        let rows: [&str; _] = [
            "fn ok(app: &mut App, name: &str) -> Result<(), String> {\n    app.show(tl!(\"Name\"));\n    if app.busy() {\n        return Err(tl_later!(\"Busy\").into());\n    }\n    app.add(name).ok_or_else(|| crate::i18n::fmt(\"{name} is taken\", &[(\"name\", name)]))\n}\n",
            // The `reason` of the pattern is another one than the label.
            "fn ok(app: &mut App, name: &str) -> Result<(), String> {\n    let reason = tl!(\"Name\");\n    if let Err(reason) = app.add(name) {\n        app.status(reason);\n    }\n    app.show(reason);\n    Ok(())\n}\n",
            // The callback asks only whether `check` refuses.
            "fn ok(app: &mut App, name: &str) -> Result<(), String> {\n    if check(app).is_ok() {\n        app.add(name);\n    }\n    Ok(())\n}\nfn check(app: &App) -> Result<(), String> {\n    Err(tl!(\"Busy\").into())\n}\n",
            // The callback reads `check` without its error.
            "fn ok(app: &mut App, name: &str) -> Result<(), String> {\n    let _ = check(app);\n    drop(check(app));\n    if let Ok(()) = check(app) {\n        app.add(name);\n    }\n    match check(app) {\n        Ok(()) => app.add(name),\n        Err(_) => Err(\"Busy\".into()),\n    }\n}\nfn check(app: &App) -> Result<(), String> {\n    Err(tl!(\"Busy\").into())\n}\n",
            "fn ok(app: &mut App, name: &str) -> Result<(), String> {\n    drop(check(app));\n    std::mem::drop(check(app));\n    app.add(name).map(drop)\n}\nfn check(app: &App) -> Result<(), String> {\n    Err(tl!(\"Busy\").into())\n}\n",
            "fn ok(app: &mut App, name: &str) -> Result<(), String> {\n    if let Err(why) = check(app) { app.show(why); }\n    match check(app) { Err(why) => app.show(why), Ok(()) => () };\n    Ok(())\n}\nfn check(app: &App) -> Result<(), String> {\n    Err(tl!(\"Busy\").into())\n}\n",
            "fn ok(app: &mut App, name: &str) -> Result<(), String> {\n    if let Err(why) = check(app) { app.show(why); return Err(\"Busy\".into()); }\n    Ok(())\n}\nfn check(app: &App) -> Result<(), String> {\n    Err(tl!(\"Busy\").into())\n}\n",
            "fn ok(app: &mut App, name: &str) -> Result<(), String> {\n    match check(app) { Err(why) => { app.show(why); return Err(\"Busy\".into()); }, Ok(()) => Ok(()) }\n}\nfn check(app: &App) -> Result<(), String> {\n    Err(tl!(\"Busy\").into())\n}\n",
            "fn ok(app: &mut App, name: &str) -> Result<(), String> {\n    let why = match check(app) { Err(_) => \"Busy\".to_string(), Ok(()) => return Ok(()) };\n    Err(app.refusal(id, why))\n}\nfn check(app: &App) -> Result<(), String> {\n    Err(tl!(\"Busy\").into())\n}\n",
            // The callback leaves out the error that it makes.
            "fn ok(app: &mut App, name: &str) -> Result<(), String> {\n    let known = app.row(name).ok_or(tl!(\"No such row\")).is_ok();\n    app.add(name, known)\n}\n",
            // The callback gives another reason than the one of `check`.
            "fn ok(app: &mut App, name: &str) -> Result<(), String> {\n    check(app).map(drop).map_err(|_| \"Busy\".to_string())?;\n    check(app).or_else(|_| app.add(name))\n}\nfn check(app: &App) -> Result<(), String> {\n    Err(tl!(\"Busy\").into())\n}\n",
            // The callback does not call `check`.
            "fn ok(app: &mut App, name: &str) -> Result<(), String> {\n    app.add(name)\n}\nfn check(app: &App) -> Result<(), String> {\n    Err(tl!(\"Busy\").into())\n}\n",
            // Two types have the method.
            "fn ok(app: &mut App, draft: &Draft) -> Result<(), String> {\n    draft.commit(app)\n}\nimpl Draft {\n    fn commit(&self, app: &mut App) -> Result<(), String> {\n        app.add(self)\n    }\n}\nimpl Row {\n    fn commit(&self, app: &mut App) -> Result<(), String> {\n        Err(tl!(\"Busy\").into())\n    }\n}\n",
            // A later result, and the reason of another value than the app.
            "fn ok(app: &mut App, held: &Held) -> Result<(), String> {\n    app.later(async { Err(tl!(\"Busy\")) });\n    held.refusal(id, tl!(\"Busy\"));\n    Ok(())\n}\n",
            "fn ok(app: &mut App, name: &str) -> Result<(), String> {\n    // test-lint: allow translated-status the text is a name\n    Err(tl!(\"Busy\").into())\n}\n",
        ];
        for functions in rows {
            assert_eq!(lines_in(&format!("{opened}{functions}")), [0; 0], "{functions}");
        }
    }

    /// A parameter that is the reason has the argument of the calls that the dialog's code makes, also through another
    /// function. What other code gives the same function is not a reason of the dialog.
    #[test]
    fn a_reason_in_a_parameter_comes_from_the_calls_of_the_dialog() {
        let helpers = concat!(
            "fn check(why: &str) -> Result<(), String> {\n    refuse(why)\n}\n",
            "fn refuse(why: &str) -> Result<(), String> {\n    Err(why.to_owned())\n}\n",
        );
        let rows: [(&str, &str, &[usize]); _] = [
            ("check(\"Busy\")", "check(tl!(\"Busy\"))", &[]),
            ("check(tl!(\"Busy\"))", "check(\"Busy\")", &[2]),
            ("check(tl!(\"Busy\"))", "refuse(tl!(\"Busy\"))", &[2]),
            ("refuse(\"Busy\")", "check(tl!(\"Busy\"))", &[]),
            ("{ let _ = check(tl!(\"Busy\")); refuse(\"Busy\") }", "Ok(())", &[]),
        ];
        for (held, panel, lines) in rows {
            let src = format!(
                "fn open(app: &mut App) {{\n    open_held(app, dialog, |app, name| {held});\n}}\nfn panel(app: &mut App) {{\n    app.show({panel});\n}}\n{helpers}"
            );
            assert_eq!(lines_in(&src), lines, "{src}");
        }
        // The function that opens the dialog takes the reason from each of its callers.
        let src = concat!(
            "fn open(app: &mut App, why: &'static str) {\n    open_held(app, dialog, move |app, name| Err(why.to_owned()));\n}\n",
            "fn panel(app: &mut App) {\n    open(app, tl!(\"Busy\"));\n}\n",
        );
        assert_eq!(lines_in(src), [5], "{src}");
    }

    /// A closure that gets the error and gives another text leaves the error out, whatever its parameter is called.
    #[test]
    fn a_closure_that_replaces_the_error_leaves_it_out() {
        for (closure, reported) in [
            ("|why| { app.show(why); \"Busy\".to_owned() }", false),
            ("|why: String| { if app.shows() { app.show(&why); } \"Busy\".to_owned() }", false),
            ("|_why| \"Busy\".to_owned()", false),
            ("|_: Box<dyn Iterator<Item = String>>| \"Busy\".to_owned()", false),
            ("|ref why| { app.show(why); \"Busy\".to_owned() }", false),
            ("|mut why| { why.push('!'); why }", true),
            ("|Refusal { why }| why", true),
            ("|why| { app.log(format!(\"{why}\"))?; \"Busy\".to_owned() }", true),
            ("|why| { app.show(&why); why }", true),
            ("|why| format!(\"Busy: {why}\")", true),
            ("|why| { app.show(&why); format!(\"Busy: {why}\") }", true),
            ("|why| { let text = why; app.show(1); text }", true),
            ("|why| { if app.shows() { return why; } \"Busy\".to_owned() }", true),
            ("|why| { text = why; text.clone() }", true),
            ("|why| { app.refusal(id, why); \"Busy\".to_owned() }", true),
            // The error in a format string.
            ("|why| { app.refusal(id, format!(\"{why}\")); \"Busy\".to_owned() }", true),
            ("|why| { app.refusal(id, format!(\"Busy: {why:?}\")); \"Busy\".to_owned() }", true),
            ("|why| { app.refusal(id, format!(\"{{why}}\")); \"Busy\".to_owned() }", false),
            ("|why| { app.refusal(id, \"{why}\".to_owned()); \"Busy\".to_owned() }", false),
            ("|why| { app.show(format!(\"{why}\")); \"Busy\".to_owned() }", false),
            // The error kept by a call.
            ("|why| { reason.replace(why); reason.take().unwrap() }", true),
            ("|why| { reasons.push(why.clone()); reasons.join(\" \") }", true),
            ("|why| { reasons.push(format!(\"{why}\")); reasons.join(\" \") }", true),
            ("|why| { std::mem::replace(&mut reason, why); reason.clone() }", true),
            ("|why| { write!(text, \"{why}\").unwrap(); text.clone() }", true),
            ("|why| { reasons.push(1); app.show(why); \"Busy\".to_owned() }", false),
        ] {
            let src = format!(
                "fn open(app: &mut App) {{ open_held(app, dialog, |app, name| check(app).map_err({closure})); }}\nfn check(app: &App) -> Result<(), String> {{ Err(tl!(\"Busy\").into()) }}"
            );
            assert_eq!(lines_in(&src), if reported { vec![2] } else { vec![] }, "{src}");
        }
    }

    /// A local that holds a result gives its error on only where a use of the local does.
    #[test]
    fn a_stored_result_counts_where_its_error_is_given_on() {
        for (body, reported) in [
            ("let result = check(app); let ready = result.is_ok(); app.show(ready); Ok(())", false),
            ("let result: Result<(), String> = check(app); if let Err(why) = &result { app.show(why); } Ok(())", false),
            ("let result = check(app); let other = result; drop(other); Ok(())", false),
            ("let result = check(app).map(drop); let result = result.is_ok(); app.show(result); Ok(())", false),
            ("let result = check(app); app.show(row.result); Ok(())", false),
            ("let result = check(app); if result.is_ok() { app.add(name); } result", true),
            ("let result = check(app); result?; Ok(())", true),
            ("let result = check(app); let other = result; other.map(drop)", true),
            ("let result = check(app); let _ = result.map_err(|why| app.refusal(id, why)); Ok(())", true),
            ("let result = check(app); if let Err(why) = result { return Err(why); } Ok(())", true),
        ] {
            let src = format!(
                "fn open(app: &mut App) {{ open_held(app, dialog, |app, name| {{ {body} }}); }}\nfn check(app: &App) -> Result<(), String> {{ Err(tl!(\"Busy\").into()) }}"
            );
            assert_eq!(lines_in(&src), if reported { vec![2] } else { vec![] }, "{src}");
        }
    }

    #[test]
    fn a_change_of_any_place_between_a_translated_reason_and_its_dialogs_counts() {
        let src = concat!(
            "fn open(app: &mut App) {\n",
            "    open_held(app, dialog, ok);\n",
            "    log(app);\n",
            "    open_held(app, other, |app, name| check(app));\n",
            "}\n",
            "fn ok(app: &mut App, name: &str) -> Result<(), String> {\n",
            "    check(app)?;\n",
            "    app.add(name)?;\n",
            "    check(app)\n",
            "}\n",
            "fn check(app: &App) -> Result<(), String> {\n",
            "    app.free().ok_or_else(\n",
            "        || tl!(\"Busy\").into(),\n",
            "    )\n",
            "}\n",
        );
        assert_eq!(counting(src), [2, 4, 7, 9, 12, 13]);
    }
}
