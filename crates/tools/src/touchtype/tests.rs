use vectorcraft_doc::{Document, Node, Selection};

use super::*;
use crate::testutil::{cx, paint, turned_view};

#[test]
fn hit_box_prefers_last_containing_and_first_nearest_tie() {
    let rect = |x| [Point::new(x, 0.0), Point::new(x + 10.0, 0.0), Point::new(x + 10.0, 10.0), Point::new(x, 10.0)];
    let overlapping = [(12, rect(0.0)), (7, rect(5.0))];
    assert_eq!(hit_box(overlapping.into_iter(), Point::new(7.0, 5.0)), Some(7));
    // A later, non-containing box cannot override an earlier containing one.
    assert_eq!(hit_box(overlapping.into_iter(), Point::new(2.0, 5.0)), Some(12));
    let separated = [(12, rect(0.0)), (7, rect(20.0))];
    assert_eq!(hit_box(separated.into_iter(), Point::new(15.0, 5.0)), Some(12));
    assert_eq!(hit_box(separated.into_iter(), Point::new(19.0, 5.0)), Some(7));
    assert_eq!(hit_box(std::iter::empty(), Point::ZERO), None);
}

/// 40 pt point type "Type" at (100, 200), selected.
fn doc_with_type() -> (Document, NodeId, Selection) {
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let t = TextObject::point(Point::new(100.0, 200.0), "Type", CharStyle { size: 40.0, ..Default::default() });
    d.insert(Some(l), 0, Node::new(id, NodeKind::Text(Box::new(t)))).unwrap();
    let mut s = Selection::default();
    s.add(id);
    (d, id, s)
}

/// The selected character's box in document space.
fn quad(t: &TouchTypeTool, cx: &ToolContext) -> [Point; 4] {
    let (_, text, b) = t.current(cx).expect("a character is selected");
    b.quad.map(|p| text.xf * p)
}

/// A press at `from`, a drag to `to` and the release: the actions of each.
fn drag(t: &mut TouchTypeTool, cx: &ToolContext, from: Point, to: Point) -> Vec<Vec<Action>> {
    [(PointerKind::Down, from), (PointerKind::Drag, to), (PointerKind::Up, to)]
        .into_iter()
        .map(|(kind, p)| t.pointer(cx, &PointerEvent::new(kind, p.x, p.y)))
        .collect()
}

