//! The `unnamed-area` rule: a part of a panel or a dialog that takes clicks, drags or the keyboard focus, and that a
//! screen reader cannot name.
//!
//! The calls in [`AREAS`] give a bare response. Use a component of `craft::ui` or call `widget_info` to give it a role
//! and a name. `labelled_by`, `accessible_name` and `set_label` in `accesskit_node_builder` give it only a name.
//! Set the role too. The rule does not check the role.
//!
//! In code of the desktop app that ships, the rule reports these calls when the sense takes input and the function
//! leaves the response unnamed. It follows a sense through at most four locals. After
//! `response.interact(Sense::click())`, a hover area counts only if it came from a listed call.
//! The rule follows the response through locals, tuples and methods that give it back, such as `on_hover_text`.
//! These are not reported:
//!
//! - an area that only senses hovering, or whose sense the function gets from its caller;
//! - a response that the function returns, stores or passes on, because other code can name it.
//!
//! The rule does not follow a response that is the result of a block, an `if` or a `match`. It does not read the name.
//! The rule does not check that the naming call runs on every path of the function. A `set_label` counts only on the
//! node that the closure in `accesskit_node_builder` gets, or on a local that holds it.

use super::flow::{
    Callable, Source, Span, arguments, bare, binding, binds, callables, holder, locals, path_start, plain_let, receiver, source, std_drop, unborrowed,
};
use super::loops::shipped;
use super::unknown_command::{in_app, statement};
use super::{
    File, Hit, Rule, annotation_start, calls_at, contains, enclosing_open, is_assignment, is_ident, let_pattern_end, matching, skip_turbofish,
    skip_ws, split_args, statement_end, words,
};

/// The methods of `Ui` that make an area: the place of the sense in the arguments, and the place of the response when
/// the method gives a tuple.
const AREAS: [(&str, usize, Option<usize>); 7] = [
    ("interact", 2, None),
    ("interact_opt", 2, None),
    ("allocate_response", 1, None),
    ("allocate_rect", 1, None),
    ("allocate_exact_size", 1, Some(1)),
    ("allocate_at_least", 1, Some(1)),
    ("allocate_painter", 1, Some(0)),
];

/// The senses that take a click, a drag or the keyboard focus.
const INPUT: [&[u8]; 7] = [b"click", b"drag", b"click_and_drag", b"focusable_noninteractive", b"CLICK", b"DRAG", b"FOCUSABLE"];

/// The methods of a response that name its area.
const NAMES: [&[u8]; 3] = [b"widget_info", b"labelled_by", b"accessible_name"];

/// The methods of a response that give the response back, besides those that start with `on_`.
const KEEPS: [&[u8]; 6] = [b"accessible_language", b"clone", b"highlight", b"interact", b"union", b"with_new_rect"];

/// How many locals a sense is followed through.
const STEPS: usize = 4;

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !in_app(file.path) || !contains(&file.m, b"Sense::") {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let all = callables(&m);
    let code = Code { file, m: &m, all: &all };
    let mut hits = vec![];
    for (at, name, method) in calls_at(&m, 0, m.len()) {
        let Some(&(_, sense, part)) = AREAS.iter().find(|(area, ..)| method && name == *area) else { continue };
        let args = arguments(&m, at);
        let Some(&sensed) = args.get(sense) else { continue };
        let Some(close) = matching(&m, skip_ws(&m, at + name.len())) else { continue };
        // `interact` takes the id of the area before the sense.
        let ids = if sense == 2 { code.id(args[1]).into_iter().collect() } else { vec![] };
        let mut area = Area { ids, input: code.takes_input(sensed, STEPS) };
        if code.is_named(receiver(&m, at).0, close + 1, part, &mut area) || !area.input || code.labels_node(at, &area.ids) {
            continue;
        }
        let mut hit = file.hit(at, Rule::UnnamedArea, "", format!("`{name}` makes an area that takes input and has no role and no name"));
        hit.first = file.lines.of(statement(&m, at));
        hits.push(hit);
    }
    hits
}

