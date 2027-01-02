//! Finds a caption that is drawn as text of its own right before the control that it names, for the rows of
//! [`shared_method`](super::shared_method).
//!
//! `Text::new(caption).show(ui);` is such a caption when the next statement that uses the same `ui` gives the
//! same caption to a control: `TextField::new(caption, …)`, `Slider::new(…).label(caption)` or a function that
//! shows one, `number_field(ui, caption, …)`, or makes one that is shown, `whole_number(caption, …).show(ui)`. A
//! colon at the end of one of the two captions makes no difference. The control can also go into a local first
//! (`let field = TextField::new(caption, …);`), when that statement shows the local or one that is made from it.
//! A closure that a `let` stores and nothing calls is no use of the `ui`.
//!
//! A caption that is a cell of its own in a `Grid` is none, because the grid lines it up.
//! The rule goes by the names `Text` and `Grid` and does not follow imports that rename them. It takes every
//! control in the next statement that uses the `ui` to be on that `ui`. For a control that a function without
//! a `ui` makes, it checks which `ui` shows it.
//!
//! It does not find a caption whose `Text` goes into a local before it is shown or whose response does, one that
//! is the last expression of a closure or a block, or a caption that the two places write in different ways. A
//! control that a function without a `ui` makes is found when `.show(ui)` or `ui.add(…)` gets it, but not when a
//! block, a method or another function with the `ui` does.
//! When a statement gives a local another value and shows it, the rule uses the value from before the statement.

use super::double_borrow::has_left;
use super::flow::{arguments, arm_arrow, bare, closure_body, path_start, plain_let, receiver, unborrowed};
use super::os_paths::grouping_paren;
use super::{
    block_close, block_statement_close, closure_body_end, closure_body_start, closure_params_end, enclosing_block, enclosing_open, is_assignment,
    is_ident, let_pattern_end, matching, name_at, name_scopes, norm, norm_words, pattern_binds, shadow_binding, skip_turbofish, skip_ws, split_args,
    stamp_after_attrs, statement_end, turbofish_head, words,
};

/// The captions in the masked code `m` that a `widget` draws right before their control. `src` is the source of
/// `m`, with the texts of the captions.
pub(super) fn captions(m: &[u8], src: &[u8], widget: &str) -> Vec<usize> {
    let is_caption = |at: usize| {
        let starts_statement = matches!(without_attributes(&m[..path_start(m, at)]).last(), Some(b';' | b'{' | b'}'));
        starts_statement && names_next_control(m, src, at + widget.len()).unwrap_or(false) && !is_grid_cell(m, at)
    };
    words(m, widget.as_bytes(), 0, m.len()).into_iter().filter(|&at| is_caption(at)).collect()
}

/// Whether the innermost closure around the statement at `at` shows the cells of a `Grid`.
fn is_grid_cell(m: &[u8], at: usize) -> bool {
    let mut around = enclosing_open(m, at);
    while let Some(block) = around.filter(|&open| m[open] == b'{') {
        around = enclosing_open(m, block);
        if !is_closure_body(m, around.map_or(0, |open| open + 1), block) {
            continue;
        }
        let Some(call) = around.filter(|&open| m[open] == b'(') else { return false };
        let name = m[..call].trim_ascii_end();
        let shown = receiver(m, name.len() - name.iter().rev().take_while(|&&c| is_ident(c)).count());
        return is_grid(m, shown, shown.0);
    }
    false
}

/// Whether the `{` at `block` opens the body of a closure whose parameters come after `from`, with a return
/// type (`|ui, _| -> () {`) or without, or a block of the expression that is the body (`|ui, _| if on {`).
fn is_closure_body(m: &[u8], from: usize, block: usize) -> bool {
    let leads = |pipe: usize| {
        let Some(end) = closure_params_end(m, pipe, block) else { return false };
        let body = closure_body_start(m, end, m.len());
        // The `|` between the patterns of a match arm starts no closure, and the block comes after the `=>` of the arm.
        let in_expression = || !has_left(m, pipe) && arm_arrow(m, body, block).is_none();
        body == block || body < block && in_expression() && closure_body_end(m, pipe, m.len()).is_some_and(|last| block < last)
    };
    // The attribute of a parameter (`|#[expect(unused, reason = "…")] ui, _|`) ends the search of its list.
    m[..block].trim_ascii_end().ends_with(b"|") || (from..block).any(|at| m[at] == b'|' && leads(at))
}

/// Whether the value `m[from..to]` is a `Grid`: `craft::ui::layout_components::Grid::new(&WIDTHS).fill_width()`,
/// or a local that has one at `seen`.
fn is_grid(m: &[u8], (from, to): (usize, usize), seen: usize) -> bool {
    let text = norm(&m[from..to]);
    let head = text.split(['(', '.']).next().unwrap_or_default();
    if head.is_empty() || head.contains("::") {
        return head.rsplit("::").nth(1) == Some("Grid");
    }
    // A parameter or a pattern that binds the name is no `let` with a value.
    let Some(bound) = shadow_binding(m, head, seen).filter(|&at| m[at..].starts_with(b"let")) else { return false };
    // The value of `let grid = grid.fill_width();` is made from the `grid` before it.
    plain_let(m, bound).is_some_and(|(_, value)| is_grid(m, value, bound))
}

/// `before`, up to the attributes at its end, such as the `#[cfg(windows)]` of a statement.
fn without_attributes(before: &[u8]) -> &[u8] {
    let mut before = before.trim_ascii_end();
    while before.ends_with(b"]") {
        let Some(rest) = enclosing_open(before, before.len() - 1).and_then(|open| before[..open].trim_ascii_end().strip_suffix(b"#")) else { break };
        before = rest.trim_ascii_end();
    }
    before
}