fn preview(acts: &[Action]) -> &Value {
    acts.iter()
        .find_map(|a| match a {
            Action::Preview(c, p) if c == "text.touchType" => Some(p),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no text.touchType preview: {acts:?}"))
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

/// The type of [`doc_with_type`] in perspective through `projection`.
fn doc_with_projected_type(projection: [f64; 9]) -> (Document, NodeId, Selection, Homography) {
    let (mut d, id, s) = doc_with_type();
    let mut attachment = vectorcraft_doc::PerspectiveAttachment::new("left", 0.0);
    attachment.projection = Some(projection);
    let projection = attachment.homography().unwrap();
    d.node_mut(id).unwrap().extras_mut().perspective = Some(Box::new(attachment));
    (d, id, s, projection)
}

/// Checks the box, the handles, the drags and the arrow keys of the second character of the horizontal, unscaled type
/// `id`, which the canvas draws through `page`, away from where it is stored. `resize` lists the cursors of the vertical,
/// the proportional and the horizontal scale handle.
fn assert_follows_the_drawn_character(d: &Document, id: NodeId, s: &Selection, resize: [Cursor; 3], page: impl Fn(Point) -> Point) {
    let p = paint();
    // Zoomed in, so that the handles of one letter do not overlap.
    let cx = ToolContext { zoom: 4.0, ..cx(d, s, &p) };
    let mut tool = TouchTypeTool { target: Some((id, 1)), ..Default::default() };
    let flat = quad(&tool, &cx);
    let [tl, tr, br, bl] = flat;
    let corners: Vec<Point> = tool
        .overlays(&cx)
        .iter()
        .filter_map(|o| match o {
            Overlay::Line { a, .. } => Some(*a),
            _ => None,
        })
        .collect();
    assert_eq!(corners.len(), 4);
    for (corner, stored) in corners.iter().zip(flat) {
        assert!(corner.distance(page(stored)) < 1e-6, "{corner:?} is not where {stored:?} is drawn");
    }
    // The resize cursors point the way each handle is dragged on the canvas.
    let shown = [tl, tr, br].map(|p| tool.cursor(&cx, page(p), Mods::default()));
    assert_eq!(shown, resize);
    assert_eq!(tool.cursor(&cx, page(tl.midpoint(br)), Mods::default()), Cursor::Move);
    assert_eq!(tool.cursor(&cx, tl.midpoint(br), Mods::default()), Cursor::Arrow, "nothing is drawn at the stored place");

    // The lower-left handle moves the character with the pointer.
    let acts = drag(&mut tool, &cx, page(bl), page(bl + Vec2::new(6.0, -4.0)));
    let moved = preview(&acts[1]);
    assert!(close(moved["dx"].as_f64().unwrap(), 6.0) && close(moved["dy"].as_f64().unwrap(), 4.0), "{moved}");
    // The lower-right handle at half the width again.
    let acts = drag(&mut tool, &cx, page(br), page(br + Vec2::new((br.x - bl.x) / 2.0, 0.0)));
    let scaled = preview(&acts[1]);
    assert!(close(scaled["hScale"].as_f64().unwrap(), 150.0), "{scaled}");
    // The top handle, a quarter turn counter-clockwise about the pen position.
    let pivot = {
        let (_, t, b) = tool.current(&cx).unwrap();
        t.xf * b.pivot
    };
    let top = tl.midpoint(tr);
    let r = top - pivot;
    let acts = drag(&mut tool, &cx, page(top), page(pivot + Vec2::new(r.y, -r.x)));
    let turned = preview(&acts[1]);
    assert!(close(turned["rotation"].as_f64().unwrap(), 90.0), "{turned}");

    // An arrow key moves the character by one point on the canvas.
    let pen = {
        let (_, t, b) = tool.current(&cx).unwrap();
        t.xf * b.pen
    };
    let acts = tool.key(&cx, ToolKey::Right, Mods::default());
    let [Action::Exec(command, nudge)] = acts.as_slice() else { panic!("{acts:?}") };
    assert_eq!(command, "text.touchType");
    let by = |key: &str| nudge.get(key).and_then(Value::as_f64).unwrap_or(0.0);
    let to = page(pen + Vec2::new(by("dx"), -by("dy")));
    assert!(to.distance(page(pen) + Vec2::new(1.0, 0.0)) < 1e-6, "{nudge}");
}

#[test]
fn the_box_and_the_drags_follow_projected_type() {
    let (d, id, s, projection) = doc_with_projected_type([0.5, 0.0, 200.0, 0.0, 0.5, 50.0, 0.0002, 0.0, 1.0]);
    let resize = [Cursor::ResizeV, Cursor::ResizeNeSw, Cursor::ResizeH];
    assert_follows_the_drawn_character(&d, id, &s, resize, |p| projection.apply(p).unwrap());
}

#[test]
fn the_box_and_the_drags_follow_type_in_a_turned_blend_key() {
    let mut d = Document::new(500.0, 500.0);
    let id = d.alloc_id();
    let mut t = TextObject::point(Point::new(50.0, 106.0), "Hello", CharStyle { size: 20.0, ..Default::default() });
    // Centered on (100, 100).
    t.cached_bounds = Some(craft_geom::Rect::new(0.0, -16.0, 100.0, 4.0));
    let m = crate::testutil::add_turned_blend_key(&mut d, Node::new(id, NodeKind::Text(Box::new(t))));
    let mut s = Selection::default();
    s.add(id);
    let resize = [Cursor::ResizeH, Cursor::ResizeNwSe, Cursor::ResizeV];
    assert_follows_the_drawn_character(&d, id, &s, resize, |p| m * p);
}

/// Past the horizon of the type's perspective a drag has no character to move: it previews nothing there and goes on
/// when the pointer is back.
#[test]
fn a_drag_past_the_horizon_previews_nothing() {
    // Drawn left of x = 500.
    let (d, id, s, projection) = doc_with_projected_type([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.002, 0.0, 1.0]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut tool = TouchTypeTool { target: Some((id, 1)), ..Default::default() };
    let from = quad(&tool, &cx)[3];
    let [at, back] = [from, from + Vec2::new(6.0, -4.0)].map(|p| projection.apply(p).unwrap());
    assert_eq!(tool.pointer(&cx, &PointerEvent::new(PointerKind::Down, at.x, at.y)), vec![]);
    assert_eq!(tool.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 600.0, at.y)), vec![]);
    let acts = tool.pointer(&cx, &PointerEvent::new(PointerKind::Drag, back.x, back.y));
    assert_eq!(acts[0], Action::Begin("Touch Type".into()));
    let moved = preview(&acts);
    assert!(close(moved["dx"].as_f64().unwrap(), 6.0) && close(moved["dy"].as_f64().unwrap(), 4.0), "{moved}");
}

/// A click on type in perspective selects the character drawn there.
#[test]
fn a_click_selects_the_character_under_projected_type() {
    let (d, id, s, projection) = doc_with_projected_type([0.5, 0.0, 200.0, 0.0, 0.5, 50.0, 0.0002, 0.0, 1.0]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut tool = TouchTypeTool::default();
    let text = text_of(&cx, id).unwrap();
    let layout = tool.layout(text);
    let glyph = layout.glyphs.iter().find(|g| g.byte == 1).unwrap();
    let flat = text.xf * (glyph.origin + Vec2::new(glyph.advance / 2.0, -10.0));
    let at = projection.apply(flat).unwrap();
    assert_eq!(tool.pointer(&cx, &PointerEvent::new(PointerKind::Down, at.x, at.y)), vec![]);
    assert_eq!(tool.options(), json!({"id": id.0, "start": 1}));
}

#[test]
fn a_click_selects_one_character_and_shows_its_box() {
    let (d, id, s) = doc_with_type();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = TouchTypeTool::default();
    assert!(t.overlays(&cx).is_empty(), "no character yet");
    // Somewhere in the second character, the "y".
    let t_object = text_of(&cx, id).unwrap().clone();
    let lay = vectorcraft_text::layout(FontDb::global(), &t_object);
    let y = lay.glyphs.iter().find(|g| g.byte == 1).unwrap();
    let at = t_object.xf * (y.origin + Vec2::new(y.advance / 2.0, -10.0));
    let acts = drag(&mut t, &cx, at, at);
    assert!(acts.iter().all(Vec::is_empty), "a click changes nothing: {acts:?}");
    assert_eq!(t.options(), json!({"id": id.0, "start": 1}));
    // Its box: four sides and five handles, the rotate handle in the middle of the top edge.
    let ov = t.overlays(&cx);
    assert_eq!(ov.iter().filter(|o| matches!(o, Overlay::Line { .. })).count(), 4);
    assert_eq!(ov.iter().filter(|o| matches!(o, Overlay::Anchor { .. })).count(), 4);
    assert_eq!(ov.iter().filter(|o| matches!(o, Overlay::CurvePoint { .. })).count(), 1);
    let q = quad(&t, &cx);
    assert!(q[0].x <= at.x && at.x <= q[1].x && q[0].y < at.y && at.y < q[3].y, "{q:?} holds {at:?}");
    assert_eq!(t.cursor(&cx, q[0].midpoint(q[1]), Mods::default()), Cursor::rotate_about(t_object.xf * y.origin, q[0].midpoint(q[1])));
    assert_eq!(t.cursor(&cx, q[2], Mods::default()), Cursor::ResizeH);
    assert_eq!(t.cursor(&cx, q[0], Mods::default()), Cursor::ResizeV);
    assert_eq!(t.cursor(&cx, q[1], Mods::default()), Cursor::ResizeNeSw);
    assert_eq!(t.cursor(&cx, q[0].midpoint(q[2]), Mods::default()), Cursor::Move);
    // Escape lets go of it.
    assert!(t.claims_key(&cx, ToolKey::Escape));
    t.key(&cx, ToolKey::Escape, Mods::default());
    assert!(t.overlays(&cx).is_empty() && t.options() == json!({}));
    // A click on type that isn't selected selects it too.
    let none = Selection::default();
    let cx = crate::testutil::cx(&d, &none, &p);
    let acts = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, at.x, at.y));
    assert_eq!(acts, vec![Action::Exec("select.set".into(), json!({"ids": [id.0]}))]);
}

/// In a list item, the first character's box holds that character and not the bullet before
/// it, and a drag of the box moves that character.
#[test]
fn the_first_character_of_a_list_item_has_its_own_box_and_drags() {
    let (mut d, id, s) = doc_with_type();
    if let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) {
        t.para.list = Some(vectorcraft_doc::text::ParaList::bulleted(vectorcraft_doc::text::Bullet::Dot));
        t.para.left_indent = 18.0;
        t.para.first_line_indent = -18.0;
    }
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = TouchTypeTool::default();
    let t_object = text_of(&cx, id).unwrap().clone();
    let lay = vectorcraft_text::layout(FontDb::global(), &t_object);
    let first = lay.glyphs.iter().find(|g| g.byte == 0 && g.len > 0).unwrap();
    let at = t_object.xf * (first.origin + Vec2::new(first.advance / 2.0, -10.0));
    drag(&mut t, &cx, at, at);
    assert_eq!(t.options(), json!({"id": id.0, "start": 0}));
    let (q, pen) = (quad(&t, &cx), t_object.xf * first.origin);
    assert!(q[0].x > pen.x - 5.0, "the box starts at the T, 18 pt past the bullet: {q:?}, the T at {pen:?}");
    let acts = drag(&mut t, &cx, at, at + Vec2::new(0.0, -4.0));
    assert_eq!(preview(&acts[1])["start"].as_u64(), Some(0));
    // A drag on the character once the type is deselected selects the type and moves it.
    let none = Selection::default();
    let cx = crate::testutil::cx(&d, &none, &p);
    let acts = drag(&mut t, &cx, at, at + Vec2::new(0.0, -4.0));
    assert_eq!(acts[0], vec![Action::Exec("select.set".into(), json!({"ids": [id.0]}))]);
    assert_eq!(preview(&acts[1])["start"].as_u64(), Some(0));
}

