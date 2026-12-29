//! Finds a caption that is drawn as text of its own right before the control that it names, for the rows of
//! [`shared_method`](super::shared_method).
//!
//! `Text::new(caption).show(ui);` is such a caption when the next statement that uses the same `ui` gives the
//! same caption to a control: `TextField::new(caption, …)`, `Slider::new(…).label(caption)` or a function that
//! shows one, `number_field(ui, caption, …)`. A colon at the end of one of the two captions makes no difference.
//! The control can also go into a local first (`let field = TextField::new(caption, …);`), when that statement
//! shows the local or one that is made from it.
//!
//! A caption that is a cell of its own in a `Grid` is none, because the grid lines it up.
//! The rule goes by the names `Text` and `Grid` and does not follow imports that rename them. It takes every
//! control in the next statement that uses the `ui` to be on that `ui`.
//!
//! It does not find a caption whose `Text` goes into a local before it is shown or whose response does, one that
//! is the last expression of a closure or a block, or a caption that the two places write in different ways.

use super::double_borrow::has_left;
use super::flow::{arguments, path_start, plain_let, receiver};
use super::{
    block_statement_close, closure_body_end, closure_body_start, closure_params_end, contains, enclosing_block, enclosing_open, is_assignment,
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
        // The `|` between the patterns of a match arm starts no closure, and the `=>` comes before the block.
        let in_expression = || !has_left(m, pipe) && !contains(&m[body..block], b"=>");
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
    let captioned = |from: usize, to: usize| (from..to).any(|open| code[open] == b'(' && gives_caption(code, src, open, &ui, &caption));
    // The locals that hold a control with the caption and are not shown yet.
    let mut controls: Vec<String> = Vec::new();
    let mut from = end + 1;
    loop {
        let attributes = from;
        from = stamp_after_attrs(code, from, code.len());
        if from >= code.len() {
            return Some(false);
        }
        let to = block_statement_close(code, from).unwrap_or_else(|| statement_end(code, from));
        if !words(code, ui.as_bytes(), from, to).is_empty() {
            return Some(captioned(from, to) || controls.iter().any(|control| shows(code, (from, to), &ui, control)));
        }
        let has_cfg = !words(code, b"cfg", attributes, from).is_empty();
        bind_control(code, (from, to), has_cfg, &mut controls, &captioned);
        from = to + 1;
    }
}

/// Reads the statement `m[from..to]` into `controls`, the names of the locals that hold a control with the caption,
/// when it is a `let` or an assignment to a local: its value makes such a control (`captioned`) or is made from one
/// (`field.enabled(on)`, `off_for(field, on)`). A statement that gives one of the names another value takes it out,
/// unless it has a `cfg`: a build without that statement keeps the control. So does an assignment inside the
/// statement, as in a block of its own.
fn bind_control(m: &[u8], (from, to): (usize, usize), has_cfg: bool, controls: &mut Vec<String>, captioned: &dyn Fn(usize, usize) -> bool) {
    let (word, word_end) = name_at(m, from);
    let is_let = &m[word..word_end] == b"let";
    let equals = if is_let { let_pattern_end(m, word_end) } else { skip_ws(m, word_end) };
    let bound = if is_let {
        plain_let(m, word)
    } else if word_end > word && is_assignment(m, equals) {
        Some((String::from_utf8_lossy(&m[word..word_end]).into_owned(), (equals + 1, to)))
    } else {
        controls.retain(|control| has_cfg || !assigns(m, (from, to), control, captioned));
        return;
    };
    // `TextField::new(caption, bind).label(other)` has the other caption.
    let relabels = |&at: &usize| arguments(m, at).last().is_some_and(|&(_, end)| captioned(receiver(m, at).0, at) && !captioned(at, end));
    let makes = |(from, to)| captioned(from, to) && !words(m, b"label", from, to).iter().any(relabels);
    let keeps = |value: (usize, usize)| controls.iter().any(|control| keeps_control(m, value, control, value.0));
    let bound = bound.filter(|&(_, value)| makes(value) || keeps(value));
    let is_rebound =
        |control: &str| if is_let { pattern_binds(m, control.as_bytes(), word_end, equals) } else { control.as_bytes() == &m[word..word_end] };
    controls.retain(|control| has_cfg || !is_rebound(control));
    controls.extend(bound.map(|(name, _)| name));
}