/// The text of an id, and where the local that it starts with is bound or last given another value.
type Id = (String, Option<usize>);

/// Tells whether the use of a local at an offset, whose name has a length, can keep the value of the local.
type Keeps = fn(&[u8], usize, usize) -> bool;

/// What the code of the function tells about an area.
struct Area {
    /// The ids that its node has in the code.
    ids: Vec<Id>,
    /// Whether it takes a click, a drag or the focus, from the start or after `response.interact(sense)`.
    input: bool,
}

/// A file, its masked code that ships, and its functions.
struct Code<'a> {
    file: &'a File<'a>,
    m: &'a [u8],
    all: &'a [Callable],
}

impl Code<'_> {
    /// Whether the sense takes a click, a drag or the focus, itself or in a local that it reads.
    fn takes_input(&self, (from, to): Span, steps: usize) -> bool {
        let input = |at: usize| {
            let name = self.m[at + "Sense".len()..to].strip_prefix(b"::").unwrap_or_default();
            INPUT.contains(&&name[..ident_len(name)])
        };
        let local = |(at, name): (usize, String)| self.values(&name, at).into_iter().any(|value| self.takes_input(value, steps - 1));
        words(self.m, b"Sense", from, to).into_iter().any(input) || steps > 0 && locals(self.m, (from, to)).into_iter().any(local)
    }

    /// The values that the local `name` can have at `pos`: the one of its `let`, and those that it gets later.
    fn values(&self, name: &str, pos: usize) -> Vec<Span> {
        let m = self.m;
        let Some((start, _)) = binding(m, self.all, name, pos) else { return vec![] };
        let first = m[start..].starts_with(b"let").then(|| plain_let(m, start)).flatten().filter(|(own, _)| own == name);
        let mut values: Vec<Span> = first.map(|(_, value)| value).into_iter().collect();
        for (at, value) in self.writes(name, start, (start, pos)) {
            if self.replaces(name, at, value, pos, keeps_value) {
                values.clear();
            }
            values.push(value);
        }
        values
    }

    /// The assignments in `from..to` to the local `name` that the code at `start` binds, and the value of each. An
    /// assignment with an operator (`sense |= Sense::click()`) is one too.
    fn writes(&self, name: &str, start: usize, (from, to): Span) -> Vec<(usize, Span)> {
        let m = self.m;
        let write = |at: usize| {
            let after = skip_ws(m, at + name.len());
            let equals = after + usize::from(m.get(after) == Some(&b'|'));
            let own =
                is_assignment(m, equals) && !member(m, at) && !binds(m, at) && binding(m, self.all, name, at).is_some_and(|(at, _)| at == start);
            own.then(|| (at, (equals + 1, statement_end(m, equals))))
        };
        words(m, name.as_bytes(), from, to).into_iter().filter_map(write).collect()
    }

    /// Whether the assignment at `at` runs before all code at `pos` in its block, and its `value` leaves nothing of the
    /// value before it, as `keeps` tells of each use of the local in `value`.
    fn replaces(&self, name: &str, at: usize, (from, to): Span, pos: usize, keeps: Keeps) -> bool {
        let m = self.m;
        let around = enclosing_open(m, at).and_then(|open| matching(m, open)).is_some_and(|close| pos < close);
        let whole = m[..at].trim_ascii_end().last().is_some_and(|c| b";{}".contains(c)) && m.get(skip_ws(m, at + name.len())) == Some(&b'=');
        around && whole && to <= pos && !words(m, name.as_bytes(), from, to).into_iter().any(|used| keeps(m, used, name.len()))
    }

    /// The last assignment in the range that replaces the value of the local before the read at its end.
    fn replacement(&self, name: &str, start: usize, (from, to): Span, keeps: Keeps) -> Option<usize> {
        self.writes(name, start, (from, to)).into_iter().rev().find_map(|(at, value)| self.replaces(name, at, value, to, keeps).then_some(at))
    }

    /// The id that an expression gives, itself or in the local that it names. A read of `next_auto_id` or
    /// `auto_id_with` can give another id after an allocation, so the rule treats each read as a new id.
    /// A local with the result of such a call stands for itself.
    fn id(&self, span: Span) -> Option<Id> {
        let (from, to) = unborrowed(self.m, span);
        if calls_at(self.m, from, to).into_iter().any(|(_, name, _)| name == "next_auto_id" || name == "auto_id_with") {
            return None;
        }
        let first = std::str::from_utf8(&self.m[from..from + ident_len(&self.m[from..to])]).unwrap_or_default();
        if first.len() == to - from
            && let Some(Source::Let(value)) = source(self.m, self.all, first, from)
            && self.m[value.0..value.1].trim_ascii().iter().all(|&c| is_ident(c) || c == b'.')
        {
            return self.id(value);
        }
        // In `r.id` the local is a response, and `r = r.on_hover_text(…)` leaves its id. In `id` it is the id.
        let keeps: Keeps = if keeps_value(self.m, from, first.len()) { keeps_id } else { keeps_value };
        let bound = binding(self.m, self.all, first, from).map(|(start, _)| self.replacement(first, start, (start, from), keeps).unwrap_or(start));
        Some((self.file.src_norm((from, to)), bound))
    }

    /// Whether the function calls one of [`NAMES`] on the response that `m[from..end]` gives, or hands it to other code.
    /// `part` is the place of the response when the expression is a tuple. Adds what the code does with the response to
    /// `area`.
    fn is_named(&self, from: usize, mut end: usize, mut part: Option<usize>, area: &mut Area) -> bool {
        let m = self.m;
        loop {
            let dot = skip_ws(m, end);
            if m.get(dot) != Some(&b'.') || m.get(dot + 1) == Some(&b'.') {
                break;
            }
            let at = skip_ws(m, dot + 1);
            let name = &m[at..at + ident_len(&m[at..])];
            end = at + name.len();
            if let Some(place) = part.take() {
                if name != place.to_string().as_bytes() {
                    return false;
                }
                continue;
            }
            if NAMES.contains(&name) {
                return true;
            }
            let close = matching(m, skip_ws(m, end)).filter(|_| name.starts_with(b"on_") || KEEPS.contains(&name));
            let Some(close) = close else { return false };
            area.input |= name == b"interact" && arguments(m, at).iter().any(|&sense| self.takes_input(sense, STEPS));
            end = close + 1;
        }
        if self.is_dropped(from, end) {
            return false;
        }
        let start = skip_ws(m, m[..from].iter().rposition(|c| b";{}".contains(c)).map_or(0, |before| before + 1));
        let before = m[start..from].trim_ascii();
        if m.get(skip_ws(m, end)) != Some(&b';') {
            return true;
        }
        // `response = response.on_hover_text(…);` leaves the response in its local.
        let itself = &m[from..from + ident_len(&m[from..])];
        if before.is_empty() || before.strip_suffix(b"=").is_some_and(|local| local.trim_ascii_end() == itself) {
            return false;
        }
        let equals = let_pattern_end(m, start);
        if !before.starts_with(b"let ") || skip_ws(m, equals + 1) != from {
            return true;
        }
        let pattern = (start + "let".len(), annotation_start(m, start + "let".len(), equals));
        self.local_is_named(start, pattern, end, part, area)
    }

    /// Whether the expression is the argument to the standard library's `drop`.
    fn is_dropped(&self, from: usize, end: usize) -> bool {
        let m = self.m;
        let next = skip_ws(m, end);
        let next = if m.get(next) == Some(&b',') { skip_ws(m, next + 1) } else { next };
        m.get(next) == Some(&b')')
            && m[..from].trim_ascii_end().strip_suffix(b"(").is_some_and(|head| {
                let end = head.trim_ascii_end().len();
                let start = path_start(m, end);
                !member(m, start) && std_drop(self.file, self.all, (start, end))
            })
    }

    /// [`Self::is_named`] for the local that the `let` at `start` gives the response to, in the code from `end`.
    fn local_is_named(&self, start: usize, pattern: Span, end: usize, mut part: Option<usize>, area: &mut Area) -> bool {
        let m = self.m;
        let (mut from, mut to) = unborrowed(m, pattern);
        if m[from] == b'('
            && let Some(place) = part.take()
        {
            let parts = matching(m, from).map_or(vec![], |close| split_args(m, from + 1, close));
            let Some(&entry) = parts.get(place) else { return true };
            (from, to) = unborrowed(m, entry);
        }
        let name = m[from..to].strip_prefix(b"mut ").unwrap_or(&m[from..to]).trim_ascii();
        let Some(name) = std::str::from_utf8(name).ok().filter(|name| !name.is_empty() && name.bytes().all(is_ident)) else { return true };
        if name == "_" {
            return false;
        }
        let Some(own) = holder(self.all, start) else { return true };
        area.ids.push((part.map_or_else(|| format!("{name}.id"), |place| format!("{name}.{place}.id")), Some(start)));
        words(m, name.as_bytes(), end, self.all[own].body.1).into_iter().any(|used| {
            let after = skip_ws(m, used + name.len());
            let label = m[after..].starts_with(b":") && !m[after..].starts_with(b"::");
            let read = !member(m, used) && !label && !is_assignment(m, after) && !binds(m, used);
            // After `response = other;` the local holds another response.
            read && binding(m, self.all, name, used).is_some_and(|(at, _)| at == start)
                && self.replacement(name, start, (end, used), keeps_value).is_none()
                && self.is_named(used, used + name.len(), part, area)
        })
    }

    /// Whether the function around `at` sets the label of the node with one of the `ids`.
    fn labels_node(&self, at: usize, ids: &[Id]) -> bool {
        let Some(own) = holder(self.all, at) else { return false };
        let (from, to) = self.all[own].body;
        calls_at(self.m, from, to).into_iter().filter(|(_, name, _)| name == "accesskit_node_builder").any(|(call, ..)| {
            let args = arguments(self.m, call);
            let &[id, (from, to), ..] = args.as_slice() else { return false };
            let pipe = closure_start(self.m, (from, to));
            let labels = calls_at(self.m, from, to)
                .into_iter()
                .any(|(at, name, method)| method && name == "set_label" && self.is_node(receiver(self.m, at), pipe));
            labels && self.id(id).is_some_and(|id| ids.contains(&id))
        })
    }

    /// Whether the expression is the node that the closure at `pipe` gets, itself or in the local that it names.
    fn is_node(&self, span: Span, pipe: usize) -> bool {
        let m = self.m;
        let (mut from, mut to) = bare(m, span);
        while from < to && m[from] == b'*' {
            (from, to) = bare(m, (from + 1, to));
        }
        let name = std::str::from_utf8(&m[from..from + ident_len(&m[from..to])]).unwrap_or_default();
        if name.is_empty() || name.len() != to - from {
            return false;
        }
        match binding(m, self.all, name, from) {
            Some((start, _)) if start == pipe => self.replacement(name, start, (start, from), keeps_value).is_none(),
            Some((_, Some(Source::Let(value)))) => self.is_node(value, pipe),
            _ => false,
        }
    }
}