#[test]
fn dragging_the_box_moves_the_character_along_its_line_and_up() {
    let (d, id, s) = doc_with_type();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = TouchTypeTool::default();
    let lay = vectorcraft_text::layout(FontDb::global(), text_of(&cx, id).unwrap());
    let y = lay.glyphs.iter().find(|g| g.byte == 1).unwrap();
    let at = Point::new(100.0, 200.0) + (y.origin.to_vec2() + Vec2::new(y.advance / 2.0, -10.0));
    // 10 pt right and 4 pt up: one preview, one undo step.
    let acts = drag(&mut t, &cx, at, at + Vec2::new(10.0, -4.0));
    assert_eq!(acts[1][0], Action::Begin("Touch Type".into()));
    let p1 = preview(&acts[1]);
    assert_eq!((p1["id"].as_u64(), p1["start"].as_u64()), (Some(id.0), Some(1)));
    assert!(close(p1["dx"].as_f64().unwrap(), 10.0) && close(p1["dy"].as_f64().unwrap(), 4.0), "{p1}");
    assert_eq!(acts[2], vec![Action::Commit]);
    // The lower-left handle moves it too.
    let bl = quad(&t, &cx)[3];
    let acts = drag(&mut t, &cx, bl, bl + Vec2::new(-3.0, 2.0));
    let p2 = preview(&acts[1]);
    assert!(close(p2["dx"].as_f64().unwrap(), -3.0) && close(p2["dy"].as_f64().unwrap(), -2.0), "{p2}");
    // The first character has no character before it on its line: it moves only up and down.
    let first = Point::new(100.0, 200.0) + Vec2::new(lay.glyphs[0].advance / 2.0, -10.0);
    let acts = drag(&mut t, &cx, first, first + Vec2::new(10.0, -4.0));
    let p3 = preview(&acts[1]);
    assert_eq!(p3["start"], json!(0));
    assert!(close(p3.get("dx").and_then(|v| v.as_f64()).unwrap_or(0.0), 0.0) && close(p3["dy"].as_f64().unwrap(), 4.0), "{p3}");
}

