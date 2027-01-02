//! The `held-context` rule: a call of an egui context inside a closure that the same context runs.
//!
//! `ctx.data_mut(|d| …)` locks the context while the closure runs, so `ctx.content_rect()` in the closure waits
//! for a lock that is never released. A debug build panics after ten seconds, and a release build hangs. It
//! compiles, and only a run that reaches the closure shows it.
//!
//! The rule reads the closures written out in a call of [`READS`] or [`WRITES`], on a name that ends in `ctx`
//! or `ui`, or on its `.ctx()`. It reports a call of [`READS`], [`WRITES`], [`ASKS`] or [`CHANGES`] on the
//! same name in the closure. Two calls that only read do not wait for each other. `input`, `output`, `fonts`
//! and `graphics` take the lock as a write does.
//!
//! It misses a call on another name of the same context, such as `ctx` inside `ui.data_mut`, a function that
//! gets the context, and the other methods of the context. It leaves out a closure that has the name without a
//! `.` before the call, which can be a parameter or a local of its own, and a call in a `move` closure or an
//! `async move` block inside it, which can run later. The rule does not check whether that one runs at once.
//! The closure that the context itself runs can be a `move` one. The rule also leaves out a call in a closure
//! or an `async` block that is itself the value the closure returns.
//!
//! It does not follow another closure without `move`, such as one that a local or a `Box::new(…)` takes out of
//! the closure, and reports a call in it.

use super::flow::{arguments, receiver};
use super::loops::is_word;
use super::{
    File, Hit, Rule, calls_at, closure_body_start, closure_params_end, contains, enclosing_open, is_ident, matching, norm, skip_ws, split_args,
    statement_end, words,
};

/// The methods that run a closure and share the context with other reads.
const READS: [&str; 4] = ["data", "memory", "options", "tessellation_options"];
/// The methods that run a closure and keep every other call out.
const WRITES: [&str; 12] = [
    "data_mut",
    "memory_mut",
    "options_mut",
    "tessellation_options_mut",
    "input",
    "input_mut",
    "output",
    "output_mut",
    "fonts",
    "fonts_mut",
    "graphics",
    "graphics_mut",
];
/// Methods of the context without a closure that read it.
const ASKS: [&str; 4] = ["global_style", "os", "theme", "viewport_id"];
/// Methods of the context without a closure that take the lock as a write does.
const CHANGES: [&str; 8] = [
    "content_rect",
    "copy_text",
    "pixels_per_point",
    "read_response",
    "request_discard",
    "request_repaint",
    "request_repaint_after",
    "viewport_rect",
];

/// A call that takes the lock of a context.
struct Lock {
    at: usize,
    method: String,
    /// The name whose context it is: `app.ui` for `app.ui.ctx().input(…)`.
    of: String,
    writes: bool,
    runs_closure: bool,
}

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    if !contains(file.src, b"egui") {
        return vec![];
    }
    let methods = calls_at(m, 0, m.len()).into_iter().filter(|(_, _, method)| *method);
    let locks: Vec<Lock> = methods.filter_map(|(at, name, _)| lock(m, at, name)).collect();
    let mut hits = vec![];
    for outer in locks.iter().filter(|lock| lock.runs_closure) {
        let [(from, to)] = arguments(m, outer.at)[..] else { continue };
        let closure = m[from..to].trim_ascii_start();
        // The method runs its closure at once, also a `move` one.
        let pipe = to - closure.strip_prefix(b"move").map_or(closure, <[u8]>::trim_ascii_start).len();
        let Some(end) = closure_params_end(m, pipe, to).filter(|_| m[pipe] == b'|') else { continue };
        let first = outer.of.split('.').next().unwrap_or_default().as_bytes();
        if !words(m, first, pipe, end).is_empty() {
            continue;
        }
        for inner in locks.iter().filter(|inner| end < inner.at && inner.at < to && inner.of == outer.of) {
            let runs_later = can_run_later(m, end, inner.at) || is_returned(m, end, to, inner.at);
            if !(outer.writes || inner.writes) || is_rebound(m, first, end, inner.at) || runs_later {
                continue;
            }
            let note = format!("`{}` waits for `{}`, whose closure it is in: both lock the context of `{}`", inner.method, outer.method, outer.of);
            let mut hit = file.hit(inner.at, Rule::HeldContext, file.test_at(inner.at), note);
            hit.first = file.lines.of(outer.at);
            hits.push(hit);
        }
    }
    hits
}

