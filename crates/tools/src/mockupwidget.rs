//! Mockup widgets: with the Selection tool, a selected Mockup shows a handle on each corner of its
//! surface and one in the middle of its artwork. A corner handle moves that corner of the surface,
//! and the middle one moves the artwork over the surface. During a drag the arrow keys move the
//! handle by one screen pixel (Shift: by ten), and Escape or a switch to another tool puts the
//! Mockup back. Where the artwork can't lie on the surface, it stays at the last place where it
//! can. Each drag previews `object.mockup.set` and is one undo step; a click changes nothing. The
//! canvas draws the handles from the same geometry. A Mockup that a blend moves as its key has its
//! handles where the blend draws it.

use craft_geom::{Affine, Point, Vec2};
use serde_json::json;
use vectorcraft_doc::hit::drawn_transform;
use vectorcraft_doc::mockup::{MockupSpec, parts, photo_share};
use vectorcraft_doc::{Document, Node, NodeId, Selection};

use crate::{Action, PointerEvent, ToolContext};

/// A corner handle's half width and the middle handle's radius (screen px), as the canvas draws them.
pub const RADIUS_PX: f32 = 4.0;
/// How near (screen px) the pointer must be to hit a handle.
const HIT_PX: f64 = 6.0;
/// How far (screen px) the pointer moves before a press is a drag.
const SLOP_PX: f64 = 3.0;
/// The undo step a drag records, as the Mockup panel's changes do.
const LABEL: &str = "Edit Mockup";

/// What a handle moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MockupHandle {
    /// A corner of the surface: 0 top left, then around it clockwise.
    Corner(usize),
    /// The artwork.
    Artwork,
}

impl MockupHandle {
    /// Where the handle is on the photo `image`, as stored, with the surface `spec`.
    fn place(self, image: &Node, spec: &MockupSpec) -> Option<Point> {
        // The surface's own corners, which a bend leaves in place.
        let ends = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)];
        match self {
            Self::Corner(i) => spec.photo_point(image, (*ends.get(i)?).into()),
            Self::Artwork => spec.center(image),
        }
    }
}

/// The handles of the selected Mockup.
#[derive(Clone, Debug, PartialEq)]
pub struct MockupWidget {
    /// The Mockup.
    pub id: NodeId,
    /// Each handle and its place on the canvas ([`drawn_transform`]). The first one within reach takes
    /// a press.
    pub handles: Vec<(MockupHandle, Point)>,
}

impl MockupWidget {
    /// The handles of the one selected object when it is a Mockup that can be edited.
    pub fn of(doc: &Document, selection: &Selection) -> Option<Self> {
        if !selection.anchors.is_empty() || selection.symbol_part.is_some() {
            return None;
        }
        let [id] = selection.objects.as_slice() else { return None };
        let (image, envelope, spec) = parts(doc.node(*id)?)?;
        // A drag changes the group and the envelope around the artwork.
        if !doc.is_editable(*id) || !doc.is_editable(envelope.id) {
            return None;
        }
        let drawn = drawn_transform(doc, *id);
        let handles = std::iter::once(MockupHandle::Artwork).chain((0..4).map(MockupHandle::Corner));
        Some(Self { id: *id, handles: handles.filter_map(|handle| Some((handle, drawn * handle.place(image, spec)?))).collect() })
    }

    fn at_point(cx: &ToolContext, p: Point) -> Option<(NodeId, MockupHandle, Point)> {
        let widget = Self::of(cx.doc, cx.selection)?;
        let near = widget.handles.into_iter().find(|(_, at)| at.distance(p) <= cx.tol(HIT_PX))?;
        Some((widget.id, near.0, near.1))
    }
}

/// Is `p` over a handle of the selected Mockup?
pub fn over_widget(cx: &ToolContext, p: Point) -> bool {
    MockupWidget::at_point(cx, p).is_some()
}