/// Whether the widget whose type name ends at `end` is a caption, and the next statement on its `ui` shows the
/// control with that caption.
fn names_next_control(m: &[u8], src: &[u8], end: usize) -> Option<bool> {
    let new = skip_ws(m, end) + "::".len();
    if !m[..new.min(m.len())].ends_with(b"::") {
        return None;
    }
    let (new, new_end) = name_at(m, new);
    let &(from, to) = arguments(m, new).first().filter(|_| &m[new..new_end] == b"new")?;
    let caption = caption_text(&m[from..to], &src[from..to])?;
    let (ui, end) = shown_on(m, new)?;
    let code = &m[..matching(m, enclosing_block(m, new)?.0)?];
    let caption = Caption { m: code, src, ui: &ui, text: &caption };
    // The locals that hold a control with the caption and are not shown yet.
    let mut controls: Vec<Control> = Vec::new();
    let mut from = end + 1;
    loop {
        let attributes = from;
        from = stamp_after_attrs(code, from, code.len());
        if from >= code.len() {
            return Some(false);
        }
        let to = block_statement_close(code, from).unwrap_or_else(|| statement_end(code, from));
        // A closure that nothing calls draws nothing.
        let stored = stored_closures(code, (from, to));
        if words(code, ui.as_bytes(), from, to).into_iter().any(|at| !is_inside(&stored, at)) {
            return Some(caption.is_given_in((from, to)) || controls.iter().any(|control| control.is_shown(&caption, (from, to))));
        }
        let has_cfg = !words(code, b"cfg", attributes, from).is_empty();
        bind_control(&caption, (from, to), has_cfg, &mut controls);
        from = to + 1;
    }
}

/// The caption that a `Text` draws on `ui`, and the masked code `m` with its source `src`.
struct Caption<'a> {
    m: &'a [u8],
    src: &'a [u8],
    ui: &'a str,
    text: &'a str,
}

/// A local that holds a control with the caption.
struct Control {
    name: String,
    /// A function that gets no `ui` made it (`whole_number(caption, …)`). Such a function can also return a text or
    /// a size, so the local is a control only where it is shown itself.
    by_function: bool,
}

impl Control {
    /// Whether the statement `m[from..to]` puts the local on the `ui` of the caption.
    fn is_shown(&self, caption: &Caption<'_>, (from, to): (usize, usize)) -> bool {
        if !self.by_function {
            return shows(caption.m, (from, to), caption.ui, &self.name);
        }
        self.uses(caption, (from, to), from).any(|value| matches!(caption.follow(value), Fate::Shown))
    }

    /// Whether the value `m[from..to]` of a local is this one, with or without changes that keep its caption.
    fn goes_into(&self, caption: &Caption<'_>, (from, to): (usize, usize), since: usize) -> bool {
        if !self.by_function {
            return keeps_control(caption.m, (from, to), &self.name, since);
        }
        self.uses(caption, (from, to), since).any(|value| caption.is_whole(value, (from, to)))
    }

    /// Where the expression `m[from..to]` uses the local, outside what is only measured.
    fn uses<'a>(&'a self, caption: &Caption<'a>, (from, to): (usize, usize), since: usize) -> impl Iterator<Item = (usize, usize)> + 'a {
        let m = caption.m;
        let measured = measured_spans(m, (from, to));
        let uses = words(m, self.name.as_bytes(), from, to).into_iter().map(move |at| (at, at + self.name.len()));
        uses.filter(move |&(at, end)| !is_inside(&measured, at) && holds_control(m, (at, end), &self.name, since))
    }
}

/// What happens to the value of an expression.
enum Fate {
    /// It is shown on the `ui`: `value.show(ui)` or `ui.add(value)`.
    Shown,
    /// It becomes the value of the expression at this span, such as `off_for(value.enabled(on), off)`.
    Held((usize, usize)),
    /// `.label(…)` gives it another caption.
    Relabeled,
    /// It is measured, shown on another `ui` or used for something else.
    Lost,
}

impl Caption<'_> {
    /// Whether the statement or the value `m[from..to]` gives a control the caption, apart from a control that is
    /// only measured.
    fn is_given_in(&self, (from, to): (usize, usize)) -> bool {
        let measured = measured_spans(self.m, (from, to));
        (from..to).any(|open| self.m[open] == b'(' && gives_caption(self, open) && !is_inside(&measured, open))
    }

    /// Whether `m[from..to]` is the call of a function without a `ui` that gets the caption, with or without changes
    /// that keep the caption: `whole_number(caption, value).enabled(on)`.
    fn is_made_by_function(&self, (from, to): (usize, usize)) -> bool {
        (from..to).any(|open| self.m[open] == b'(' && self.function_call(open).is_some_and(|call| self.is_whole(call, (from, to))))
    }

    /// Whether the expression `value` gives the whole expression `m[from..to]` its value.
    fn is_whole(&self, value: (usize, usize), (from, to): (usize, usize)) -> bool {
        matches!(self.follow(value), Fate::Held(held) if held == trimmed(self.m, (from, to)))
    }

    /// The call with the `(` at `open`, when a function whose name starts with a small letter gets the caption there:
    /// `rows::whole_number(units, caption)`.
    fn function_call(&self, open: usize) -> Option<(usize, usize)> {
        let from = function_start(self.m, open)?;
        let close = matching(self.m, open)?;
        let args = split_args(self.m, open + 1, close);
        let given = args.iter().position(|arg| self.is(arg))?;
        (!has_text(self.m, &args[..given])).then_some((from, close + 1))
    }

    /// Whether the argument `m[from..to]` is the caption.
    fn is(&self, &(from, to): &(usize, usize)) -> bool {
        caption_text(&self.m[from..to], &self.src[from..to]).as_deref() == Some(self.text)
    }

    /// Whether the argument `m[from..to]` is the `ui` of the caption.
    fn is_ui(&self, &(from, to): &(usize, usize)) -> bool {
        place_name(&self.m[from..to]).as_deref() == Some(self.ui)
    }

    /// Follows the value of the expression `span` through the methods called on it and the functions that get it.
    fn follow(&self, span: (usize, usize)) -> Fate {
        let m = self.m;
        let (mut from, mut to) = span;
        loop {
            to = match self.follow_methods(to) {
                Ok(end) => end,
                Err(fate) => return fate,
            };
            let held = Fate::Held((from, to));
            let Some(open) = enclosing_open(m, from).filter(|&open| m[open] == b'(') else { return held };
            let Some(close) = matching(m, open) else { return held };
            let args = split_args(m, open + 1, close);
            let Some(given) = args.iter().position(|&arg| unborrowed(m, arg) == (from, to)) else { return held };
            let Some(start) = function_start(m, open) else {
                // A comma after the value makes even one expression a tuple.
                if grouping_paren(m, open) && trimmed(m, (open + 1, close)) == (from, to) {
                    (from, to) = (open, close + 1);
                    continue;
                }
                return if self.is_add(open) { Fate::Shown } else { Fate::Lost };
            };
            if has_text(m, &args[..given]) {
                return Fate::Lost;
            }
            (from, to) = (start, close + 1);
        }
    }

    /// The end of the methods called on the expression that ends at `to`; an error when one of them decides what
    /// happens to the value.
    fn follow_methods(&self, mut to: usize) -> Result<usize, Fate> {
        let m = self.m;
        loop {
            let next = skip_ws(m, to);
            match m.get(next) {
                Some(b'?') => to = next + 1,
                Some(b'.') if m.get(next + 1) != Some(&b'.') => {
                    let (name, end) = name_at(m, next + 1);
                    let open = skip_turbofish(m, skip_ws(m, end));
                    // A field is another value.
                    let close = matching(m, open).filter(|_| m[open] == b'(').ok_or(Fate::Lost)?;
                    let first = arguments(m, name).first().copied();
                    match &m[name..end] {
                        b"show" => return Err(if first.is_some_and(|arg| self.is_ui(&arg)) { Fate::Shown } else { Fate::Lost }),
                        b"label" if first.is_some_and(|arg| !self.is(&arg)) => return Err(Fate::Relabeled),
                        method if method.starts_with(b"measure") => return Err(Fate::Lost),
                        _ => to = close + 1,
                    }
                }
                _ => return Ok(to),
            }
        }
    }

    /// Whether the `(` at `open` is the one of `ui.add(…)`.
    fn is_add(&self, open: usize) -> bool {
        let head = self.m[..open].trim_ascii_end();
        let is_method = head.strip_suffix(b"add").is_some_and(|before| before.trim_ascii_end().ends_with(b"."));
        is_method && self.is_ui(&receiver(self.m, head.len() - "add".len()))
    }
}

