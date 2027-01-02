//! The `output-reads` rule: an export that measures its art and encodes it reads each linked file once.
//!
//! The page of an exported selection is the box of what the selection draws, linked files included. When a linked
//! file changes between that and the encoding, the file is drawn on a page that does not fit it. While an
//! `OutputReads` is alive, both steps use the file as it was first read.
//!
//! In the code of the commands and of the desktop interface that ships, the rule reports a function or a closure
//! that calls one of [`MEASURES`], or a parameter that gives a document and its box, and then an encoder.
//! The encoders include [`ENCODES`] and `encode` with a path ending in `fileio::`.
//! The rule also recognizes that path as the value of a local that the code calls.
//! The calls can be in functions and closures of the file that it runs. They need one `OutputReads` that a `let`
//! keeps over both, or an `OutputReads::go_on` over the encoding, which takes over the files that were read before.
//! An `OutputReads` is for the thread that it starts on. An encoding on another thread needs its own `go_on`.
//! For the code in a closure, an `OutputReads` from outside it counts when it is alive where the closure runs.
//!
//! It does not see an `OutputReads` of the caller, the steps of a function in another file, or that a measuring and
//! an encoding call are in two branches of which one runs.

use super::flow::{
    Callable, Source, Span, arguments, bare, binding, callables, called, closure_around, holder, is_declared, is_method, name_before, path_start,
    plain_let, receiver, runs, value_runs, whole_call,
};
use super::loops::shipped;
use super::{
    File, Hit, Rule, angle_end, block_close, calls_at, contains, is_ident, matching, name_at, skip_ws, statement_end, statement_start, words,
};
use std::cmp::Reverse;

/// Where the rule looks.
const FOLDERS: [&str; 2] = ["crates/engine/src/cmd/", "crates/ui-egui/src/"];

/// The files that declare the functions of [`MEASURES`] and [`ENCODES`].
const EXPORTERS: &str = "crates/engine/src/cmd/fileio";

/// The functions that measure or isolate the art of an export.
const MEASURES: [&str; 3] = ["export_doc", "export_source", "selection_doc"];

/// The functions that draw or write the art.
const ENCODES: [&str; 12] = [
    "automatic_pens",
    "encode_all",
    "encode_all_with_base",
    "encode_native_into",
    "encode_native_to",
    "encode_with_base",
    "encode_with_images",
    "encode_with_notes",
    "encode_with_notes_and_base",
    "encode_with_warnings",
    "encode_with_warnings_and_base",
    "write_native_with",
];

/// How many functions of the file the calls are followed through.
const STEPS: usize = 5;

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    let inside = FOLDERS.iter().any(|folder| file.path.starts_with(folder));
    let has_fileio_encode = || words(&file.m, b"encode", 0, file.m.len()).into_iter().any(|at| fileio_encode(&file.m, at, "encode").is_some());
    if !inside || !(ENCODES.iter().any(|name| contains(&file.m, name.as_bytes())) || has_fileio_encode()) {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let all = callables(&m);
    let code = Code { file, m: &m, guards: guards(&m, &all), threads: threads(&m), renames: renames(&m), all };
    let calls = code.calls();
    let mut known = vec![None; code.all.len()];
    for _ in 0..STEPS {
        known = calls.iter().enumerate().map(|(own, calls)| code.whole(own, calls, &known)).collect();
    }
    let mut hits = vec![];
    for calls in &calls {
        let steps: Vec<(&Call, Step)> = calls.iter().filter_map(|call| Some((call, call.step(&known)?))).collect();
        for &(encode, step) in &steps {
            let Step::Encodes { goes_on: false, away } = step else { continue };
            if !away && code.goes_on(encode.at) {
                continue;
            }
            // The arguments of a call run before it.
            let before =
                |&&(call, step): &&(&Call, Step)| step == Step::Measures && call.at < encode.end && (away || !code.shared(call.at, encode.at));
            let Some((measure, _)) = steps.iter().find(before) else { continue };
            let note = format!("`{}` encodes the art that `{}` measures, and can read its linked files again", encode.name, measure.name);
            let mut hit = file.hit(encode.at, Rule::OutputReads, "", note);
            hit.gates.extend([measure.at, encode.at].map(|at| file.lines.of(at)));
            hits.push(hit);
        }
    }
    hits
}