/// Where the parameters of the closure start that the expression gives, itself or at the end of a block.
fn closure_start(m: &[u8], span: Span) -> usize {
    let (mut from, to) = bare(m, span);
    let block = from < to && m[from] == b'{';
    from += usize::from(block);
    loop {
        let start = skip_ws(m, from);
        let pipe = if m[start..].starts_with(b"move") { skip_ws(m, start + "move".len()) } else { start };
        if !block || pipe >= to || m[pipe] == b'|' {
            return pipe;
        }
        from = part_end(m, (start, to));
    }
}

/// The end of the first `;` or `{…}` in the span, outside `(…)` and `[…]`. A statement such as `if on { … }` has no `;`.
fn part_end(m: &[u8], (from, to): Span) -> usize {
    let mut at = from;
    while at < to {
        let end = matching(m, at).map_or(at + 1, |close| close + 1);
        if matches!(m[at], b';' | b'{') {
            return end;
        }
        at = end;
    }
    to
}

/// Whether the word at `at` names a member or part of a path.
fn member(m: &[u8], at: usize) -> bool {
    let head = m[..at].trim_ascii_end();
    head.ends_with(b".") && !head.ends_with(b"..") || head.ends_with(b"::")
}

/// Whether this use can keep the whole value. A field read such as `r.rect` uses only the field.
fn keeps_value(m: &[u8], at: usize, len: usize) -> bool {
    if member(m, at) {
        return false;
    }
    let dot = skip_ws(m, at + len);
    if m.get(dot) != Some(&b'.') || m[dot..].starts_with(b"..") {
        return true;
    }
    let name = skip_ws(m, dot + 1);
    let end = skip_ws(m, name + ident_len(&m[name..]));
    m.get(skip_turbofish(m, end)) == Some(&b'(')
}