/// Where the path of the function that is called with the `(` at `open` starts. `None` for a method, a macro, a
/// constructor and a name with a capital, such as `Some`.
fn function_start(m: &[u8], open: usize) -> Option<usize> {
    let head = turbofish_head(m[..open].trim_ascii_end());
    let name = head.len() - head.iter().rev().take_while(|&&c| is_ident(c)).count();
    let before = head[..name].trim_ascii_end();
    let is_function = head.get(name).is_some_and(|&c| c == b'_' || c.is_ascii_lowercase());
    (is_function && !before.ends_with(b".") && !is_constructor(before.strip_suffix(b"::"), &head[name..])).then(|| path_start(m, name))
}

/// Whether one of the arguments `args` is a text. A text before the caption names the control in its place, as in
/// `button_with_tip(tl!("Apply"), caption)`. One inside another argument does not, as in
/// `whole_number(unit("px"), caption)`.
fn has_text(m: &[u8], args: &[(usize, usize)]) -> bool {
    args.iter().any(|&arg| {
        let (from, to) = bare(m, arg);
        let text = &m[from..to];
        text.starts_with(b"\"")
            || text.starts_with(b"tl!")
            || text.strip_prefix(b"r").is_some_and(|raw| matches!(raw.iter().find(|&&c| c != b'#'), Some(b'"')))
    })
}

/// The expression `m[from..to]` without the space around it.
fn trimmed(m: &[u8], (from, to): (usize, usize)) -> (usize, usize) {
    let from = skip_ws(m, from).min(to);
    (from, from + m[from..to].trim_ascii_end().len())
}

/// The closures in `m[from..to]` that a `let` stores (`let draw = || field.show(ui);`) and the code after it in the
/// block does not use, so that they do not run.
fn stored_closures(m: &[u8], (from, to): (usize, usize)) -> Vec<(usize, usize)> {
    let stored = |at: usize| {
        let (name, value) = plain_let(m, at)?;
        closure_body(m, value).filter(|_| words(m, name.as_bytes(), value.1, block_close(m, at).max(value.1)).is_empty()).map(|_| value)
    };
    words(m, b"let", from, to).into_iter().filter_map(stored).collect()
}

/// The spans in `m[from..to]` that draw nothing: the [`stored_closures`], and what is only measured, as in
/// `field.measure_in(ui, …)` and other methods whose name starts with `measure`, with the value they are called on and
/// the code in their arguments.
fn measured_spans(m: &[u8], (from, to): (usize, usize)) -> Vec<(usize, usize)> {
    let measured = |open: usize| {
        let head = turbofish_head(m[..open].trim_ascii_end());
        let name = head.len() - head.iter().rev().take_while(|&&c| is_ident(c)).count();
        let is_method = m[..name].trim_ascii_end().ends_with(b".");
        (is_method && head[name..].starts_with(b"measure")).then(|| (receiver(m, name).0, matching(m, open).unwrap_or(to)))
    };
    (from..to).filter(|&open| m[open] == b'(').filter_map(measured).chain(stored_closures(m, (from, to))).collect()
}

/// Whether `at` is inside one of the `spans`.
fn is_inside(spans: &[(usize, usize)], at: usize) -> bool {
    spans.iter().any(|&(from, to)| from <= at && at < to)
}

/// Reads the statement `m[from..to]` into `controls`, the locals that hold a control with the `caption`, when it is a
/// `let` or an assignment to a local: its value makes such a control or is made from one (`field.enabled(on)`,
/// `off_for(field, on)`). A statement that gives one of the locals another value takes it out, unless it has a
/// `cfg`: a build without that statement keeps the control. So does an assignment inside the statement, as in a
/// block of its own.
fn bind_control(caption: &Caption<'_>, (from, to): (usize, usize), has_cfg: bool, controls: &mut Vec<Control>) {
    let m = caption.m;
    let (word, word_end) = name_at(m, from);
    let is_let = &m[word..word_end] == b"let";
    let equals = if is_let { let_pattern_end(m, word_end) } else { skip_ws(m, word_end) };
    let bound = if is_let {
        plain_let(m, word)
    } else if word_end > word && is_assignment(m, equals) {
        Some((String::from_utf8_lossy(&m[word..word_end]).into_owned(), (equals + 1, to)))
    } else {
        controls.retain(|control| has_cfg || !assigns(caption, (from, to), control));
        return;
    };
    // `Boxed::new(TextField::new(caption, bind)).label(other)` has the other caption.
    let relabels = |&at: &usize| {
        arguments(m, at).last().is_some_and(|&(_, end)| caption.is_given_in((receiver(m, at).0, at)) && !caption.is_given_in((at, end)))
    };
    let makes = |(from, to)| caption.is_given_in((from, to)) && !words(m, b"label", from, to).iter().any(relabels);
    let keeps = |value: (usize, usize), by_function: bool| {
        controls.iter().any(|control| control.by_function == by_function && control.goes_into(caption, value, value.0))
    };
    let bound = bound.and_then(|(name, value)| {
        let by_function = !makes(value) && !keeps(value, false);
        (!by_function || caption.is_made_by_function(value) || keeps(value, true)).then_some(Control { name, by_function })
    });
    let is_rebound =
        |control: &str| if is_let { pattern_binds(m, control.as_bytes(), word_end, equals) } else { control.as_bytes() == &m[word..word_end] };
    controls.retain(|control| has_cfg || !is_rebound(&control.name));
    controls.extend(bound);
}