/// Dragging a Mockup's handle.
#[derive(Clone, Debug)]
pub struct MockupDrag {
    id: NodeId,
    handle: MockupHandle,
    /// The handle, less the pointer, at the press.
    grip: Vec2,
    start: Point,
    /// What the arrow keys added to the pointer's place.
    keys: Vec2,
    /// The last place where the artwork could lie on the surface, which is the one on show.
    placed: Point,
    /// The handle is where the pointer's last position put it: that place was not refused.
    follows: bool,
    /// The document's revision at the press.
    revision: (u64, u64),
    began: bool,
}

impl MockupDrag {
    /// The document changed after the press and before the drag began, so the handle may no longer
    /// be where it was pressed.
    pub fn stale(&self, cx: &ToolContext) -> bool {
        !self.began && self.revision != cx.revision
    }

    /// The drag has left the click.
    pub fn adjusting(&self) -> bool {
        self.began
    }

    /// Start a drag when the press `ev` is on a handle of the selected Mockup.
    pub fn hit(cx: &ToolContext, ev: &PointerEvent) -> Option<Self> {
        let (id, handle, at) = MockupWidget::at_point(cx, ev.pos)?;
        Some(Self { id, handle, grip: at - ev.pos, start: ev.pos, keys: Vec2::ZERO, placed: at, follows: true, revision: cx.revision, began: false })
    }

    /// An edit that the press entered ([`crate::Tool::press_shown`]) changed the document to that of
    /// `cx`: the drag moves the handle from where it is there. False when the handle is gone.
    pub fn settle(&mut self, cx: &ToolContext) -> bool {
        let widget = MockupWidget::of(cx.doc, cx.selection).filter(|w| w.id == self.id);
        let Some((_, at)) = widget.and_then(|w| w.handles.into_iter().find(|(handle, _)| *handle == self.handle)) else { return false };
        (self.grip, self.placed, self.revision) = (at - self.start, at, cx.revision);
        true
    }

    /// The parameters that put the handle at the canvas point `p`. They name only what the
    /// handle moves: the rest of the Mockup is as the drag began, or as a command during the drag
    /// left it. `None` where the artwork can't lie on the surface.
    fn moved(&self, cx: &ToolContext, p: Point) -> Option<serde_json::Value> {
        let doc = cx.interaction_doc.unwrap_or(cx.doc);
        let (image, _, now) = parts(doc.node(self.id)?)?;
        let drawn = drawn_transform(doc, self.id);
        let stored = drawn.inverse() * p;
        let mut spec = now.clone();
        let mut params = match self.handle {
            MockupHandle::Corner(i) => {
                spec.corners[i] = photo_share(image, stored)?;
                if spec.corners != now.corners {
                    spec = spec.measured(image);
                }
                let mut corners = json!([null, null, null, null]);
                corners[i] = json!([p.x, p.y]);
                json!({ "id": self.id.0, "corners": corners })
            }
            MockupHandle::Artwork => {
                let uv = now.center_at(image, stored)?;
                let (x, y) = (uv.x * 100.0, uv.y * 100.0);
                (spec.placement.x, spec.placement.y) = (x / 100.0, y / 100.0);
                json!({ "id": self.id.0, "placement": {"x": x, "y": y} })
            }
        };
        if drawn != Affine::IDENTITY {
            params["drawn"] = json!(true);
        }
        spec.envelope_on_canvas(image, doc.canvas).is_ok().then_some(params)
    }

    /// Puts the handle at `p`. Nothing where the artwork can't lie on the surface.
    fn preview(&mut self, cx: &ToolContext, p: Point) -> Vec<Action> {
        let Some(params) = self.moved(cx, p) else { return vec![] };
        self.placed = p;
        let mut out = vec![];
        if !self.began {
            self.began = true;
            out.push(Action::Begin(LABEL.into()));
        }
        out.push(Action::Preview("object.mockup.set".into(), params));
        out
    }