/// What a call does for an export.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Measures,
    /// With `goes_on`, it keeps the files that were read before. With `away`, an encoding that still needs those
    /// files runs on a thread of its own.
    Encodes {
        goes_on: bool,
        away: bool,
    },
}

/// What a name stands for.
enum Runs {
    Step(Step),
    /// The functions or closures of the file that the call can run.
    Own(Vec<usize>),
}

struct Call {
    at: usize,
    /// The end of its arguments.
    end: usize,
    name: String,
    runs: Runs,
}

impl Call {
    /// The step that the call is, with what is `known` of the functions of the file.
    fn step(&self, known: &[Option<Step>]) -> Option<Step> {
        match &self.runs {
            Runs::Step(step) => Some(*step),
            Runs::Own(own) => own.iter().find_map(|&own| known[own]),
        }
    }
}

/// A local that keeps an `OutputReads`, from its `let` to where it is dropped.
struct Guard {
    alive: Span,
    goes_on: bool,
    /// The function that has it.
    function: Option<usize>,
}

fn guards(m: &[u8], all: &[Callable]) -> Vec<Guard> {
    let kept = |at: usize| {
        let rest = &m[at + "OutputReads".len()..];
        let goes_on = rest.starts_with(b"::go_on(");
        let start = skip_ws(m, statement_start(m, 0, at));
        if !goes_on && !rest.starts_with(b"::begin(") || !m[start..].starts_with(b"let ") {
            return None;
        }
        // `let _ = …` drops the value at once.
        let (name, value) = plain_let(m, start).filter(|(name, _)| name != "_")?;
        whole_call(m, value).filter(|_| path_start(m, at) == value.0)?;
        let close = block_close(m, start);
        let is_own = |&given: &Span| {
            let (from, to) = bare(m, given);
            &m[from..to] == name.as_bytes()
        };
        let dropped = |(at, call, method): &(usize, String, bool)| !method && call == "drop" && arguments(m, *at).first().is_some_and(is_own);
        let end = calls_at(m, start, close).into_iter().find(dropped).map_or(close, |(at, _, _)| at);
        Some(Guard { alive: (start, end), goes_on, function: function(all, start) })
    };
    words(m, b"OutputReads", 0, m.len()).into_iter().filter_map(kept).collect()
}

/// The innermost function around `at`, past the closures.
fn function(all: &[Callable], at: usize) -> Option<usize> {
    (0..all.len()).filter(|&i| all[i].scope.is_none() && all[i].body.0 <= at && at <= all[i].body.1).max_by_key(|&i| all[i].body.0)
}

/// The names that the file gives the exporters in a `use … as …`, each with the step.
fn renames(m: &[u8]) -> Vec<(String, Step)> {
    let renamed = |name: &&str| {
        let step = exporter(name)?;
        let names = words(m, name.as_bytes(), 0, m.len()).into_iter().filter_map(move |at| {
            let rest = m[at + name.len()..].trim_ascii_start().strip_prefix(b"as ")?.trim_ascii_start();
            let end = rest.iter().take_while(|&&c| is_ident(c)).count();
            Some((String::from_utf8_lossy(&rest[..end]).into_owned(), step))
        });
        Some(names.collect::<Vec<_>>())
    };
    MEASURES.iter().chain(&ENCODES).filter_map(renamed).flatten().collect()
}

/// The step of the exporter with that name.
fn exporter(name: &str) -> Option<Step> {
    if MEASURES.contains(&name) {
        return Some(Step::Measures);
    }
    ENCODES.contains(&name).then_some(Step::Encodes { goes_on: false, away: false })
}

/// Returns the encoding step for `encode` with a path ending in `fileio::`.
fn fileio_encode(m: &[u8], at: usize, name: &str) -> Option<Runs> {
    if name != "encode" {
        return None;
    }
    let prefix = m[..at].trim_ascii_end().strip_suffix(b"::")?.trim_ascii_end();
    let owner = name_before(prefix)?;
    (&prefix[owner..] == b"fileio").then_some(Runs::Step(Step::Encodes { goes_on: false, away: false }))
}