/// The lock that the method `method` at `at` takes, when its receiver is named like a context or a `Ui`.
fn lock(m: &[u8], at: usize, method: String) -> Option<Lock> {
    let is_in = |methods: &[&str]| methods.contains(&method.as_str());
    let (runs_closure, writes) = (is_in(&READS) || is_in(&WRITES), is_in(&WRITES) || is_in(&CHANGES));
    if !runs_closure && !writes && !is_in(&ASKS) {
        return None;
    }
    let (from, to) = receiver(m, at);
    let text = norm(&m[from..to]);
    let of = text.strip_suffix(".ctx()").unwrap_or(&text);
    if !of.bytes().all(|c| is_ident(c) || c == b'.') {
        return None;
    }
    let last = of.rsplit('.').next().unwrap_or_default();
    // A `Ui` has only the methods that run a closure.
    let is_known = if of.len() < text.len() { !last.is_empty() } else { last.ends_with("ctx") || (last.ends_with("ui") && runs_closure) };
    let of = of.to_owned();
    is_known.then_some(Lock { at, method, of, writes, runs_closure })
}

/// Whether the code between `from` and `to` has `name` without a `.` after it, as the pattern of a local or a
/// parameter does.
fn is_rebound(m: &[u8], name: &[u8], from: usize, to: usize) -> bool {
    words(m, name, from + 1, to).into_iter().any(|at| !m[at + name.len()..].trim_ascii_start().starts_with(b"."))
}

/// Whether the code at `at` is in a closure or an `async` block that the closure returns, whose parameters end at
/// `params_end` and which ends at `to`: `|_| || ctx.request_repaint()`. The lock is released before it runs.
fn is_returned(m: &[u8], params_end: usize, to: usize, at: usize) -> bool {
    let (mut value, mut value_end) = (closure_body_start(m, params_end, to), to);
    if m.get(value) == Some(&b'{')
        && let Some(close) = matching(&m[..to], value).filter(|&close| m[close + 1..to].trim_ascii().is_empty())
    {
        // The value of a block stands after its last `;`.
        let mut end = value;
        while end < close {
            value = end + 1;
            end = statement_end(&m[..close], value);
        }
        (value, value_end) = (skip_ws(m, value), close);
    }
    let inner = if is_word(m, value, b"async") { skip_ws(m, value + "async".len()) } else { value };
    // A method after the block, as in `async { … }.poll_once()`, can run it at once.
    let is_whole = |close: usize| at < close && m[close + 1..value_end].trim_ascii().is_empty();
    match m.get(inner) {
        Some(b'|') => inner < at,
        Some(b'{') if inner > value => inner < at && matching(&m[..value_end], inner).is_some_and(is_whole),
        _ => false,
    }
}