/// Whether the statement `m[from..to]` gives the local `control` a value that neither has the caption nor is made
/// from the local.
fn assigns(m: &[u8], (from, to): (usize, usize), control: &str, captioned: &dyn Fn(usize, usize) -> bool) -> bool {
    words(m, control.as_bytes(), from, to).into_iter().any(|at| {
        let end = at + control.len();
        let equals = skip_ws(m, end);
        let value = (equals + 1, statement_end(m, equals + 1).min(to));
        is_assignment(m, equals)
            && holds_control(m, (at, end), control, from)
            && !captioned(value.0, value.1)
            && !keeps_control(m, value, control, from)
    })
}

/// Whether a call in the statement `m[from..to]` puts the local `control` on `ui`: `control.show(ui)`,
/// `off_for(control, on).show(ui)`, `show_field(ui, control)` or `ui.add(control)`. `control.measure_in(ui, …)` and
/// other methods whose name starts with `measure` draw nothing, and neither does the code in their arguments.
fn shows(m: &[u8], (from, to): (usize, usize), ui: &str, control: &str) -> bool {
    let mut measured = from;
    (from..to).filter(|&open| m[open] == b'(').any(|open| {
        let head = turbofish_head(m[..open].trim_ascii_end());
        let name = head.len() - head.iter().rev().take_while(|&&c| is_ident(c)).count();
        if name == head.len() || open < measured {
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
    let measured: Vec<(usize, usize)> = (from..to)
        .filter(|&open| m[open] == b'(')
        .filter_map(|open| {
            let head = turbofish_head(m[..open].trim_ascii_end());
            let name = head.len() - head.iter().rev().take_while(|&&c| is_ident(c)).count();
            let is_method = m[..name].trim_ascii_end().ends_with(b".");
            (is_method && head[name..].starts_with(b"measure")).then(|| (receiver(m, name).0, matching(m, open).unwrap_or(to)))
        })
        .collect();
    words(m, control.as_bytes(), from, to).into_iter().any(|at| {
        if name_scopes::binders(m).let_declares(control.as_bytes(), at) || measured.iter().any(|&(from, to)| from <= at && at < to) {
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
/// constructor, as the argument of `.label(…)`, or after the `ui` of a function.
fn gives_caption(m: &[u8], src: &[u8], open: usize, ui: &str, caption: &str) -> bool {
    let head = turbofish_head(m[..open].trim_ascii_end());
    let name = &head[head.len() - head.iter().rev().take_while(|&&c| is_ident(c)).count()..];
    if name.is_empty() {
        return false;
    }
    let Some(close) = matching(m, open) else { return false };
    let args = split_args(m, open + 1, close);
    let Some((first, rest)) = args.split_first() else { return false };
    let is_caption = |&(from, to): &(usize, usize)| caption_text(&m[from..to], &src[from..to]).as_deref() == Some(caption);
    let before = head[..head.len() - name.len()].trim_ascii_end();
    if before.ends_with(b".") {
        return name == b"label" && is_caption(first);
    }
    if is_type(before.strip_suffix(b"::")) {
        return name != b"from" && is_caption(first);
    }
    place_name(&m[first.0..first.1]).as_deref() == Some(ui) && rest.iter().any(is_caption)
}

/// Whether the code before a `::` ends with the name of a type that can be a control, with generic arguments
/// (`List::<usize>`) or without: `egui::Id` is none.
fn is_type(owner: Option<&[u8]>) -> bool {
    let Some(owner) = owner.map(|owner| turbofish_head(owner.trim_ascii_end())) else { return false };
    let len = owner.iter().rev().take_while(|&&c| is_ident(c)).count();
    let name = &owner[owner.len() - len..];
    name.first().is_some_and(u8::is_ascii_uppercase) && name != b"Id"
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
        ] {
            assert_eq!(lines(&format!("Text::new(a).show(ui);\n{after}")), [1], "{after}");
        }
    }

    #[test]
    fn a_local_that_is_not_the_next_control_does_not_count() {
        for after in [
            "let field = TextField::new(b, bind);\nfield.show(ui);",
            "let field = TextField::new(a, bind);\nui.separator();\nfield.show(ui);",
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
            "let field = TextField::new(a, bind);\nrecord_size(ui, field.measure_in(ui, Proposal::Ideal));",
        ] {
            assert_eq!(lines(&format!("Text::new(a).show(ui);\n{after}")), [0; 0], "{after}");
        }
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
            "|ui, _| match kind { A | B | C => {\nCELL\n} _ => {} }",
            "|ui, _| match kind { | A | B => {\nCELL\n} _ => {} }",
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