/// 40 pt point type "Type" at (100, 200) whose "y" is rotated by `rotation` degrees, selected.
fn doc_with_rotated_y(rotation: f64) -> (Document, NodeId, Selection) {
    let (mut d, id, s) = doc_with_type();
    if let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) {
        edit::style_range(&mut t.runs, 1, 2, |st| st.rotation = rotation);
    }
    (d, id, s)
}

/// Near and at a quarter turn, a drag still splits into kerning along the line and baseline shift
/// across it: right 10 pt and up 4 pt is `dx` 10 and `dy` 4 at every rotation, and a drag straight
/// across the line is all `dy`. Arrow keys nudge the same way.
#[test]
fn a_character_rotated_near_a_quarter_turn_moves_across_its_line() {
    for rotation in [45.0, 85.0, 90.0, 95.0, -90.0] {
        let (d, id, s) = doc_with_rotated_y(rotation);
        let p = paint();
        let cx = cx(&d, &s, &p);
        let mut t = TouchTypeTool { target: Some((id, 1)), ..Default::default() };
        let q = quad(&t, &cx);
        let at = q[0].midpoint(q[2]);
        let acts = drag(&mut t, &cx, at, at + Vec2::new(10.0, -4.0));
        let p1 = preview(&acts[1]);
        assert!(close(p1["dx"].as_f64().unwrap(), 10.0) && close(p1["dy"].as_f64().unwrap(), 4.0), "{rotation}°: {p1}");
        let acts = drag(&mut t, &cx, at, at + Vec2::new(0.0, -6.0));
        let p2 = preview(&acts[1]);
        assert!(p2.get("dx").is_none_or(|v| close(v.as_f64().unwrap(), 0.0)) && close(p2["dy"].as_f64().unwrap(), 6.0), "{rotation}°: {p2}");
        let acts = t.key(&cx, ToolKey::Up, Mods::default());
        let p3 = match &acts[0] {
            Action::Exec(c, v) if c == "text.touchType" => v,
            other => panic!("{other:?}"),
        };
        assert!(close(p3["dy"].as_f64().unwrap(), 1.0) && p3.get("dx").is_none_or(|v| close(v.as_f64().unwrap(), 0.0)), "{rotation}°: {p3}");
    }
}

/// In vertical type, a character standing upright (§) still splits a drag into kerning down its
/// column and baseline shift across it: down 10 pt and right 4 pt is `dx` 10 and `dy` 4. Every
/// arrow key nudges it.
#[test]
fn an_upright_character_in_vertical_type_moves_down_and_across_its_column() {
    let (mut d, id, s) = doc_with_type();
    if let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) {
        **t = TextObject::point(Point::new(100.0, 200.0), "l§", CharStyle { size: 40.0, ..Default::default() });
        t.vertical = true;
    }
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = TouchTypeTool { target: Some((id, 1)), ..Default::default() };
    let q = quad(&t, &cx);
    let at = q[0].midpoint(q[2]);
    let acts = drag(&mut t, &cx, at, at + Vec2::new(4.0, 10.0));
    let p1 = preview(&acts[1]);
    assert!(close(p1["dx"].as_f64().unwrap_or(0.0), 10.0) && close(p1["dy"].as_f64().unwrap_or(0.0), 4.0), "{p1}");
    // Each arrow key moves it the way the arrow points: `dx` counts down the column and `dy` to its right.
    for (key, dx, dy) in [(ToolKey::Up, -1.0, 0.0), (ToolKey::Down, 1.0, 0.0), (ToolKey::Left, 0.0, -1.0), (ToolKey::Right, 0.0, 1.0)] {
        let acts = t.key(&cx, key, Mods::default());
        let moved = match acts.first() {
            Some(Action::Exec(c, v)) if c == "text.touchType" => v,
            other => panic!("{key:?}: {other:?}"),
        };
        let part = |name: &str| moved[name].as_f64().unwrap_or(0.0);
        assert!(close(part("dx"), dx) && close(part("dy"), dy), "{key:?}: {moved}");
    }
}