/// Whether the statement `m[from..to]` gives the local `control` a value that neither has the `caption` nor is made
/// from the local.
fn assigns(caption: &Caption<'_>, (from, to): (usize, usize), control: &Control) -> bool {
    let m = caption.m;
    words(m, control.name.as_bytes(), from, to).into_iter().any(|at| {
        let end = at + control.name.len();
        let equals = skip_ws(m, end);
        if !is_assignment(m, equals) || !holds_control(m, (at, end), &control.name, from) {
            return false;
        }
        let block_end = enclosing_block(m, at).and_then(|(open, _)| matching(m, open)).unwrap_or(to).min(to);
        let value = (equals + 1, statement_end(&m[..block_end], equals + 1));
        !caption.is_given_in(value) && !caption.is_made_by_function(value) && !control.goes_into(caption, value, from)
    })
}

/// Whether a call in the statement `m[from..to]` puts the local `control` on `ui`: `control.show(ui)`,
/// `off_for(control, on).show(ui)`, `show_field(ui, control)` or `ui.add(control)`. `control.measure_in(ui, …)` and
/// other methods whose name starts with `measure` draw nothing, and neither does the code in their arguments or in one
/// of the [`stored_closures`].
fn shows(m: &[u8], (from, to): (usize, usize), ui: &str, control: &str) -> bool {
    let mut measured = from;
    let stored = stored_closures(m, (from, to));
    (from..to).filter(|&open| m[open] == b'(').any(|open| {
        let head = turbofish_head(m[..open].trim_ascii_end());
        let name = head.len() - head.iter().rev().take_while(|&&c| is_ident(c)).count();
        if name == head.len() || open < measured || is_inside(&stored, open) {
            return false;
        }
        if head[name..].starts_with(b"measure") {
            measured = matching(m, open).unwrap_or(to);
            return false;
        }
        let mut parts = arguments(m, name);
        if m[..name].trim_ascii_end().ends_with(b".") {
            parts.push(receiver(m, name));
        }
        parts.iter().any(|&(from, to)| place_name(&m[from..to]).as_deref() == Some(ui))
            && parts.iter().any(|&part| keeps_control(m, part, control, from))
    })
}

/// Whether the expression `m[from..to]` uses the local `control` and keeps its caption. A `.label(…)` call gives
/// it another caption when the call has an argument and its receiver holds the control.
fn keeps_control(m: &[u8], (from, to): (usize, usize), control: &str, since: usize) -> bool {
    let relabels = |at| {
        if !m[..at].trim_ascii_end().ends_with(b".") || arguments(m, at).is_empty() {
            return false;
        }
        let span = receiver(m, at);
        span.0 >= from && holds_control(m, span, control, since)
    };
    holds_control(m, (from, to), control, since) && !words(m, b"label", from, to).into_iter().any(relabels)
}

/// Whether the expression uses the local `control`. Fields, methods, functions and modules are excluded, along
/// with locals bound at `since` or later, such as closure parameters, the names that a `let` declares and a
/// control that is only measured.
fn holds_control(m: &[u8], (from, to): (usize, usize), control: &str, since: usize) -> bool {
    let measured = measured_spans(m, (from, to));
    words(m, control.as_bytes(), from, to).into_iter().any(|at| {
        if name_scopes::binders(m).let_declares(control.as_bytes(), at) || is_inside(&measured, at) {
            return false;
        }
        let after = m[at + control.len()..to].trim_ascii_start();
        let before = m[..at].trim_ascii_end();
        let is_field = before.ends_with(b".") && !before.ends_with(b"..");
        let is_local = !is_field && !before.ends_with(b"::") && !after.starts_with(b":");
        is_local && shadow_binding(m, control, at).is_none_or(|bound| bound < since)
    })
}

/// The name of the `ui` that the widget made by the `new` at `new` is shown on, and the `;` that ends its
/// statement. `None` when the statement goes on around the widget.
fn shown_on(m: &[u8], new: usize) -> Option<(String, usize)> {
    let mut ui = None;
    let mut next = after_call(m, new)?;
    loop {
        match m.get(next)? {
            b';' => return ui.map(|ui| (ui, next)),
            b'?' => next = skip_ws(m, next + 1),
            b'.' => {
                let (name, end) = name_at(m, next + 1);
                next = match after_call(m, name) {
                    Some(after) => {
                        if &m[name..end] == b"show" {
                            ui = arguments(m, name).first().and_then(|&(from, to)| place_name(&m[from..to]));
                        }
                        after
                    }
                    None if end > name => skip_ws(m, end),
                    None => return None,
                };
            }
            _ => return None,
        }
    }
}

/// What follows the call whose name starts at `name`; `None` when no `(` follows the name.
fn after_call(m: &[u8], name: usize) -> Option<usize> {
    let open = skip_turbofish(m, skip_ws(m, name_at(m, name).1));
    (m.get(open) == Some(&b'(')).then(|| matching(m, open)).flatten().map(|close| skip_ws(m, close + 1))
}

/// The local that an argument borrows from: `ui` for `ui`, `&mut *ui` and `&mut ui[0]`. `None` for the result of
/// a call, such as `ui.ctx()`.
fn place_name(argument: &[u8]) -> Option<String> {
    let mut place = argument.trim_ascii();
    if place.contains(&b'(') {
        return None;
    }
    while let Some(rest) = [&b"&"[..], b"*", b"mut "].iter().find_map(|mark| place.strip_prefix(*mark)) {
        place = rest.trim_ascii_start();
    }
    let (from, to) = name_at(place, 0);
    (to > from).then(|| String::from_utf8_lossy(&place[from..to]).into_owned())
}

