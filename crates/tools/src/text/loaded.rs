use vectorcraft_doc::hit::hit_test;
use vectorcraft_doc::{Node, NodeId, NodeKind};

use super::{Action, Cursor, Overlay, Point, PointerEvent, PointerKind, Port, PortState, Rect, ToolContext, Value, json, port_at, port_states};
use crate::select::is_threadable;

/// The text of area type or type on a path `from` that a click on one of its ports loaded into the
/// pointer of the Selection tool or a Type tool.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LoadedText {
    from: NodeId,
    /// Loaded from the in port: the frame the text goes into comes before `from` in its thread, not
    /// after it.
    before: bool,
    /// Where the press that places the text went down and where the pointer is now.
    press: Option<(Point, Point)>,
    /// What a click with this press threads into, found when the press was made on art shown before
    /// an edit it entered ([`crate::Tool::press_shown`]).
    shown_to: Option<Option<NodeId>>,
}

impl LoadedText {
    /// The text a press at `p` on a port of selected type ([`port_at`]) loads.
    pub(crate) fn at_port(cx: &ToolContext, p: Point) -> Option<Self> {
        port_at(cx, p).map(|(from, port)| Self { from, before: port == Port::In, press: None, shown_to: None })
    }

    /// The type it came from.
    pub(crate) fn source(self) -> NodeId {
        self.from
    }

    /// Whether it came from the in port.
    pub(crate) fn before(self) -> bool {
        self.before
    }

    /// Whether a press is placing it.
    pub(crate) fn pressed(self) -> bool {
        self.press.is_some()
    }

    /// Whether the source type is editable and can thread.
    pub(crate) fn has_source(self, cx: &ToolContext) -> bool {
        cx.doc.is_editable(self.from) && cx.doc.node(self.from).is_some_and(is_threadable)
    }

    /// The text as it was before the press that places it.
    pub(crate) fn unpressed(self) -> Self {
        Self { press: None, shown_to: None, ..self }
    }

    /// The text with the press that places it made on the art in `shown`: a click threads it into
    /// the object there, whatever lies under the pointer now.
    pub(crate) fn pressed_on(self, shown: &ToolContext) -> Self {
        Self { shown_to: self.press.map(|(start, _)| thread_target(shown, self.from, start)), ..self }
    }

    /// The object a click at `p` threads the text into ([`thread_target`]).
    fn target(self, cx: &ToolContext, p: Point) -> Option<NodeId> {
        self.shown_to.unwrap_or_else(|| thread_target(cx, self.from, p))
    }

    /// `ev` with this text loaded: a press starts placing it, and its release threads it
    /// (`text.thread.add`), into a frame put before or after the type it came from → the text still
    /// loaded after the event, and the actions. When that type can no longer thread, a press gives
    /// None for the actions, as it is an ordinary one with no text loaded, and a release threads
    /// nothing.
    pub(crate) fn pointer(mut self, cx: &ToolContext, ev: &PointerEvent) -> (Option<Self>, Option<Vec<Action>>) {
        let p = ev.pos;
        match (ev.kind, self.press) {
            // The second press of a double-click on the port that loaded the text: the text is
            // put down, and the double-click breaks the thread there.
            (PointerKind::Down, _) if port_at(cx, p) == Some((self.from, if self.before { Port::In } else { Port::Out })) => {
                return (None, Some(vec![]));
            }
            (PointerKind::Down, _) if !self.has_source(cx) => return (None, None),
            (PointerKind::Down, _) => (self.press, self.shown_to) = (Some((p, p)), None),
            (PointerKind::Drag, Some((start, _))) => self.press = Some((start, p)),
            // A command run while the button was down deleted, locked or hid the type.
            (PointerKind::Up, Some(_)) if !self.has_source(cx) => return (None, Some(vec![])),
            (PointerKind::Up, Some((start, _))) => {
                let mut params = self.thread_params(cx, start, p);
                if self.before {
                    params["before"] = json!(true);
                }
                return (None, Some(vec![Action::Exec("text.thread.add".into(), params)]));
            }
            _ => {}
        }
        (Some(self), Some(vec![]))
    }

    /// The link cursor where a click at `p` threads the text into the object there (for a press
    /// held down, the object pressed on until the drag draws a new frame), else the loaded text.
    pub(crate) fn cursor(self, cx: &ToolContext, p: Point) -> Cursor {
        let at = match self.press {
            Some((start, cur)) => new_frame_rect(cx, start, cur).is_none().then_some(start),
            None => Some(p),
        };
        if at.and_then(|q| self.target(cx, q)).is_some() { Cursor::LoadedTextLink } else { Cursor::LoadedText }
    }

    /// The outline of the frame a press is drawing.
    pub(crate) fn outline(self) -> Option<Overlay> {
        self.press.map(|(start, cur)| Overlay::Marquee(Rect::from_points(start, cur)))
    }

    /// Where the text goes for a press at `start` released at `end`: a dragged rectangle, else the
    /// object pressed on that can take it ([`Self::target`]), else a new frame with its top-left at
    /// `start`.
    fn thread_params(self, cx: &ToolContext, start: Point, end: Point) -> Value {
        if let Some(r) = new_frame_rect(cx, start, end) {
            return json!({ "from": self.from.0, "rect": [r.x0, r.y0, r.width(), r.height()] });
        }
        match self.target(cx, start) {
            Some(to) => json!({ "from": self.from.0, "to": to.0 }),
            None => json!({ "from": self.from.0, "at": [start.x, start.y] }),
        }
    }
}

/// A double-click at `p` on a port of selected type: it breaks the thread there
/// (`text.thread.break`) when the frame is threaded on that side, and does nothing on any other
/// port. None where there is no port.
pub(crate) fn double_click_port(cx: &ToolContext, p: Point) -> Option<Vec<Action>> {
    let (id, port) = port_at(cx, p)?;
    let (input, output) = port_states(cx.doc, id, false);
    let (state, name) = if port == Port::In { (input, "in") } else { (output, "out") };
    Some(if state == PortState::Threaded { vec![Action::Exec("text.thread.break".into(), json!({ "id": id.0, "port": name }))] } else { vec![] })
}

/// The rectangle a press at `start` dragged to `end` draws for a new frame, None when the drag
/// is too small to be one (a click).
fn new_frame_rect(cx: &ToolContext, start: Point, end: Point) -> Option<Rect> {
    let r = Rect::from_points(start, end);
    (r.width() > cx.tol(6.0) && r.height() > cx.tol(6.0)).then_some(r)
}

/// The object a click at `p` threads the text of `from` into: the closed path, area type or type
/// on a path drawn there, other than `from`, not inside a compound path and in no thread yet, as
/// `text.thread.add` takes for `to`. None elsewhere, where the click makes a new frame, and when
/// `from` can no longer thread.
fn thread_target(cx: &ToolContext, from: NodeId, p: Point) -> Option<NodeId> {
    let d = cx.doc;
    let frame = |n: &Node| is_threadable(n) || matches!(&n.kind, NodeKind::Path { path, .. } if path.subpaths.first().is_some_and(|s| s.closed));
    // The art the text flows into: what is drawn, not a clipping path's outline.
    let id = hit_test(d, p, cx.hit_options()).map(|h| h.top_object(cx.isolation))?;
    let ok = id != from
        && d.node(from).is_some_and(is_threadable)
        && d.node(id).is_some_and(frame)
        && !d.parent_of(id).and_then(|i| d.node(i)).is_some_and(|n| matches!(n.kind, NodeKind::Compound { .. }))
        && !d.text_threads.iter().any(|t| t.contains(&id));
    ok.then_some(id)
}
