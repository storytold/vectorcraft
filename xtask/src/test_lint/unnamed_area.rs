//! The `unnamed-area` rule: a part of a panel or a dialog that takes clicks, drags or the keyboard focus, and that a
//! screen reader cannot name.
//!
//! `ui.interact(rect, id, Sense::click())` and the `allocate_…` methods of [`AREAS`] give a bare response. Assistive
//! technology finds no role and no name for it until the code calls `widget_info`, `labelled_by` or `accessible_name`
//! on the response, or sets a label on its node with `accesskit_node_builder`. A component of `craft::ui` does this itself.
//!
//! In code of the desktop app that ships, the rule reports such a call when its sense takes input and the function
//! does none of these. It follows the response through locals, tuples and the methods that give it back, such as
//! `on_hover_text`. These are not reported:
//!
//! - an area that only senses hovering, or whose sense the function gets from its caller;
//! - a response that the function returns, stores or passes on, because other code can name it.
//!
//! The rule does not follow a response that is the result of a block, an `if` or a `match`. It does not read which role
//! or name the code gives.

use super::flow::{Callable, Source, Span, arguments, binding, binds, callables, holder, locals, plain_let, receiver, source, unborrowed};
use super::loops::shipped;
use super::unknown_command::{in_app, statement};
use super::{
    File, Hit, Rule, annotation_start, calls_at, contains, enclosing_open, is_assignment, is_ident, let_pattern_end, matching, skip_ws, split_args,
    statement_end, words,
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
const KEEPS: [&[u8]; 4] = [b"clone", b"highlight", b"interact", b"with_new_rect"];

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
        let ids = if sense == 2 { vec![code.id(args[1])] } else { vec![] };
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
            if self.replaces(name, at, value, pos) {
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
            let own = is_assignment(m, equals) && !binds(m, at) && binding(m, self.all, name, at).is_some_and(|(at, _)| at == start);
            own.then(|| (at, (equals + 1, statement_end(m, equals))))
        };
        words(m, name.as_bytes(), from, to).into_iter().filter_map(write).collect()
    }

    /// Whether the assignment at `at` runs before all code at `pos` in its block, and its `value` leaves nothing of the
    /// value before it.
    fn replaces(&self, name: &str, at: usize, (from, to): Span, pos: usize) -> bool {
        let m = self.m;
        let around = enclosing_open(m, at).and_then(|open| matching(m, open)).is_some_and(|close| pos < close);
        let whole = m[..at].trim_ascii_end().last().is_some_and(|c| b";{}".contains(c)) && m.get(skip_ws(m, at + name.len())) == Some(&b'=');
        around && whole && to <= pos && words(m, name.as_bytes(), from, to).is_empty()
    }

    /// The last assignment in the range that replaces the value of the local before the read at its end.
    fn replacement(&self, name: &str, start: usize, (from, to): Span) -> Option<usize> {
        self.writes(name, start, (from, to)).into_iter().rev().find_map(|(at, value)| self.replaces(name, at, value, to).then_some(at))
    }

    /// The id that an expression gives, itself or in the local that it names. A local with the result of a call stands
    /// for itself, because `ui.next_auto_id()` gives another id each time.
    fn id(&self, span: Span) -> Id {
        let (from, to) = unborrowed(self.m, span);
        let first = std::str::from_utf8(&self.m[from..from + ident_len(&self.m[from..to])]).unwrap_or_default();
        if first.len() == to - from
            && let Some(Source::Let(value)) = source(self.m, self.all, first, from)
            && self.m[value.0..value.1].trim_ascii().iter().all(|&c| is_ident(c) || c == b'.')
        {
            return self.id(value);
        }
        let bound = binding(self.m, self.all, first, from).map(|(start, _)| self.replacement(first, start, (start, from)).unwrap_or(start));
        (self.file.src_norm((from, to)), bound)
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
            let (head, after) = (m[..used].trim_ascii_end(), skip_ws(m, used + name.len()));
            let member = head.ends_with(b".") && !head.ends_with(b"..") || head.ends_with(b"::");
            let label = m[after..].starts_with(b":") && !m[after..].starts_with(b"::");
            let read = !member && !label && !is_assignment(m, after) && !binds(m, used);
            // After `response = other;` the local holds another response.
            read && binding(m, self.all, name, used).is_some_and(|(at, _)| at == start)
                && self.replacement(name, start, (end, used)).is_none()
                && self.is_named(used, used + name.len(), part, area)
        })
    }

    /// Whether the function around `at` sets the label of the node with one of the `ids`.
    fn labels_node(&self, at: usize, ids: &[Id]) -> bool {
        let Some(own) = holder(self.all, at) else { return false };
        let (from, to) = self.all[own].body;
        calls_at(self.m, from, to).into_iter().filter(|(_, name, _)| name == "accesskit_node_builder").any(|(call, ..)| {
            let args = arguments(self.m, call);
            let labels = args.get(1).is_some_and(|&(from, to)| !words(self.m, b"set_label", from, to).is_empty());
            labels && ids.contains(&self.id(args[0]))
        })
    }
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
            (
                "let first = ui.next_auto_id();\nui.interact(rect, first, Sense::click());\nlet second = ui.next_auto_id();\nui.ctx().accesskit_node_builder(second, |node| node.set_label(name));",
                2,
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
        let failed = finish(&hits_in(PANEL, src), 0, 1, "main").unwrap_err();
        assert!(failed.contains("unnamed-area") && failed.contains("widget_info"), "{failed}");
        let allowed = src.replace("    ui.", "    // test-lint: allow unnamed-area the row has the name\n    ui.");
        assert_ne!(src, allowed);
        assert_eq!(hits_in(PANEL, &allowed), []);
    }
}