/// Whether the call with the `(` at `open` gives a control the `caption`: as the first argument of a
/// constructor, as the argument of `.label(…)`, after the `ui` of a function, or as an argument of a function whose
/// result is shown on the `ui`.
fn gives_caption(caption: &Caption<'_>, open: usize) -> bool {
    let m = caption.m;
    let head = turbofish_head(m[..open].trim_ascii_end());
    let name = &head[head.len() - head.iter().rev().take_while(|&&c| is_ident(c)).count()..];
    if name.is_empty() {
        return false;
    }
    let Some(close) = matching(m, open) else { return false };
    let args = split_args(m, open + 1, close);
    let Some((first, rest)) = args.split_first() else { return false };
    let before = head[..head.len() - name.len()].trim_ascii_end();
    if before.ends_with(b".") {
        return name == b"label"
            && caption.is(first)
            && !matches!(caption.follow((receiver(m, head.len() - name.len()).0, close + 1)), Fate::Relabeled);
    }
    if is_constructor(before.strip_suffix(b"::"), name) {
        let made = (path_start(m, head.len() - name.len()), close + 1);
        return name != b"from" && caption.is(first) && !matches!(caption.follow(made), Fate::Relabeled);
    }
    if caption.is_ui(first) {
        return rest.iter().any(|arg| caption.is(arg));
    }
    caption.function_call(open).is_some_and(|call| matches!(caption.follow(call), Fate::Shown))
}

/// Whether this is a call on a type that can make a control. `egui::Id` is none. A `Self` call with a name that
/// starts with a small letter is a function, except for `Self::new`.
fn is_constructor(owner: Option<&[u8]>, function: &[u8]) -> bool {
    let Some(owner) = owner.map(|owner| turbofish_head(owner.trim_ascii_end())) else { return false };
    let len = owner.iter().rev().take_while(|&&c| is_ident(c)).count();
    let name = &owner[owner.len() - len..];
    let self_function = name == b"Self" && function != b"new" && function.first().is_some_and(u8::is_ascii_lowercase);
    name.first().is_some_and(u8::is_ascii_uppercase) && name != b"Id" && !self_function
}

/// The caption that an argument holds, without what only borrows, copies or converts it and without the colon
/// at its end; `None` for an empty one.
fn caption_text(m: &[u8], src: &[u8]) -> Option<String> {
    let text = caption_words(m, src);
    let mut caption = text.as_str();
    loop {
        let shorter = caption.trim_start_matches(['&', '*']);
        let shorter =
            [".to_owned()", ".to_string()", ".clone()", ".into()", ".as_str()"].iter().fold(shorter, |text, end| text.trim_end_matches(end));
        let shorter = ["Label::from(", "String::from("].iter().find_map(|from| shorter.strip_prefix(from)?.strip_suffix(')')).unwrap_or(shorter);
        if shorter == caption {
            break;
        }
        caption = shorter;
    }
    (!matches!(caption, "" | "\"\"")).then(|| caption.to_owned())
}

/// Normalized code with the original text of each string and character, apart from a colon at the end of a
/// string.
fn caption_words(m: &[u8], src: &[u8]) -> String {
    let mut text = String::new();
    let (mut from, mut at) = (0, 0);
    while at < m.len() {
        let Some(close) = literal_close(m, at) else {
            at += 1;
            continue;
        };
        text.push_str(&norm_words(&m[from..=at]));
        let literal = &src[at + 1..close];
        let literal = if m[at] == b'"' { literal.strip_suffix(b":").unwrap_or(literal) } else { literal };
        text.push_str(&String::from_utf8_lossy(literal));
        text.push(char::from(m[at]));
        from = close + 1;
        at = from;
    }
    text.push_str(&norm_words(&m[from..]));
    text
}

/// The quote that closes the string or the character whose quote is at `open`. `None` for the quote of a
/// lifetime, whose name the masked code keeps.
fn literal_close(m: &[u8], open: usize) -> Option<usize> {
    let quote = Some(m[open]).filter(|c| matches!(c, b'"' | b'\''))?;
    let close = (open + 1..m.len()).find(|&at| !matches!(m[at], b' ' | b'\n'))?;
    (m[close] == quote && (quote == b'"' || close > open + 1)).then_some(close)
}

#[cfg(test)]
mod tests {
    use super::super::File;
    use super::captions;

    /// The lines of the captions in the function body `body`.
    fn lines(body: &str) -> Vec<usize> {
        let src = format!("fn f(ui: &mut Ui) {{\n{body}\n}}\n");
        let file = File::new("crates/x/src/lib.rs", &src);
        captions(&file.m, file.src, "Text").into_iter().map(|at| file.lines.of(at) - 1).collect()
    }

    #[test]
    fn a_caption_before_its_control_is_found() {
        for body in [
            "Text::new(tl!(\"Name:\")).show(ui);\nTextField::new(tl!(\"Name:\"), bind).show(ui);",
            "Text::new(tl!(\"Name:\")).shade(Shade::Muted).show(ui);\nlet out = Select::new(tl!(\"Name\"), bind, &all).show(ui);",
            "Text::new(caption.to_owned()).show(ui);\nnumber_field(ui, caption, value, range).1",
            "Text::new(caption).show(ui);\nnumber_field::<T>(ui, caption, value);",
            "Text::new(caption).show(ui);\nnumber_field::<{ 1 << 2 }>(ui, caption, value);",
            "Text::new(caption).show(ui);\nnumber_field::<{ N > 2 }, fn() -> u8>(ui, caption, value);",
            "Text::new(word(\"Presets:\")).show(ui);\nlet _ = List::<usize>::new(word(\"Presets:\")).show(ui);",
            "Text::new(caption).show(ui);\nui::Select::<Option<u8>, fn() -> u8>::new(caption, bind, &all).show(ui);",
            "craft::ui::Text::new(label.clone()).show(&mut *ui);\nif on { NumberField::length(&label, bind).show(ui); }",
            "Text::new(label).show(ui);\nlet before = *value;\nif before > 1 { log(before); }\nSlider::new(bind, 0..=1).label(label).show(ui);",
            "Text::new(Label::from(name.clone())).show(ui).response.id;\nsuper::select_row(ui, name, &all);",
            "Text::new(names[0]).show(&mut cells[0]);\nTextField::new(names[0], bind).show(&mut cells[1]);",
        ] {
            assert_eq!(lines(body), [1], "{body}");
        }
        assert_eq!(lines("let on = true;\n#[cfg(windows)]\nText::new(a).show(ui);\n#[cfg(windows)]\nTextField::new(a, bind).show(ui);"), [3]);
        assert_eq!(lines("show_in(ui, |ui| {\nText::new(a).show(ui);\nTextField::new(a, bind).show(ui);\n});"), [2]);
    }