/// The arguments of each call of a `spawn`. The code in them runs on another thread.
fn threads(m: &[u8]) -> Vec<Span> {
    let given = |(at, ..): (usize, String, bool)| {
        let arguments = arguments(m, at);
        Some((arguments.first()?.0, arguments.last()?.1))
    };
    calls_at(m, 0, m.len()).into_iter().filter(|(_, name, _)| name == "spawn").filter_map(given).collect()
}

/// The code that ships, with what the rule looks up in it.
struct Code<'a> {
    file: &'a File<'a>,
    m: &'a [u8],
    all: Vec<Callable>,
    guards: Vec<Guard>,
    threads: Vec<Span>,
    renames: Vec<(String, Step)>,
}

impl Code<'_> {
    /// The calls in each function and named closure that can be a step, in the order of the code. A closure counts
    /// where it runs or is given away.
    fn calls(&self) -> Vec<Vec<Call>> {
        let (m, all) = (self.m, &self.all);
        let mut found: Vec<Vec<Call>> = all.iter().map(|_| vec![]).collect();
        let mut add = |at: usize, name: String, runs: Runs| {
            if let Some(own) = holder(all, at) {
                let end = arguments(m, at).last().map_or(at + 1, |&(_, to)| to);
                found[own].push(Call { at, end, name, runs });
            }
        };
        for (at, name, method) in calls_at(m, 0, m.len()) {
            if is_declared(m, at) {
                continue;
            }
            if let Some(step) = self.runs(at, &name, method) {
                add(at, name, step);
            }
        }
        for (own, closure) in all.iter().enumerate().filter(|(_, closure)| closure.scope.is_some()) {
            // The masked code has no test there.
            for at in runs(self.file, all, own).into_iter().filter(|&at| !m[at].is_ascii_whitespace()) {
                add(at, closure.name.clone(), Runs::Own(vec![own]));
            }
        }
        for calls in &mut found {
            calls.sort_by_key(|call| call.at);
        }
        found
    }

    /// What the call of `name` at `at` runs. `None` for a call that is no step. The calls of a closure of the file
    /// are left to [`Self::calls`].
    fn runs(&self, at: usize, name: &str, method: bool) -> Option<Runs> {
        let (m, all) = (self.m, &self.all);
        if method {
            let (from, to) = receiver(m, at);
            let methods: Vec<usize> = (0..all.len()).filter(|&i| all[i].name == name && is_method(&all[i])).collect();
            return (&m[from..to] == b"self" && methods.len() == 1).then_some(Runs::Own(methods));
        }
        if let Some(encode) = fileio_encode(m, at, name) {
            return Some(encode);
        }
        let own = called(self.file, all, name, at);
        if !own.is_empty() && !(self.file.path.starts_with(EXPORTERS) && exporter(name).is_some()) {
            return own.iter().all(|&own| all[own].scope.is_none()).then_some(Runs::Own(own));
        }
        if path_start(m, at) == at
            && let Some((_, source)) = binding(m, all, name, at)
        {
            return match source? {
                Source::Param(own, index) => self.is_crop(&all[own], index).then_some(Runs::Step(Step::Measures)),
                Source::Let(value) => {
                    let (from, to) = bare(m, value);
                    let last = from + name_before(&m[from..to])?;
                    let name = std::str::from_utf8(&m[last..to]).ok()?;
                    fileio_encode(m, last, name).or_else(|| self.named(name))
                }
            };
        }
        self.named(name)
    }

    fn named(&self, name: &str) -> Option<Runs> {
        let renamed = || self.renames.iter().find(|(own, _)| own == name).map(|&(_, step)| step);
        exporter(name).or_else(renamed).map(Runs::Step)
    }

    /// Whether the parameter is a function that gives a document and its box: by its type, by the bound of that type,
    /// or by the `type` that it names.
    fn is_crop(&self, callable: &Callable, index: usize) -> bool {
        let (m, name) = (self.m, callable.params[index].as_bytes());
        let after = |from: usize, to: usize, name: &[u8], sign: u8| {
            words(m, name, from, to).into_iter().map(|at| skip_ws(m, at + name.len())).find(|&at| m.get(at) == Some(&sign)).map(|at| at + 1)
        };
        let head = (callable.span.0, callable.body.0);
        let Some(from) = after(head.0, head.1, name, b':') else { return false };
        let kind = (from, type_end(m, from));
        let gives_crop = |(from, to): Span| {
            let has = |word: &str| !words(m, word.as_bytes(), from, to).is_empty();
            has("SelectionCrop") || ["Fn", "FnMut", "FnOnce", "fn"].into_iter().any(has) && has("Document") && has("Rect")
        };
        if gives_crop(kind) {
            return true;
        }
        let other = m[kind.0..kind.1].trim_ascii();
        let plain = !other.is_empty() && other.iter().all(|&c| is_ident(c));
        let bound = || after(head.0, head.1, other, b':').map(|from| (from, type_end(m, from)));
        let alias = || {
            let named = words(m, b"type", 0, m.len()).into_iter().find(|&at| {
                let (from, to) = name_at(m, at + "type".len());
                &m[from..to] == other
            });
            named.map(|at| (at, statement_end(m, at)))
        };
        plain && bound().into_iter().chain(alias()).any(gives_crop)
    }

    /// What the function or closure `own` with these calls is as a whole. One that measures and encodes is an export
    /// of its own.
    fn whole(&self, own: usize, calls: &[Call], known: &[Option<Step>]) -> Option<Step> {
        let steps: Vec<(usize, Step)> = calls.iter().filter_map(|call| Some((call.at, call.step(known)?))).collect();
        let measures = steps.iter().filter(|(_, step)| *step == Step::Measures).count();
        if measures == steps.len() {
            return (measures > 0).then_some(Step::Measures);
        }
        if measures > 0 {
            return None;
        }
        // A `spawn` around the whole callable starts the thread that the callable and its caller both run on.
        let start = self.all[own].body.0;
        let spawned = |at: usize| self.threads.iter().any(|&(from, to)| start <= from && from <= at && at < to);
        let mut goes_on = true;
        for (at, step) in steps {
            if let Step::Encodes { goes_on: false, away } = step
                && (away || !self.goes_on(at))
            {
                if away || spawned(at) {
                    return Some(Step::Encodes { goes_on: false, away: true });
                }
                goes_on = false;
            }
        }
        Some(Step::Encodes { goes_on, away: false })
    }

    /// The locals alive at `at`, on the thread that runs it, each with its [`Self::closures_between`].
    fn alive(&self, at: usize) -> impl Iterator<Item = (usize, &Guard)> {
        self.guards.iter().filter_map(move |guard| Some((self.closures_between(guard, at, STEPS)?, guard)))
    }

    /// How many closures the code at `at` is in that do not hold the local. `None` when the local is not alive
    /// whenever that code runs, on the same thread. One from outside a closure counts in it when it is alive at each
    /// place that runs the closure. At most `steps` closures are followed.
    fn closures_between(&self, guard: &Guard, at: usize, steps: usize) -> Option<usize> {
        let (m, all) = (self.m, &self.all);
        let holds = |(from, to): Span, at: usize| from <= at && at < to;
        if guard.function != function(all, at) || self.threads.iter().any(|&thread| holds(thread, at) && !holds(thread, guard.alive.0)) {
            return None;
        }
        let closure = closure_around(m, all, at).filter(|&(span, _)| !holds(span, guard.alive.0));
        let Some((span, own)) = closure else { return (guard.alive.0 < at && at < guard.alive.1).then_some(0) };
        let steps = steps.checked_sub(1)?;
        let places = match own {
            Some(own) => runs(self.file, all, own),
            None => value_runs(self.file, all, span, 0),
        };
        // The masked code has no test there.
        let mut places = places.into_iter().filter(|&place| !m[place].is_ascii_whitespace());
        places.try_fold(1, |most, place| Some(most.max(self.closures_between(guard, place, steps)? + 1)))
    }

    /// Whether the code at `at` uses the files that were read before. The guard that starts first decides: a later
    /// one has no effect while it is alive. One from outside a closure starts before those in it, also when the code
    /// has it after the closure.
    fn goes_on(&self, at: usize) -> bool {
        self.alive(at).min_by_key(|(closures, guard)| (Reverse(*closures), guard.alive.0)).is_some_and(|(_, guard)| guard.goes_on)
    }

    /// Whether one local is alive at both places.
    fn shared(&self, one: usize, other: usize) -> bool {
        self.alive(one).any(|(_, guard)| self.alive(other).any(|(_, later)| std::ptr::eq(guard, later)))
    }
}