/// Whether the code at `at` is in a `move` closure or an `async move` block that starts after `from`.
fn can_run_later(m: &[u8], from: usize, at: usize) -> bool {
    words(m, b"move", from, at).into_iter().any(|start| {
        let close = enclosing_open(m, start).and_then(|open| matching(m, open)).unwrap_or(m.len());
        let pipe = skip_ws(m, start + b"move".len());
        if m.get(pipe) == Some(&b'|')
            && let Some(params_end) = closure_params_end(m, pipe, close)
            && m[skip_ws(m, params_end + 1)..].starts_with(b"->")
        {
            let body = closure_body_start(m, params_end, close);
            return matching(&m[..close], body).is_some_and(|end| at < end);
        }
        // The closure ends with its statement, its argument or the bracket around it.
        let end = statement_end(&m[..close], start);
        split_args(m, start, end).first().is_some_and(|&(_, end)| at < end)
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file};

    /// The lines of the hits in a function of code that ships with the body `body`.
    fn hits(body: &str) -> Vec<(usize, String)> {
        let src = format!("use egui::Context;\nfn f(ctx: &Context, ui: &mut egui::Ui) {{\n{body}\n}}\n");
        let found = lint_file("crates/ui-egui/src/panel.rs", &src, &Ctx::default());
        found.into_iter().filter(|hit| hit.rule.id() == "held-context").map(|hit| (hit.line, hit.note)).collect()
    }

    #[test]
    fn a_call_of_the_context_in_its_own_closure_is_reported() {
        for body in [
            "ctx.data_mut(|d| d.insert_temp(id, ctx.content_rect()));",
            "ctx.input(|i| i.pointer.any_down() && ctx.memory(|m| m.focused().is_some()));",
            "ctx.memory(|m| m.focused().map(|id| ctx.read_response(id)));",
            "ctx.data(|d| ctx.data_mut(|e| e.clear()));",
            "ctx.data_mut(|d| ctx.data(|e| e.len()));",
            "ctx.output_mut(|o| { let ppp = ctx.pixels_per_point(); o.copy(ppp); });",
            "ctx.data_mut(move |_| ctx.request_repaint());",
            "ctx.data_mut(|d| { let later = move || 0; d.insert_temp(id, later); ctx.request_repaint(); });",
            "ctx.data_mut(|d| d.insert_temp(later(move |a, b| a + b), ctx.content_rect()));",
            "ctx.data_mut(|d| d.insert(move || { f(); }, ctx.content_rect()));",
            "ctx.data_mut(|d| d.keys().for_each(|_| ctx.request_repaint()));",
            "ctx.data_mut(|d| { d.keys().for_each(|_| ctx.request_repaint()); || 0 });",
            "ctx.data_mut(|_| (|| ctx.request_repaint())());",
            "ctx.data_mut(|_| async { ctx.request_repaint(); }.poll_once());",
            "ctx.data_mut(|d| { d.clear(); async { ctx.request_repaint(); }.poll_once() });",
            "app.ctx.memory_mut(|m| { app.ctx.request_repaint(); });",
            "ui.data_mut(|d| d.insert_temp(id, ui.input(|i| i.time)));",
            "ui.ctx().data_mut(|d| d.insert_temp(id, ui.input(|i| i.time)));",
            "ui.data_mut(|d| d.insert_temp(id, ui.ctx().content_rect()));",
        ] {
            assert_eq!(hits(body).len(), 1, "{body}");
        }
        let found = hits("ctx.data_mut(|d| {\n    ctx.request_repaint();\n});");
        assert_eq!(found, [(4, "`request_repaint` waits for `data_mut`, whose closure it is in: both lock the context of `ctx`".to_owned())]);
    }

    #[test]
    fn a_call_that_does_not_wait_is_not_reported() {
        for body in [
            "let rect = ctx.content_rect();\nctx.data_mut(|d| d.insert_temp(id, rect));",
            "ctx.data_mut(|d| d.insert_temp(id, 1.0));\nctx.request_repaint();",
            "ctx.memory(|m| m.focused()).and_then(|id| ctx.read_response(id));",
            "ctx.data(|d| ctx.memory(|m| m.focused()));",
            "ctx.data_mut(|d| d.insert_temp(id, ctx.clone()));",
            "ctx.data_mut(|d| d.insert_temp(id, other.ctx.content_rect()));",
            "ctx.data_mut(|ctx| ctx.options(|o| o.len()));",
            "ctx.data_mut(|d| { let ctx = d.inner(); ctx.request_repaint(); });",
            "ctx.data_mut(|d| d.each(|ctx| ctx.request_repaint()));",
            "ctx.data_mut(|d| d.insert_temp(id, later(move || ctx.request_repaint())));",
            "ctx.data_mut(|d| d.insert_temp(id, later(move || -> Result<(), Error> { ctx.request_repaint(); Ok(()) })));",
            "ctx.data_mut(|d| d.insert_temp(id, later(move |a, b| { f(a, b); ctx.request_repaint(); })));",
            "ctx.data_mut(|d| { let later = move || g(1, ctx.content_rect()); d.insert_temp(id, later); });",
            "let later = ctx.data_mut(|_| || ctx.request_repaint());\nlater();",
            "let later = ctx.data_mut(|d| { d.clear(); |n| { g(n); ctx.request_repaint(); } });",
            "let later = ctx.data_mut(|_| async { ctx.request_repaint(); });",
            "let later = ctx.data_mut(|d| { d.clear(); async || ctx.request_repaint() });",
            "ui.data_mut(|d| d.insert_temp(id, ui.layer_id()));",
            "ui.data_mut(|d| d.insert_temp(id, ui.available_width()));",
            "table.data_mut(|d| table.input(|i| i.len()));",
        ] {
            assert_eq!(hits(body), [], "{body}");
        }
    }

    #[test]
    fn the_hit_covers_the_outer_call_and_takes_a_reason() {
        let src = "fn f(ctx: &egui::Context) {\n    ctx.data_mut(|d| {\n        ctx.request_repaint();\n    });\n}\n";
        let of = |src: &str| -> Vec<super::super::Hit> {
            let found = lint_file("crates/ui-egui/src/panel.rs", src, &Ctx::default());
            found.into_iter().filter(|hit| hit.rule.id() == "held-context").collect()
        };
        let found = of(src);
        assert_eq!((found[0].first, found[0].line, found[0].last), (2, 3, 3));
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("held-context") && failed.contains("before the closure"), "{failed}");
        let allowed = src.replace("        ctx.", "        // test-lint: allow held-context the two are different contexts\n        ctx.");
        assert_eq!(of(&allowed), []);
    }
}