    #[test]
    fn a_caption_before_a_control_in_a_local_is_found() {
        for after in [
            "let field = TextField::new(a, bind);\nfield.show(ui);",
            "let field = TextField::new(a, bind);\nfield.enabled(!entry.label().is_empty()).show(ui);",
            "let value = read();\nlet mut field: TextField<'_> = TextField::new(a, bind).id_salt(\"a\");\nlet out = off_for(field, on).show(ui);",
            "let field = TextField::new(a, bind);\nlet field = field.enabled(on);\nif let Some(text) = field.show(ui).value() { save(text); }",
            "let field = TextField::new(a, bind);\nlet narrow = if on { field.sizing(fill) } else { field };\nRow::new().show(ui, |ui, _| narrow.show(ui));",
            "let field = TextField::new(a, bind);\nshow_field(&mut *ui, field);",
            "let field = TextField::new(a, bind);\nui.add(field);",
            "let mut field = TextField::new(a, bind);\nfield = field.enabled(on);\nfield.show(ui);",
            "let field;\nfield = TextField::new(a, bind);\nfield.show(ui);",
            "let mut field = TextField::new(a, bind);\n{ let field = TextField::new(b, bind); }\nfield.show(ui);",
            "let mut field = TextField::new(a, bind);\nif on { field = field.enabled(false); }\nfield.show(ui);",
            "let field = TextField::new(b, bind).label(a);\nfield.show(ui);",
            "let field = TextField::new(a, bind).label(a);\nfield.show(ui);",
            "#[cfg(windows)]\nlet field = TextField::new(a, bind);\n#[cfg(not(windows))]\nlet field = TextField::new(b, bind);\nfield.show(ui);",
            // A closure that nothing calls comes before the control.
            "let _draw = || TextField::new(a, bind).show(ui);\nTextField::new(a, bind).show(ui);",
            "let _draw = || ui.separator();\nTextField::new(a, bind).show(ui);",
            "let field = TextField::new(a, bind);\nlet _draw = || other.show(ui);\nfield.show(ui);",
        ] {
            assert_eq!(lines(&format!("Text::new(a).show(ui);\n{after}")), [1], "{after}");
        }
    }

    #[test]
    fn a_local_that_is_not_the_next_control_does_not_count() {
        for after in [
            "let field = TextField::new(b, bind);\nfield.show(ui);",
            "let field = TextField::new(a, bind);\nui.separator();\nfield.show(ui);",
            "let _draw = || TextField::new(a, bind).show(ui);\nTextField::new(b, bind).show(ui);",
            "let draw = || ui.separator();\ndraw();\nTextField::new(a, bind).show(ui);",
            "let field = TextField::new(a, bind);\nkeep(field);\nother.field.show(ui);",
            "let field = TextField::new(a, bind);\nlet field = TextField::new(b, bind);\nfield.show(ui);",
            "let field = TextField::new(a, bind);\nlet Some((field, _)) = other() else { return };\nfield.show(ui);",
            "let field = TextField::new(a, bind);\nannounce(ui.ctx(), field);",
            "let field = TextField::new(a, bind);\nlet row = Entry { field: 1 };\nrow.show(ui);",
            "let mut field = TextField::new(a, bind);\nfield = TextField::new(b, bind);\nfield.show(ui);",
            "let field = TextField::new(a, bind);\nlet size = field.measure_in(ui, Proposal::Ideal);",
            "let field = TextField::new(a, bind);\nlet size = Row::new().measure_in(ui, Proposal::Ideal, |ui, _| field.show(ui));",
            "let field = TextField::new(a, bind);\nRow::new().show(ui, |ui, _| {\nlet field = TextField::new(b, bind);\nfield.show(ui);\n});",
            "let field = TextField::new(a, bind);\nshow_each(ui, |ui, field| field.show(ui));",
            "let field = TextField::new(a, bind);\nlet field = field.label(b);\nfield.show(ui);",
            "let field = TextField::new(a, bind);\nfield.label(b).show(ui);",
            "let field = TextField::new(a, bind);\noff_for(field, on).label(b).show(ui);",
            "let id = Id::new(a);\nTextField::new(b, bind).id(id).show(ui);",
            "let mut field = TextField::new(a, bind);\n{ field = TextField::new(b, bind); }\nfield.show(ui);",
            "let mut field = TextField::new(a, bind);\nif on { field = TextField::new(b, bind); }\nfield.show(ui);",
            "let field = TextField::new(a, bind).label(b);\nfield.show(ui);",
            "let field = Boxed::new(TextField::new(a, bind)).label(b);\nfield.show(ui);",
            "let field = TextField::new(a, bind);\nrecord_size(ui, field.measure_in(ui, Proposal::Ideal));",
        ] {
            assert_eq!(lines(&format!("Text::new(a).show(ui);\n{after}")), [0; 0], "{after}");
        }
    }