/// In a turned view (Rotate View) the resize and rotate pointers show the directions on screen.
#[test]
fn the_pointers_of_the_handles_turn_with_the_view() {
    let (d, id, s) = doc_with_type();
    let p = paint();
    // Zoomed in, so that the handles of one letter do not overlap.
    let mut cx = ToolContext { zoom: 4.0, ..cx(&d, &s, &p) };
    let tool = TouchTypeTool { target: Some((id, 1)), ..Default::default() };
    let [tl, tr, br, _] = quad(&tool, &cx);
    let top = tl.midpoint(tr);
    let shown = |cx: &ToolContext| [tl, tr, br, top].map(|p| tool.cursor(cx, p, Mods::default()));
    assert_eq!(shown(&cx), [Cursor::ResizeV, Cursor::ResizeNeSw, Cursor::ResizeH, Cursor::RotateToward(0)]);
    cx.screen = turned_view(90.0);
    assert_eq!(shown(&cx), [Cursor::ResizeH, Cursor::ResizeNwSe, Cursor::ResizeV, Cursor::RotateToward(2)]);
    // The direction turns by the 30° before it is rounded: the proportional handle is then 15° above level.
    cx.screen = turned_view(30.0);
    assert_eq!(shown(&cx)[..3], [Cursor::ResizeNeSw, Cursor::ResizeH, Cursor::ResizeNwSe]);
}

/// In type scaled unevenly, a drag's parts are measured in document points: right 10 pt and up 4
/// pt of a quarter-turned character is `dx` 10 and `dy` 4.
#[test]
fn a_quarter_turned_character_in_unevenly_scaled_type_follows_the_pointer() {
    let (mut d, id, s) = doc_with_rotated_y(90.0);
    if let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) {
        t.xf = Affine::scale_non_uniform(2.0, 0.5) * t.xf;
    }
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = TouchTypeTool { target: Some((id, 1)), ..Default::default() };
    let q = quad(&t, &cx);
    let at = q[0].midpoint(q[2]);
    let acts = drag(&mut t, &cx, at, at + Vec2::new(10.0, -4.0));
    let p1 = preview(&acts[1]);
    assert!(close(p1["dx"].as_f64().unwrap(), 10.0) && close(p1["dy"].as_f64().unwrap(), 4.0), "{p1}");
}

/// A character with a baseline shift turns about the middle of its cell moved up by the shift,
/// rotated or not, and the rotate handle measures its turn about that point.
#[test]
fn a_shifted_character_turns_about_its_shifted_cell_center() {
    for rotation in [0.0_f64, 30.0, 90.0] {
        let (mut d, id, s) = doc_with_rotated_y(rotation);
        if let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) {
            edit::style_range(&mut t.runs, 1, 2, |st| st.baseline_shift = 10.0);
        }
        let p = paint();
        let cx = cx(&d, &s, &p);
        let t = TouchTypeTool { target: Some((id, 1)), ..Default::default() };
        let (_, text, b) = t.current(&cx).expect("a character is selected");
        let lay = vectorcraft_text::layout(FontDb::global(), text);
        let y = lay.glyphs.iter().find(|g| g.byte == 1).unwrap();
        let face = FontDb::global().face_by_id(y.font_id).unwrap();
        let em = 40.0 / face.units_per_em();
        let (sin, cos) = rotation.to_radians().sin_cos();
        let width = (face.advance(y.gid) * em * cos).abs() + (40.0 * sin).abs();
        let want = y.origin + Vec2::new(width * 0.5, -10.0 - face.cap_height() * em * 0.5);
        assert!((b.pivot - want).hypot() < 1e-6, "{rotation}°: {:?}, want {want:?}", b.pivot);
        // The rotate handle turned a quarter turn about that point is a quarter turn more.
        let mut t = t;
        let top = text.xf * b.handle(Part::Rotate);
        let centre = text.xf * want;
        let r = top - centre;
        let acts = drag(&mut t, &cx, top, centre + Vec2::new(r.y, -r.x));
        let ps = preview(&acts[1]);
        let turned = (ps["rotation"].as_f64().unwrap() - rotation - 90.0).rem_euclid(360.0);
        assert!(turned.min(360.0 - turned) < 1e-6, "{rotation}°: {ps}");
    }
}