/// Where the type or the bound from `at` ends: at a `,`, a closing bracket or a `{` outside its brackets.
fn type_end(m: &[u8], mut at: usize) -> usize {
    while let Some(&c) = m.get(at) {
        at = match c {
            b'(' | b'[' => matching(m, at).map_or(m.len(), |close| close + 1),
            b'<' => angle_end(m, at),
            b'-' if m.get(at + 1) == Some(&b'>') => at + 2,
            b',' | b')' | b']' | b'>' | b'{' | b'|' => return at,
            _ => at + 1,
        };
    }
    m.len()
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, lint_file};

    const DIALOG: &str = "crates/ui-egui/src/dialogs/tiff_options.rs";

    /// The lines with a hit.
    fn lines(path: &str, src: &str) -> Vec<usize> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "output-reads").map(|h| h.line).collect()
    }

    /// The number of hits in a function with `body`.
    fn in_function(body: &str) -> usize {
        let crop = "impl FnOnce(&DocState, &str, &str) -> Result<(Document, Rect), EngineError>";
        lines(DIALOG, &format!("fn page(st: &DocState, crop: {crop}, read: &ReadForOutput) -> Result<Encoded, EngineError> {{\n{body}\n}}\n")).len()
    }

    #[test]
    fn an_export_that_can_read_its_files_twice_is_reported() {
        for body in [
            "    let (doc, _) = fileio::selection_doc(st, \"a\", \"tiff\")?;\n    fileio::encode_all(&doc, \"tiff\", &p)",
            "    let (doc, _) = crop(st, \"a\", \"tiff\")?;\n    fileio::encode_all_with_base(&doc, \"tiff\", &p, base)",
            "    let doc = fileio::export_source(st, &p)?;\n    fileio::hpgl::automatic_pens(&doc, &p, base)",
            "    let (cropped, fell_back) = with_lobe_fallback(|| crop(st, \"a\", \"tiff\"));\n    pdf::encode_with_base(\"a\", &cropped?.0, &p, base)",
            // The argument is measured first.
            "    fileio::encode_all(&crop(st, \"a\", \"tiff\")?.0, \"tiff\", &p)",
            // Through a local and a closure.
            "    let isolate = fileio::selection_doc;\n    let (doc, _) = isolate(st, \"a\", \"tiff\")?;\n    fileio::encode_all(&doc, \"tiff\", &p)",
            "    let write = |doc: &Document| fileio::encode_all(doc, \"tiff\", &p);\n    write(&crop(st, \"a\", \"tiff\")?.0)",
        ] {
            assert_eq!(in_function(body), 1, "{body}");
        }
    }

    #[test]
    fn fileio_encoders_need_the_reads_from_measuring() {
        let measure = "    let (doc, _) = crop(st, \"a\", \"svg\")?;\n";
        for encode in [
            "fileio::encode(&doc, \"svg\", &p)",
            "crate::cmd::fileio::encode(&doc, \"svg\", &p)",
            "fileio::encode_with_images(&doc, \"svg\", &p, base)",
            "let write = crate::cmd::fileio::encode;\n    write(&doc, \"svg\", &p)",
        ] {
            let body = format!("{measure}    {encode}");
            assert_eq!(in_function(&body), 1, "{encode}");
            assert_eq!(in_function(&format!("    let _output = OutputReads::begin();\n{body}")), 0, "{encode}");
        }
        for encode in ["png::encode(&doc)", "other_fileio::encode(&doc)", "encode(&doc)", "writer.encode(&doc)"] {
            assert_eq!(in_function(&format!("{measure}    {encode}")), 0, "{encode}");
        }
    }

    #[test]
    fn streaming_encoders_need_the_reads_from_measuring() {
        let measure = "    let (doc, _) = crop(st, \"a\", \"vectorcraft\")?;\n";
        for encode in ["fileio::write_native_with(path, stream, &doc, f, p, base, check)", "encode::encode_native_to(&doc, f, p, base, writer)"] {
            let body = format!("{measure}    {encode}");
            assert_eq!(in_function(&body), 1, "{encode}");
            assert_eq!(in_function(&format!("    let _output = OutputReads::begin();\n{body}")), 0, "{encode}");
        }
    }

    #[test]
    fn only_a_guard_that_lives_over_both_steps_counts() {
        let steps = |before: &str, between: &str| {
            in_function(&format!("{before}    let (doc, _) = crop(st, \"a\", \"tiff\")?;\n{between}    fileio::encode_all(&doc, \"tiff\", &p)"))
        };
        let begin = "    let _output = OutputReads::begin();\n";
        let resume = "    let _resume = OutputReads::go_on(read);\n";
        assert_eq!(steps("", ""), 1);
        assert_eq!(steps(begin, ""), 0);
        assert_eq!(steps("    let _output = vectorcraft_doc::placed_document::OutputReads::begin();\n", ""), 0);
        assert_eq!(steps("", resume), 0);
        assert_eq!(steps("", &format!("{begin}{resume}")), 1);
        assert_eq!(steps("", &format!("{resume}{begin}")), 0);
        // It starts late, is dropped at once or early, or is no value of its own.
        assert_eq!(steps("", begin), 1);
        assert_eq!(steps("    let _ = OutputReads::begin();\n", ""), 1);
        assert_eq!(steps("    OutputReads::begin();\n", ""), 1);
        assert_eq!(steps(begin, "    drop(_output);\n"), 1);
        assert_eq!(steps("    {\n        let _output = OutputReads::begin();\n    }\n", ""), 1);
        let measured = "    let doc = {\n        let _output = OutputReads::begin();\n        crop(st, \"a\", \"tiff\")?.0\n    };\n";
        assert_eq!(in_function(&format!("{measured}    fileio::encode_all(&doc, \"tiff\", &p)")), 1);
        // A thread goes on with the files that were read to measure.
        let work = "    let work = move || {\n        let _output = OutputReads::go_on(&read);\n        fileio::encode_all(&doc, \"tiff\", &p)\n    };\n    run(work)";
        assert_eq!(in_function(&format!("{measured}{work}")), 0);
        assert_eq!(in_function(&format!("{measured}{}", work.replace("        let _output = OutputReads::go_on(&read);\n", ""))), 1);
        // An `OutputReads` is for the thread that it starts on.
        let write = "|| fileio::encode_all(&doc, \"tiff\", &p)";
        for (run, found) in [("thread::spawn(write)", 1), ("jobs.spawn(\"write\", Box::new(write))", 1), ("run(write)", 0)] {
            assert_eq!(steps(begin, &format!("    let write = {write};\n    {run};\n")), found, "{run}");
            assert_eq!(steps(begin, &format!("    {};\n", run.replace("write)", &format!("{write})")))), found, "{run}");
        }
        let kept = "    thread::spawn(move || {\n        let _output = OutputReads::go_on(&read);\n        fileio::encode_all(&doc, \"tiff\", &p)\n    });\n";
        assert_eq!(steps(begin, kept), 0);
        // The whole export is on the other thread, with its closure.
        let whole = "    thread::spawn(move || {\n        let _output = OutputReads::begin();\n        let write = |doc: &Document| fileio::encode_all(doc, \"tiff\", &p);\n        let (doc, _) = crop(st, \"a\", \"tiff\")?;\n        write(&doc)\n    });";
        assert_eq!(in_function(whole), 0);
        assert_eq!(in_function(&whole.replace("        let _output = OutputReads::begin();\n", "")), 1);
    }

    #[test]
    fn a_closure_has_the_guards_of_the_place_that_runs_it() {
        let measure = "    let (doc, _) = crop(st, \"a\", \"tiff\")?;\n";
        let resume = "    let _output = OutputReads::go_on(read);\n";
        let encode = "fileio::encode_all(&doc, \"tiff\", &p)";
        let places = [
            ("thread::spawn(job)", 1),
            ("jobs.spawn(\"write\", job)", 1),
            ("drop(_output);\n    run(job)", 1),
            ("run(&job);\n    thread::spawn(job)", 1),
            ("run(job)", 0),
        ];
        for (run, found) in places {
            for closure in [format!("move || {encode}"), format!("Box::new(move || {encode})")] {
                let job = format!("    let job = {closure};\n");
                assert_eq!(in_function(&format!("{measure}{resume}{job}    {run}")), found, "{closure} {run}");
                assert_eq!(in_function(&format!("{measure}{job}{resume}    {run}")), found, "{run} after {closure}");
            }
            // Both steps are in the closure.
            let begin = resume.replace("go_on(read)", "begin()");
            let job = format!("    let job = move || {{\n    {measure}        {encode}\n    }};\n");
            assert_eq!(in_function(&format!("{begin}{job}    {run}")), found, "{job} {run}");
        }
        // The closure that runs the other one is on the thread of the guard, or on another.
        let inner = format!("{measure}{resume}    let write = || {encode};\n    let job = move || write();\n");
        assert_eq!(in_function(&format!("{inner}    run(job)")), 0);
        assert_eq!(in_function(&format!("{inner}    thread::spawn(job)")), 1);
    }

    #[test]
    fn a_guard_around_the_run_of_a_closure_starts_before_those_in_it() {
        let measure = "    let (doc, _) = crop(st, \"a\", \"tiff\")?;\n";
        let begin = "    let _output = OutputReads::begin();\n";
        let encode = "fileio::encode_all(&doc, \"tiff\", &p)";
        let write = format!("    let write = || {{\n        let _resume = OutputReads::go_on(read);\n        {encode}\n    }};\n");
        assert_eq!(in_function(&format!("{measure}{write}    write()")), 0);
        assert_eq!(in_function(&format!("{measure}{begin}{write}    write()")), 1);
        assert_eq!(in_function(&format!("{measure}{write}{begin}    write()")), 1);
        // The guard is in the closure that runs the other one.
        let job = format!("    let job = || {{\n    {begin}        write()\n    }};\n");
        assert_eq!(in_function(&format!("{measure}{write}{job}    job()")), 1);
        let resume = begin.replace("begin()", "go_on(read)");
        assert_eq!(in_function(&format!("{measure}{write}{job}{resume}    job()")), 0);
    }

    #[test]
    fn a_helper_that_spawns_an_encoder_needs_a_guard_on_the_worker() {
        let helpers = "fn spawn_writer(doc: Document, read: ReadForOutput) {\n    thread::spawn(move || {\n        \
                       fileio::encode_all(&doc, \"tiff\", &Value::Null)\n    });\n}\n\
                       fn forward(doc: Document, read: ReadForOutput) {\n    let _output = OutputReads::go_on(&read);\n    \
                       spawn_writer(doc, read);\n}\n";
        let guarded = helpers.replace("fileio::encode_all", "let _output = OutputReads::go_on(&read);\n        fileio::encode_all");
        for call in ["spawn_writer", "forward"] {
            for resume in ["", "    let _resume = OutputReads::go_on(&read);\n"] {
                let caller = format!(
                    "fn page(st: &DocState) -> Result<()> {{\n    let _output = OutputReads::begin();\n    \
                     let (doc, _) = fileio::selection_doc(st, \"a\", \"tiff\")?;\n    let read = ReadForOutput::so_far();\n\
                     {resume}    {call}(doc, read);\n    Ok(())\n}}\n"
                );
                assert_eq!(lines(DIALOG, &format!("{helpers}{caller}")).len(), 1, "{call}");
                assert_eq!(lines(DIALOG, &format!("{guarded}{caller}")).len(), 0, "{call}");
            }
        }
    }

    #[test]
    fn one_step_alone_is_not_reported() {
        for body in [
            "    crop(st, \"a\", \"tiff\").map(|(_, r)| r.width())",
            "    fileio::encode_all(&st.doc, \"tiff\", &p)",
            // The document that is measured is another one, after the file is written.
            "    let made = fileio::encode_all(&st.doc, \"tiff\", &p);\n    crop(st, \"a\", \"tiff\")?;\n    made",
            // A parameter and a local that hide the function.
            "    let (doc, _) = crop(st, \"a\", \"tiff\")?;\n    let encode_all = |doc: &Document| doc.len();\n    encode_all(&doc)",
            "    let shown = |selection_doc: &dyn Fn(u8) -> u8| selection_doc(1);\n    shown(&one);\n    fileio::encode_all(&st.doc, \"tiff\", &p)",
        ] {
            assert_eq!(in_function(body), 0, "{body}");
        }
    }

    #[test]
    fn the_steps_are_found_in_functions_of_the_file() {
        let src = "fn source(st: &DocState, crop: SelectionCrop) -> Result<Document> {\n    Ok(crop(st, \"a\", \"hpgl\")?.0)\n}\n\
                   fn pens(st: &DocState, crop: SelectionCrop) -> Result<Vec<String>> {\n    let doc = source(st, crop)?;\n    \
                   fileio::hpgl::automatic_pens(&doc, &p, base)\n}\n\
                   fn automatic_pens(st: &DocState) -> Result<Vec<String>> {\n    pens(st, fileio::selection_doc)\n}\n\
                   fn shown(st: &DocState) -> usize {\n    source(st, fileio::selection_doc);\n    automatic_pens(st).len()\n}\n";
        // `automatic_pens` of this file measures for itself.
        assert_eq!(lines(DIALOG, src), [6]);
        let kept = src.replace("    let doc = source", "    let _output = OutputReads::begin();\n    let doc = source");
        assert_eq!(lines(DIALOG, &kept).len(), 0);
        // The same steps as methods, and as functions of a type.
        let methods = "impl Page<'_> {\n    fn cut(&self) -> Document {\n        export_source(self.st, &p)\n    }\n    fn write(doc: &Document) -> Encoded {\n        \
                       encode_all(doc, \"tiff\", &p)\n    }\n    fn run(&self) -> Encoded {\n        let doc = self.cut();\n        Self::write(&doc)\n    }\n}\n";
        assert_eq!(lines(DIALOG, methods), [10]);
    }

    #[test]
    fn a_crop_is_known_by_the_type_of_the_parameter() {
        let page = |generics: &str, kind: &str, rest: &str| {
            let body = "    let doc = isolate(st)?.0;\n    encode_all(&doc, \"tiff\", &p)\n";
            lines(DIALOG, &format!("fn page{generics}(st: &DocState, isolate: {kind}, n: u8) -> Result<Encoded> {{\n{body}}}\n{rest}"))
        };
        let crop = "FnOnce(&DocState) -> Result<(Document, Rect)>";
        assert_eq!(page("", &format!("impl {crop}"), ""), [3]);
        assert_eq!(page("", &format!("Box<dyn {crop}>"), ""), [3]);
        assert_eq!(page("", "&dyn Fn(&DocState) -> Result<(Document, Rect)>", ""), [3]);
        assert_eq!(page(&format!("<F: {crop}>"), "F", ""), [3]);
        assert_eq!(page("", "Isolate", "type Isolate = fn(&DocState) -> Result<(Document, Rect)>;\n"), [3]);
        // Functions that give something else.
        assert_eq!(page("", "impl FnOnce(&DocState) -> Result<(Document, usize)>", "").len(), 0);
        assert_eq!(page("<F: FnOnce(&DocState) -> Result<Vec<u8>>>", "F", "").len(), 0);
    }

    #[test]
    fn a_renamed_import_is_the_same_function() {
        let src = "use fileio::{encode_all as write, selection_doc as isolate};\nfn page(st: &DocState) -> Result<Encoded> {\n    \
                   let (doc, _) = isolate(st, \"a\", \"tiff\")?;\n    write(&doc, \"tiff\", &p)\n}\n";
        assert_eq!(lines(DIALOG, src), [4]);
        assert_eq!(lines(DIALOG, &src.replace("encode_all as write", "check as write")).len(), 0);
    }

    #[test]
    fn the_rule_reads_the_exporters_and_leaves_other_code_alone() {
        let src = "pub fn encode_all(doc: &Document) -> Encoded {\n    written(doc)\n}\npub fn selection_doc(st: &DocState) -> Document {\n    st.doc.clone()\n}\n\
                   fn page(st: &DocState) -> Encoded {\n    let doc = selection_doc(st);\n    encode_all(&doc)\n}\n";
        assert_eq!(lines("crates/engine/src/cmd/fileio/export.rs", src), [9]);
        // Functions of the same names in another file, a file of tests and another crate.
        assert_eq!(lines(DIALOG, src).len(), 0);
        assert_eq!(lines("crates/engine/src/cmd/fileio/tests.rs", src).len(), 0);
        assert_eq!(lines("crates/svg/src/export.rs", src).len(), 0);
        let allowed = src.replace("    encode_all(&doc)", "    // test-lint: allow output-reads The document has no links.\n    encode_all(&doc)");
        assert_eq!(lines("crates/engine/src/cmd/fileio/export.rs", &allowed).len(), 0);
    }
}