    /// The pointer moves to `p`: the handle follows it once it has left the click. Nothing where the
    /// artwork can't lie on the surface.
    pub fn drag(&mut self, cx: &ToolContext, p: Point) -> Vec<Action> {
        if !self.began && p.distance(self.start) < cx.tol(SLOP_PX) {
            return vec![];
        }
        let out = self.preview(cx, p + self.grip + self.keys);
        self.follows = !out.is_empty();
        out
    }

    /// An arrow key during the drag: `dx` pixels right and `dy` down on the screen (each times ten
    /// when `big`) from the handle's place on show. While the pointer is where the artwork can't
    /// lie, the keys move the handle on its own, and it goes back to the pointer when that returns.
    pub fn step(&mut self, cx: &ToolContext, (dx, dy): (f64, f64), big: bool) -> Vec<Action> {
        if self.stale(cx) {
            return vec![];
        }
        let (right, down) = match cx.screen {
            Some(s) => (s.right, s.down),
            None => (Vec2::new(cx.tol(1.0), 0.0), Vec2::new(0.0, cx.tol(1.0))),
        };
        // A command during the drag can leave a Mockup that refuses the last place, which then shows
        // the handle where the command left it.
        let doc = cx.interaction_doc.unwrap_or(cx.doc);
        if self.moved(cx, self.placed).is_none()
            && let Some((image, _, spec)) = doc.node(self.id).and_then(parts)
            && let Some(at) = self.handle.place(image, spec)
        {
            (self.placed, self.follows) = (drawn_transform(doc, self.id) * at, false);
        }
        let by = (right * dx + down * dy) * if big { 10.0 } else { 1.0 };
        let out = self.preview(cx, self.placed + by);
        // A refused step is not kept, so the way back starts at once.
        if self.follows && !out.is_empty() {
            self.keys += by;
        }
        out
    }