#[test]
fn arrow_keys_nudge_the_selected_character() {
    let (d, id, s) = doc_with_type();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = TouchTypeTool::default();
    let lay = vectorcraft_text::layout(FontDb::global(), text_of(&cx, id).unwrap());
    let y = lay.glyphs.iter().find(|g| g.byte == 1).unwrap();
    let at = Point::new(100.0, 200.0) + (y.origin.to_vec2() + Vec2::new(y.advance / 2.0, -10.0));
    drag(&mut t, &cx, at, at);
    assert!(t.claims_key(&cx, ToolKey::Right));
    let acts = t.key(&cx, ToolKey::Right, Mods::default());
    let p1 = match &acts[0] {
        Action::Exec(c, v) if c == "text.touchType" => v,
        other => panic!("{other:?}"),
    };
    assert!(close(p1["dx"].as_f64().unwrap(), 1.0) && p1.get("dy").is_none(), "{p1}");
    // The first character can't kern: a horizontal nudge does nothing.
    let first = Point::new(100.0, 200.0) + Vec2::new(lay.glyphs[0].advance / 2.0, -10.0);
    drag(&mut t, &cx, first, first);
    assert!(t.key(&cx, ToolKey::Left, Mods::default()).is_empty());
    let acts = t.key(&cx, ToolKey::Up, Mods::default());
    let p2 = match &acts[0] {
        Action::Exec(_, v) => v,
        other => panic!("{other:?}"),
    };
    assert!(close(p2["dy"].as_f64().unwrap(), 1.0), "{p2}");
    // Shift multiplies the increment (on a character that can kern).
    drag(&mut t, &cx, at, at);
    let acts = t.key(&cx, ToolKey::Right, Mods { shift: true, ..Mods::default() });
    let p3 = match &acts[0] {
        Action::Exec(_, v) => v,
        other => panic!("{other:?}"),
    };
    assert!(close(p3["dx"].as_f64().unwrap(), 10.0), "{p3}");
}

#[test]
fn the_handles_scale_and_rotate_the_character() {
    let (d, id, s) = doc_with_type();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = TouchTypeTool::default();
    let lay = vectorcraft_text::layout(FontDb::global(), text_of(&cx, id).unwrap());
    let y = lay.glyphs.iter().find(|g| g.byte == 1).unwrap();
    let at = Point::new(100.0, 200.0) + (y.origin.to_vec2() + Vec2::new(y.advance / 2.0, -10.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, at.x, at.y));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Up, at.x, at.y));
    let [tl, tr, br, _] = quad(&t, &cx);
    let (w, h) = (tr.x - tl.x, br.y - tr.y);
    let above = 200.0 - tl.y;
    // The lower-right handle: horizontal scale; half the width again is 150 %.
    let acts = drag(&mut t, &cx, br, br + Vec2::new(w / 2.0, 7.0));
    let ps = preview(&acts[1]);
    assert!(close(ps["hScale"].as_f64().unwrap(), 150.0) && ps.get("vScale").is_none(), "{ps}");
    // The upper-left handle: vertical scale, measured from the baseline.
    let acts = drag(&mut t, &cx, tl, tl + Vec2::new(5.0, -above));
    let ps = preview(&acts[1]);
    assert!(close(ps["vScale"].as_f64().unwrap(), 200.0) && ps.get("hScale").is_none(), "{ps}");
    // The upper-right handle: both alike.
    let pen = Point::new(tl.x, 200.0);
    let acts = drag(&mut t, &cx, tr, pen + (tr - pen) * 0.5);
    let ps = preview(&acts[1]);
    assert!(close(ps["hScale"].as_f64().unwrap(), 50.0) && close(ps["vScale"].as_f64().unwrap(), 50.0), "{ps}");
    // A scale past the largest the command takes is sent as the largest.
    let acts = drag(&mut t, &cx, br, br + Vec2::new(w * 200.0, 0.0));
    assert_eq!(preview(&acts[1])["hScale"], json!(10_000.0));
    // The top handle: a quarter turn counter-clockwise about its pen position on the baseline.
    let top = tl.midpoint(tr);
    let pivot = Point::new(100.0, 200.0) + (y.xf * y.turn_center).to_vec2();
    let r = top - pivot;
    let acts = drag(&mut t, &cx, top, pivot + Vec2::new(r.y, -r.x));
    let ps = preview(&acts[1]);
    assert!(close(ps["rotation"].as_f64().unwrap(), 90.0), "{ps}");
    assert!(h > 0.0);
    // Escape mid-drag cancels the drag and keeps the character.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, top.x, top.y));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, top.x + 20.0, top.y));
    assert!(t.claims_key(&cx, ToolKey::Escape));
    assert_eq!(t.key(&cx, ToolKey::Escape, Mods::default()), vec![Action::Cancel]);
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, top.x + 20.0, top.y)), vec![]);
    assert_eq!(t.options(), json!({"id": id.0, "start": 1}));
    // Switching tools mid-drag drops the drag.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, top.x, top.y));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, top.x + 20.0, top.y));
    assert_eq!(t.deactivate(&cx), vec![Action::Cancel]);
}