    #[test]
    fn a_caption_before_a_control_that_a_function_makes_is_found() {
        for after in [
            "let field = whole(units, a, value).show(ui);",
            "whole(unit(\"px\"), a, value).show(ui);",
            "whole((\"px\", scale), a, value).show(ui);",
            "whole((\"px\",), a, value).show(ui);",
            "rows::whole::<u8>(&a, value)?.enabled(on).show(&mut *ui);",
            "Self::whole(units, a, value).show(ui);",
            "let field = Self::whole(units, a, value);\nfield.show(ui);",
            "Self::field(ui, a);",
            "if let Some(n) = off_for(whole(a, value), on).show(ui).value() { save(n); }",
            "if (whole(a, value)).show(ui).changed() { save(); }",
            "Row::new().show(ui, |ui, _| { whole(a, value).show(ui); });",
            "ui.scope(|ui| { let draw = |ui| whole(a, value).show(ui); draw(ui); });",
            "let draw = || whole(a, value).show(ui);\ndraw();",
            "ui.add(whole(a, value).enabled(on));",
            "let field = (whole(a, value));\n(field).show(ui);",
            "let field = whole(a, value).enabled(on);\nfield.show(ui);",
            "let field = whole(a, value);\nlet field = off_for(field.enabled(on), off);\nlet out = field.show(ui);",
            "let field = whole(a, value);\nui.add(field);",
            "let field;\nfield = whole(a, value);\nfield.show(ui);",
            "let mut field = whole(a, value);\nif on { field = field.enabled(false); }\nfield.show(ui);",
            "let mut field = whole(a, value);\nif on { field = whole(a, 1); }\nfield.show(ui);",
            "let mut field = whole(a, value);\nif on { field = whole(a, 1) } else { field = whole(a, 2); }\nfield.show(ui);",
            "let title = \"Apply\";\nbutton_with_tip(title, a).show(ui);",
        ] {
            assert_eq!(lines(&format!("Text::new(a).show(ui);\n{after}")), [1], "{after}");
        }
        assert_eq!(lines("Text::new(tl!(\"Width:\")).show(ui);\nwhole(units, tl!(\"Width\"), value).show(ui);"), [1]);
    }

    #[test]
    fn a_function_that_makes_no_control_with_the_caption_does_not_count() {
        for after in [
            "whole(b, value).show(ui);",
            "(whole(a, value),).show(ui);",
            "button_with_tip(\"Apply\", a).show(ui);",
            "button_with_tip(r\"Apply\", a).show(ui);",
            "button_with_tip(r#\"Apply\"#, a).show(ui);",
            "button_with_tip(tl!(name), a).show(ui);",
            "button_with_tip((\"Apply\"), a).show(ui);",
            "button_with_tip(&(tl!(name)), a).show(ui);",
            "button_with_tip(\"Apply\", make_tip(a)).show(ui);",
            // The closure is stored, and the statement does not run it.
            "let draw = || whole(a, value).show(ui);",
            "let mut draw = move || { TextField::new(a, bind).show(ui); };",
            "let field = whole(a, value);\nlet draw = || field.show(ui);",
            "let field = TextField::new(a, bind);\nlet draw = || field.show(ui);",
            "let tip = make_tip(a);\nbutton_with_tip(tl!(name), tip).show(ui);",
            "whole(a, value).label(b).show(ui);",
            "whole(a, value).label(a).label(b).show(ui);",
            "off_for(whole(a, value), on).label(b).show(ui);",
            "whole(a, value).show(other);\nTextField::new(b, bind).show(ui);",
            "Row::new().show(ui, |ui, _| { whole(a, value).show(other); });",
            "Row::new().show(ui, |ui, _| { other.add(whole(a, value)); });",
            "Text::new(about(a)).show(ui);",
            "Text::new(Self::about(a)).show(ui);",
            "announce(ui, about(a));",
            "about(a).lines.show(ui);",
            "let size = whole(a, value).measure_in(ui, Proposal::Ideal);",
            "Row::new().measure_in(ui, Proposal::Ideal, |ui, _| whole(a, value).show(ui));",
            "let line = about(a);\nText::new(line).show(ui);",
            "let line = about(a);\nlet text = Text::new(line);\ntext.show(ui);",
            "let field = whole(a, value);\nlet size = Row::new().measure_in(ui, Proposal::Ideal, |ui, _| field.show(ui));",
            "let field = whole(a, value);\nlet field = whole(b, value);\nfield.show(ui);",
            "let mut field = whole(a, value);\nif on { field = whole(b, value); }\nfield.show(ui);",
            "let field = whole(a, value);\nshow_each(ui, |ui, field| field.show(ui));",
            "let field = whole(a, value).label(b);\nfield.show(ui);",
        ] {
            assert_eq!(lines(&format!("Text::new(a).show(ui);\n{after}")), [0; 0], "{after}");
        }
    }

    #[test]
    fn a_control_that_is_measured_or_relabeled_in_one_statement_does_not_count() {
        for after in [
            "let size = Row::new().measure_in(ui, Proposal::Ideal, |ui, _| TextField::new(a, bind).show(ui));",
            "let size = TextField::new(a, bind).measure_in(ui, Proposal::Ideal);",
            "TextField::new(a, bind).label(b).show(ui);",
            "TextField::new(b, bind).label(a).label(b).show(ui);",
            "off_for(TextField::new(a, bind), on).label(b).show(ui);",
        ] {
            assert_eq!(lines(&format!("Text::new(a).show(ui);\n{after}")), [0; 0], "{after}");
        }
        assert_eq!(lines("Text::new(a).show(ui);\nTextField::new(a, bind).label(a).show(ui);"), [1], "the label is the caption");
    }

    #[test]
    fn each_caption_of_a_block_is_found() {
        let body = "Row::new().show(ui, |ui, _| {\nText::new(a).show(ui);\nTextField::new(a, bind).show(ui);\nText::new(b).show(ui);\nTextField::new(b, bind).show(ui);\n});";
        assert_eq!(lines(body), [2, 4]);
        let in_grid = format!("Grid::new(&WIDTHS).show(ui, |ui, _| {{\n{body}\n}});");
        assert_eq!(lines(&in_grid), [3, 5], "the row in the cell places the captions");
        let typed = in_grid.replacen("\nRow::new().show(ui, |ui, _| {", "\nRow::new().show(ui, |ui, _| -> () {", 1);
        assert_eq!(lines(&typed), [3, 5], "the closure of the row has a return type");
        let branch = in_grid.replacen("\nRow::new().show(ui, |ui, _| {", "\nRow::new().show(ui, |ui, _| if on {", 1);
        assert_eq!(lines(&branch), [3, 5], "the closure of the row has a body without braces");
    }