/// [`keeps_value`] for a local that holds an id. A method such as `id.with("a")` and a call that takes the id give
/// another id. `other.unwrap_or(id)` can give the id itself.
fn keeps_id(m: &[u8], at: usize, len: usize) -> bool {
    let method = m.get(skip_ws(m, at + len)) == Some(&b'.');
    let fallback = |open: usize| [&b".unwrap_or"[..], b".unwrap_or_else", b".map_or"].iter().any(|name| m[..open].ends_with(name));
    let argument = enclosing_open(m, at).is_some_and(|open| m[open] != b'{' && !fallback(open));
    keeps_value(m, at, len) && !method && !argument
}

/// How long the name at the start of `m` is.
fn ident_len(m: &[u8]) -> usize {
    m.iter().take_while(|&&c| is_ident(c)).count()
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, Hit, finish, lint_file};

    const PANEL: &str = "crates/ui-egui/src/panels/stroke.rs";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "unnamed-area").collect()
    }

    /// The lines of the hits in the body of a function, whose first line is 1.
    fn in_panel(body: &str) -> Vec<usize> {
        let src = format!("fn row(ui: &mut Ui, app: &mut App, given: Sense) {{\n{body}\n}}\n");
        hits_in(PANEL, &src).iter().map(|h| h.line - 1).collect()
    }

    #[test]
    fn an_area_that_takes_input_without_a_name_is_reported() {
        for (body, line) in [
            (
                "let r = ui.interact(rect, id, egui::Sense::click());\nlet r = r.on_hover_text(tl!(\"Change\"));\nif r.clicked() {\n    pick(app);\n}",
                1,
            ),
            ("if ui.interact(rect, id, Sense::click_and_drag()).clicked() {\n    pick(app);\n}", 1),
            ("ui.interact_opt(rect, id, Sense::CLICK | Sense::HOVER, options);", 1),
            ("let _ = ui.allocate_response(size, Sense::focusable_noninteractive());", 1),
            ("let (rect, r) = ui.allocate_exact_size(size, Sense::drag());\nmove_by(app, r.drag_delta());", 1),
            ("let out = ui.allocate_at_least(size, Sense::click());\npaint(ui, out.0);\nif out.1.clicked() {\n    pick(app);\n}", 1),
            ("let (r, painter) = ui.allocate_painter(size, Sense::click());\npainter.rect(r.rect);", 1),
            (
                "let sense = if on { Sense::click() } else { Sense::hover() };\nlet mut r = ui.allocate_rect(rect, sense);\nr = r.on_hover_text(\"a\");\nhover(app, r.hovered());",
                2,
            ),
            (
                "let mut sense = Sense::hover();\nif on {\n    sense = Sense::click();\n}\nlet r = ui.interact(rect, id, sense);\npick(app, r.clicked());",
                5,
            ),
            ("let mut sense = Sense::hover();\nsense |= Sense::DRAG;\nui.interact(rect, id, sense);", 3),
            // The response takes input later.
            ("let r = ui.allocate_rect(rect, Sense::hover());\nlet r = r.interact(Sense::click());\npick(app, r.clicked());", 1),
            ("if ui.interact(rect, id, given).interact(Sense::drag()).dragged() {\n    pick(app);\n}", 1),
            (
                "let mut r = ui.interact(rect, id, Sense::click());\npick(app, r.clicked());\nr = Button::new(\"a\").show(ui);\nr.widget_info(info);",
                1,
            ),
            ("let mut r = ui.interact(rect, id, Sense::click());\nr = ui.interact(r.rect, new_id, Sense::click());\nr.widget_info(info);", 1),
            ("let r = ui.interact(rect, id, Sense::click());\ndrop(r);", 1),
            (
                "let first = ui.next_auto_id();\nui.interact(rect, first, Sense::click());\nui.skip_ahead_auto_ids(1);\nlet second = ui.next_auto_id();\nui.ctx().accesskit_node_builder(second, |node| node.set_label(name));",
                2,
            ),
            (
                "ui.interact(rect, ui.next_auto_id(), Sense::click());\nui.skip_ahead_auto_ids(1);\nui.ctx().accesskit_node_builder(ui.next_auto_id(), |node| node.set_label(name));",
                1,
            ),
            (
                "ui.interact(rect, ui.auto_id_with(\"a\"), Sense::click());\nui.skip_ahead_auto_ids(1);\nui.ctx().accesskit_node_builder(ui.auto_id_with(\"a\"), |node| node.set_label(name));",
                1,
            ),
            // The local holds another id at the label.
            (
                "let mut id = ui.make_persistent_id(\"a\");\nui.interact(rect, id, Sense::click());\nid = id.with(\"b\");\nui.ctx().accesskit_node_builder(id, |node| node.set_label(name));",
                2,
            ),
            (
                "let mut id = ui.make_persistent_id(\"a\");\nui.interact(rect, id, Sense::click());\nid = child_of(id);\nui.ctx().accesskit_node_builder(id, |node| node.set_label(name));",
                2,
            ),
            // The label goes to a node that is not the one of the callback.
            ("ui.interact(rect, id, Sense::click());\nui.ctx().accesskit_node_builder(id, |_node| {\n    other_node.set_label(name);\n});", 1),
            (
                "ui.interact(rect, id, Sense::click());\nui.ctx().accesskit_node_builder(id, |node| {\n    let node = other_node;\n    node.set_label(name);\n});",
                1,
            ),
            (
                "ui.interact(rect, id, Sense::click());\nui.ctx().accesskit_node_builder(id, |mut node| {\n    node = other_node;\n    node.set_label(name);\n});",
                1,
            ),
            (
                "ui.interact(rect, id, Sense::click());\nui.ctx().accesskit_node_builder(id, |node| {\n    node.set_read_only();\n    ctx.accesskit_node_builder(child, |node| node.set_label(name));\n});",
                1,
            ),
            // Another response has the name.
            (
                "let r = ui.interact(rect, id, Sense::click());\nlet other = ui.interact(rect, id2, Sense::click());\nother.widget_info(info);\nif r.clicked() {\n    pick(app);\n}",
                1,
            ),
            (
                "{\n    let r = ui.interact(rect, id, Sense::click());\n    pick(app, r.clicked());\n}\nlet r = Button::new(\"a\").show(ui);\nr.widget_info(info);",
                2,
            ),
            // The node gets no label, or it is another node.
            ("let r = ui.interact(rect, id, Sense::click());\nui.ctx().accesskit_node_builder(r.id, |node| node.set_read_only());", 1),
            ("ui.interact(rect, id, Sense::click());\nui.ctx().accesskit_node_builder(id, |node| node.set_description(set_label));", 1),
            ("let r = ui.interact(rect, id, Sense::click());\nui.ctx().accesskit_node_builder(other, |node| node.set_label(name));", 1),
            (
                "let r = ui.interact(rect, id, Sense::click());\nlet r = Button::new(\"a\").show(ui);\nui.ctx().accesskit_node_builder(r.id, |node| node.set_label(name));",
                1,
            ),
            (
                "let mut r = ui.interact(rect, id, Sense::click());\nr = Button::new(\"a\").show(ui);\nui.ctx().accesskit_node_builder(r.id, |node| node.set_label(name));",
                1,
            ),
            (
                "let mut r = ui.interact(rect, id, Sense::click());\nr = Button::new(\"a\").show(ui);\nlet node = r.id;\nui.ctx().accesskit_node_builder(node, |node| node.set_label(name));",
                1,
            ),
            ("ui.interact(rect, id.with(\"a\"), Sense::click());\nui.ctx().accesskit_node_builder(id.with(\"b\"), |node| node.set_label(name));", 1),
        ] {
            assert_eq!(in_panel(body), [line], "{body}");
        }
    }

    #[test]
    fn a_named_area_is_not_reported() {
        for body in [
            "let r = ui.interact(rect, id, Sense::click());\nr.widget_info(|| info(name));\nif r.clicked() {\n    pick(app);\n}",
            "ui.interact(rect, id, Sense::click()).on_hover_text(\"a\").widget_info(info);",
            "ui.interact(rect, id, Sense::click()).accessible_language(\"en\").widget_info(info);",
            "let r = ui.interact(rect, id, Sense::click());\nlet r = r.union(other);\nr.widget_info(info);",
            "let r = ui.interact(rect, id, Sense::click()).labelled_by(caption.id);\npick(app, r.clicked());",
            "let r = ui.interact(rect, id, Sense::click()).accessible_name(name);\npick(app, r.clicked());",
            "let (rect, r) = ui.allocate_exact_size(size, Sense::drag());\nlet r = r.on_hover_cursor(cursor);\nr.widget_info(info);",
            "let out = ui.allocate_exact_size(size, Sense::drag());\nout.1.widget_info(info);",
            "let mut r = ui.interact(rect, id, Sense::click());\nr = r.on_hover_text(\"a\");\nr.widget_info(info);",
            "let r = ui.interact(rect, id, Sense::click());\nui.ctx().accesskit_node_builder(r.id, |node| node.set_label(name));",
            "let r = ui.interact(rect, id, Sense::click());\nlet node = r.id;\nui.ctx().accesskit_node_builder(node, |node| node.set_label(name));",
            "let mut r = ui.interact(rect, id, Sense::click());\nlet node = r.id;\nr = Button::new(\"a\").show(ui);\nui.ctx().accesskit_node_builder(node, |node| node.set_label(name));",
            "let r = ui.allocate_rect(rect, Sense::hover());\nlet r = r.interact(Sense::click());\nr.widget_info(info);",
            "let id = ui.id().with(\"a\");\nui.interact(rect, id, Sense::click());\nui.ctx().accesskit_node_builder(id, |node| {\n    node.set_label(name);\n});",
            "let own = ui.auto_id_with(\"a\");\nui.interact(rect, own, Sense::click());\nui.skip_ahead_auto_ids(1);\nui.ctx().accesskit_node_builder(own, |node| node.set_label(name));",
            "let mut id = ui.make_persistent_id(\"a\");\nlet own = id;\nui.interact(rect, id, Sense::click());\nid = id.with(\"b\");\nui.ctx().accesskit_node_builder(own, |node| node.set_label(name));",
            "let mut id = ui.make_persistent_id(\"a\");\nid = id.with(\"b\");\nui.interact(rect, id, Sense::click());\nui.ctx().accesskit_node_builder(id, |node| node.set_label(name));",
            "let mut id = ui.make_persistent_id(\"a\");\nui.interact(rect, id, Sense::click());\nid = if on { id.with(\"b\") } else { id };\nui.ctx().accesskit_node_builder(id, |node| node.set_label(name));",
            "let mut id = ui.make_persistent_id(\"a\");\nui.interact(rect, id, Sense::click());\nid = other.unwrap_or(id);\nui.ctx().accesskit_node_builder(id, |node| node.set_label(name));",
            "let mut id = ui.make_persistent_id(\"a\");\nui.interact(rect, id, Sense::click());\nid = other.unwrap_or_else(|| id);\nui.ctx().accesskit_node_builder(id, |node| node.set_label(name));",
            "let mut id = ui.make_persistent_id(\"a\");\nui.interact(rect, id, Sense::click());\nid = other.map_or(id, child_of);\nui.ctx().accesskit_node_builder(id, |node| node.set_label(name));",
            "ui.interact(rect, id, Sense::click());\nui.ctx().accesskit_node_builder(id, {\n    if on {\n        prepare();\n    }\n    move |node| if on { node.set_label(name) } else { node.set_label(other) }\n});",
            "let mut r = ui.interact(rect, id, Sense::click());\nr = r.on_hover_text(\"a\");\nui.ctx().accesskit_node_builder(r.id, |node| node.set_label(name));",
            "ui.interact(rect, id, Sense::click());\nui.ctx().accesskit_node_builder(id, |node: &mut Node| {\n    let own = &mut *node;\n    own.set_label(name);\n});",
            "ui.interact(rect, id, Sense::click());\nui.ctx().accesskit_node_builder(id, move |node| (*node).set_label(name));",
            "ui.interact(rect, id, Sense::click());\nui.ctx().accesskit_node_builder(id, |node| {\n    name.iter().for_each(|name| node.set_label(name));\n});",
            "ui.interact(rect, id, Sense::click());\nui.ctx().accesskit_node_builder(id, {\n    let name = name.clone();\n    move |node| node.set_label(name)\n});",
        ] {
            assert_eq!(in_panel(body), Vec::<usize>::new(), "{body}");
        }
    }

    #[test]
    fn an_area_that_takes_no_input_or_that_other_code_can_name_is_not_reported() {
        for body in [
            "let r = ui.interact(rect, id, Sense::hover());\nhover(app, r.hovered());",
            "let r = ui.interact(rect, id, given);\npick(app, r.clicked());",
            "let mut sense = Sense::click();\nsense = Sense::hover();\nui.interact(rect, id, sense);",
            "let sense = Sense::hover();\nstate.sense = Sense::click();\nui.interact(rect, id, sense);",
            "let visuals = ui.style().interact(&r);",
            "let r = ui.interact(rect, id, Sense::click());\nname_it(&r);\npick(app, r.clicked());",
            "let (rect, r) = ui.allocate_exact_size(size, Sense::click());\npaint(ui, rect);\nr",
            "let r = ui.interact(rect, id, Sense::click());\nreturn r;",
            "let r = ui.interact(rect, id, Sense::click());\nlet shown = Shown { rect, r };",
            "ui.interact(rect, id, Sense::click())",
        ] {
            assert_eq!(in_panel(body), Vec::<usize>::new(), "{body}");
        }
    }

    #[test]
    fn only_shipped_code_of_the_app_is_read_and_an_allow_takes_a_reason() {
        let src = "fn row(ui: &mut Ui) {\n    ui.interact(rect, id, Sense::click());\n}\n";
        assert_eq!(hits_in("crates/ui-dialogs/src/duotone.rs", src).len(), 1);
        for path in ["crates/engine/src/doc.rs", "crates/ui-egui/src/panels/stroke/tests.rs", "crates/ui-egui-tests-canvas/src/tests/taskbar.rs"] {
            assert_eq!(hits_in(path, src), [], "{path}");
        }
        assert_eq!(hits_in(PANEL, &format!("#[cfg(test)]\nmod tests {{\n{src}}}\n")), []);
        let ctx = Ctx { module_cfgs: [(PANEL.to_owned(), vec!["test".to_owned()])].into(), ..Ctx::default() };
        assert!(!lint_file(PANEL, src, &ctx).iter().any(|h| h.rule.id() == "unnamed-area"));
        let failed = finish(&hits_in(PANEL, src), 0, 1, "main").unwrap_err();
        assert!(failed.contains("unnamed-area") && failed.contains("widget_info"), "{failed}");
        let bare = src.replace("    ui.", "    // test-lint: allow unnamed-area\n    ui.");
        assert_eq!(hits_in(PANEL, &bare).len(), 1, "an allow comment needs a reason");
        let allowed = src.replace("    ui.", "    // test-lint: allow unnamed-area the row has the name\n    ui.");
        assert_ne!(src, allowed);
        assert_eq!(hits_in(PANEL, &allowed), []);
    }
}