#[test]
fn the_box_of_a_character_drawn_with_two_glyphs_holds_both() {
    // An All Caps ß is two glyphs (SS) with one byte range.
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let text = TextObject::point(Point::new(100.0, 200.0), "aße", CharStyle { size: 40.0, all_caps: true, ..Default::default() });
    d.insert(Some(l), 0, Node::new(id, NodeKind::Text(Box::new(text.clone())))).unwrap();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let lay = vectorcraft_text::layout(FontDb::global(), &text);
    let esses: Vec<_> = lay.glyphs.iter().filter(|g| g.byte == 1).collect();
    assert_eq!(esses.len(), 2);
    // A click on the second S selects the ß, and its box reaches from the first S to the end of the second.
    let second = esses[1];
    let at = text.xf * (second.origin + Vec2::new(second.advance / 2.0, -10.0));
    let mut t = TouchTypeTool::default();
    drag(&mut t, &cx, at, at);
    assert_eq!(t.options(), json!({"id": id.0, "start": 1}));
    let q = quad(&t, &cx);
    let ends = |g: &PositionedGlyph| (text.xf * glyph_quad(g).unwrap()[1]).x;
    assert!((q[1].x - ends(second)).abs() < 1e-9 && q[0].x < ends(esses[0]), "{q:?}");
    // Dragging the lower-right handle by half the box's width is 150 %.
    let w = q[1].x - q[0].x;
    let acts = drag(&mut t, &cx, q[2], q[2] + Vec2::new(w / 2.0, 0.0));
    assert!(close(preview(&acts[1])["hScale"].as_f64().unwrap(), 150.0));
    // Both glyphs share a turning center and fit inside the box.
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let text = TextObject::point(Point::new(100.0, 200.0), "aße", CharStyle { size: 40.0, all_caps: true, rotation: 30.0, ..Default::default() });
    d.insert(Some(l), 0, Node::new(id, NodeKind::Text(Box::new(text.clone())))).unwrap();
    let mut s = Selection::default();
    s.add(id);
    let cx = crate::testutil::cx(&d, &s, &p);
    let t = TouchTypeTool { target: Some((id, 1)), ..Default::default() };
    let q = quad(&t, &cx);
    let (across, down) = (q[1] - q[0], q[3] - q[0]);
    assert!(across.dot(down).abs() < 1e-9, "a rectangle: {q:?}");
    let lay = vectorcraft_text::layout(FontDb::global(), &text);
    let first = lay.glyphs.iter().find(|g| g.byte == 1).unwrap();
    let center = first.xf * first.turn_center;
    for g in lay.glyphs.iter().filter(|g| g.byte == 1) {
        assert!(center.distance(g.xf * g.turn_center) < 1e-6);
        for c in glyph_quad(g).unwrap() {
            let v = text.xf * c - q[0];
            let (a, b) = (v.dot(across) / across.hypot2(), v.dot(down) / down.hypot2());
            assert!((-1e-9..=1.0 + 1e-9).contains(&a) && (-1e-9..=1.0 + 1e-9).contains(&b), "{c:?} outside {q:?}");
        }
    }
}

/// A character of type on an open path that is not drawn, because it falls before the path's
/// start, has no box, so the tool shows no handles for it; a drawn character of the same type has
/// one.
#[test]
fn a_character_before_an_open_paths_start_has_no_box() {
    let mut d = Document::new(600.0, 500.0);
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let mut text = TextObject::point(Point::ZERO, "Type", CharStyle { size: 40.0, ..Default::default() });
    let line = craft_geom::PathData::new(vec![craft_geom::SubPath::polyline(&[Point::new(100.0, 200.0), Point::new(500.0, 200.0)], false)]);
    text.kind = vectorcraft_doc::TextKind::OnPath { path: line, start: -0.05, end: None };
    d.insert(Some(l), 0, Node::new(id, NodeKind::Text(Box::new(text.clone())))).unwrap();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let lay = vectorcraft_text::layout(FontDb::global(), &text);
    assert!(lay.glyphs[0].off_path && !lay.glyphs[1].off_path, "the T is before the path's start, the y is on it");
    assert!(char_box(&text, &lay, 0).is_none());
    assert!(TouchTypeTool { target: Some((id, 0)), ..Default::default() }.current(&cx).is_none());
    assert!(TouchTypeTool { target: Some((id, 1)), ..Default::default() }.current(&cx).is_some());
    // An All Caps ß is two glyphs: with the first before the path's start and the second drawn, the
    // character has the second's box.
    let mut caps = text.clone();
    caps.runs = vec![vectorcraft_doc::TextRun::new("ße", CharStyle { size: 40.0, all_caps: true, ..Default::default() })];
    if let vectorcraft_doc::TextKind::OnPath { start, .. } = &mut caps.kind {
        *start = 0.0;
    }
    let adv = vectorcraft_text::layout(FontDb::global(), &caps).glyphs[0].advance;
    if let vectorcraft_doc::TextKind::OnPath { start, .. } = &mut caps.kind {
        *start = -1.2 * adv / 400.0;
    }
    let mut d = Document::new(600.0, 500.0);
    let l = d.layers[0].id;
    let id = d.alloc_id();
    d.insert(Some(l), 0, Node::new(id, NodeKind::Text(Box::new(caps.clone())))).unwrap();
    let mut s = Selection::default();
    s.add(id);
    let cx = crate::testutil::cx(&d, &s, &p);
    let lay = vectorcraft_text::layout(FontDb::global(), &caps);
    assert!(lay.glyphs[0].byte == 0 && lay.glyphs[1].byte == 0 && lay.glyphs[0].off_path && !lay.glyphs[1].off_path);
    let t = TouchTypeTool { target: Some((id, 0)), ..Default::default() };
    let (_, _, b) = t.current(&cx).expect("the ß has a box");
    assert!((b.pen - lay.glyphs[1].xf * Point::ZERO).hypot() < 1e-9, "{:?}", b.pen);
    // A press on its drawn glyph, on the path, starts a drag of it.
    let q = glyph_quad(&lay.glyphs[1]).unwrap();
    let at = Point::new(q[0].midpoint(q[2]).x, 200.0);
    assert!(in_quad(&q, at), "{at:?} {q:?}");
    let mut t = TouchTypeTool::default();
    let acts = drag(&mut t, &cx, at, at + Vec2::new(0.0, -5.0));
    assert_eq!(preview(&acts[1])["start"], 0, "{:?}", acts[1]);
}