    /// The release of the pointer: records the drag as one undo step, and nothing for a click.
    pub fn finish(self) -> Vec<Action> {
        if self.began { vec![Action::Commit] } else { vec![] }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_geom::{Rect, shapes};
    use vectorcraft_doc::live::{EnvelopeOptions, default_fidelity};
    use vectorcraft_doc::mockup::{MockupSpec, Placement};
    use vectorcraft_doc::{Appearance, ImageObject, Node, NodeKind};

    use super::*;
    use crate::select::SelectionTool;
    use crate::testutil::*;
    use crate::{PointerKind, Tool, ToolKey};

    /// A photo over the 400 × 400 page with a square on the surface from (100, 100) to (300, 300),
    /// selected.
    fn mockup_doc() -> (Document, NodeId, Selection) {
        let mut d = Document::new(400.0, 400.0);
        let (layer, group) = (d.layers[0].id, mockup(&mut d, Affine::IDENTITY));
        let id = group.id;
        d.insert(Some(layer), 0, group).unwrap();
        let mut s = Selection::default();
        s.add(id);
        (d, id, s)
    }

    /// A Mockup of a 400 × 400 photo that `xf` places, for `d`, with a square on the middle of it.
    fn mockup(d: &mut Document, xf: Affine) -> Node {
        let (photo, art, envelope, id) = (d.alloc_id(), d.alloc_id(), d.alloc_id(), d.alloc_id());
        let image = ImageObject { key: "photo".into(), width: 400, height: 400, xf, link: None, placement: Default::default(), pixels: None };
        let image = Node::new(photo, NodeKind::Image(Box::new(image)));
        let corners = [(0.25, 0.25), (0.75, 0.25), (0.75, 0.75), (0.25, 0.75)].map(Point::from);
        let spec = MockupSpec { corners, aspect: 1.0, bend: [0.0; 2], relief: None, placement: Placement::FULL };
        let kind = Box::new(spec.envelope(&image).unwrap());
        let square = Node::path(art, shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::default_art());
        let (options, frame) = (EnvelopeOptions::NEW, Box::new(Affine::IDENTITY));
        let artwork = NodeKind::Envelope { content: vec![Arc::new(square)], kind, fidelity: default_fidelity(), editing: false, options, frame };
        let mut group = Node::group(id, vec![Arc::new(image), Arc::new(Node::new(envelope, artwork))]);
        group.extras_mut().mockup = Some(Box::new(spec));
        group
    }

    fn ev(kind: PointerKind, p: Point) -> PointerEvent {
        PointerEvent::new(kind, p.x, p.y)
    }

    /// The parameters of the one preview in `actions`.
    fn previewed(actions: &[Action]) -> &serde_json::Value {
        let mut previews = actions.iter().filter_map(|a| match a {
            Action::Preview(command, params) if command == "object.mockup.set" => Some(params),
            _ => None,
        });
        let params = previews.next().unwrap_or_else(|| panic!("no preview in {actions:?}"));
        assert!(previews.next().is_none());
        params
    }

    fn close(value: &serde_json::Value, expected: f64) -> bool {
        (value.as_f64().unwrap() - expected).abs() < 1e-6
    }

    #[test]
    fn dragging_the_middle_handle_moves_the_artwork_and_a_corner_moves_the_surface() {
        let (d, id, s) = mockup_doc();
        let p = paint();
        let c = cx(&d, &s, &p);
        let mut t = SelectionTool::default();
        // Pressed a little off the handle: the artwork does not jump to the pointer.
        let at = Point::new(202.0, 199.0);
        assert!(t.pointer(&c, &ev(PointerKind::Down, at)).is_empty());
        let a = t.pointer(&c, &ev(PointerKind::Drag, at + Vec2::new(20.0, -40.0)));
        assert_eq!(a[0], Action::Begin(LABEL.into()));
        let params = previewed(&a);
        assert_eq!(params["id"], id.0);
        assert!(close(&params["placement"]["x"], 60.0) && close(&params["placement"]["y"], 30.0), "{params}");
        // The arrow keys add to the drag.
        let a = t.key(&c, ToolKey::Right, Default::default());
        assert!(close(&previewed(&a)["placement"]["x"], 60.5), "{a:?}");
        assert_eq!(t.pointer(&c, &ev(PointerKind::Up, at + Vec2::new(20.0, -40.0))), vec![Action::Commit]);

        let corner = Point::new(300.0, 100.0);
        assert!(t.pointer(&c, &ev(PointerKind::Down, corner)).is_empty());
        let a = t.pointer(&c, &ev(PointerKind::Drag, corner + Vec2::new(30.0, 10.0)));
        let corners = &previewed(&a)["corners"];
        assert!(close(&corners[1][0], 330.0) && close(&corners[1][1], 110.0), "{corners}");
        // The other corners are not named, so they stay as they are.
        assert_eq!([&corners[0], &corners[2], &corners[3]], [&serde_json::Value::Null; 3]);
        assert_eq!(corners.as_array().map(Vec::len), Some(4));
        // Past the opposite corner the surface would turn over, so the last place stays.
        assert!(t.pointer(&c, &ev(PointerKind::Drag, Point::new(90.0, 320.0))).is_empty());
        assert_eq!(t.deactivate(&c), vec![Action::Cancel]);
    }

    /// The document changes between the press and the first move: the drag, or the arrow key, does
    /// not put the surface of the press back. A drag that began goes on over its own previews.
    #[test]
    fn a_press_is_dropped_when_the_document_changes_before_the_drag() {
        let (d, _, s) = mockup_doc();
        let p = paint();
        let pressed = cx(&d, &s, &p);
        let changed = ToolContext { revision: (0, 1), ..cx(&d, &s, &p) };
        let (corner, to) = (Point::new(300.0, 100.0), Point::new(330.0, 110.0));
        let mut t = SelectionTool::default();
        assert!(t.pointer(&pressed, &ev(PointerKind::Down, corner)).is_empty());
        assert_eq!(t.pointer(&changed, &ev(PointerKind::Drag, to)), vec![]);
        assert_eq!(t.pointer(&changed, &ev(PointerKind::Up, to)), vec![]);

        assert!(t.pointer(&pressed, &ev(PointerKind::Down, corner)).is_empty());
        assert_eq!(t.key(&changed, ToolKey::Right, Default::default()), vec![]);
        assert_eq!(t.pointer(&changed, &ev(PointerKind::Up, corner)), vec![]);

        assert!(t.pointer(&pressed, &ev(PointerKind::Down, corner)).is_empty());
        previewed(&t.pointer(&pressed, &ev(PointerKind::Drag, to)));
        let on = to + Vec2::new(5.0, 0.0);
        previewed(&t.pointer(&changed, &ev(PointerKind::Drag, on)));
        assert_eq!(t.pointer(&changed, &ev(PointerKind::Up, on)), vec![Action::Commit]);
    }

    /// A press on a handle that also commits a panel's edit, which moved the photo here: the drag goes
    /// on from where the handle is after the edit. An edit after the press still drops it.
    #[test]
    fn a_press_that_commits_an_edit_drags_the_handle_where_it_is_now() {
        let (d, id, s) = mockup_doc();
        let p = paint();
        let mut edited = d.clone();
        let photo = parts(edited.node(id).unwrap()).unwrap().0.id;
        let NodeKind::Image(im) = &mut edited.node_mut(photo).unwrap().kind else { panic!("an image") };
        im.xf = Affine::translate((10.0, 0.0));
        let shown = cx(&d, &s, &p);
        let now = ToolContext { revision: (0, 1), ..cx(&edited, &s, &p) };
        let (corner, to) = (Point::new(300.0, 100.0), Point::new(330.0, 110.0));
        let mut t = SelectionTool::default();
        assert_eq!(t.press_shown(&shown, &now, &ev(PointerKind::Down, corner)), vec![]);
        let a = t.pointer(&now, &ev(PointerKind::Drag, to));
        let corners = &previewed(&a)["corners"];
        assert!(close(&corners[1][0], 340.0) && close(&corners[1][1], 110.0), "{corners}");
        assert_eq!([&corners[0], &corners[2], &corners[3]], [&serde_json::Value::Null; 3]);
        assert_eq!(t.pointer(&now, &ev(PointerKind::Up, to)), vec![Action::Commit]);

        assert_eq!(t.press_shown(&shown, &now, &ev(PointerKind::Down, corner)), vec![]);
        let later = ToolContext { revision: (0, 2), ..cx(&edited, &s, &p) };
        assert_eq!(t.pointer(&later, &ev(PointerKind::Drag, to)), vec![]);
    }

    /// A press that enters a typed value picks the handle on the document it was aimed at, and drags
    /// it from where the value put it.
    #[test]
    fn a_press_that_enters_an_edit_drags_the_handle_as_the_edit_left_it() {
        let (d, id, s) = mockup_doc();
        let mut edited = d.clone();
        edited.node_mut(id).unwrap().extras_mut().mockup.as_mut().unwrap().corners[1] = Point::new(0.8, 0.25);
        let p = paint();
        let (corner, by) = (Point::new(300.0, 100.0), Vec2::new(10.0, 20.0));
        let shown = cx(&d, &s, &p);
        let now = ToolContext { revision: (0, 1), ..cx(&edited, &s, &p) };
        let mut t = SelectionTool::default();
        assert!(t.press_shown(&shown, &now, &ev(PointerKind::Down, corner)).is_empty());
        let a = t.pointer(&now, &ev(PointerKind::Drag, corner + by));
        let corners = &previewed(&a)["corners"];
        assert!(close(&corners[1][0], 330.0) && close(&corners[1][1], 120.0), "{corners}");
        assert_eq!(t.pointer(&now, &ev(PointerKind::Up, corner + by)), vec![Action::Commit]);

        // The edit took the Mockup's surface away, so there is no handle to drag.
        edited.node_mut(id).unwrap().extras_mut().mockup = None;
        let now = ToolContext { revision: (0, 2), ..cx(&edited, &s, &p) };
        assert!(t.press_shown(&shown, &now, &ev(PointerKind::Down, corner)).is_empty());
        assert_eq!(t.pointer(&now, &ev(PointerKind::Drag, corner + by)), vec![]);
        assert_eq!(t.pointer(&now, &ev(PointerKind::Up, corner + by)), vec![]);
    }

    /// The top right corner that the one preview in `actions` sets.
    fn top_right(actions: &[Action]) -> Point {
        let corner = &previewed(actions)["corners"][1];
        Point::new(corner[0].as_f64().unwrap(), corner[1].as_f64().unwrap())
    }

    /// A blend that turns the Mockup draws its handles there too. A drag and the arrow keys move them on
    /// the canvas, and the command is told that the places are where the canvas shows them.
    #[test]
    fn the_handles_of_a_turned_blend_key_are_where_it_is_drawn() {
        let mut d = Document::new(400.0, 400.0);
        // A 200 × 200 photo about (100, 100), its surface from (50, 50) to (150, 150).
        let group = mockup(&mut d, Affine::scale(0.5));
        let id = group.id;
        let m = add_turned_blend_key(&mut d, group);
        let mut s = Selection::default();
        s.add(id);
        let stored = [(100.0, 100.0), (50.0, 50.0), (150.0, 50.0), (150.0, 150.0), (50.0, 150.0)].map(Point::from);
        let handles = MockupWidget::of(&d, &s).unwrap().handles;
        assert_eq!(handles.len(), stored.len());
        for ((handle, at), stored) in handles.iter().zip(stored) {
            assert!(at.distance(m * stored) < 1e-6, "{handle:?} at {at:?}");
        }

        let p = paint();
        let c = cx(&d, &s, &p);
        let mut t = SelectionTool::default();
        // The top right corner is drawn at the bottom right.
        let (corner, by) = (m * stored[2], Vec2::new(-10.0, 5.0));
        assert!(corner.distance(Point::new(150.0, 150.0)) < 1e-6, "{corner:?}");
        assert_eq!(t.pointer(&c, &ev(PointerKind::Down, corner)), vec![]);
        let a = t.pointer(&c, &ev(PointerKind::Drag, corner + by));
        assert_eq!(previewed(&a)["drawn"], true);
        assert!(top_right(&a).distance(corner + by) < 1e-6, "{a:?}");
        let at = top_right(&t.key(&c, ToolKey::Right, Default::default()));
        assert!(at.distance(corner + by + Vec2::new(1.0, 0.0)) < 1e-6, "{at:?}");
        assert_eq!(t.pointer(&c, &ev(PointerKind::Up, corner + by)), vec![Action::Commit]);

        // A command during the drag can leave a surface that refuses the last place: the keys then go on
        // from where the blend draws the corner that the command left.
        let mut higher = d.clone();
        let corners = [(0.25, 0.05), (0.75, 0.05), (0.75, 0.2), (0.25, 0.2)].map(Point::from);
        higher.node_mut(id).unwrap().extras_mut().mockup.as_mut().unwrap().corners = corners;
        let mut t = SelectionTool::default();
        assert_eq!(t.pointer(&c, &ev(PointerKind::Down, corner)), vec![]);
        top_right(&t.pointer(&c, &ev(PointerKind::Drag, corner + by)));
        let after = ToolContext { revision: (0, 1), interaction_doc: Some(&higher), ..cx(&higher, &s, &p) };
        let at = top_right(&t.key(&after, ToolKey::Right, Default::default()));
        assert!(at.distance(m * Point::new(150.0, 10.0) + Vec2::new(1.0, 0.0)) < 1e-6, "{at:?}");

        // The middle handle moves the artwork by the same turn: down on the canvas is right on the photo.
        let middle = m * stored[0];
        let mut t = SelectionTool::default();
        assert_eq!(t.pointer(&c, &ev(PointerKind::Down, middle)), vec![]);
        let a = t.pointer(&c, &ev(PointerKind::Drag, middle + Vec2::new(0.0, 10.0)));
        let place = &previewed(&a)["placement"];
        assert!(close(&place["x"], 60.0) && close(&place["y"], 50.0), "{place}");
        assert_eq!(previewed(&a)["drawn"], true);
    }

    /// After the pointer went where the artwork can't lie, the arrow keys move the corner from its
    /// place on show, and the corner goes back to the pointer when that returns.
    #[test]
    fn the_arrow_keys_start_from_the_last_place_after_a_refused_move() {
        let (d, _, s) = mockup_doc();
        let p = paint();
        let c = cx(&d, &s, &p);
        let mut t = SelectionTool::default();
        assert_eq!(t.pointer(&c, &ev(PointerKind::Down, Point::new(300.0, 100.0))), vec![]);
        let last = Point::new(330.0, 110.0);
        assert!(top_right(&t.pointer(&c, &ev(PointerKind::Drag, last))).distance(last) < 1e-6);
        assert_eq!(t.pointer(&c, &ev(PointerKind::Drag, Point::new(90.0, 320.0))), vec![]);
        for right in [1.0, 2.0] {
            let at = top_right(&t.key(&c, ToolKey::Right, Default::default()));
            assert!(at.distance(last + Vec2::new(right, 0.0)) < 1e-6, "{at:?} after {right}");
        }
        let back = Point::new(320.0, 105.0);
        assert!(top_right(&t.pointer(&c, &ev(PointerKind::Drag, back))).distance(back) < 1e-6);
        // Here the keys add to the pointer's place again.
        assert!(top_right(&t.key(&c, ToolKey::Down, Default::default())).distance(back + Vec2::new(0.0, 1.0)) < 1e-6);
        let on = Point::new(325.0, 105.0);
        assert!(top_right(&t.pointer(&c, &ev(PointerKind::Drag, on))).distance(on + Vec2::new(0.0, 1.0)) < 1e-6);
        assert_eq!(t.pointer(&c, &ev(PointerKind::Up, on)), vec![Action::Commit]);
    }

    /// A command during the drag can leave a surface that refuses the corner's last place. The arrow
    /// keys then move the corner from where the command left it.
    #[test]
    fn the_arrow_keys_start_from_the_corner_a_command_left() {
        let (d, id, s) = mockup_doc();
        let mut higher = d.clone();
        let corners = [(0.25, 0.05), (0.75, 0.05), (0.75, 0.2), (0.25, 0.2)].map(Point::from);
        higher.node_mut(id).unwrap().extras_mut().mockup.as_mut().unwrap().corners = corners;
        let p = paint();
        let c = cx(&d, &s, &p);
        let mut t = SelectionTool::default();
        assert_eq!(t.pointer(&c, &ev(PointerKind::Down, Point::new(300.0, 100.0))), vec![]);
        let last = Point::new(330.0, 110.0);
        assert!(top_right(&t.pointer(&c, &ev(PointerKind::Drag, last))).distance(last) < 1e-6);
        let after = ToolContext { revision: (0, 1), interaction_doc: Some(&higher), ..cx(&higher, &s, &p) };
        for right in [1.0, 2.0] {
            let at = top_right(&t.key(&after, ToolKey::Right, Default::default()));
            assert!(at.distance(Point::new(300.0 + right, 20.0)) < 1e-6, "{at:?} after {right}");
        }
    }

    /// A press on the document as it was before an edit that the press entered drags the corner from
    /// where that edit put it. A change after the press still drops it.
    #[test]
    fn a_press_on_the_document_before_an_edit_drags_the_corner_there_is_now() {
        let (d, id, s) = mockup_doc();
        let mut edited = d.clone();
        edited.node_mut(id).unwrap().extras_mut().mockup.as_mut().unwrap().corners[1] = Point::new(0.8, 0.3);
        let p = paint();
        let shown = cx(&d, &s, &p);
        let now = ToolContext { revision: (0, 1), ..cx(&edited, &s, &p) };
        let press = ev(PointerKind::Down, Point::new(301.0, 100.0));
        let to = press.pos + Vec2::new(10.0, -5.0);
        let mut t = SelectionTool::default();
        assert_eq!(t.press_shown(&shown, &now, &press), vec![]);
        let at = top_right(&t.pointer(&now, &ev(PointerKind::Drag, to)));
        assert!(at.distance(Point::new(330.0, 115.0)) < 1e-6, "{at:?}");
        assert_eq!(t.pointer(&now, &ev(PointerKind::Up, to)), vec![Action::Commit]);

        let later = ToolContext { revision: (0, 2), ..cx(&edited, &s, &p) };
        assert_eq!(t.press_shown(&shown, &now, &press), vec![]);
        assert_eq!(t.pointer(&later, &ev(PointerKind::Drag, to)), vec![]);
        assert_eq!(t.pointer(&later, &ev(PointerKind::Up, to)), vec![]);
    }

    /// A press that first puts a typed value into the document drags the handle from where it lies
    /// after that, over the other corners as they are then.
    #[test]
    fn a_press_that_changes_the_document_drags_the_handle_as_it_is_now() {
        let (d, id, s) = mockup_doc();
        let p = paint();
        let mut after = d.clone();
        after.node_mut(id).unwrap().extras_mut().mockup.as_mut().unwrap().corners[1] = Point::new(0.7, 0.3);
        let shown = cx(&d, &s, &p);
        let now = ToolContext { revision: (0, 1), ..cx(&after, &s, &p) };
        let corner = Point::new(300.0, 100.0);
        let mut t = SelectionTool::default();
        assert_eq!(t.press_shown(&shown, &now, &ev(PointerKind::Down, corner)), vec![]);
        let a = t.pointer(&now, &ev(PointerKind::Drag, corner + Vec2::new(30.0, 10.0)));
        let corners = &previewed(&a)["corners"];
        assert!(close(&corners[1][0], 310.0) && close(&corners[1][1], 130.0), "{corners}");
        assert!(corners[2].is_null(), "the other corners stay as the document has them: {corners}");
        assert_eq!(t.pointer(&now, &ev(PointerKind::Up, corner + Vec2::new(30.0, 10.0))), vec![Action::Commit]);

        // A Mockup that the change locked has no handle left to drag.
        after.node_mut(id).unwrap().locked = true;
        let now = ToolContext { revision: (0, 2), ..cx(&after, &s, &p) };
        assert_eq!(t.press_shown(&shown, &now, &ev(PointerKind::Down, corner)), vec![]);
        assert_eq!(t.pointer(&now, &ev(PointerKind::Drag, corner + Vec2::new(30.0, 10.0))), vec![]);
    }

    #[test]
    fn a_click_on_a_handle_changes_nothing_and_only_an_editable_mockup_has_handles() {
        let (mut d, id, s) = mockup_doc();
        let p = paint();
        let at = Point::new(100.0, 100.0);
        {
            let c = cx(&d, &s, &p);
            let mut t = SelectionTool::default();
            assert!(over_widget(&c, at));
            assert!(t.pointer(&c, &ev(PointerKind::Down, at)).is_empty());
            assert!(t.pointer(&c, &ev(PointerKind::Up, at)).is_empty());
        }
        d.node_mut(id).unwrap().locked = true;
        assert_eq!(MockupWidget::of(&d, &s), None, "locked");
        d.node_mut(id).unwrap().locked = false;
        assert!(MockupWidget::of(&d, &s).is_some());
        let envelope = parts(d.node(id).unwrap()).unwrap().1.id;
        d.node_mut(envelope).unwrap().locked = true;
        assert_eq!(MockupWidget::of(&d, &s), None, "locked artwork");
        d.node_mut(envelope).unwrap().locked = false;
        d.node_mut(envelope).unwrap().visible = false;
        assert_eq!(MockupWidget::of(&d, &s), None, "hidden artwork");
        d.node_mut(envelope).unwrap().visible = true;
        assert!(MockupWidget::of(&d, &s).is_some());
        d.node_mut(id).unwrap().extras_mut().mockup = None;
        assert_eq!(MockupWidget::of(&d, &s), None, "a plain group");
    }
}