    #[test]
    fn a_cell_of_a_grid_can_be_any_kind_of_closure() {
        let cell = "Text::new(a).show(ui);\nTextField::new(a, bind).show(ui);";
        let shown = |shape: &str, call: &str| lines(&format!("{call}.show(ui, {});", shape.replacen("CELL", cell, 1)));
        for shape in [
            "|ui, _| -> Wrap<{ 3 }> {\nCELL\n}",
            "|ui, _| -> Result<Wrap<{ 3 }>, E> {\nCELL\n}",
            "|ui, _| if enabled {\nCELL\n}",
            "|ui, _| if rows.iter().any(|row| row.on) {\nCELL\n}",
            "|ui, _| if enabled { ui.separator(); } else {\nCELL\n}",
            "|ui, _| if match kind { A => true, _ => false } {\nCELL\n}",
            "|ui, _| match kind { A | B | C => {\nCELL\n} _ => {} }",
            "|ui, _| match kind { | A | B => {\nCELL\n} _ => {} }",
            "|ui, _| match kind { | A | B if match size { C => true, _ => false } => {\nCELL\n} _ => {} }",
            "move |ui, _| unsafe {\nCELL\n}",
        ] {
            assert_eq!(shown(shape, "Grid::new(&WIDTHS)"), [0; 0], "{shape}");
            assert_eq!(shown(shape, "Row::new()"), [2], "{shape}");
        }
    }

    #[test]
    fn a_character_in_a_caption_counts() {
        let pair = |text: &str, control: &str| lines(&format!("Text::new({text}).show(ui);\nTextField::new({control}, bind).show(ui);"));
        assert_eq!(pair("'A'.to_string()", "'A'.to_string()"), [1]);
        assert_eq!(pair("'A'.to_string()", "'B'.to_string()"), [0; 0]);
        assert_eq!(pair(r"key('\'', '\n')", r"key('\'', '\n')"), [1]);
        assert_eq!(pair(r"key('\'', '\n')", r"key('\'', '\t')"), [0; 0]);
        assert_eq!(pair("word::<'a>('A', \"Name\")", "word::<'a>('A', \"Name:\")"), [1], "a lifetime is no character");
        assert_eq!(pair("word::<'a>('A', \"Name\")", "word::<'a>('B', \"Name\")"), [0; 0]);
    }

    #[test]
    fn a_grid_counts_only_where_its_name_is_in_scope() {
        let shown = "grid.show(ui, |ui, _| {\nText::new(a).show(ui);\nTextField::new(a, bind).show(ui);\n});";
        let after = |before: &str| lines(&format!("{before}\n{shown}"));
        assert_eq!(after("let grid = Row::new();\n{ let grid = Grid::new(&WIDTHS); }"), [4], "the grid of the block is gone");
        assert_eq!(after("let grid = Grid::new(&WIDTHS);\n{ let grid = Row::new(); }"), [0; 0], "the row of the block is gone");
        assert_eq!(after("let grid = Grid::new(&WIDTHS);\nlet grid = Row::new();"), [4], "the later name hides the grid");
        let parameter = format!("let grid = Grid::new(&WIDTHS);\nshow_in(ui, |ui, grid| {{\n{shown}\n}});");
        assert_eq!(lines(&parameter), [4], "the parameter hides the grid");
    }

    #[test]
    fn other_text_is_not_found() {
        for body in [
            "Text::new(tl!(\"Enter a name.\")).show(ui);\nTextField::new(tl!(\"Name\"), bind).show(ui);",
            "Text::new(title).show(ui);\nui.separator();\nTextField::new(title, bind).show(ui);",
            "Text::new(title).show(ui);\n#[cfg(windows)]\nif flag { ui.separator(); }\nTextField::new(title, bind).show(ui);",
            "Text::new(title).show(ui);\nlog::info(title);",
            "Text::new(title).show(ui);\nrows.push(String::from(title), ui);",
            "Row::new().show(ui, |ui, _| {\nText::new(a).show(ui);\n});\nTextField::new(a, bind).show(ui);",
            "Row::new().show(ui, |ui, _| Text::new(a).show(ui));\nTextField::new(a, bind).show(ui);",
            "Text::new(\"\").show(ui);\nTextField::new(\"\", bind).show(ui);",
            "Grid::new(&WIDTHS).fill_width().show(ui, |ui, _| {\nfor a in names {\nText::new(a).show(ui);\nTextField::new(a, bind).show(ui);\n}\n});",
            "let grid = Grid::new(&WIDTHS);\nlet grid = grid.fill_width();\nlet mut wide = grid;\nwide.show(ui, |ui, _| {\nText::new(a).show(ui);\nTextField::new(a, bind).show(ui);\n});",
            "Grid::new(&WIDTHS).show(ui, |ui, _| -> () {\nText::new(a).show(ui);\nTextField::new(a, bind).show(ui);\n});",
            "Grid::new(&WIDTHS).show(ui, |ui, #[expect(unused, reason = \"wide\")] at| {\nText::new(a).show(ui);\nTextField::new(a, bind).show(ui);\n});",
            "let grid: _ = Grid::new(&WIDTHS);\ngrid.show(ui, |ui, _| {\nText::new(a).show(ui);\nTextField::new(a, bind).show(ui);\n});",
            "let mut grid: ui::Grid<'_> = Grid::new(&WIDTHS);\ngrid.show(ui, |ui, _| {\nText::new(a).show(ui);\nTextField::new(a, bind).show(ui);\n});",
            "let shown = Text::new(path).show(ui);\ncopy_shown(ui, &shown, path);",
            "Text::new(title).show(ui);\nlet id = egui::Id::new(title).with(ui.id());",
            "Text::new(title).show(ui);\nlet names = Vec::<Label>::from(title).show(ui);",
            "Text::new(message).show(ui);\nannounce(ui.ctx(), message, Politeness::Polite);",
            "Text::new(tl!(\"A B\")).show(ui);\nTextField::new(tl!(\"AB\"), bind).show(ui);",
            "Text::new(tl!(\"A / B\")).show(ui);\nTextField::new(tl!(\"A/B\"), bind).show(ui);",
            "RichText::new(a).show(ui);\nTextField::new(a, bind).show(ui);",
            "Text::plain(a).show(ui);\nTextField::new(a, bind).show(ui);",
            "Field::new(a).show(ui, |ui, _| TextField::new(a, bind).show(ui));",
            "// Text::new(a).show(ui);\nTextField::new(a, bind).show(ui);",
        ] {
            assert_eq!(lines(body), [0; 0], "{body}");
        }
    }
}