/// A glyph skewed by its transform (the Skew effect of type on a path) keeps its own box.
#[test]
fn a_skewed_glyph_keeps_its_own_box() {
    let text = TextObject::point(Point::new(100.0, 200.0), "Type", CharStyle { size: 40.0, ..Default::default() });
    let mut lay = vectorcraft_text::layout(FontDb::global(), &text);
    lay.glyphs[1].xf *= Affine::skew(0.5, 0.0);
    let b = char_box(&text, &lay, 1).unwrap();
    let own = glyph_quad(&lay.glyphs[1]).unwrap();
    // test-lint: allow all-unguarded b.quad and own are [Point; 4]
    assert!(b.quad.iter().zip(own).all(|(a, b)| (*a - b).hypot() < 1e-9), "{:?} {own:?}", b.quad);
}

/// `create` makes the Touch Type tool: a click with it selects a character.
#[test]
fn the_tool_is_made_by_its_id() {
    let (d, id, s) = doc_with_type();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let lay = vectorcraft_text::layout(FontDb::global(), text_of(&cx, id).unwrap());
    let at = Point::new(100.0, 200.0) + Vec2::new(lay.glyphs[0].advance / 2.0, -10.0);
    let mut t = crate::create(ID);
    assert_eq!(t.id(), ID);
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, at.x, at.y));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Up, at.x, at.y));
    assert_eq!(t.options(), json!({"id": id.0, "start": 0}));
}

#[test]
fn touch_type_rtl_middle_character_can_drag_and_nudge_along_its_line() {
    let _inputs = crate::testutil::changing_layout_inputs();
    use vectorcraft_text::test_fonts::{RIGHT_TO_LEFT_OPTICAL_FAMILY, right_to_left_optical_font};

    // The process-wide database deduplicates the same synthetic face across tests.
    FontDb::global().add_font(right_to_left_optical_font().unwrap());
    let mut d = Document::new(500.0, 500.0);
    let layer = d.layers[0].id;
    let id = d.alloc_id();
    let style = CharStyle { font_family: RIGHT_TO_LEFT_OPTICAL_FAMILY.into(), size: 100.0, ..Default::default() };
    let text = TextObject::point(Point::new(300.0, 250.0), "אבא", style);
    let lay = vectorcraft_text::layout(FontDb::global(), &text);
    assert_eq!(lay.glyphs.len(), 3);
    assert!(lay.glyphs.iter().all(|g| g.rtl));
    d.insert(Some(layer), 0, Node::new(id, NodeKind::Text(Box::new(text)))).unwrap();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut tool = TouchTypeTool { target: Some((id, 2)), ..Default::default() };
    let q = quad(&tool, &cx);
    let acts = drag(&mut tool, &cx, q[3], q[3] + Vec2::new(-5.0, -3.0));
    let params = preview(&acts[1]);
    assert!(close(params["dx"].as_f64().unwrap(), 5.0) && close(params["dy"].as_f64().unwrap(), 3.0), "{params}");
    let acts = tool.key(&cx, ToolKey::Left, Mods::default());
    assert_eq!(acts.len(), 1);
    let Action::Exec(command, params) = &acts[0] else { panic!("{acts:?}") };
    assert_eq!(command, "text.touchType");
    assert!(close(params["dx"].as_f64().unwrap(), 1.0), "left is forward in reading order: {params}");
    tool.target = Some((id, 0));
    assert!(tool.key(&cx, ToolKey::Left, Mods::default()).is_empty(), "the first logical character has no preceding character to kern");
}

#[test]
fn touch_type_direction_boundary_offers_only_vertical_movement() {
    let text = TextObject::point(Point::new(100.0, 200.0), "abc אבג", CharStyle { size: 40.0, ..Default::default() });
    let lay = vectorcraft_text::layout(FontDb::global(), &text);
    let at = lay.glyphs.iter().position(|g| g.byte == 4).unwrap();
    let b = char_box(&text, &lay, at).unwrap();
    assert!(!b.kerned, "the previous logical character has a different reading direction");
    let params = TouchTypeTool::move_params(NodeId(1), &text, &b, Vec2::new(-5.0, -3.0));
    assert!(params.get("dx").is_none(), "{params}");
    assert!(params.get("dy").is_some(), "{params}");
}
