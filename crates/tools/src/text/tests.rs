//! Type tool state-machine tests (the engine side is covered in vectorcraft-engine's
//! `tests_textedit`).

use super::*;
use crate::testutil::{cx, paint};
use vectorcraft_doc::{CharStyle, Document, Node, NodeKind, Selection, TextObject};
use vectorcraft_text::FontDb;

fn doc_with_text(text: &str) -> (Document, NodeId) {
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let t = TextObject::point(Point::new(100.0, 100.0), text, CharStyle { size: 20.0, ..Default::default() });
    d.insert(Some(l), 0, Node::new(id, NodeKind::Text(Box::new(t)))).unwrap();
    (d, id)
}

fn editing(text: &str) -> (Document, NodeId, TypeTool) {
    let (d, id) = doc_with_text(text);
    let mut tool = TypeTool::new("type");
    tool.start_editing(id, 0);
    (d, id, tool)
}

#[test]
fn idle_type_hover_guides_clear_when_leaving_canvas() {
    let (doc, _) = crate::testutil::doc_with_rect();
    let selection = Selection::default();
    let paint = paint();
    let context = cx(&doc, &selection, &paint);
    let mut tool = TypeTool::new("type");
    let hover = PointerEvent::new(PointerKind::Move, 98.0, 102.0);
    tool.pointer(&context, &hover);
    assert!(says_anchor(&tool, &context), "{:?}", tool.overlays(&context));
    tool.hover_ended(&context);
    assert_eq!(tool.overlays(&context), []);
    tool.pointer(&context, &hover);
    assert!(says_anchor(&tool, &context), "{:?}", tool.overlays(&context));
}

/// Whether the tool draws the Smart Guides' "anchor" label at the rectangle's corner (100, 100).
fn says_anchor(tool: &TypeTool, context: &ToolContext) -> bool {
    let corner = |o: &Overlay| matches!(o, Overlay::Label { p, text, .. } if text == "anchor" && *p == Point::new(100.0, 100.0));
    tool.overlays(context).iter().any(corner)
}

#[test]
fn type_hover_exit_preserves_the_caret_edit() {
    let (mut doc, _) = crate::testutil::doc_with_rect();
    let text_id = doc.alloc_id();
    let text = TextObject::point(Point::new(300.0, 300.0), "text", CharStyle::default());
    doc.insert(Some(doc.layers[0].id), 1, Node::new(text_id, NodeKind::Text(Box::new(text)))).unwrap();
    let selection = Selection::default();
    let paint = paint();
    let context = cx(&doc, &selection, &paint);
    let mut tool = TypeTool::new("type");
    tool.start_editing(text_id, 1);
    let hover = PointerEvent::new(PointerKind::Move, 98.0, 102.0);
    tool.pointer(&context, &hover);
    assert!(says_anchor(&tool, &context), "{:?}", tool.overlays(&context));
    tool.hover_ended(&context);
    assert!(!says_anchor(&tool, &context), "{:?}", tool.overlays(&context));
    assert!(tool.snap.guides().is_empty());
    assert_eq!(tool.editing, Some(text_id));
    assert_eq!(tool.caret, 1);
    assert!(tool.wants_text());
}

/// Point type "Hello" with its baseline starting at `at`, added on top of `d`'s first layer.
fn add_hello(d: &mut Document, at: Point) -> NodeId {
    let (layer, id) = (d.layers[0].id, d.alloc_id());
    let t = TextObject::point(at, "Hello", CharStyle { size: 20.0, ..Default::default() });
    d.insert(Some(layer), usize::MAX, Node::new(id, NodeKind::Text(Box::new(t)))).unwrap();
    id
}

/// The hover names the type that a click at the same point starts to edit, and none where the click
/// makes new type: beside the type and over locked or hidden type.
#[test]
fn the_hover_names_the_type_a_click_edits() {
    let (mut d, id) = doc_with_text("Hello");
    let (sel, p) = (Selection::default(), paint());
    let over = Point::new(110.0, 95.0);
    let agree = |d: &Document, at: Point, tool: &str| {
        let c = cx(d, &sel, &p);
        let hovered = TypeTool::new(tool).hover_object(&c, at, Mods::default());
        assert!(hovered.as_ref().is_none_or(|h| h.arrow.is_none()), "{tool}: no side of a path");
        let mut clicked = TypeTool::new(tool);
        let acts = click(&mut clicked, &c, at.x, at.y);
        assert_eq!(hovered.as_ref().map(|h| h.id), clicked.editing, "{tool} at {at:?}");
        assert_eq!(hovered.is_none(), made(&acts).is_some(), "{tool} at {at:?}: new type where no type is named");
        hovered.map(|h| h.id)
    };
    for tool in ["type", "verticalAreaType"] {
        assert_eq!(agree(&d, over, tool), Some(id));
        assert_eq!(agree(&d, Point::new(400.0, 400.0), tool), None);
    }
    d.node_mut(id).unwrap().locked = true;
    assert_eq!(agree(&d, over, "type"), None, "locked");
    let n = d.node_mut(id).unwrap();
    (n.locked, n.visible) = (false, false);
    assert_eq!(agree(&d, over, "type"), None, "hidden");
}

/// While type is edited, the hover names other type, which a click would edit next, and not the
/// type being edited, where a click moves the caret.
#[test]
fn the_hover_leaves_out_the_type_being_edited() {
    let (mut d, _, tool) = editing("Hello");
    let other = add_hello(&mut d, Point::new(300.0, 300.0));
    let (sel, p) = (Selection::default(), paint());
    let c = cx(&d, &sel, &p);
    assert_eq!(tool.hover_object(&c, Point::new(110.0, 95.0), Mods::default()), None);
    assert_eq!(tool.hover_object(&c, Point::new(310.0, 295.0), Mods::default()).map(|h| h.id), Some(other));
}

/// Over the type being edited, other type in front of it changes nothing: the hover names none, and
/// a click moves the caret. With no edit, the hover and the click take the type in front.
#[test]
fn the_type_being_edited_comes_before_type_in_front_of_it() {
    let (mut d, id, mut tool) = editing("Hello");
    let front = add_hello(&mut d, Point::new(100.0, 100.0));
    let (sel, p) = (Selection::default(), paint());
    let c = cx(&d, &sel, &p);
    let at = Point::new(120.0, 95.0);
    assert_eq!(TypeTool::new("type").hover_object(&c, at, Mods::default()).map(|h| h.id), Some(front));
    assert_eq!(tool.hover_object(&c, at, Mods::default()), None);
    click(&mut tool, &c, at.x, at.y);
    assert_eq!(tool.editing, Some(id));
    assert!(tool.caret > 0, "the caret moved from the start");
}

/// Smart Guides go over the type being edited also where a shape is in front of it.
#[test]
fn no_smart_guides_show_over_edited_type_behind_a_shape() {
    let (mut d, _) = crate::testutil::doc_with_rect();
    let (layer, id) = (d.layers[0].id, d.alloc_id());
    let t = TextObject::point(Point::new(140.0, 155.0), "Hello", CharStyle { size: 20.0, ..Default::default() });
    d.insert(Some(layer), 0, Node::new(id, NodeKind::Text(Box::new(t)))).unwrap();
    let (sel, p) = (Selection::default(), paint());
    let c = cx(&d, &sel, &p);
    // Beside the center of the rectangle, which a new object snaps to.
    let over = PointerEvent::new(PointerKind::Move, 151.0, 150.0);
    let mut tool = TypeTool::new("type");
    tool.pointer(&c, &over);
    assert_ne!(tool.overlays(&c), [], "a click there makes new type");
    tool.start_editing(id, 0);
    tool.pointer(&c, &over);
    // Only what editing draws without the pointer, such as the caret.
    let mut away = TypeTool::new("type");
    away.start_editing(id, 0);
    assert_eq!(tool.overlays(&c), away.overlays(&c));
}

/// Smart Guides show where a click would put new type. They go when the pointer comes over type
/// that the click would edit instead, also the type being edited.
#[test]
fn no_smart_guides_show_over_type_a_click_edits() {
    let (mut d, _) = crate::testutil::doc_with_rect();
    let id = add_hello(&mut d, Point::new(145.0, 335.0));
    let (sel, p) = (Selection::default(), paint());
    let c = cx(&d, &sel, &p);
    let mut edits = TypeTool::new("type");
    edits.start_editing(id, 0);
    for mut tool in [TypeTool::new("type"), edits] {
        tool.pointer(&c, &PointerEvent::new(PointerKind::Move, 98.0, 102.0));
        assert!(says_anchor(&tool, &c), "{:?}", tool.overlays(&c));
        // In line with the middle of the rectangle, over the type.
        tool.pointer(&c, &PointerEvent::new(PointerKind::Move, 151.0, 330.0));
        assert!(tool.snap.guides().is_empty(), "{:?}", tool.snap.guides());
    }
}

fn key(tool: &mut TypeTool, d: &Document, k: ToolKey, mods: Mods) -> Vec<Action> {
    let (sel, p) = (Selection::default(), paint());
    tool.key(&cx(d, &sel, &p), k, mods)
}

const SHIFT: Mods = Mods { shift: true, alt: false, cmd: false, ctrl: false, space: false };
const CMD: Mods = Mods { shift: false, alt: false, cmd: true, ctrl: false, space: false };
const ALT: Mods = Mods { shift: false, alt: true, cmd: false, ctrl: false, space: false };
const SHIFT_ALT: Mods = Mods { shift: true, alt: true, cmd: false, ctrl: false, space: false };

/// Apply the tool's previews like the engine would (on top of the session snapshot).
fn apply(d: &mut Document, snapshot: &Document, acts: &[Action]) {
    for a in acts {
        if let Action::Preview(cmd, p) = a {
            assert_eq!(cmd, "text.editRange");
            *d = snapshot.clone();
            let id = NodeId(p["id"].as_u64().unwrap());
            let runs: Vec<TextRun> = serde_json::from_value(p["runs"].clone()).unwrap();
            if let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) {
                edit::replace_range_styled(&mut t.runs, p["start"].as_u64().unwrap() as usize, p["end"].as_u64().unwrap() as usize, &runs);
            }
        }
    }
}

#[test]
fn type_arrows_keep_devanagari_clusters_with_an_rtl_suffix() {
    // Use the text tests' installed-family order, requiring coverage of the unchanged Hindi input.
    // The Hebrew suffix selects the Type tool's existing visual-arrow route.
    let hindi = "हिन्दी";
    let second = "हि".len();
    assert_eq!((second, hindi.len()), (6, 18));
    let db = FontDb::global();
    let face = ["Kohinoor Devanagari", "ITF Devanagari", "Devanagari Sangam MN", "Noto Sans Devanagari", "Nirmala UI", "Mangal"]
        .into_iter()
        .filter_map(|name| db.face(name, "Regular").filter(|face| face.family == name))
        .find(|face| hindi.chars().all(|ch| face.covers(ch)));
    let Some(face) = face else {
        eprintln!("SKIPPED: type_arrows_keep_devanagari_clusters_with_an_rtl_suffix; no installed candidate font covers the Hindi input");
        return;
    };
    assert!(hindi.chars().all(|ch| face.covers(ch)), "the selected face covers the unchanged Hindi prefix");
    let style = CharStyle { font_family: face.family.clone(), font_style: face.style.clone(), size: 20.0, ..Default::default() };

    // The plain-LTR control runs first. Each case uses a fresh document and tool.
    for (case, text, visual_route) in [("plain_ltr", "हिन्दी", false), ("mixed_rtl", "हिन्दी שלום", true)] {
        let (mut d, id, mut tool) = editing(text);
        let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("text fixture") };
        for run in &mut t.runs {
            run.style = style.clone();
        }
        assert_eq!(t.plain_text(), text);
        assert_eq!(&text[..hindi.len()], hindi);
        let lay = vectorcraft_text::layout(db, t);
        assert_eq!(lay.lines.len(), 1, "{case}: one ordinary horizontal line");
        assert!(!lay.vertical, "{case}: horizontal Type");
        let mut hindi_spans: Vec<_> = lay.glyphs.iter().filter(|g| g.byte < hindi.len()).map(|g| (g.byte, g.len)).collect();
        hindi_spans.sort_unstable();
        hindi_spans.dedup();
        // Raw shaping spans are diagnostic; editing boundaries do not depend on their count.
        assert!(!hindi_spans.is_empty(), "{case}: Hindi glyph source spans are present");
        for glyph in lay.glyphs.iter().filter(|g| g.byte < hindi.len()) {
            let used = db.face_by_id(glyph.font_id).expect("the Hindi glyph's loaded face");
            assert!(used.file_data() == face.file_data(), "{case}: Hindi uses the selected face bytes");
            assert_eq!(used.face_index(), face.face_index(), "{case}: Hindi uses the selected face index");
            assert_ne!(glyph.gid, 0, "{case}: Hindi glyph is present");
            assert!(!glyph.rtl, "{case}: Hindi prefix remains LTR");
        }
        assert_eq!(lay.glyphs.iter().any(|g| g.rtl), visual_route, "{case}: actual Type arrow-route predicate");
        if visual_route {
            assert!(lay.glyphs.iter().any(|g| g.rtl && g.byte > hindi.len()), "{case}: the ordinary suffix supplies RTL glyphs");
        }
        assert_eq!(edit::next_cluster(text, second), hindi.len(), "{case}: logical cluster end");
        assert_eq!(edit::prev_cluster(text, hindi.len()), second, "{case}: logical cluster start");
        tool.caret = second;
        tool.anchor = second;
        assert_eq!(tool.editing, Some(id));
        assert_eq!(tool.sel(), (second, second), "{case}: collapsed caret before Right");
        assert!(tool.typing.is_none(), "{case}: no pending typing session");
        key(&mut tool, &d, ToolKey::Right, Mods::default());
        assert_eq!((tool.caret, tool.anchor), (hindi.len(), hindi.len()), "{case}: Right must move 6 -> 18 across the Hindi cluster");
        key(&mut tool, &d, ToolKey::Left, Mods::default());
        assert_eq!((tool.caret, tool.anchor), (second, second), "{case}: Left must move 18 -> 6 across the Hindi cluster");
    }
}

fn assert_unwrapped_hindi_glyphs(
    db: &FontDb,
    face: &vectorcraft_text::FontFace,
    hindi_glyphs: &[&vectorcraft_text::PositionedGlyph],
    hindi: &str,
    text: &str,
) {
    for glyph in hindi_glyphs {
        let used = db.face_by_id(glyph.font_id).expect("the Hindi glyph's loaded face");
        assert!(used.file_data() == face.file_data(), "setup: Hindi uses the selected face bytes");
        assert_eq!(used.face_index(), face.face_index(), "setup: Hindi uses the selected face index");
        assert_ne!(glyph.gid, 0, "setup: Hindi glyph is present");
        assert!(!glyph.rtl, "setup: Hindi prefix is LTR");
        assert!(glyph.len > 0 && glyph.byte + glyph.len <= hindi.len(), "setup: Hindi glyph source range");
        assert!(
            text.is_char_boundary(glyph.byte) && text.is_char_boundary(glyph.byte + glyph.len),
            "setup: glyph source ranges are UTF-8 boundaries"
        );
    }
}

fn assert_wrapped_hindi_glyphs(db: &FontDb, face: &vectorcraft_text::FontFace, lay: &vectorcraft_text::TextLayout, hindi: &str) {
    for glyph in lay.glyphs.iter().filter(|g| g.byte < hindi.len()) {
        let used = db.face_by_id(glyph.font_id).expect("the wrapped Hindi glyph's loaded face");
        assert!(used.file_data() == face.file_data(), "setup: wrapped Hindi uses the selected face bytes");
        assert_eq!(used.face_index(), face.face_index(), "setup: wrapped Hindi uses the selected face index");
        assert_ne!(glyph.gid, 0, "setup: wrapped Hindi glyph is present");
        assert!(!glyph.rtl, "setup: wrapped Hindi prefix stays LTR");
    }
}

#[test]
fn type_arrows_keep_devanagari_clusters_across_wrapped_lines() {
    use craft_geom::{Affine, PathData};
    use vectorcraft_doc::{Composer, Justify};

    // Use the installed-family order and unchanged Hindi input from the single-line test.
    // Shaping and wrapping capabilities vary by face; an eligibility skip is not arrow coverage.
    let hindi = "हिन्दी";
    let text = "हिन्दी שלום";
    let second = "हि".len();
    let split = "हिन्".len();
    assert_eq!((second, split, hindi.len()), (6, 12, 18));
    let db = FontDb::global();
    let face = ["Kohinoor Devanagari", "ITF Devanagari", "Devanagari Sangam MN", "Noto Sans Devanagari", "Nirmala UI", "Mangal"]
        .into_iter()
        .filter_map(|name| db.face(name, "Regular").filter(|face| face.family == name))
        .find(|face| hindi.chars().all(|ch| face.covers(ch)));
    let Some(face) = face else {
        eprintln!("SKIPPED: type_arrows_keep_devanagari_clusters_across_wrapped_lines; no installed candidate font covers the Hindi input");
        return;
    };
    let style = CharStyle { font_family: face.family.clone(), font_style: face.style.clone(), size: 20.0, ..Default::default() };
    let (mut d, id, mut tool) = editing(text);
    let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("text fixture") };
    for run in &mut t.runs {
        run.style = style.clone();
    }
    t.para.justify = Justify::Left;
    t.para.composer = Composer::SingleLine;
    t.para.hyphenate = false;
    assert_eq!(t.plain_text(), text);
    assert_eq!(&text[..hindi.len()], hindi);

    // Measure once on the selected face. No width sweep or invented line endpoints.
    let natural = vectorcraft_text::layout(db, t);
    assert_eq!(natural.lines.len(), 1, "setup: natural point text is a single line");
    assert!(!natural.vertical, "setup: horizontal text");
    let hindi_glyphs: Vec<_> = natural.glyphs.iter().filter(|g| g.byte < hindi.len()).collect();
    assert!(!hindi_glyphs.is_empty(), "setup: actual Hindi glyphs exist");
    assert_unwrapped_hindi_glyphs(db, &face, &hindi_glyphs, hindi, text);
    let prefix_width: f64 = hindi_glyphs.iter().filter(|g| g.byte < split).map(|g| g.advance).sum();
    let split_width: f64 = hindi_glyphs.iter().filter(|g| g.byte == split).map(|g| g.advance).sum();
    assert!(prefix_width.is_finite() && prefix_width > 0.0, "setup: prefix has positive finite advance");
    assert!(split_width.is_finite(), "setup: the internal raw-group advance is finite");
    assert!(split_width > 0.0, "setup: {} lays out a positive-advance raw group at internal byte {split}", face.family);
    let width = prefix_width + split_width * 0.5;
    assert!(width.is_finite() && width > prefix_width && width < prefix_width + split_width, "setup: one measured width separates the raw groups");

    t.kind = TextKind::Area { frame: PathData::from_bezpath(&Rect::new(0.0, 0.0, width, 500.0).to_path(0.1)) };
    t.xf = Affine::IDENTITY;
    assert_eq!((t.area.rows, t.area.columns, t.area.inset), (1, 1, 0.0));
    assert_eq!((t.para.left_indent, t.para.first_line_indent, t.para.right_indent), (0.0, 0.0, 0.0));
    let lay = vectorcraft_text::layout(db, t);
    assert!(!lay.overflow, "setup: the full RTL suffix fits the tall frame");
    assert!(!lay.vertical, "setup: horizontal area text");
    assert!(lay.glyphs.iter().any(|g| g.rtl && g.byte > hindi.len()), "setup: actual RTL suffix selects Type's visual-arrow route");
    assert_wrapped_hindi_glyphs(db, &face, &lay, hindi);
    assert_eq!(edit::next_cluster(text, second), hindi.len(), "setup: logical cluster end is 18");
    assert_eq!(edit::prev_cluster(text, hindi.len()), second, "setup: logical cluster start is 6");
    assert_eq!(edit::prev_cluster(text, split), second, "setup: raw line endpoint 12 is inside the grapheme");
    assert_eq!(edit::next_cluster(text, split), hindi.len(), "setup: raw line endpoint 12 is not its end");
    assert!(lay.lines.len() >= 2, "setup: actual wrapping occurred");
    assert_eq!(
        (lay.lines[0].start, lay.lines[0].end, lay.lines[1].start),
        (0, split, split),
        "setup: actual adjacent line endpoints reach internal byte 12"
    );
    assert_eq!(lay.line_of(second), 0, "setup: caret 6 is on the preceding line");
    assert!(!lay.lines[0].rtl, "setup: the preceding paragraph line is LTR");
    tool.caret = second;
    tool.anchor = second;
    assert_eq!(tool.editing, Some(id));
    assert_eq!(tool.sel(), (second, second), "setup: collapsed caret before Right");
    assert!(tool.typing.is_none(), "setup: no pending typing session");
    key(&mut tool, &d, ToolKey::Right, Mods::default());
    assert_eq!((tool.caret, tool.anchor), (hindi.len(), hindi.len()), "wrapped Right must move 6 -> 18 across the Hindi grapheme");
    key(&mut tool, &d, ToolKey::Left, Mods::default());
    assert_eq!((tool.caret, tool.anchor), (second, second), "wrapped Left must move 18 -> 6 across the Hindi grapheme");
}

#[test]
fn typing_is_one_coalesced_preview() {
    let (mut d, id, mut tool) = editing("Hello");
    let snap = d.clone();
    let (sel, p) = (Selection::default(), paint());
    tool.caret = 5;
    tool.anchor = 5;
    let a1 = tool.text_input(&cx(&d, &sel, &p), " w");
    assert_eq!(a1[0], Action::Begin("Typing".into()));
    apply(&mut d, &snap, &a1);
    let a2 = tool.text_input(&cx(&d, &sel, &p), "orld");
    apply(&mut d, &snap, &a2);
    let NodeKind::Text(t) = &d.node(id).unwrap().kind else { panic!() };
    assert_eq!(t.plain_text(), "Hello world");
    assert!(!a2.iter().any(|a| matches!(a, Action::Begin(_))), "same session");
    let Action::Preview(cmd, params) = a2.last().unwrap() else { panic!("{a2:?}") };
    assert_eq!(cmd, "text.editRange");
    assert_eq!(params["id"], json!(id.0));
    assert_eq!((params["start"].as_u64(), params["end"].as_u64()), (Some(5), Some(5)));
    let runs: Vec<TextRun> = serde_json::from_value(params["runs"].clone()).unwrap();
    assert_eq!(runs[0].text, " world");
    assert_eq!(tool.caret, 11);
    // Moving the caret ends the session.
    let a3 = key(&mut tool, &d, ToolKey::Left, Mods::default());
    assert_eq!(a3, vec![Action::Commit]);
    assert_eq!(tool.caret, 10);
    // A document change behind the tool's back (undo) starts a fresh session.
    let a4 = tool.text_input(&cx(&snap, &sel, &p), "!");
    assert!(a4.contains(&Action::Begin("Typing".into())));
}

/// What the engine does around Edit › Undo or Redo (`what`) that puts the document back to `to`:
/// it ends the typing session, runs the step, tells the tool, then lets it finish the command.
fn history_step(tool: &mut TypeTool, to: &Document, id: NodeId, what: &str) {
    let (mut sel, p) = (Selection::default(), paint());
    sel.set([id]);
    tool.set_option("endTyping", &json!(true));
    tool.notify(&cx(to, &sel, &p), what);
    assert_eq!(tool.after_command(&cx(to, &sel, &p)), vec![]);
}

fn type_in(tool: &mut TypeTool, d: &mut Document, s: &str) {
    let (sel, p) = (Selection::default(), paint());
    let snap = d.clone();
    let acts = tool.text_input(&cx(d, &sel, &p), s);
    apply(d, &snap, &acts);
}

fn plain_of(d: &Document, id: NodeId) -> String {
    let NodeKind::Text(t) = &d.node(id).unwrap().kind else { panic!("text") };
    t.plain_text()
}

/// Undo of typing puts the caret where the typed text began, and Redo puts it after the text.
#[test]
fn undo_and_redo_of_typing_put_the_caret_where_the_text_changed() {
    let (mut d, id, mut tool) = editing("XYZ");
    let before = d.clone();
    type_in(&mut tool, &mut d, "abc");
    assert_eq!((plain_of(&d, id).as_str(), tool.caret), ("abcXYZ", 3));
    let after = d.clone();
    history_step(&mut tool, &before, id, "edit.undo");
    assert_eq!((tool.caret, tool.anchor), (0, 0));
    history_step(&mut tool, &after, id, "edit.redo");
    assert_eq!((tool.caret, tool.anchor), (3, 3));
    // Typing in the middle of the text: Undo goes back to where the typing began.
    tool.caret = 4;
    tool.anchor = 4;
    type_in(&mut tool, &mut d, "-");
    assert_eq!(plain_of(&d, id), "abcX-YZ");
    history_step(&mut tool, &after, id, "edit.undo");
    assert_eq!((tool.caret, tool.anchor), (4, 4));
}

/// Undo of a deletion puts the caret after the text it puts back, and Redo where it was taken out.
#[test]
fn undo_of_a_deletion_puts_the_caret_after_the_restored_text() {
    let (mut d, id, mut tool) = editing("Hello big world");
    let before = d.clone();
    let snap = d.clone();
    tool.caret = 10;
    tool.anchor = 10;
    let acts = key(&mut tool, &d, ToolKey::Backspace, Mods { alt: true, ..Default::default() });
    apply(&mut d, &snap, &acts);
    assert_eq!((plain_of(&d, id).as_str(), tool.caret), ("Hello world", 6));
    let after = d.clone();
    // The caret moved away before the Undo.
    key(&mut tool, &d, ToolKey::End, Mods::default());
    history_step(&mut tool, &before, id, "edit.undo");
    assert_eq!((tool.caret, tool.anchor), (10, 10));
    history_step(&mut tool, &after, id, "edit.redo");
    assert_eq!((tool.caret, tool.anchor), (6, 6));
}

/// A step that changes no characters (a formatting change) leaves the caret and the selection, and
/// the Undo of the typing before it still puts the caret where the typing began.
#[test]
fn undo_of_formatting_leaves_the_caret_and_selection() {
    let (mut d, id, mut tool) = editing("Hello world");
    let before = d.clone();
    tool.caret = 5;
    tool.anchor = 5;
    type_in(&mut tool, &mut d, ",");
    let typed = d.clone();
    // A panel makes the typed text larger (a command from outside the tool).
    let mut large = d.clone();
    let NodeKind::Text(t) = &mut large.node_mut(id).unwrap().kind else { panic!("text") };
    edit::style_range(&mut t.runs, 0, 6, |s| s.size = 30.0);
    let (mut sel, p) = (Selection::default(), paint());
    sel.set([id]);
    tool.set_option("endTyping", &json!(true));
    tool.after_command(&cx(&large, &sel, &p));
    tool.anchor = 2;
    tool.caret = 8;
    history_step(&mut tool, &typed, id, "edit.undo");
    assert_eq!((tool.anchor, tool.caret), (2, 8));
    history_step(&mut tool, &before, id, "edit.undo");
    assert_eq!((tool.anchor, tool.caret), (5, 5));
}

/// The caret lands on character boundaries in multi-byte text.
#[test]
fn undo_and_redo_keep_the_caret_on_character_boundaries() {
    let (mut d, id, mut tool) = editing("café 🙂 ok");
    let before = d.clone();
    tool.caret = "café 🙂".len();
    tool.anchor = tool.caret;
    type_in(&mut tool, &mut d, "é🙂");
    assert_eq!(plain_of(&d, id), "café 🙂é🙂 ok");
    let after = d.clone();
    history_step(&mut tool, &before, id, "edit.undo");
    assert_eq!(tool.caret, "café 🙂".len());
    history_step(&mut tool, &after, id, "edit.redo");
    assert_eq!(tool.caret, "café 🙂é🙂".len());
}

/// Typing or deleting the same characters as the text next to it: Undo and Redo put the caret where
/// the tool made the change, not at the other end of the repeated characters.
#[test]
fn undo_and_redo_of_repeated_characters_find_the_tools_own_edit() {
    for (text, at, typed, undone, redone) in [("aaa", 0, "a", 0, 1), ("éé", 2, "é", 2, 4), ("ab ab", 3, "ab ", 3, 6)] {
        let (mut d, id, mut tool) = editing(text);
        let before = d.clone();
        tool.caret = at;
        tool.anchor = at;
        type_in(&mut tool, &mut d, typed);
        let after = d.clone();
        history_step(&mut tool, &before, id, "edit.undo");
        assert_eq!((tool.caret, tool.anchor), (undone, undone), "{text}: undo");
        history_step(&mut tool, &after, id, "edit.redo");
        assert_eq!((tool.caret, tool.anchor), (redone, redone), "{text}: redo");
    }
    // A deleted character next to the same character comes back with the caret after it.
    let (mut d, id, mut tool) = editing("aaa");
    let before = d.clone();
    tool.caret = 1;
    tool.anchor = 1;
    let snap = d.clone();
    let acts = key(&mut tool, &d, ToolKey::Backspace, Mods::default());
    apply(&mut d, &snap, &acts);
    assert_eq!(plain_of(&d, id), "aa");
    history_step(&mut tool, &before, id, "edit.undo");
    assert_eq!(tool.caret, 1);
    // Two steps whose texts are each other's: each Undo and Redo finds its own step.
    let (mut d, id, mut tool) = editing("aaa");
    let first = d.clone();
    type_in(&mut tool, &mut d, "a");
    let second = d.clone();
    key(&mut tool, &d, ToolKey::End, Mods::default());
    let snap = d.clone();
    let acts = key(&mut tool, &d, ToolKey::Backspace, Mods::default());
    apply(&mut d, &snap, &acts);
    let third = d.clone();
    assert_eq!(plain_of(&third, id), "aaa");
    for (to, what, at) in [(&second, "edit.undo", 4), (&first, "edit.undo", 0), (&second, "edit.redo", 1), (&third, "edit.redo", 3)] {
        history_step(&mut tool, to, id, what);
        assert_eq!(tool.caret, at, "{what} to {}", plain_of(to, id));
    }
    // A step from outside the tool after an Undo drops the undone step from Redo: Redo of the
    // outside step does not take the dropped step's place.
    let (mut d, id, mut tool) = editing("aaa");
    let first = d.clone();
    type_in(&mut tool, &mut d, "a");
    history_step(&mut tool, &first, id, "edit.undo");
    assert_eq!(tool.caret, 0);
    let mut appended = first.clone();
    let NodeKind::Text(t) = &mut appended.node_mut(id).unwrap().kind else { panic!("text") };
    edit::replace_range(&mut t.runs, 3, 3, "a");
    let (mut sel, p) = (Selection::default(), paint());
    sel.set([id]);
    assert_eq!(tool.after_command(&cx(&appended, &sel, &p)), vec![]);
    history_step(&mut tool, &first, id, "edit.undo");
    history_step(&mut tool, &appended, id, "edit.redo");
    assert_eq!(tool.caret, 4);
    // A command from outside the tool that leaves the text as it is (a query) keeps the undone
    // step for Redo.
    let (mut d, id, mut tool) = editing("aaa");
    let first = d.clone();
    type_in(&mut tool, &mut d, "a");
    let second = d.clone();
    history_step(&mut tool, &first, id, "edit.undo");
    let (mut sel, p) = (Selection::default(), paint());
    sel.set([id]);
    assert_eq!(tool.after_command(&cx(&first, &sel, &p)), vec![]);
    history_step(&mut tool, &second, id, "edit.redo");
    assert_eq!(tool.caret, 1);
    // Commands from outside the tool that repeat the change of a step the tool made are steps of
    // their own: Undo of the last one does not take back the tool's step.
    let (mut d, id, mut tool) = editing("aaa");
    let first = d.clone();
    type_in(&mut tool, &mut d, "a");
    let typed = d.clone();
    let (mut sel, p) = (Selection::default(), paint());
    sel.set([id]);
    tool.set_option("endTyping", &json!(true));
    let mut removed = typed.clone();
    let NodeKind::Text(t) = &mut removed.node_mut(id).unwrap().kind else { panic!("text") };
    edit::replace_range(&mut t.runs, 3, 4, "");
    assert_eq!(tool.after_command(&cx(&removed, &sel, &p)), vec![]);
    let mut appended = removed.clone();
    let NodeKind::Text(t) = &mut appended.node_mut(id).unwrap().kind else { panic!("text") };
    edit::replace_range(&mut t.runs, 3, 3, "a");
    assert_eq!(tool.after_command(&cx(&appended, &sel, &p)), vec![]);
    for (to, what, at) in [(&removed, "edit.undo", 3), (&typed, "edit.undo", 4), (&first, "edit.undo", 0), (&typed, "edit.redo", 1)] {
        history_step(&mut tool, to, id, what);
        assert_eq!(tool.caret, at, "{what} to {}", plain_of(to, id));
    }
    // A typing session that leaves the text as it was (a character typed and deleted again) does
    // not stop Undo of the step before it from finding where that step typed.
    let (mut d, id, mut tool) = editing("aaa");
    let first = d.clone();
    type_in(&mut tool, &mut d, "a");
    key(&mut tool, &d, ToolKey::End, Mods::default());
    // The session's previews each replace the text it started from.
    let session = d.clone();
    type_in(&mut tool, &mut d, "b");
    let acts = key(&mut tool, &d, ToolKey::Backspace, Mods::default());
    apply(&mut d, &session, &acts);
    assert_eq!(plain_of(&d, id), "aaaa");
    history_step(&mut tool, &d, id, "edit.undo");
    history_step(&mut tool, &first, id, "edit.undo");
    assert_eq!(tool.caret, 0);
}

#[test]
fn shift_arrows_select_and_typing_replaces() {
    let (d, _, mut tool) = editing("Hello world");
    key(&mut tool, &d, ToolKey::End, Mods::default());
    assert_eq!(tool.caret, 11);
    key(&mut tool, &d, ToolKey::Left, Mods { alt: true, ..SHIFT });
    assert_eq!(tool.sel(), (6, 11));
    let (sel, p) = (Selection::default(), paint());
    let acts = tool.text_input(&cx(&d, &sel, &p), "there");
    let Action::Preview(_, params) = acts.last().unwrap() else { panic!() };
    assert_eq!((params["start"].as_u64(), params["end"].as_u64()), (Some(6), Some(11)));
    assert_eq!(tool.caret, 11);
    assert_eq!(tool.sel(), (11, 11));
}

#[test]
fn word_and_line_navigation_keys() {
    let (d, _, mut tool) = editing("One two three");
    key(&mut tool, &d, ToolKey::Right, CMD);
    assert_eq!(tool.caret, 3);
    key(&mut tool, &d, ToolKey::Right, CMD);
    assert_eq!(tool.caret, 7);
    key(&mut tool, &d, ToolKey::Left, CMD);
    assert_eq!(tool.caret, 4);
    key(&mut tool, &d, ToolKey::End, SHIFT);
    assert_eq!(tool.sel(), (4, 13));
    // Left collapses a selection to its start.
    key(&mut tool, &d, ToolKey::Left, Mods::default());
    assert_eq!(tool.sel(), (4, 4));
    key(&mut tool, &d, ToolKey::Home, Mods::default());
    assert_eq!(tool.caret, 0);
    key(&mut tool, &d, ToolKey::End, CMD);
    assert_eq!(tool.caret, 13);
}

#[test]
fn up_down_move_between_lines() {
    let (d, _, mut tool) = editing("First line\nSecond line");
    tool.caret = 3;
    tool.anchor = 3;
    key(&mut tool, &d, ToolKey::Down, Mods::default());
    assert!(tool.caret > 11 && tool.caret < 16, "{}", tool.caret);
    key(&mut tool, &d, ToolKey::Up, Mods::default());
    assert_eq!(tool.caret, 3, "goal column kept");
    key(&mut tool, &d, ToolKey::Down, SHIFT);
    key(&mut tool, &d, ToolKey::Down, SHIFT);
    assert_eq!(tool.sel(), (3, 22));
}

#[test]
fn backspace_deletes_selection_or_word() {
    let (d, _, mut tool) = editing("Hello big world");
    tool.caret = 9;
    tool.anchor = 9;
    let acts = key(&mut tool, &d, ToolKey::Backspace, Mods { alt: true, ..Default::default() });
    let Action::Preview(_, params) = acts.last().unwrap() else { panic!() };
    assert_eq!((params["start"].as_u64(), params["end"].as_u64()), (Some(6), Some(9)));
    assert_eq!(tool.caret, 6);
}

/// Tab and Shift+Tab with the caret at the start of a list paragraph move it a level down or up
/// with one `text.setFormat` (one undo step), ending the typing first; at level 1 Shift+Tab and at
/// level 9 Tab do nothing. Anywhere else Tab inserts a tab: in the middle or at the end of a list
/// paragraph, with characters selected, and in a paragraph in no list.
#[test]
fn tab_at_the_start_of_a_list_paragraph_changes_its_level() {
    use vectorcraft_doc::text::{Bullet, ParaList};
    let (mut d, id, mut tool) = editing("One\nTwo\nThree");
    let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("text") };
    let dot = |level| vectorcraft_doc::ParaStyle { list: Some(ParaList::bulleted(Bullet::Dot).at_level(level)), ..Default::default() };
    t.set_paragraph_styles(vec![dot(1), dot(9), vectorcraft_doc::ParaStyle::default()]);
    let press = |tool: &mut TypeTool, at: (usize, usize), mods: Mods| {
        (tool.anchor, tool.caret) = at;
        key(tool, &d, ToolKey::Tab, mods)
    };
    let level = |acts: &[Action]| match acts {
        [Action::Exec(cmd, p)] if cmd == "text.setFormat" => {
            assert_eq!((p["id"].as_u64(), p["end"].as_u64()), (Some(id.0), p["start"].as_u64()));
            assert_eq!(p["typeSelection"], true);
            (p["start"].as_u64(), p["listLevel"].as_i64())
        }
        other => panic!("not a level change: {other:?}"),
    };
    assert_eq!(level(&press(&mut tool, (0, 0), Mods::default())), (Some(0), Some(2)));
    assert_eq!(level(&press(&mut tool, (4, 4), SHIFT)), (Some(4), Some(8)));
    assert!(press(&mut tool, (0, 0), SHIFT).is_empty(), "Shift+Tab at level 1 does nothing");
    assert!(press(&mut tool, (4, 4), Mods::default()).is_empty(), "Tab at level 9 does nothing");
    let inserts_tab = |acts: &[Action], at: u64| {
        acts.iter().any(
            |a| matches!(a, Action::Preview(cmd, p) if cmd == "text.editRange" && p["start"].as_u64() == Some(at) && p["runs"][0]["text"] == "\t"),
        )
    };
    for (at, why) in [((1, 1), "mid-item"), ((3, 3), "at the item's end"), ((0, 2), "with characters selected"), ((8, 8), "in no list")] {
        let mut fresh = TypeTool::new("type");
        fresh.start_editing(id, 0);
        let acts = press(&mut fresh, at, Mods::default());
        assert!(inserts_tab(&acts, at.0 as u64), "{why}: {acts:?}");
    }
    // While typing, Tab at the start of a list paragraph ends the typing first.
    let mut typing = TypeTool::new("type");
    typing.start_editing(id, 3);
    let snapshot = d.clone();
    let mut after = d.clone();
    let acts = typing.text_input(&cx(&d, &Selection::default(), &paint()), "!");
    apply(&mut after, &snapshot, &acts);
    // Tab at level 9 does nothing, and the typing goes on as one undo step.
    (typing.anchor, typing.caret) = (5, 5);
    let acts = typing.key(&cx(&after, &Selection::default(), &paint()), ToolKey::Tab, Mods::default());
    assert!(acts.is_empty() && typing.typing.is_some(), "Tab at level 9 while typing: {acts:?}");
    let acts = {
        (typing.anchor, typing.caret) = (5, 5);
        typing.key(&cx(&after, &Selection::default(), &paint()), ToolKey::Tab, SHIFT)
    };
    assert_eq!(acts.first(), Some(&Action::Commit));
    assert!(matches!(&acts[1..], [Action::Exec(cmd, p)] if cmd == "text.setFormat" && p["listLevel"] == 8 && p["start"] == 5), "{acts:?}");
}

/// In a threaded frame, the start of the frame is the start of a list paragraph only when the
/// frames before it end with a paragraph break: Tab there in a paragraph that goes on from the
/// frame before inserts a tab, and Tab after the paragraph's end changes the next one's level.
#[test]
fn tab_at_the_start_of_a_threaded_frame_changes_a_level_only_at_a_paragraph_start() {
    use vectorcraft_doc::text::{Bullet, ParaList};
    let dot = vectorcraft_doc::ParaStyle { list: Some(ParaList::bulleted(Bullet::Dot)), ..Default::default() };
    let threaded = |first: &str, second: &str| {
        let (mut d, a) = doc_with_text(first);
        let l = d.layers[0].id;
        let b = d.alloc_id();
        let mut t = TextObject::point(Point::new(100.0, 300.0), second, CharStyle { size: 20.0, ..Default::default() });
        t.set_paragraph_styles(vec![dot.clone(); second.matches('\n').count() + 1]);
        let NodeKind::Text(head) = &d.node(a).unwrap().kind else { panic!("text") };
        t.first_para_continues = vectorcraft_text::thread::continued(&[head, &t])[1];
        d.insert(Some(l), 0, Node::new(b, NodeKind::Text(Box::new(t)))).unwrap();
        let NodeKind::Text(t) = &mut d.node_mut(a).unwrap().kind else { panic!("text") };
        t.set_paragraph_styles(vec![dot.clone(); first.matches('\n').count() + 1]);
        d.text_threads.push(vec![a, b]);
        let mut tool = TypeTool::new("type");
        tool.start_editing(b, 0);
        (d, b, tool)
    };
    let level_change = |acts: &[Action]| matches!(acts, [Action::Exec(cmd, p)] if cmd == "text.setFormat" && p["listLevel"] == 2);
    let inserts_tab =
        |acts: &[Action]| acts.iter().any(|a| matches!(a, Action::Preview(cmd, p) if cmd == "text.editRange" && p["runs"][0]["text"] == "\t"));
    // "Two" goes on from the first frame: Tab at the frame's start inserts a tab, and Tab at the
    // start of "Three" changes its level.
    let (d, _, mut tool) = threaded("One\nTw", "o\nThree");
    let acts = key(&mut tool, &d, ToolKey::Tab, Mods::default());
    assert!(inserts_tab(&acts), "mid-paragraph: {acts:?}");
    let (d, _, mut tool) = threaded("One\nTw", "o\nThree");
    (tool.anchor, tool.caret) = (2, 2);
    let acts = key(&mut tool, &d, ToolKey::Tab, Mods::default());
    assert!(level_change(&acts), "at the next paragraph: {acts:?}");
    // A frame after a paragraph break, or after frames with no text, starts a paragraph.
    for first in ["One\n", ""] {
        let (d, _, mut tool) = threaded(first, "Two");
        let acts = key(&mut tool, &d, ToolKey::Tab, Mods::default());
        assert!(level_change(&acts), "after {first:?}: {acts:?}");
    }
}

#[test]
fn double_and_triple_click_select_word_and_paragraph() {
    let (d, id, mut tool) = editing("Alpha beta\ngamma");
    let (sel, p) = (Selection::default(), paint());
    let t = TypeTool::text(&cx(&d, &sel, &p), id).unwrap().clone();
    let lay = vectorcraft_text::layout(FontDb::global(), &t);
    let (top, bot) = vectorcraft_text::caret_position(&lay, 7);
    let at = t.xf * top.midpoint(bot);
    let c = cx(&d, &sel, &p);
    for k in [PointerKind::Down, PointerKind::Up, PointerKind::Down, PointerKind::Up, PointerKind::DoubleClick] {
        tool.pointer(&c, &PointerEvent::new(k, at.x, at.y));
    }
    assert_eq!(tool.sel(), (6, 10), "word");
    tool.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
    tool.pointer(&c, &PointerEvent::new(PointerKind::Up, at.x, at.y));
    assert_eq!(tool.sel(), (0, 10), "paragraph");
}

/// While editing with no text selected the caret is its own overlay, which the canvas blinks
/// (#6406), at the caret's place; with text selected there is none.
#[test]
fn the_caret_is_an_overlay_of_its_own() {
    let (d, id, mut tool) = editing("Blink");
    let (sel, p) = (Selection::default(), paint());
    let c = cx(&d, &sel, &p);
    let t = TypeTool::text(&c, id).unwrap().clone();
    let lay = vectorcraft_text::layout(FontDb::global(), &t);
    let (top, bot) = vectorcraft_text::caret_position(&lay, tool.sel().0);
    let o = tool.overlays(&c);
    let carets: Vec<_> = o.iter().filter(|o| matches!(o, Overlay::TextCaret { .. })).collect();
    assert_eq!(carets, [&Overlay::TextCaret { a: t.xf * top, b: t.xf * bot, dashed: false, at: 0 }], "{o:?}");
    assert!(!o.iter().any(|o| matches!(o, Overlay::Line { color: [0, 0, 0], .. })), "no black line besides it: {o:?}");
    let (a, b) = (t.xf * top.midpoint(bot), {
        let (p, q) = vectorcraft_text::caret_position(&lay, 3);
        t.xf * p.midpoint(q)
    });
    tool.pointer(&c, &PointerEvent::new(PointerKind::Down, a.x + 0.1, a.y));
    tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, b.x + 0.1, b.y));
    tool.pointer(&c, &PointerEvent::new(PointerKind::Up, b.x + 0.1, b.y));
    assert!(!tool.overlays(&c).iter().any(|o| matches!(o, Overlay::TextCaret { .. })), "a selection has no caret");
}

/// #16833: the logical caret can move into overset area text, but it has no visible segment there.
#[test]
fn an_overset_area_text_caret_is_hidden_until_it_returns_to_visible_text() {
    use craft_geom::{Affine, PathData};

    let text = "Visible\nOverset";
    let (mut d, id, mut tool) = editing(text);
    let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("text fixture") };
    t.xf = Affine::IDENTITY;
    t.kind = TextKind::Area { frame: PathData::from_bezpath(&Rect::new(0.0, 0.0, 200.0, 500.0).to_path(0.1)) };
    let full = vectorcraft_text::layout(FontDb::global(), t);
    assert_eq!(full.lines.len(), 2, "setup: both paragraphs fit the tall frame");
    let bottom = |i: usize| full.lines[i].baseline + full.lines[i].descent;
    let height = (bottom(0) + bottom(1)) * 0.5;
    t.kind = TextKind::Area { frame: PathData::from_bezpath(&Rect::new(0.0, 0.0, 200.0, height).to_path(0.1)) };
    let visible = vectorcraft_text::layout(FontDb::global(), t);
    assert!(visible.overflow, "setup: second paragraph is overset");
    assert_eq!(visible.lines.len(), 1, "setup: first paragraph remains visible");
    let end = visible.lines[0].end;
    assert_eq!(end, "Visible".len(), "setup: exact visible byte boundary");

    let (sel, p) = (Selection::default(), paint());
    let c = cx(&d, &sel, &p);
    tool.start_editing(id, end);
    let has_caret = |tool: &TypeTool| tool.overlays(&c).iter().any(|o| matches!(o, Overlay::TextCaret { .. }));
    assert!(has_caret(&tool), "the visible line's end still has a caret");

    tool.key(&c, ToolKey::Right, Mods::default());
    assert_eq!(tool.sel(), (end + 1, end + 1), "logical caret moves into the hidden paragraph");
    assert!(!has_caret(&tool), "no visual caret belongs to an overset position");

    tool.key(&c, ToolKey::Right, Mods::default());
    assert_eq!(tool.sel(), (end + 2, end + 2));
    assert!(!has_caret(&tool), "the caret remains hidden while moving through overset text");

    tool.key(&c, ToolKey::Left, Mods::default());
    tool.key(&c, ToolKey::Left, Mods::default());
    assert_eq!(tool.sel(), (end, end));
    assert!(has_caret(&tool), "returning to the last visible byte shows the caret again");
}

/// A frame that fits the first of two laid-out lines, but not the second one.
fn one_line_area(text: &str) -> (Document, NodeId, TypeTool) {
    let (mut d, id, tool) = editing(text);
    let t = text_mut(&mut d, id);
    t.xf = craft_geom::Affine::IDENTITY;
    t.kind = area_kind(200.0, 500.0);
    let full = vectorcraft_text::layout(FontDb::global(), t);
    assert_eq!(full.lines.len(), 2, "setup: both lines fit the tall frame");
    let bottom = |i: usize| full.lines[i].baseline + full.lines[i].descent;
    t.kind = area_kind(200.0, (bottom(0) + bottom(1)) * 0.5);
    (d, id, tool)
}

fn shows_text_caret(tool: &TypeTool, context: &ToolContext) -> bool {
    tool.overlays(context).iter().any(|o| matches!(o, Overlay::TextCaret { .. }))
}

/// #16833: unlike a paragraph return, a soft return is included in the last visible line.
#[test]
fn an_overset_caret_hides_at_the_offset_after_a_soft_return() {
    let text = "Visible\u{2028}Overset";
    let (mut d, id, mut tool) = one_line_area(text);
    let visible = vectorcraft_text::layout(FontDb::global(), text_mut(&mut d, id));
    assert!(visible.overflow);
    assert_eq!(visible.lines.len(), 1);
    let before = "Visible".len();
    let after = "Visible\u{2028}".len();
    assert_eq!(visible.lines[0].end, after, "the line includes its soft return");

    let (sel, p) = (Selection::default(), paint());
    let c = cx(&d, &sel, &p);
    tool.start_editing(id, before - 1);
    tool.key(&c, ToolKey::Down, Mods::default());
    assert_eq!(tool.sel(), (before, before), "Down stays before the soft return when no line follows");
    assert!(shows_text_caret(&tool, &c), "Down keeps the visible caret");
    tool.start_editing(id, before - 1);
    tool.key(&c, ToolKey::End, Mods::default());
    assert_eq!(tool.sel(), (before, before), "End stops before the soft return on the visible line");
    assert!(shows_text_caret(&tool, &c), "the caret before the soft return is visible");
    tool.key(&c, ToolKey::Right, Mods::default());
    assert_eq!(tool.sel(), (after, after));
    assert!(!shows_text_caret(&tool, &c), "the caret after the soft return is overset");
    for key in [ToolKey::Down, ToolKey::End] {
        for mods in [Mods::default(), SHIFT] {
            tool.key(&c, key, mods);
            assert_eq!(tool.sel(), (after, after), "{key:?} must not step back from the overset offset, even with Shift");
            assert!(!shows_text_caret(&tool, &c), "the caret remains overset");
        }
    }
    tool.key(&c, ToolKey::Left, Mods::default());
    assert_eq!(tool.sel(), (before, before));
    assert!(shows_text_caret(&tool, &c), "Left restores visibility");
}

/// #16833: a soft-return boundary remains visible when the story has another frame.
#[test]
fn the_caret_after_a_soft_return_stays_visible_before_the_next_frame() {
    for text in ["Visible\u{2028}", "Visible\u{2028}\n"] {
        let (mut d, id, mut tool) = editing(text);
        let t = text_mut(&mut d, id);
        t.xf = craft_geom::Affine::IDENTITY;
        t.kind = area_kind(200.0, 500.0);
        let full = vectorcraft_text::layout(FontDb::global(), t);
        assert!(full.lines.len() >= 2, "setup: the soft-return continuation fits in the tall frame");
        let bottom = |i: usize| full.lines[i].baseline + full.lines[i].descent;
        t.kind = area_kind(200.0, (bottom(0) + bottom(1)) * 0.5);
        let laid = vectorcraft_text::layout(FontDb::global(), t);
        let after = "Visible\u{2028}".len();
        assert!(laid.overflow, "setup: the soft-return continuation does not fit");
        assert_eq!(laid.lines.len(), 1);
        assert_eq!(laid.lines[0].end, after);

        let (sel, p) = (Selection::default(), paint());
        {
            let c = cx(&d, &sel, &p);
            tool.start_editing(id, after);
            assert!(!shows_text_caret(&tool, &c), "the last frame has no visible continuation");
            tool.start_editing(id, text.len());
            assert!(!shows_text_caret(&tool, &c), "the end of the overflowing last frame is hidden");
        }

        let layer = d.layers[0].id;
        let next = d.alloc_id();
        let mut t = TextObject::point(Point::new(300.0, 100.0), "Next", CharStyle { size: 20.0, ..Default::default() });
        t.kind = area_kind(200.0, 500.0);
        d.insert(Some(layer), 0, Node::new(next, NodeKind::Text(Box::new(t)))).unwrap();
        d.text_threads.push(vec![id, next]);
        assert_eq!(d.story_of(id), vec![id, next]);
        let c = cx(&d, &sel, &p);
        tool.start_editing(id, "Visible".len() - 1);
        tool.key(&c, ToolKey::End, Mods::default());
        assert_eq!(tool.sel(), ("Visible".len(), "Visible".len()), "End stays before the soft return");
        assert!(shows_text_caret(&tool, &c));
        tool.start_editing(id, "Visible".len());
        tool.key(&c, ToolKey::Right, Mods::default());
        assert_eq!(tool.sel(), (after, after));
        assert!(shows_text_caret(&tool, &c), "the boundary before a following frame remains visible");
        tool.start_editing(id, text.len());
        assert!(shows_text_caret(&tool, &c), "the end of a non-last frame remains visible");
    }
}

/// #16833: a visible empty continuation line has a caret, even if a later paragraph is overset.
#[test]
fn a_placed_empty_soft_return_continuation_keeps_its_caret() {
    let text = "Visible\u{2028}\nOverset";
    let (mut d, id, mut tool) = editing(text);
    let t = text_mut(&mut d, id);
    t.xf = craft_geom::Affine::IDENTITY;
    t.kind = area_kind(200.0, 500.0);
    let full = vectorcraft_text::layout(FontDb::global(), t);
    assert_eq!(full.lines.len(), 3, "setup: all three lines fit");
    let bottom = |i: usize| full.lines[i].baseline + full.lines[i].descent;
    t.kind = area_kind(200.0, (bottom(1) + bottom(2)) * 0.5);
    let visible = vectorcraft_text::layout(FontDb::global(), t);
    let at = "Visible\u{2028}".len();
    assert!(visible.overflow, "setup: the third line is overset");
    assert_eq!(visible.lines.len(), 2);
    assert_eq!((visible.lines[1].start, visible.lines[1].end), (at, at));
    assert_eq!(visible.line_of(at), 1);

    let (sel, p) = (Selection::default(), paint());
    let c = cx(&d, &sel, &p);
    tool.start_editing(id, at);
    tool.key(&c, ToolKey::End, Mods::default());
    assert_eq!(tool.sel(), (at, at), "End stays on the placed empty continuation");
    assert!(shows_text_caret(&tool, &c), "the empty line is still visible");
    tool.key(&c, ToolKey::Down, Mods::default());
    assert_eq!(tool.sel(), (at, at), "Down stays on the placed empty continuation");
    assert!(shows_text_caret(&tool, &c));
    tool.key(&c, ToolKey::Right, Mods::default());
    assert_eq!(tool.sel(), (at + 1, at + 1));
    assert!(!shows_text_caret(&tool, &c), "the next paragraph is overset");
    tool.key(&c, ToolKey::Left, Mods::default());
    assert_eq!(tool.sel(), (at, at));
    assert!(shows_text_caret(&tool, &c), "Left restores the caret on the empty line");
}

/// #16833: a missing empty last paragraph is beyond the frame even without the overflow flag.
#[test]
fn a_return_at_the_end_of_a_full_unthreaded_frame_hides_the_caret() {
    let text = "Visible\n";
    let (mut d, id, mut tool) = one_line_area(text);
    let visible = vectorcraft_text::layout(FontDb::global(), text_mut(&mut d, id));
    assert!(!visible.overflow, "the empty last paragraph has no characters to overflow");
    assert_eq!(visible.lines.len(), 1);
    let before = "Visible".len();
    let after = text.len();
    assert_eq!(visible.lines[0].end, before);

    let (sel, p) = (Selection::default(), paint());
    {
        let c = cx(&d, &sel, &p);
        tool.start_editing(id, before);
        assert!(shows_text_caret(&tool, &c));
        tool.key(&c, ToolKey::Right, Mods::default());
        assert_eq!(tool.sel(), (after, after));
        assert!(!shows_text_caret(&tool, &c), "the caret is beyond the frame");
        tool.key(&c, ToolKey::Left, Mods::default());
        assert_eq!(tool.sel(), (before, before));
        assert!(shows_text_caret(&tool, &c));
    }

    // A following frame is not a terminal overset paragraph.
    let layer = d.layers[0].id;
    let next = d.alloc_id();
    let mut t = TextObject::point(Point::new(300.0, 100.0), "", CharStyle { size: 20.0, ..Default::default() });
    t.kind = area_kind(200.0, 500.0);
    d.insert(Some(layer), 0, Node::new(next, NodeKind::Text(Box::new(t)))).unwrap();
    d.text_threads.push(vec![id, next]);
    {
        let c = cx(&d, &sel, &p);
        tool.start_editing(id, after);
        assert!(shows_text_caret(&tool, &c), "the frame has a following frame");
    }

    // In a terminal frame with room for the empty paragraph, its caret remains visible.
    d.text_threads.clear();
    let t = text_mut(&mut d, id);
    t.kind = area_kind(200.0, 500.0);
    let full = vectorcraft_text::layout(FontDb::global(), t);
    assert_eq!(full.lines.len(), 2);
    assert_eq!(full.lines[1].end, after);
    let c = cx(&d, &sel, &p);
    tool.start_editing(id, after);
    assert!(shows_text_caret(&tool, &c));
}

/// On a path the marks of a split caret and the direction tick are turned with the type.
#[test]
fn a_split_caret_on_a_turned_path_draws_both_marks_and_the_tick() {
    let s = "abc שלום";
    let at = s.find('ש').unwrap();
    let (mut d, id) = doc_with_text(s);
    let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("text") };
    // Straight down the page: letters lean on their sides, and right to left runs up.
    let down = craft_geom::Line::new((0.0, 0.0), (0.0, 300.0)).to_path(0.1);
    t.kind = TextKind::OnPath { path: craft_geom::PathData::from_bezpath(&down), start: 0.0, end: None };
    let mut tool = TypeTool::new("type");
    tool.start_editing(id, 0);
    (tool.anchor, tool.caret) = (at, at);
    let (sel, p) = (Selection::default(), paint());
    let marks: Vec<_> = tool
        .overlays(&cx(&d, &sel, &p))
        .into_iter()
        .filter_map(|o| if let Overlay::TextCaret { a, b, dashed, at } = o { Some((a, b, dashed, at)) } else { None })
        .collect();
    let [(top, bottom, false, _), (other_top, other_bottom, true, _), (tick, tip, false, _)] = marks[..] else {
        panic!("the caret, the second mark and the tick: {marks:?}")
    };
    assert_eq!(marks.iter().map(|m| m.3).collect::<Vec<_>>(), [at; 3]);
    for (a, b) in [(top, bottom), (other_top, other_bottom)] {
        assert!((a.y - b.y).abs() < 1e-6 && a.x > b.x, "a mark lies across the path: {a:?} {b:?}");
    }
    assert!(other_top.y + 1.0 < top.y, "the second mark stands before the Hebrew, the caret past it");
    assert!(tick == top && (tip.x - tick.x).abs() < 1e-6 && tip.y < tick.y, "the tick points back along the path");
}

#[test]
fn drag_selects_and_overlay_highlights() {
    let (d, id, mut tool) = editing("Select me please");
    let (sel, p) = (Selection::default(), paint());
    let c = cx(&d, &sel, &p);
    let t = TypeTool::text(&c, id).unwrap().clone();
    let lay = vectorcraft_text::layout(FontDb::global(), &t);
    let pt = |b: usize| {
        let (a, bb) = vectorcraft_text::caret_position(&lay, b);
        t.xf * a.midpoint(bb)
    };
    let (a, b) = (pt(7), pt(9));
    tool.pointer(&c, &PointerEvent::new(PointerKind::Down, a.x + 0.1, a.y));
    assert!(tool.busy());
    tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, b.x + 0.1, b.y));
    tool.pointer(&c, &PointerEvent::new(PointerKind::Up, b.x + 0.1, b.y));
    assert_eq!(tool.sel(), (7, 9));
    let o = tool.overlays(&c);
    assert!(o.iter().any(|o| matches!(o, Overlay::TextSelection { .. })));
    let opts = tool.options();
    assert_eq!((opts["start"].as_u64(), opts["end"].as_u64()), (Some(7), Some(9)));
}

#[test]
fn a_drag_across_type_not_being_edited_selects_its_text() {
    let (d, id) = doc_with_text("Select me please");
    let mut tool = TypeTool::new("type");
    let (sel, p) = (Selection::default(), paint());
    let c = cx(&d, &sel, &p);
    let t = TypeTool::text(&c, id).unwrap().clone();
    let lay = vectorcraft_text::layout(FontDb::global(), &t);
    let pt = |b: usize| {
        let (a, bb) = vectorcraft_text::caret_position(&lay, b);
        t.xf * a.midpoint(bb)
    };
    let (a, b) = (pt(7), pt(9));
    // The press starts editing the type and the drag selects, in one gesture.
    let out = tool.pointer(&c, &PointerEvent::new(PointerKind::Down, a.x + 0.1, a.y));
    assert!(out.contains(&Action::Exec("select.set".into(), json!({"ids": [id.0]}))));
    tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, b.x + 0.1, b.y));
    tool.pointer(&c, &PointerEvent::new(PointerKind::Up, b.x + 0.1, b.y));
    assert_eq!(tool.editing, Some(id));
    assert_eq!(tool.sel(), (7, 9));
    // A plain click still just places the caret.
    let mut tool = TypeTool::new("type");
    tool.pointer(&c, &PointerEvent::new(PointerKind::Down, a.x + 0.1, a.y));
    tool.pointer(&c, &PointerEvent::new(PointerKind::Up, a.x + 0.1, a.y));
    assert_eq!((tool.editing, tool.sel()), (Some(id), (7, 7)));
}

#[test]
fn a_dropped_press_keeps_the_type_in_editing() {
    let (d, id, mut tool) = editing("Hello world");
    let (sel, p) = (Selection::default(), paint());
    let c = cx(&d, &sel, &p);
    let t = TypeTool::text(&c, id).unwrap().clone();
    let lay = vectorcraft_text::layout(FontDb::global(), &t);
    let pt = |i: usize| {
        let (a, b) = vectorcraft_text::caret_position(&lay, i);
        t.xf * a.midpoint(b)
    };
    let (at, to) = (pt(3), pt(7));
    tool.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x + 0.1, at.y));
    tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, to.x + 0.1, to.y));
    assert!(tool.busy());
    assert_eq!(tool.sel(), (3, 7));
    // The press is dropped: the caret and selection are as they were before it.
    let out = tool.drop_press(&c);
    assert!(!out.iter().any(|a| matches!(a, Action::SwitchTool(_))));
    assert!(!tool.busy());
    assert_eq!((tool.editing, tool.sel()), (Some(id), (0, 0)));
    // The dropped press does not count toward a double or triple click.
    assert_eq!(tool.clicks, (None, 0));
    tool.pointer(&c, &PointerEvent::new(PointerKind::Up, at.x + 0.1, at.y));
    assert_eq!((tool.editing, tool.sel()), (Some(id), (0, 0)));
    // A Shift-press that extends the selection, dropped, leaves the caret where a click put it.
    tool.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x + 0.1, at.y));
    tool.pointer(&c, &PointerEvent::new(PointerKind::Up, at.x + 0.1, at.y));
    assert_eq!(tool.sel(), (3, 3));
    tool.pointer(&c, &PointerEvent { mods: SHIFT, ..PointerEvent::new(PointerKind::Down, to.x + 0.1, to.y) });
    assert_eq!(tool.sel(), (3, 7));
    tool.drop_press(&c);
    assert_eq!((tool.editing, tool.sel()), (Some(id), (3, 3)));
}

#[test]
fn a_dropped_press_on_other_type_restores_the_edit_target_and_selection() {
    let (mut d, first, mut tool) = editing("First text");
    let second = d.alloc_id();
    let text = TextObject::point(Point::new(300.0, 100.0), "Second text", CharStyle { size: 20.0, ..Default::default() });
    d.insert(Some(d.layers[0].id), 1, Node::new(second, NodeKind::Text(Box::new(text)))).unwrap();
    tool.fresh = Some(first);
    tool.caret = 5;
    tool.anchor = 2;
    let (mut selection, p) = (Selection::default(), paint());
    selection.set([first]);
    let c = cx(&d, &selection, &p);
    let target = TypeTool::text(&c, second).unwrap();
    let layout = vectorcraft_text::layout(FontDb::global(), target);
    let (a, b) = vectorcraft_text::caret_position(&layout, 3);
    let at = target.xf * a.midpoint(b);
    let down = tool.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x + 0.1, at.y));
    assert!(down.contains(&Action::Exec("select.set".into(), json!({"ids": [second.0]}))));
    assert_eq!(tool.editing, Some(second));
    selection.set([second]);
    let c = cx(&d, &selection, &p);
    let dropped = tool.drop_press(&c);
    assert!(dropped.is_empty());
    assert_eq!((tool.editing, tool.caret, tool.anchor), (Some(first), 5, 2));
    assert!(tool.pointer(&c, &PointerEvent::new(PointerKind::Up, at.x + 0.1, at.y)).is_empty());
    assert_eq!(tool.editing, Some(first));
    selection.set([first]);
    let typed = tool.text_input(&cx(&d, &selection, &p), "!");
    assert!(typed.iter().any(|action| matches!(action, Action::Preview(_, params) if params["id"] == first.0)));
    let NodeKind::Text(first_text) = &mut d.node_mut(first).unwrap().kind else { panic!("text fixture") };
    first_text.runs.clear();
    let ended = tool.finish(&cx(&d, &selection, &p));
    assert!(ended.contains(&Action::Exec("text.discardEmpty".into(), json!({"id": first.0}))));
}

#[test]
fn a_dropped_press_does_not_reselect_discarded_empty_type() {
    let (mut d, first, mut tool) = editing("");
    tool.fresh = Some(first);
    let second = d.alloc_id();
    let text = TextObject::point(Point::new(300.0, 100.0), "Second text", CharStyle { size: 20.0, ..Default::default() });
    d.insert(Some(d.layers[0].id), 1, Node::new(second, NodeKind::Text(Box::new(text)))).unwrap();
    let (mut selection, p) = (Selection::default(), paint());
    selection.set([first]);
    let c = cx(&d, &selection, &p);
    let target = TypeTool::text(&c, second).unwrap();
    let layout = vectorcraft_text::layout(FontDb::global(), target);
    let (a, b) = vectorcraft_text::caret_position(&layout, 3);
    let at = target.xf * a.midpoint(b);
    let down = tool.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x + 0.1, at.y));
    assert!(down.contains(&Action::Exec("text.discardEmpty".into(), json!({"id": first.0}))));
    d.remove(first).unwrap();
    selection.set([second]);
    let dropped = tool.drop_press(&cx(&d, &selection, &p));
    assert!(dropped.is_empty());
    assert_eq!(tool.editing, None);
}

#[test]
fn select_all_and_styled_paste() {
    let (d, _, mut tool) = editing("abc");
    tool.set_option("selectAll", &json!(true));
    let (sel, p) = (Selection::default(), paint());
    let c = cx(&d, &sel, &p);
    tool.key(&c, ToolKey::Right, SHIFT);
    assert_eq!(tool.sel(), (0, 3));
    let big = TextRun { text: "XY".into(), style: CharStyle { size: 40.0, ..Default::default() }, inline: None };
    tool.set_option("copy", &serde_json::to_value(vec![big.clone()]).unwrap());
    let acts = tool.text_input(&c, "XY");
    let Action::Preview(_, params) = acts.last().unwrap() else { panic!() };
    let runs: Vec<TextRun> = serde_json::from_value(params["runs"].clone()).unwrap();
    assert_eq!(runs, vec![big]);
}

#[test]
fn a_styled_paste_over_the_same_text_takes_its_formatting() {
    let (d, _, mut tool) = editing("abc");
    tool.caret = 2;
    tool.anchor = 1;
    let (sel, p) = (Selection::default(), paint());
    let c = cx(&d, &sel, &p);
    let big = TextRun { text: "b".into(), style: CharStyle { size: 40.0, ..Default::default() }, inline: None };
    tool.set_option("copy", &json!(vec![big.clone()]));
    let acts = tool.text_input(&c, "b");
    let Action::Preview(_, params) = acts.last().unwrap() else { panic!() };
    assert_eq!((params["start"].as_u64(), params["end"].as_u64()), (Some(1), Some(2)));
    assert_eq!(serde_json::from_value::<Vec<TextRun>>(params["runs"].clone()).unwrap(), vec![big]);
}

/// Copied type marked as the clipboard's is pasted with `text.paste`. The caret moves once the
/// command has run, and stays where it was when the command failed.
#[test]
fn a_paste_that_brings_resources_moves_the_caret_once_it_has_run() {
    let (mut d, id, mut tool) = editing("abc");
    tool.caret = 2;
    tool.anchor = 1;
    let before = d.clone();
    let (sel, p) = (Selection::default(), paint());
    let copy = json!({"runs": [TextRun::new("xyz", CharStyle::default())], "clipboard": true});
    assert_eq!(tool.check_option("copy", &copy), Ok(()));
    assert!(tool.check_option("copy", &json!({"runs": [], "clipboard": 1})).is_err());
    tool.set_option("copy", &copy);
    let acts = tool.text_input(&cx(&before, &sel, &p), "xyz");
    let [Action::Exec(cmd, params), Action::Notify(what)] = &acts[..] else { panic!("{acts:?}") };
    assert_eq!((cmd.as_str(), params), ("text.paste", &json!({"id": id.0, "start": 1, "end": 2, "clear": []})));
    assert_eq!(what, "text.paste");
    // The typing the tool commits first draws the type too, and moves nothing.
    tool.drew(&cx(&before, &sel, &p), id);
    assert_eq!((tool.anchor, tool.caret), (1, 2));

    // The paste failed and the option is set again: nothing is on its way any more.
    tool.set_option("copy", &json!([]));
    tool.notify(&cx(&before, &sel, &p), "text.paste");
    assert_eq!((tool.anchor, tool.caret), (1, 2));

    tool.set_option("copy", &copy);
    tool.text_input(&cx(&before, &sel, &p), "xyz");
    let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("not type") };
    edit::replace_text(t, 1, 2, "xyz", None);
    tool.notify(&cx(&d, &sel, &p), "text.paste");
    assert_eq!((tool.anchor, tool.caret), (4, 4));
}

/// The tool tells what it would insert only while it edits type: with none edited it inserts nothing.
#[test]
fn text_is_inserted_only_in_edited_type() {
    let (d, _, mut tool) = editing("abc");
    let (sel, p) = (Selection::default(), paint());
    let cx = cx(&d, &sel, &p);
    assert_eq!(tool.text_as_inserted(&cx, "x").as_deref(), Some("x"));
    tool.edit_none();
    assert_eq!(tool.text_as_inserted(&cx, "x"), None);
    assert!(tool.text_input(&cx, "x").is_empty());
}

/// The answers beside the copied type go to `text.paste` with the characters, and keys that answer nothing are refused.
#[test]
fn a_paste_that_brings_resources_passes_the_answers_on() {
    let (d, id, mut tool) = editing("abc");
    tool.caret = 2;
    tool.anchor = 1;
    let (sel, p) = (Selection::default(), paint());
    let copy = |clipboard: Value| json!({"runs": [TextRun::new("xyz", CharStyle::default())], "clipboard": clipboard});
    let answers = json!({"swatchConflict": {"Brand": "add"}, "profileMismatch": "convert"});
    assert_eq!(tool.check_option("copy", &copy(answers.clone())), Ok(()));
    for taken in [
        json!({"swatchConflict": "merge", "profileMismatch": "preserveNumbers"}),
        json!({"swatchConflict": null, "profileMismatch": {"rgb": "convert", "cmyk": "preserveNumbers"}}),
        json!({}),
        json!(true),
        json!(false),
    ] {
        assert_eq!(tool.check_option("copy", &copy(taken.clone())), Ok(()), "{taken}");
    }
    for refused in [
        json!({"end": 0}),
        json!({"end": null}),
        json!({"swatchConflict": true}),
        json!({"swatchConflict": "convert"}),
        json!({"swatchConflict": {"Brand": 1}}),
        json!({"profileMismatch": 42}),
        json!({"profileMismatch": "merge"}),
        json!({"profileMismatch": {"rgb": null}}),
        json!({"profileMismatch": {"lab": "convert"}}),
    ] {
        let error = tool.check_option("copy", &copy(refused.clone())).unwrap_err();
        assert!(error.contains("swatchConflict?, profileMismatch?"), "{refused}: {error}");
    }
    tool.set_option("copy", &copy(answers));
    let acts = tool.text_input(&cx(&d, &sel, &p), "xyz");
    let [Action::Exec(cmd, params), Action::Notify(_)] = &acts[..] else { panic!("{acts:?}") };
    assert_eq!(cmd, "text.paste");
    let expected = json!({"id": id.0, "start": 1, "end": 2, "clear": [], "swatchConflict": {"Brand": "add"}, "profileMismatch": "convert"});
    assert_eq!(params, &expected);
}

#[test]
fn insert_font_applies_only_to_the_next_text_input() {
    let (mut d, id, mut tool) = editing("abc");
    let snapshot = d.clone();
    let (sel, p) = (Selection::default(), paint());
    let own = TypeTool::text(&cx(&d, &sel, &p), id).unwrap().runs[0].style.clone();
    tool.set_option("select", &json!({"start": 0, "end": 1}));
    tool.set_option("insertFont", &json!({"family": "Insertion Font", "style": "Bold"}));
    let actions = tool.text_input(&cx(&d, &sel, &p), "a");
    apply(&mut d, &snapshot, &actions);
    let c = cx(&d, &sel, &p);
    let runs = &TypeTool::text(&c, id).unwrap().runs;
    assert_eq!(runs[0].text, "a");
    assert_eq!(runs[0].style.font_family, "Insertion Font");
    assert_eq!(runs[0].style.font_style, "Bold");
    assert_eq!(runs[1].style, own);

    tool.set_option("select", &json!({"start": 3, "end": 3}));
    let actions = tool.text_input(&cx(&d, &sel, &p), "!");
    apply(&mut d, &snapshot, &actions);
    let c = cx(&d, &sel, &p);
    let runs = &TypeTool::text(&c, id).unwrap().runs;
    assert_eq!(runs[0].style.font_family, "Insertion Font");
    assert_eq!(runs[1].text, "bc!");
    assert_eq!(runs[1].style, own);
}

#[test]
fn common_affixes_are_char_safe() {
    assert_eq!(common_affixes("hello", "help", usize::MAX), (3, 0));
    assert_eq!(common_affixes("aXb", "ab", usize::MAX), (1, 1));
    assert_eq!(common_affixes("aaa", "aaaa", usize::MAX), (3, 0));
    assert_eq!(common_affixes("é1", "è1", usize::MAX), (0, 1));
    // Return at the end of a paragraph: the span starts where the edit did (before the old break).
    assert_eq!(common_affixes("abc\ndef", "abc\n\ndef", 3), (3, 4));
    assert_eq!(common_affixes("abc\ndef", "abc\n\ndef", 4), (4, 3));
}

#[test]
fn area_and_path_tools_convert_clicked_paths() {
    let (d, rect) = crate::testutil::doc_with_rect();
    let (sel, p) = (Selection::default(), paint());
    let c = cx(&d, &sel, &p);
    let mut tool = TypeTool::new("areaType");
    assert_eq!(tool.id(), "areaType");
    tool.pointer(&c, &PointerEvent::new(PointerKind::Down, 100.0, 150.0));
    let acts = tool.pointer(&c, &PointerEvent::new(PointerKind::Up, 100.0, 150.0));
    assert!(
        acts.iter().any(|a| matches!(a, Action::Exec(cmd, p) if cmd == "text.createInPath" && p["path"] == json!(rect.0) && p["mode"] == "area")),
        "{acts:?}"
    );
    let mut tool = TypeTool::new("typeOnPath");
    tool.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 100.0));
    let acts = tool.pointer(&c, &PointerEvent::new(PointerKind::Up, 150.0, 100.0));
    assert!(acts.iter().any(|a| matches!(a, Action::Exec(cmd, p) if cmd == "text.createInPath" && p["mode"] == "onPath")), "{acts:?}");
}

/// Area Type and Type on a Path follow the reference app: click the path outline, not the fill interior
/// (helpx: add-text-work-with-type-objects, creating-type-path).
#[test]
fn area_and_path_tools_hit_path_outline_not_fill_interior() {
    let (mut d, rect) = crate::testutil::doc_with_rect();
    if let Some(n) = d.node_mut(rect) {
        n.appearance.set_stroke(vectorcraft_color::Paint::None);
    }
    let (sel, p) = (Selection::default(), paint());
    let c = cx(&d, &sel, &p);
    let edge = (100.0, 150.0);
    let interior = (150.0, 150.0);
    for tool_id in ["areaType", "typeOnPath"] {
        let mut tool = TypeTool::new(tool_id);
        tool.pointer(&c, &PointerEvent::new(PointerKind::Down, edge.0, edge.1));
        let acts = tool.pointer(&c, &PointerEvent::new(PointerKind::Up, edge.0, edge.1));
        assert!(
            acts.iter().any(|a| matches!(a, Action::Exec(cmd, v) if cmd == "text.createInPath" && v["path"] == json!(rect.0))),
            "{tool_id} on outline: {acts:?}"
        );
        let mut tool = TypeTool::new(tool_id);
        tool.pointer(&c, &PointerEvent::new(PointerKind::Down, interior.0, interior.1));
        let acts = tool.pointer(&c, &PointerEvent::new(PointerKind::Up, interior.0, interior.1));
        assert!(
            !acts.iter().any(|a| matches!(a, Action::Exec(cmd, _) if cmd == "text.createInPath")),
            "{tool_id} in fill interior should not attach to path: {acts:?}"
        );
    }
}

#[test]
fn vertical_tools_preserve_their_ids_and_create_vertical_text() {
    for id in ["verticalType", "verticalAreaType", "verticalTypeOnPath"] {
        let tool = TypeTool::new(id);
        assert_eq!(tool.id(), id);
        assert!(tool.vertical);
    }
}

/// A press from `tool` at `from` with `down` held, dragged to `to` (none for a click) and released
/// with `up` held → the actions of the release.
fn gesture(tool: &mut TypeTool, c: &ToolContext, from: (f64, f64), to: Option<(f64, f64)>, down: Mods, up: Mods) -> Vec<Action> {
    tool.pointer(c, &PointerEvent::new(PointerKind::Down, from.0, from.1).with_mods(down));
    let end = to.unwrap_or(from);
    if to.is_some() {
        tool.pointer(c, &PointerEvent::new(PointerKind::Drag, end.0, end.1).with_mods(down));
    }
    tool.pointer(c, &PointerEvent::new(PointerKind::Up, end.0, end.1).with_mods(up))
}

/// The command that makes new type among `acts`, with its params.
fn made(acts: &[Action]) -> Option<(&str, &Value)> {
    acts.iter().find_map(|a| match a {
        Action::Exec(cmd, p) if cmd == "text.create" || cmd == "text.createInPath" => Some((cmd.as_str(), p)),
        _ => None,
    })
}

/// [`crate::testutil::doc_with_rect`] plus an open path from (100, 400) to (400, 400).
fn doc_with_rect_and_line() -> (Document, NodeId, NodeId) {
    let (mut d, rect) = crate::testutil::doc_with_rect();
    let l = d.layers[0].id;
    let line = d.alloc_id();
    let path = craft_geom::PathData::from_bezpath(&BezPath::from_vec(vec![
        craft_geom::PathEl::MoveTo(Point::new(100.0, 400.0)),
        craft_geom::PathEl::LineTo(Point::new(400.0, 400.0)),
    ]));
    d.insert(Some(l), 1, Node::path(line, path, vectorcraft_doc::Appearance::default_art())).unwrap();
    (d, rect, line)
}

/// Shift held at the press makes the new type as the horizontal or vertical counterpart of each
/// Type tool would, for a click and for a drag; the keys at the release do not matter, and the
/// next press without Shift acts as the tool chosen.
#[test]
fn shift_switches_between_the_horizontal_and_the_vertical_type_tool() {
    let (d, rect) = crate::testutil::doc_with_rect();
    let (sel, p) = (Selection::default(), paint());
    let c = cx(&d, &sel, &p);
    for (id, at, cmd) in [
        ("type", (400.0, 400.0), "text.create"),
        ("verticalType", (400.0, 400.0), "text.create"),
        ("areaType", (100.0, 150.0), "text.createInPath"),
        ("verticalAreaType", (100.0, 150.0), "text.createInPath"),
        ("typeOnPath", (150.0, 100.0), "text.createInPath"),
        ("verticalTypeOnPath", (150.0, 100.0), "text.createInPath"),
    ] {
        let vertical = id.starts_with("vertical");
        let mut tool = TypeTool::new(id);
        let acts = gesture(&mut tool, &c, at, None, SHIFT, Mods::default());
        let (made_by, params) = made(&acts).unwrap_or_else(|| panic!("{id}: {acts:?}"));
        assert_eq!(made_by, cmd, "{id}");
        assert_eq!(params["vertical"], json!(!vertical), "{id} with Shift");
        if cmd == "text.createInPath" {
            assert_eq!(params["path"], json!(rect.0), "{id}");
            assert_eq!(params["mode"], if id.contains("OnPath") { "onPath" } else { "area" }, "{id}");
        }
        assert_eq!(tool.id(), id, "the tool chosen stays");
        let acts = gesture(&mut tool, &c, at, None, Mods::default(), SHIFT);
        assert_eq!(made(&acts).map(|(_, p)| p["vertical"].clone()), Some(json!(vertical)), "{id} without Shift at the press");
    }
    // A frame dragged out with Shift held.
    let mut tool = TypeTool::new("type");
    let acts = gesture(&mut tool, &c, (300.0, 300.0), Some((400.0, 400.0)), SHIFT, Mods::default());
    let (cmd, params) = made(&acts).unwrap_or_else(|| panic!("{acts:?}"));
    assert_eq!((cmd, &params["area"], &params["vertical"]), ("text.create", &json!({"width": 100.0, "height": 100.0}), &json!(true)));
}

/// The character settings chosen with no type selected go with the command that makes the type, for a
/// click, a dragged frame and type in or on a path; with none chosen the command has no `attrs`.
#[test]
fn new_type_takes_the_settings_chosen_with_no_type_selected() {
    let (d, _) = crate::testutil::doc_with_rect();
    let (sel, p) = (Selection::default(), paint());
    let mut c = cx(&d, &sel, &p);
    let attrs = json!({"size": 30.0, "features": ["frac"]});
    for chosen in [None, Some(&attrs)] {
        c.new_type_attrs = chosen.and_then(Value::as_object);
        for (id, from, to) in [
            ("type", (400.0, 400.0), None),
            ("type", (300.0, 300.0), Some((400.0, 400.0))),
            ("areaType", (100.0, 150.0), None),
            ("typeOnPath", (150.0, 100.0), None),
        ] {
            let acts = gesture(&mut TypeTool::new(id), &c, from, to, Mods::default(), Mods::default());
            let (_, params) = made(&acts).unwrap_or_else(|| panic!("{id}: {acts:?}"));
            assert_eq!(params.get("attrs"), chosen, "{id}");
        }
    }
}

/// Alt held at the press makes the new type as Type on a Path would with the Area Type tools and
/// as Area Type would with the Type on a Path tools, keeping their writing direction; with Shift
/// too, the direction switches as well. The Type tools have no counterpart for Alt.
#[test]
fn alt_switches_between_area_type_and_type_on_a_path() {
    let (d, rect, line) = doc_with_rect_and_line();
    let (sel, p) = (Selection::default(), paint());
    let c = cx(&d, &sel, &p);
    let (on_line, on_rect) = ((250.0, 400.0), (100.0, 150.0));
    for (id, at, mods, path, mode, vertical) in [
        ("areaType", on_line, ALT, line, "onPath", false),
        ("verticalAreaType", on_line, ALT, line, "onPath", true),
        ("typeOnPath", on_rect, ALT, rect, "area", false),
        ("verticalTypeOnPath", on_rect, ALT, rect, "area", true),
        ("areaType", on_line, SHIFT_ALT, line, "onPath", true),
        ("verticalTypeOnPath", on_rect, SHIFT_ALT, rect, "area", false),
    ] {
        let mut tool = TypeTool::new(id);
        let acts = gesture(&mut tool, &c, at, None, mods, Mods::default());
        let (cmd, params) = made(&acts).unwrap_or_else(|| panic!("{id} {mods:?}: {acts:?}"));
        assert_eq!(cmd, "text.createInPath", "{id} {mods:?}");
        assert_eq!((&params["path"], &params["mode"], &params["vertical"]), (&json!(path.0), &json!(mode), &json!(vertical)), "{id} {mods:?}");
        assert_eq!(tool.id(), id);
    }
    // An open path is no frame for the Area Type tool without Alt, and Type on a Path keeps the
    // rectangle as a baseline.
    let acts = gesture(&mut TypeTool::new("areaType"), &c, on_line, None, Mods::default(), Mods::default());
    assert_eq!(made(&acts).map(|(cmd, _)| cmd), Some("text.create"), "{acts:?}");
    let acts = gesture(&mut TypeTool::new("typeOnPath"), &c, on_rect, None, Mods::default(), Mods::default());
    assert_eq!(made(&acts).map(|(_, p)| p["mode"].clone()), Some(json!("onPath")), "{acts:?}");
    for id in ["type", "verticalType"] {
        let acts = gesture(&mut TypeTool::new(id), &c, (450.0, 450.0), None, ALT, Mods::default());
        let (cmd, params) = made(&acts).unwrap_or_else(|| panic!("{id}: {acts:?}"));
        assert_eq!((cmd, &params["vertical"]), ("text.create", &json!(id == "verticalType")), "{id} with Alt");
    }
}

/// The pointer shows the Type tool that a press would act as with the keys held, and while a press
/// is held, the one it acts as.
#[test]
fn the_pointer_shows_the_type_tool_shift_or_alt_switches_to() {
    let (d, _, _) = doc_with_rect_and_line();
    let (sel, p) = (Selection::default(), paint());
    let c = cx(&d, &sel, &p);
    let (away, on_line) = (Point::new(450.0, 450.0), Point::new(250.0, 400.0));
    let cursor = |id: &str, at: Point, mods: Mods| TypeTool::new(id).cursor(&c, at, mods);
    assert_eq!(cursor("type", away, SHIFT), Cursor::TypeVertical);
    assert_eq!(cursor("verticalType", away, SHIFT), Cursor::Text);
    assert_eq!(cursor("verticalAreaType", away, SHIFT), Cursor::Text);
    assert_eq!(cursor("areaType", on_line, Mods::default()), Cursor::Text, "no frame for area type");
    assert_eq!(cursor("areaType", on_line, ALT), Cursor::TypeOnPath, "a baseline for type on a path");
    assert_eq!(cursor("typeOnPath", on_line, ALT), Cursor::Text);
    let mut tool = TypeTool::new("type");
    tool.pointer(&c, &PointerEvent::new(PointerKind::Down, away.x, away.y).with_mods(SHIFT));
    assert_eq!(tool.cursor(&c, away, Mods::default()), Cursor::TypeVertical, "the press keeps the tool it acts as");
    tool.pointer(&c, &PointerEvent::new(PointerKind::Up, away.x, away.y));
    assert_eq!(tool.cursor(&c, away, Mods::default()), Cursor::Text);
}

/// The plain Type tools make type in or along a path clicked on its outline: area type inside a
/// closed path (Alt held or not: type along a closed path is Type on a Path's) and type on a path
/// along an open one. A click away from paths still makes point type, a drag still draws a frame
/// (even from a path's outline), and a click on existing type edits it. The pointer says which.
#[test]
fn the_type_tool_makes_type_in_or_along_a_clicked_path() {
    let (mut d, rect, line) = doc_with_rect_and_line();
    let (sel, p) = (Selection::default(), paint());
    let (on_line, on_rect, away) = ((250.0, 400.0), (100.0, 150.0), (450.0, 450.0));
    for id in ["type", "verticalType"] {
        let vertical = id == "verticalType";
        let c = cx(&d, &sel, &p);
        for (at, mods, path, mode, cursor) in [
            (on_rect, Mods::default(), rect, "area", if vertical { Cursor::TypeAreaVertical } else { Cursor::TypeArea }),
            (on_line, Mods::default(), line, "onPath", if vertical { Cursor::TypeOnPathVertical } else { Cursor::TypeOnPath }),
            (on_rect, ALT, rect, "area", if vertical { Cursor::TypeAreaVertical } else { Cursor::TypeArea }),
            (on_line, ALT, line, "onPath", if vertical { Cursor::TypeOnPathVertical } else { Cursor::TypeOnPath }),
        ] {
            assert_eq!(TypeTool::new(id).cursor(&c, Point::new(at.0, at.1), mods), cursor, "{id} {at:?} {mods:?}");
            let mut tool = TypeTool::new(id);
            let acts = gesture(&mut tool, &c, at, None, mods, Mods::default());
            let (cmd, params) = made(&acts).unwrap_or_else(|| panic!("{id} {at:?} {mods:?}: {acts:?}"));
            assert_eq!(cmd, "text.createInPath", "{id} {at:?} {mods:?}");
            assert_eq!(
                (&params["path"], &params["mode"], &params["vertical"]),
                (&json!(path.0), &json!(mode), &json!(vertical)),
                "{id} {at:?} {mods:?}"
            );
            assert_eq!(tool.id(), id, "the tool chosen stays");
        }
        // Shift switches the direction over a path too.
        let acts = gesture(&mut TypeTool::new(id), &c, on_rect, None, SHIFT, Mods::default());
        assert_eq!(made(&acts).map(|(_, p)| (p["mode"].clone(), p["vertical"].clone())), Some((json!("area"), json!(!vertical))));
        // Away from paths: point type.
        assert_eq!(
            TypeTool::new(id).cursor(&c, Point::new(away.0, away.1), Mods::default()),
            if vertical { Cursor::TypeVertical } else { Cursor::Text }
        );
        let acts = gesture(&mut TypeTool::new(id), &c, away, None, Mods::default(), Mods::default());
        let (cmd, params) = made(&acts).unwrap_or_else(|| panic!("{acts:?}"));
        assert_eq!((cmd, params.get("area")), ("text.create", None), "{id}: point type");
        // A drag from the rectangle's outline draws a frame.
        let acts = gesture(&mut TypeTool::new(id), &c, on_rect, Some((200.0, 250.0)), Mods::default(), Mods::default());
        let (cmd, params) = made(&acts).unwrap_or_else(|| panic!("{acts:?}"));
        assert_eq!((cmd, &params["area"]), ("text.create", &json!({"width": 100.0, "height": 100.0})), "{id}: drag");
    }
    // A click on existing type over the rectangle's outline edits the type.
    let l = d.layers[0].id;
    let tid = d.alloc_id();
    let t = TextObject::point(Point::new(95.0, 155.0), "Hello", Default::default());
    d.insert(Some(l), 2, Node::new(tid, NodeKind::Text(Box::new(t)))).unwrap();
    let c = cx(&d, &sel, &p);
    let mut tool = TypeTool::new("type");
    let acts = gesture(&mut tool, &c, (100.0, 150.0), None, Mods::default(), Mods::default());
    assert!(made(&acts).is_none(), "{acts:?}");
    assert_eq!(tool.editing, Some(tid));
}

/// What hovering `at` with `mods` held shows: the path the click would use, and the tip of the arrow
/// to the side type along it takes.
fn hover(tool: &TypeTool, c: &ToolContext, at: (f64, f64), mods: Mods) -> Option<(NodeId, Option<Point>)> {
    let target = tool.hover_object(c, Point::new(at.0, at.1), mods)?;
    // The arrow's shaft comes first: from the path to the tip.
    let tip = target.arrow.map(|a| match a.elements() {
        [_, craft_geom::PathEl::LineTo(tip), ..] => *tip,
        e => panic!("no shaft: {e:?}"),
    });
    Some((target.id, tip))
}

/// While the pointer hovers where a click sets type in or along a path, the tool names that path,
/// selected or not, with an arrow to the pointer's side when the type goes along it. The path is the
/// one the click then uses and the arrow's side the one it takes. Over empty canvas, inside a shape
/// and while type is being edited there is none, and over type there is the type.
#[test]
fn hovering_names_the_path_the_click_uses_and_the_side_the_type_takes() {
    let (mut d, rect, line) = doc_with_rect_and_line();
    let (sel, p) = (Selection::default(), paint());
    let c = cx(&d, &sel, &p);
    // The line runs to the right, so its left is above it: there the click does not flip the type.
    for (id, at, mods, path, above) in [
        ("type", (250.0, 398.0), Mods::default(), line, Some(true)),
        ("type", (250.0, 402.0), Mods::default(), line, Some(false)),
        ("type", (250.0, 400.0), Mods::default(), line, Some(true)),
        ("verticalType", (250.0, 402.0), Mods::default(), line, Some(false)),
        ("areaType", (250.0, 402.0), ALT, line, Some(false)),
        ("type", (100.0, 150.0), Mods::default(), rect, None),
        ("typeOnPath", (100.0, 150.0), ALT, rect, None),
    ] {
        let mut tool = TypeTool::new(id);
        let (hovered, tip) = hover(&tool, &c, at, mods).unwrap_or_else(|| panic!("{id} {at:?}"));
        assert_eq!((hovered, tip.map(|t| t.y < 400.0)), (path, above), "{id} {at:?}");
        let acts = gesture(&mut tool, &c, at, None, mods, Mods::default());
        let (_, params) = made(&acts).unwrap_or_else(|| panic!("{acts:?}"));
        assert_eq!((&params["path"], params["flip"].as_bool()), (&json!(path.0), above.map(|a| !a)), "{id} {at:?}");
    }
    for (id, at) in [("type", (450.0, 450.0)), ("typeOnPath", (150.0, 150.0)), ("areaType", (250.0, 400.0))] {
        assert_eq!(hover(&TypeTool::new(id), &c, at, Mods::default()), None, "{id} {at:?}");
    }
    // Large type over the rectangle's left side, well above its baseline: a click on the characters edits them also
    // with Type Object Selection by Path Only on.
    let l = d.layers[0].id;
    let tid = d.alloc_id();
    let t = TextObject::point(Point::new(70.0, 175.0), "MMM", CharStyle { size: 60.0, ..Default::default() });
    d.insert(Some(l), 2, Node::new(tid, NodeKind::Text(Box::new(t)))).unwrap();
    let mut c = cx(&d, &sel, &p);
    c.type_path_only = true;
    let mut tool = TypeTool::new("type");
    assert_eq!(hover(&tool, &c, (100.0, 150.0), Mods::default()), Some((tid, None)), "the click edits the type over the outline");
    assert_eq!(tool.cursor(&c, Point::new(100.0, 150.0), Mods::default()), Cursor::Text);
    assert!(made(&gesture(&mut TypeTool::new("type"), &c, (100.0, 150.0), None, Mods::default(), Mods::default())).is_none());
    assert!(hover(&tool, &c, (250.0, 400.0), Mods::default()).is_some());
    tool.start_editing(tid, 0);
    assert_eq!(hover(&tool, &c, (250.0, 400.0), Mods::default()), None, "the click only ends the editing");
}

/// The arrow keeps its size on screen at any zoom, and points away from the corner of a path, between
/// the directions its two segments give.
#[test]
fn the_side_arrow_keeps_its_screen_size_and_splits_a_corner() {
    let corner = craft_geom::PathData::from_bezpath(&BezPath::from_svg("M0 100 L100 100 L100 200").unwrap());
    let outside = PathSide::of(&corner, Point::new(103.0, 97.0)).unwrap();
    let inside = PathSide::of(&corner, Point::new(97.0, 110.0)).unwrap();
    assert!(!outside.flip && inside.flip);
    let shaft = |zoom: f64| {
        let b = outside.arrow(zoom).bounding_box();
        assert!(b.x1 > 100.0 && b.y0 < 100.0, "away from the corner: {b:?}");
        assert!(((b.x1 - 100.0) - (100.0 - b.y0)).abs() < 1e-6, "between the two segments: {b:?}");
        (b.x1 - 100.0) * zoom
    };
    assert!((shaft(1.0) - shaft(8.0)).abs() < 1e-6);
}

/// Which side of a sharp point the pointer is on does not depend on which of its two segments the
/// nearest point is found on, also at the seam of a closed path and past an anchor doubled up on the
/// point.
#[test]
fn the_side_at_a_sharp_point_is_the_outside() {
    // A thin spike to the right, drawn clockwise: outside is the left of its direction.
    for d in ["M0 0 L100 10 L0 20 Z", "M100 10 L0 20 L0 0 Z", "M0 0 L100 10 L100 10 L0 20 Z"] {
        let spike = craft_geom::PathData::from_bezpath(&BezPath::from_svg(d).unwrap());
        for p in [(103.0, 9.0), (103.0, 10.0), (103.0, 11.0)] {
            assert!(!PathSide::of(&spike, p.into()).unwrap().flip, "{d} {p:?}");
        }
        assert!(PathSide::of(&spike, Point::new(50.0, 10.0)).unwrap().flip, "{d}: inside");
    }
    let point = craft_geom::PathData::from_bezpath(&BezPath::from_svg("M5 5 L5 5").unwrap());
    assert!(PathSide::of(&point, Point::new(6.0, 5.0)).is_none(), "a path with no length has no sides");
    let after_a_point = craft_geom::PathData::from_bezpath(&BezPath::from_svg("M100 100 L100 100 M100 100 L500 100").unwrap());
    assert!(PathSide::of(&after_a_point, Point::new(99.0, 102.0)).unwrap().flip, "below the line, past the piece with no length");
}

/// A guide is no path to set type in or along while guides are hidden or locked: the click makes
/// point type, as it does on the selection tools' terms.
#[test]
fn the_type_tool_leaves_hidden_or_locked_guides_alone() {
    let (mut d, rect, _) = doc_with_rect_and_line();
    if let Some(NodeKind::Path { guide, .. }) = d.node_mut(rect).map(|n| &mut n.kind) {
        *guide = true;
    }
    let (sel, p) = (Selection::default(), paint());
    let mut c = cx(&d, &sel, &p);
    c.guides_pickable = false;
    assert_eq!(TypeTool::new("type").cursor(&c, Point::new(100.0, 150.0), Mods::default()), Cursor::Text);
    let acts = gesture(&mut TypeTool::new("type"), &c, (100.0, 150.0), None, Mods::default(), Mods::default());
    assert_eq!(made(&acts).map(|(cmd, _)| cmd), Some("text.create"), "{acts:?}");
    c.guides_pickable = true;
    let acts = gesture(&mut TypeTool::new("type"), &c, (100.0, 150.0), None, Mods::default(), Mods::default());
    assert_eq!(made(&acts).map(|(cmd, _)| cmd), Some("text.createInPath"), "{acts:?}");
}

/// While type is being edited, Shift and Alt switch no tool: a frame dragged out is the tool
/// chosen's, and the pointer stays its own.
#[test]
fn shift_and_alt_switch_no_tool_while_type_is_edited() {
    let (d, _, mut tool) = editing("Hello");
    let (sel, p) = (Selection::default(), paint());
    let c = cx(&d, &sel, &p);
    assert_eq!(tool.cursor(&c, Point::new(400.0, 400.0), SHIFT), Cursor::Text);
    let acts = gesture(&mut tool, &c, (300.0, 300.0), Some((400.0, 400.0)), SHIFT_ALT, SHIFT_ALT);
    let (cmd, params) = made(&acts).unwrap_or_else(|| panic!("{acts:?}"));
    assert_eq!((cmd, &params["vertical"]), ("text.create", &json!(false)));
}

#[test]
fn ime_ranges_convert_characters_to_bytes() {
    assert_eq!(char_range_to_bytes("ががく", 1..3), Some(3..9));
    assert_eq!(char_range_to_bytes("ががく", 3..3), Some(9..9));
    assert_eq!(char_range_to_bytes("a雅b", 1..2), Some(1..4));
    assert_eq!(char_range_to_bytes("ががく", 2..4), None, "past the end");
    #[allow(clippy::reversed_empty_ranges)]
    let backwards = 2..1;
    assert_eq!(char_range_to_bytes("ががく", backwards), None, "backwards");
}

#[test]
fn marked_text_is_underlined_with_the_converting_clause_thick() {
    let (mut d, id, mut tool) = editing("曲");
    let snap = d.clone();
    let (sel, p) = (Selection::default(), paint());
    tool.caret = 3;
    tool.anchor = 3;
    let acts = tool.ime_preedit(&cx(&d, &sel, &p), "雅楽演奏", Some(2..4));
    apply(&mut d, &snap, &acts);
    let NodeKind::Text(t) = &d.node(id).unwrap().kind else { panic!() };
    assert_eq!(t.plain_text(), "曲雅楽演奏");
    assert_eq!(tool.preedit, Some(Preedit { range: 3..15, active: Some(6..12) }));
    let widths: Vec<f32> = tool
        .overlays(&cx(&d, &sel, &p))
        .iter()
        .filter_map(|o| match o {
            Overlay::Path { width, .. } => Some(*width),
            _ => None,
        })
        .collect();
    assert_eq!(widths, vec![1.0, 2.5], "a thin underline, then the thick one under 演奏");
    // The candidate window follows the converting clause.
    let (top, _) = tool.ime_caret(&cx(&d, &sel, &p)).unwrap();
    let lay = vectorcraft_text::layout(FontDb::global(), t);
    let (at, _) = vectorcraft_text::caret_position(&lay, 9);
    assert!((top - t.xf * at).hypot() < 1e-6);
    // Keys wait for the IME; a commit replaces the marked text.
    assert!(key(&mut tool, &d, ToolKey::Backspace, Mods::default()).is_empty());
    let acts = tool.text_input(&cx(&d, &sel, &p), "雅楽演奏会");
    apply(&mut d, &snap, &acts);
    let NodeKind::Text(t) = &d.node(id).unwrap().kind else { panic!() };
    assert_eq!(t.plain_text(), "曲雅楽演奏会");
    assert!(!tool.composing());
}

#[test]
fn spacing_arrows_follow_each_text_objects_orientation() {
    let cases = [
        (ToolKey::Down, ALT, "kerning", 1.0),
        (ToolKey::Up, ALT, "kerning", -1.0),
        (ToolKey::Left, ALT, "leading", 1.0),
        (ToolKey::Right, ALT, "leading", -1.0),
        (ToolKey::Right, SHIFT_ALT, "baselineShift", 1.0),
        (ToolKey::Left, SHIFT_ALT, "baselineShift", -1.0),
        (ToolKey::Down, SHIFT_ALT, "kerning", 1.0),
        (ToolKey::Up, SHIFT_ALT, "kerning", -1.0),
        (ToolKey::Down, Mods { cmd: true, ..ALT }, "kerning", 5.0),
        (ToolKey::Up, Mods { cmd: true, ..ALT }, "kerning", -5.0),
    ];
    for kind in 0..3 {
        for selected in [false, true] {
            let (mut d, id, mut tool) = editing("abcd");
            let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("text") };
            t.vertical = true;
            let path = craft_geom::PathData::from_bezpath(&Rect::new(0.0, 0.0, 100.0, 100.0).to_path(0.1));
            t.kind = match kind {
                1 => TextKind::Area { frame: path },
                2 => TextKind::OnPath { path, start: 0.0, end: None },
                _ => TextKind::Point,
            };
            tool.caret = 2;
            tool.anchor = if selected { 1 } else { 2 };
            for (key_code, mods, caret_attribute, by) in cases {
                let before = (tool.anchor, tool.caret);
                let actions = key(&mut tool, &d, key_code, mods);
                let step = actions
                    .iter()
                    .find_map(|action| match action {
                        Action::Exec(command, params) if command == "type.step" => Some(params),
                        _ => None,
                    })
                    .expect("spacing command");
                assert_eq!(
                    step["attribute"],
                    if selected && caret_attribute == "kerning" { "tracking" } else { caret_attribute },
                    "kind {kind}, selected {selected}"
                );
                assert_eq!(step["by"], by);
                assert_eq!(step["typeSelection"], true);
                assert_eq!((tool.anchor, tool.caret), before);
            }
        }
    }
    let (mut d, id, mut tool) = editing("abcd");
    let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("text") };
    t.vertical = true;
    key(&mut tool, &d, ToolKey::Down, SHIFT);
    assert_eq!((tool.anchor, tool.caret), (0, 1));
    let (d, _, mut tool) = editing("abcd");
    let actions = key(&mut tool, &d, ToolKey::Right, ALT);
    assert!(actions.iter().any(
        |action| matches!(action, Action::Exec(command, params) if command == "type.step" && params["attribute"] == "kerning" && params["by"] == 1.0)
    ));
}

#[test]
fn arrows_follow_the_columns_of_vertical_type() {
    let (mut d, id) = doc_with_text("§§§\n§§§");
    if let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) {
        t.vertical = true;
    }
    let mut tool = TypeTool::new("type");
    tool.start_editing(id, 0);
    let s = "§".len();
    key(&mut tool, &d, ToolKey::Down, Mods::default());
    assert_eq!(tool.caret, s, "↓ goes down the column to the next character");
    key(&mut tool, &d, ToolKey::Left, Mods::default());
    assert_eq!(tool.caret, "§§§\n§".len(), "← goes on to the next column, keeping the place in it");
    key(&mut tool, &d, ToolKey::Right, Mods::default());
    assert_eq!(tool.caret, s, "→ comes back");
    key(&mut tool, &d, ToolKey::Up, Mods::default());
    assert_eq!(tool.caret, 0);
}

#[test]
fn hebrew_typing_and_visual_arrows_keep_logical_text() {
    let (mut d, id, mut tool) = editing("");
    let snap = d.clone();
    let (sel, p) = (Selection::default(), paint());
    let actions = tool.text_input(&cx(&d, &sel, &p), "שלום");
    apply(&mut d, &snap, &actions);
    assert_eq!(tool.caret, "שלום".len());
    key(&mut tool, &d, ToolKey::Right, Mods::default());
    assert_eq!(tool.caret, 6, "Right moves toward the logical start in Hebrew");
    key(&mut tool, &d, ToolKey::Left, Mods::default());
    assert_eq!(tool.caret, 8);
    let NodeKind::Text(t) = &d.node(id).unwrap().kind else { panic!() };
    assert_eq!(t.plain_text(), "שלום");
}

/// On a path that runs to the left, the Left and Right arrows follow the path, in vertical type and
/// with right-to-left text too, and an arrow that ends a selection goes to its end on that side.
#[test]
fn arrows_follow_a_path_that_runs_to_the_left() {
    let latin = [
        (ToolKey::Right, (1, 1), 2),
        (ToolKey::Left, (2, 2), 1),
        (ToolKey::Right, (1, 3), 3),
        (ToolKey::Left, (1, 3), 1),
        (ToolKey::Right, (3, 1), 3),
    ];
    // The Hebrew takes bytes 5 to 13, two for each letter, and runs back along the path.
    let hebrew = [(ToolKey::Right, (7, 7), 5), (ToolKey::Left, (5, 5), 7), (ToolKey::Right, (5, 9), 5), (ToolKey::Left, (5, 9), 9)];
    let mixed = [&latin[..], &hebrew[..]].concat();
    for (s, vertical, cases) in [("abcd", false, latin.to_vec()), ("abcd", true, latin.to_vec()), ("abcd שלום", false, mixed)] {
        let (mut d, id) = doc_with_text(s);
        let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) else { panic!("text") };
        t.vertical = vertical;
        let path = craft_geom::Line::new((400.0, 0.0), (0.0, 0.0)).to_path(0.1);
        t.kind = TextKind::OnPath { path: craft_geom::PathData::from_bezpath(&path), start: 0.0, end: None };
        let mut tool = TypeTool::new("type");
        tool.start_editing(id, 0);
        for (arrow, from, to) in cases {
            (tool.anchor, tool.caret) = from;
            key(&mut tool, &d, arrow, Mods::default());
            assert_eq!((tool.anchor, tool.caret), (to, to), "{s:?}, vertical {vertical}: {arrow:?} from {from:?}");
        }
    }
}

/// Spacing closes type up round the outside of a curve, so the caret inside a ligature is drawn past the start of
/// the next one. Negative kerning draws it past the ligature's own end. The Left and Right arrows visit the carets
/// as they stand round the curve, and end a selection at its end on their side. With an empty paragraph between
/// the ligatures they go by the text, and reach each character.
#[test]
fn arrows_follow_the_carets_of_closed_up_type_on_a_path() {
    let _inputs = crate::testutil::changing_layout_inputs();
    let font = vectorcraft_text::test_fonts::ligature_caret_font(Some(600)).expect("the test font builds");
    assert_eq!(FontDb::global().add_font(font), 1, "the test font is new to this process");
    let mut arc = BezPath::new();
    arc.move_to((0.0, 0.0));
    let half = kurbo::Arc::new(Point::new(0.0, 100.0), (100.0, 100.0), -std::f64::consts::FRAC_PI_2, std::f64::consts::PI, 0.0);
    arc.extend(half.append_iter(0.01));
    // The stops of Right from the start and of Left from the last of them, and the ends that Left and Right leave of
    // a selection of the first i.
    let cases = [
        ("fifi", None, 300.0, vec![2, 1, 3, 4], vec![3, 1, 2, 0], (2, 1)),
        ("fi", Some(-400.0), 0.0, vec![2, 1], vec![2, 0], (2, 1)),
        ("fi\n\nfi", None, 300.0, vec![1, 2, 3, 4, 5, 6], vec![5, 4, 3, 2, 1, 0], (1, 2)),
    ];
    for (s, kerning, spacing, right, left, (left_end, right_end)) in cases {
        let (mut d, id) = doc_with_text(s);
        let t = text_mut(&mut d, id);
        for run in &mut t.runs {
            run.style.font_family = vectorcraft_text::test_fonts::LIGATURE_CARET_FAMILY.into();
            (run.style.size, run.style.kerning) = (12.0, kerning);
        }
        t.path_spacing = spacing;
        t.kind = TextKind::OnPath { path: craft_geom::PathData::from_bezpath(&arc), start: 0.0, end: None };
        let mut tool = TypeTool::new("type");
        tool.start_editing(id, 0);
        (tool.anchor, tool.caret) = (0, 0);
        for (arrow, stops) in [(ToolKey::Right, right), (ToolKey::Left, left)] {
            for to in stops {
                let from = tool.caret;
                key(&mut tool, &d, arrow, Mods::default());
                assert_eq!(tool.caret, to, "{s:?}: {arrow:?} from {from}");
            }
        }
        for (arrow, to) in [(ToolKey::Left, left_end), (ToolKey::Right, right_end)] {
            for selected in [(1, 2), (2, 1)] {
                (tool.anchor, tool.caret) = selected;
                key(&mut tool, &d, arrow, Mods::default());
                assert_eq!((tool.anchor, tool.caret), (to, to), "{s:?}: {arrow:?} ends the selection {selected:?}");
            }
        }
    }
}

/// On a straight path with Spacing, the arrows reach each character next to a paragraph break, in an empty paragraph
/// and in the type that overflows the path, one after the other.
#[test]
fn arrows_reach_each_character_of_type_on_a_path() {
    for (s, length, overflows) in [("a\nb", 400.0, false), ("a\n\nb", 400.0, false), ("abcdef", 25.0, true)] {
        let (mut d, id) = doc_with_text(s);
        let t = text_mut(&mut d, id);
        let path = craft_geom::Line::new((0.0, 0.0), (length, 0.0)).to_path(0.1);
        t.path_spacing = 10.0;
        t.kind = TextKind::OnPath { path: craft_geom::PathData::from_bezpath(&path), start: 0.0, end: None };
        assert_eq!(vectorcraft_text::layout(FontDb::global(), t).overflow, overflows, "{s:?}");
        let mut tool = TypeTool::new("type");
        tool.start_editing(id, 0);
        (tool.anchor, tool.caret) = (0, 0);
        for to in 1..=s.len() {
            key(&mut tool, &d, ToolKey::Right, Mods::default());
            assert_eq!(tool.caret, to, "{s:?}: Right");
        }
        for to in (0..s.len()).rev() {
            key(&mut tool, &d, ToolKey::Left, Mods::default());
            assert_eq!(tool.caret, to, "{s:?}: Left");
        }
    }
}

/// View › Snap to Glyph: new point type placed near live text snaps to its baseline.
#[test]
fn snap_to_glyph_lines_up_new_point_type_with_a_baseline() {
    let (d, _) = doc_with_text("Baseline");
    let (sel, p) = (Selection::default(), paint());
    let mut c = cx(&d, &sel, &p);
    c.snap_to_glyph = true;
    let existing = match &d.layers[0].children().unwrap()[0].kind {
        NodeKind::Text(t) => t,
        _ => panic!("text"),
    };
    let lay = vectorcraft_text::layout(FontDb::global(), existing);
    let baseline_y = (existing.xf * Point::new(0.0, lay.lines[0].baseline)).y;
    let mut tool = TypeTool::new("type");
    tool.pointer(&c, &PointerEvent::new(PointerKind::Down, 250.0, baseline_y + 2.0));
    let acts = tool.pointer(&c, &PointerEvent::new(PointerKind::Up, 250.0, baseline_y + 2.0));
    assert!(
        acts.iter().any(|a| matches!(a, Action::Exec(cmd, v) if cmd == "text.create" && (v["y"].as_f64().unwrap() - baseline_y).abs() < 0.5)),
        "{acts:?}"
    );
    c.snap_to_glyph = false;
    tool.pointer(&c, &PointerEvent::new(PointerKind::Down, 250.0, baseline_y + 2.0));
    let acts = tool.pointer(&c, &PointerEvent::new(PointerKind::Up, 250.0, baseline_y + 2.0));
    assert!(
        acts.iter().any(|a| matches!(a, Action::Exec(cmd, v) if cmd == "text.create" && (v["y"].as_f64().unwrap() - (baseline_y + 2.0)).abs() < 0.5)),
        "{acts:?}"
    );
}

/// Where new type goes snaps to Smart Guides (#506): a click beside a rect lines up with its
/// centre, and hovering shows it first; an area's corners land on its anchors.
#[test]
fn new_type_snaps_to_smart_guides() {
    let (d, _) = crate::testutil::doc_with_rect();
    let (sel, p) = (Selection::default(), paint());
    let c = cx(&d, &sel, &p);
    let mut tool = TypeTool::new("type");
    tool.pointer(&c, &PointerEvent::new(PointerKind::Move, 151.0, 330.0));
    assert!(tool.overlays(&c).iter().any(|o| matches!(o, Overlay::Label { text, p, .. } if text == "align" && *p == Point::new(150.0, 330.0))));
    tool.pointer(&c, &PointerEvent::new(PointerKind::Down, 151.0, 330.0));
    let acts = tool.pointer(&c, &PointerEvent::new(PointerKind::Up, 151.0, 330.0));
    assert!(acts.iter().any(|a| matches!(a, Action::Exec(cmd, v) if cmd == "text.create" && v["x"] == 150.0 && v["y"] == 330.0)), "{acts:?}");
    let mut tool = TypeTool::new("type");
    tool.pointer(&c, &PointerEvent::new(PointerKind::Down, 102.0, 98.0));
    tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, 199.0, 202.0));
    let acts = tool.pointer(&c, &PointerEvent::new(PointerKind::Up, 199.0, 202.0));
    let area = json!({"width": 100.0, "height": 100.0});
    assert!(acts.iter().any(|a| matches!(a, Action::Exec(cmd, v) if cmd == "text.create" && v["x"] == 100.0 && v["area"] == area)), "{acts:?}");
}

#[test]
fn area_type_drag_measure_labels_honor_preference() {
    let (d, _) = crate::testutil::doc_with_rect();
    let (sel, p) = (Selection::default(), paint());
    let on = ToolContext { measurement_labels: true, ..cx(&d, &sel, &p) };
    let off = ToolContext { measurement_labels: false, ..cx(&d, &sel, &p) };
    let mut tool = TypeTool::new("type");
    tool.pointer(&on, &PointerEvent::new(PointerKind::Down, 100.0, 100.0));
    tool.pointer(&on, &PointerEvent::new(PointerKind::Drag, 200.0, 150.0));
    let want = on.size_label(100.0, 50.0);
    assert!(tool.overlays(&on).iter().any(|o| matches!(o, Overlay::Measure { text, .. } if text == &want)));
    assert!(!tool.overlays(&off).iter().any(|o| matches!(o, Overlay::Measure { .. })));
}

#[test]
fn layout_cache_follows_fonts_added_later() {
    let _inputs = crate::testutil::changing_layout_inputs();
    // Other tests can load system fonts; this assertion needs its own process-wide database.
    #[cfg(not(target_arch = "wasm32"))]
    if std::env::var("VECTORCRAFT_FONT_CACHE_TEST_CHILD").as_deref() != Ok("1") {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "text::tests::layout_cache_follows_fonts_added_later", "--nocapture", "--test-threads=1"])
            .env("VECTORCRAFT_FONT_CACHE_TEST_CHILD", "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("test result: ok. 1 passed; 0 failed;"),
            "isolated font cache test failed:\n{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr),
        );
        return;
    }
    // The web build adds fonts after startup: a caret layout cached before one arrived is stale.
    let (d, id, tool) = editing("abc");
    let NodeKind::Text(t) = &d.node(id).unwrap().kind else { panic!("not text") };
    let before = tool.layout(t);
    assert!(Arc::ptr_eq(&before, &tool.layout(t)), "cached while the fonts don't change");
    let font = vectorcraft_text::test_fonts::variable_font().unwrap();
    assert!(FontDb::global().add_font(font) > 0, "the test font is new to this process");
    assert!(!Arc::ptr_eq(&before, &tool.layout(t)), "a font added after the layout must refresh it");
}

#[test]
fn escape_returns_to_previous_tool_when_set() {
    let (d, _id, mut tool) = editing("Hello");
    tool.set_option("prevTool", &json!("directSelection"));
    let acts = key(&mut tool, &d, ToolKey::Escape, Mods::default());
    assert_eq!(acts.last(), Some(&Action::SwitchTool("directSelection".into())));

    // Without prevTool set, Escape defaults to Selection tool.
    let (d2, _id2, mut tool2) = editing("World");
    let acts2 = key(&mut tool2, &d2, ToolKey::Escape, Mods::default());
    assert_eq!(acts2.last(), Some(&Action::SwitchTool("selection".into())));
}

/// Cmd+Enter (Ctrl+Enter on Windows and Linux) ends editing as Escape does and types no line
/// break. Ctrl+Enter on macOS, Shift and Alt with it still type one.
#[test]
fn cmd_enter_ends_editing_like_escape() {
    let (d, _id, mut tool) = editing("Hello");
    tool.set_option("prevTool", &json!("directSelection"));
    let acts = key(&mut tool, &d, ToolKey::Enter, CMD);
    assert!(acts.iter().all(|a| !matches!(a, Action::Preview(..))), "no line break: {acts:?}");
    assert_eq!(acts.last(), Some(&Action::SwitchTool("directSelection".into())));
    assert!(!tool.wants_text(), "editing ended");
    // Ctrl+Enter on Windows and Linux, and Cmd+Ctrl+Enter on macOS.
    let cmd_ctrl = Mods { ctrl: true, ..CMD };
    let (d, _id, mut tool) = editing("Hello");
    assert_eq!(key(&mut tool, &d, ToolKey::Enter, cmd_ctrl).last(), Some(&Action::SwitchTool("selection".into())));
    let mac_ctrl = Mods { ctrl: true, ..Mods::default() };
    for mods in [mac_ctrl, Mods { shift: true, ..CMD }, Mods { alt: true, ..CMD }] {
        let (d, _id, mut tool) = editing("Hello");
        let acts = key(&mut tool, &d, ToolKey::Enter, mods);
        assert!(acts.iter().any(|a| matches!(a, Action::Preview(..))), "{mods:?} types a line break: {acts:?}");
        assert!(tool.wants_text(), "{mods:?} keeps editing");
    }
}

/// A click from `tool` at (x, y) → the actions of the press and the release.
fn click(tool: &mut TypeTool, c: &ToolContext, x: f64, y: f64) -> Vec<Action> {
    let mut acts = tool.pointer(c, &PointerEvent::new(PointerKind::Down, x, y));
    acts.extend(tool.pointer(c, &PointerEvent::new(PointerKind::Up, x, y)));
    acts
}

fn creates(acts: &[Action]) -> bool {
    acts.iter().any(|a| matches!(a, Action::Exec(cmd, _) if cmd == "text.create" || cmd == "text.createInPath"))
}

/// A click in the empty part of an area type frame, below its one line, edits that type: the
/// selection tools pass such clicks through to the art behind (#7274), the Type tool does not.
#[test]
fn a_click_in_an_area_frame_below_its_text_edits_it() {
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let mut t = TextObject::point(Point::new(100.0, 100.0), "Hi", CharStyle { size: 20.0, ..Default::default() });
    t.kind = TextKind::Area { frame: craft_geom::PathData::from_bezpath(&Rect::new(0.0, 0.0, 200.0, 200.0).to_path(0.1)) };
    t.cached_bounds = Some(Rect::new(0.0, 0.0, 30.0, 24.0));
    d.insert(Some(l), 0, Node::new(id, NodeKind::Text(Box::new(t)))).unwrap();
    let (sel, p) = (Selection::default(), paint());
    let c = cx(&d, &sel, &p);
    assert!(vectorcraft_doc::hit::hit_test(&d, Point::new(250.0, 250.0), c.selection_hit_options()).is_none(), "selection tools: passes through");
    let mut tool = TypeTool::new("type");
    let acts = click(&mut tool, &c, 250.0, 250.0);
    assert!(!creates(&acts), "{acts:?}");
    assert_eq!(tool.editing, Some(id));
}

/// Laid-out area type "HHH" in a 200 × 100 frame at (100, 200), its first baseline on the frame's
/// top edge and its letters above it → the type and the box of its letters in the document.
fn letters_above_their_frame(style: CharStyle) -> (TextObject, Rect) {
    let mut t = TextObject::point(Point::new(100.0, 200.0), "HHH", style);
    t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 100.0)) };
    t.area.first_baseline = vectorcraft_text::FirstBaseline::Fixed;
    t.area.first_baseline_min = 0.0;
    let (lay, ink) = vectorcraft_text::layout_and_ink(FontDb::global(), &t);
    t.cached_bounds = Some(lay.bounds);
    t.cached_baselines = lay.baselines();
    t.cached_ink = Some((lay.bounds, ink));
    let letters = t.xf.transform_rect_bbox(ink.unwrap());
    (t, letters)
}

/// While area type or type on a path is edited, a Shift-click on the stroke of a letter outside its
/// frame or laid-out line extends the selection, as one on the letter does, and does not start the
/// edit again.
#[test]
fn a_shift_click_on_a_stroke_outside_the_type_extends_the_selection() {
    let black = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
    let style = CharStyle { size: 40.0, stroke: black, stroke_width: 60.0, ..Default::default() };
    let (area, _) = letters_above_their_frame(style);
    let mut on_path = area.clone();
    let line = craft_geom::PathData::single(craft_geom::SubPath::polyline(&[Point::ZERO, Point::new(200.0, 0.0)], false));
    on_path.kind = TextKind::OnPath { path: line, start: 0.0, end: None };
    for mut t in [area, on_path] {
        let (lay, ink) = vectorcraft_text::layout_and_ink(FontDb::global(), &t);
        t.cached_bounds = Some(lay.bounds);
        t.cached_ink = Some((lay.bounds, ink));
        let letters = t.xf.transform_rect_bbox(ink.unwrap());
        let laid_out = t.xf.transform_rect_bbox(lay.bounds);
        let mut d = Document::new(500.0, 500.0);
        let id = d.alloc_id();
        d.insert(Some(d.layers[0].id), 0, Node::new(id, NodeKind::Text(Box::new(t)))).unwrap();
        let (sel, p) = (Selection::default(), paint());
        let c = cx(&d, &sel, &p);
        let mut tool = TypeTool::new("type");
        click(&mut tool, &c, letters.x0 + 1.0, letters.center().y);
        assert_eq!((tool.editing, tool.sel()), (Some(id), (0, 0)));

        let on_stroke = letters.y0 - 25.0;
        assert!(laid_out.y0 - on_stroke > c.tol(4.0), "setup: past the click tolerance of the line");
        let mut shift = PointerEvent::new(PointerKind::Down, letters.x1 - 1.0, on_stroke);
        shift.mods = SHIFT;
        assert!(tool.pointer(&c, &shift).is_empty(), "the edit goes on");
        assert_eq!((tool.editing, tool.sel()), (Some(id), (0, 3)));
    }
}

/// A click on type that lies in front of the edited area type's letters outside their frame edits
/// the type in front.
#[test]
fn type_in_front_of_letters_outside_the_frame_is_edited_by_a_click() {
    let style = CharStyle { size: 40.0, ..Default::default() };
    let (t, letters) = letters_above_their_frame(style);
    let mut d = Document::new(500.0, 500.0);
    let (back, front) = (d.alloc_id(), d.alloc_id());
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, Node::new(back, NodeKind::Text(Box::new(t)))).unwrap();
    let small = TextObject::point(Point::new(letters.x1 - 15.0, letters.center().y + 3.0), "ab", CharStyle { size: 10.0, ..Default::default() });
    d.insert(Some(layer), 1, Node::new(front, NodeKind::Text(Box::new(small)))).unwrap();
    let (sel, p) = (Selection::default(), paint());
    let c = cx(&d, &sel, &p);
    let mut tool = TypeTool::new("type");
    click(&mut tool, &c, letters.x0 + 1.0, letters.center().y);
    assert_eq!(tool.editing, Some(back), "clear of the type in front");

    click(&mut tool, &c, letters.x1 - 12.0, letters.center().y);
    assert_eq!(tool.editing, Some(front));
}

/// Letters that stand out of area type's frame are clicked as those inside it: the selection tools
/// pick the type there, the Type tool starts editing it, and while it is edited a click there moves
/// the caret and a double-click selects the word. A click above the letters ends the editing.
#[test]
fn clicks_on_letters_outside_an_area_frame_reach_the_type() {
    let (t, letters) = letters_above_their_frame(CharStyle { size: 40.0, ..Default::default() });
    let mut d = Document::new(500.0, 500.0);
    let id = d.alloc_id();
    let (sel, p) = (Selection::default(), paint());
    d.insert(Some(d.layers[0].id), 0, Node::new(id, NodeKind::Text(Box::new(t)))).unwrap();
    let c = cx(&d, &sel, &p);
    let y = letters.y0 + letters.height() * 0.25;
    assert!(y + c.tol(4.0) < d.node(id).unwrap().geometric_bounds().unwrap().y0, "setup: the click is above the frame");

    let hit = vectorcraft_doc::hit::hit_test(&d, Point::new(letters.center().x, y), c.selection_hit_options());
    assert_eq!(hit.map(|h| h.leaf), Some(id), "selection tools");
    let mut tool = TypeTool::new("type");
    let acts = click(&mut tool, &c, letters.x0 + 1.0, y);
    assert!(!creates(&acts), "{acts:?}");
    assert_eq!((tool.editing, tool.sel()), (Some(id), (0, 0)), "the click starts editing at the first letter");

    let acts = click(&mut tool, &c, letters.x1 - 1.0, y);
    assert!(acts.is_empty(), "the edit goes on: {acts:?}");
    assert_eq!((tool.editing, tool.sel()), (Some(id), (3, 3)), "after the last letter");
    tool.pointer(&c, &PointerEvent::new(PointerKind::DoubleClick, letters.center().x, y));
    assert_eq!(tool.sel(), (0, 3), "the word");

    click(&mut tool, &c, letters.center().x, letters.y0 - 3.0 * c.tol(4.0));
    assert_eq!(tool.editing, None, "above the letters");
}

/// While type is being edited, a click on blank canvas ends the editing and makes no new type;
/// the Type tool stays, and the next click makes point type (#2871, #2854). The same holds when
/// the editing began with a double-click from a selection tool.
#[test]
fn a_click_away_from_the_type_being_edited_only_ends_editing() {
    for prev in [None, Some("selection")] {
        let (d, _, mut tool) = editing("Hello");
        if let Some(prev) = prev {
            tool.set_option("prevTool", &json!(prev));
        }
        let (sel, p) = (Selection::default(), paint());
        let c = cx(&d, &sel, &p);
        let acts = click(&mut tool, &c, 400.0, 400.0);
        assert!(!creates(&acts), "{prev:?}: {acts:?}");
        assert!(!acts.iter().any(|a| matches!(a, Action::SwitchTool(_))), "{prev:?}: {acts:?}");
        assert_eq!((tool.id(), tool.editing), ("type", None));
        assert_eq!(tool.prev_tool.as_deref(), prev);
        let acts = click(&mut tool, &c, 400.0, 400.0);
        assert!(
            acts.iter().any(|a| matches!(a, Action::Exec(cmd, v) if cmd == "text.create" && v["x"] == 400.0 && v.get("area").is_none())),
            "{acts:?}"
        );
    }
}

/// Point type a click placed and left empty is still discarded by the click away, and that click
/// places no other type.
#[test]
fn a_click_away_from_empty_new_type_discards_it_and_makes_none() {
    let (d, id, mut tool) = editing("");
    tool.fresh = Some(id);
    let (sel, p) = (Selection::default(), paint());
    let acts = click(&mut tool, &cx(&d, &sel, &p), 400.0, 400.0);
    assert_eq!(acts, vec![Action::Exec("text.discardEmpty".into(), json!({"id": id.0}))]);
}

/// Selecting other characters of new type with the `textSelection` option goes on with its edit; selecting
/// characters of another type object ends it.
#[test]
fn a_text_selection_in_the_same_new_type_leaves_it_new() {
    let (mut d, id, mut tool) = editing("Hi");
    let other = d.alloc_id();
    let select = |tool: &mut TypeTool, id: NodeId| tool.set_option("textSelection", &json!({"editing": id.0, "anchor": 0, "caret": 2}));
    select(&mut tool, id);
    assert!(!tool.edits_new_type(), "type that was there before the edit");
    tool.set_new_type(true);
    select(&mut tool, id);
    assert!(tool.edits_new_type());
    select(&mut tool, other);
    assert!(!tool.edits_new_type());
    select(&mut tool, id);
    assert!(!tool.edits_new_type());
}

/// Area Type and Type on a Path: a click on a path while other type is being edited ends the
/// editing only; the next click turns the path into a frame or a baseline.
#[test]
fn a_click_on_a_path_while_editing_only_ends_editing() {
    let (mut d, rect) = crate::testutil::doc_with_rect();
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let t = TextObject::point(Point::new(300.0, 400.0), "Hello", CharStyle { size: 20.0, ..Default::default() });
    d.insert(Some(l), 1, Node::new(id, NodeKind::Text(Box::new(t)))).unwrap();
    let (sel, p) = (Selection::default(), paint());
    let c = cx(&d, &sel, &p);
    for (tool_id, at) in [("areaType", (100.0, 150.0)), ("typeOnPath", (150.0, 100.0))] {
        let mut tool = TypeTool::new(tool_id);
        tool.start_editing(id, 0);
        let acts = click(&mut tool, &c, at.0, at.1);
        assert!(!creates(&acts), "{tool_id}: {acts:?}");
        assert_eq!(tool.editing, None);
        let acts = click(&mut tool, &c, at.0, at.1);
        assert!(
            acts.iter().any(|a| matches!(a, Action::Exec(cmd, v) if cmd == "text.createInPath" && v["path"] == json!(rect.0))),
            "{tool_id}: {acts:?}"
        );
    }
}

/// Escape during a drag that draws an area-type frame cancels it: the release makes no type, and
/// type being edited stays in editing.
#[test]
fn escape_cancels_an_area_type_drag() {
    let (d, id, mut tool) = editing("Hello");
    let (sel, p) = (Selection::default(), paint());
    let c = cx(&d, &sel, &p);
    for edited in [Some(id), None] {
        tool.editing = edited;
        tool.pointer(&c, &PointerEvent::new(PointerKind::Down, 300.0, 300.0));
        tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, 400.0, 400.0));
        assert!(tool.busy());
        assert!(tool.key(&c, ToolKey::Escape, Mods::default()).is_empty(), "{edited:?}");
        assert!(!tool.busy());
        assert!(tool.pointer(&c, &PointerEvent::new(PointerKind::Up, 400.0, 400.0)).is_empty(), "{edited:?}");
        assert_eq!(tool.editing, edited);
    }
}

/// While type is being edited, a drag that draws an area-type frame still makes it, and a click
/// on other type edits that type at once.
#[test]
fn a_drag_or_a_click_on_other_type_while_editing_acts_at_once() {
    let (mut d, id, mut tool) = editing("Hello");
    let (sel, p) = (Selection::default(), paint());
    let acts = {
        let c = cx(&d, &sel, &p);
        tool.pointer(&c, &PointerEvent::new(PointerKind::Down, 300.0, 300.0));
        tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, 400.0, 400.0));
        tool.pointer(&c, &PointerEvent::new(PointerKind::Up, 400.0, 400.0))
    };
    let area = json!({"width": 100.0, "height": 100.0});
    assert!(acts.iter().any(|a| matches!(a, Action::Exec(cmd, v) if cmd == "text.create" && v["area"] == area)), "{acts:?}");
    let l = d.layers[0].id;
    let other = d.alloc_id();
    let t = TextObject::point(Point::new(100.0, 300.0), "Other", CharStyle { size: 20.0, ..Default::default() });
    d.insert(Some(l), 1, Node::new(other, NodeKind::Text(Box::new(t)))).unwrap();
    let c = cx(&d, &sel, &p);
    let t = TypeTool::text(&c, other).unwrap().clone();
    let lay = vectorcraft_text::layout(FontDb::global(), &t);
    let (top, bot) = vectorcraft_text::caret_position(&lay, 2);
    let at = t.xf * top.midpoint(bot);
    tool.start_editing(id, 0);
    let acts = click(&mut tool, &c, at.x, at.y);
    assert!(!creates(&acts), "{acts:?}");
    assert!(acts.contains(&Action::Exec("select.set".into(), json!({"ids": [other.0]}))), "{acts:?}");
    assert_eq!(tool.editing, Some(other));
}

/// #2572: selected area type shows its in and out ports with any tool, not only the Type tools
/// (#2323): empty while its text fits and it isn't threaded, the out port's red "+" when the text
/// doesn't fit, an arrow in the port on the side where it is threaded.
#[test]
fn selected_type_shows_its_ports_in_each_state() {
    let (mut d, id) = crate::testutil::doc_with_area_type();
    let (mut sel, p) = (Selection::default(), paint());
    sel.set([id]);
    let mut marks = PortMarks::default();
    // (white boxes, outlines, glyph strokes, red outlines)
    let count = |ov: &[Overlay]| {
        let n = |f: &dyn Fn(&Overlay) -> bool| ov.iter().filter(|o| f(o)).count();
        (
            n(&|o| matches!(o, Overlay::Highlight { color: [255, 255, 255, 255], .. })),
            n(&|o| matches!(o, Overlay::Path { .. })),
            n(&|o| matches!(o, Overlay::Line { .. })),
            n(&|o| matches!(o, Overlay::Path { color: [230, 30, 30], .. })),
        )
    };
    assert_eq!(count(&thread_ports(&mut marks, &cx(&d, &sel, &p))), (2, 2, 0, 0), "the text fits: two empty ports");
    let Some(NodeKind::Text(t)) = d.node(id).map(|n| &n.kind) else { panic!("not text") };
    let (input, output) = (t.xf * Point::new(0.0, PORT_RISE_PX), t.xf * Point::new(120.0, 40.0 - PORT_RISE_PX));
    let near = |a: Option<Point>, b: Point| a.is_some_and(|a| a.distance(b) < 1e-9);
    assert!(near(port_centre(t, Port::In, 1.0), input), "on the left side, below the top-left corner");
    assert!(near(port_centre(t, Port::Out, 1.0), output), "on the right side, above the bottom-right corner");
    let ov = thread_ports(&mut marks, &cx(&d, &sel, &p));
    let box_at = |c: Point| ov.iter().any(|o| matches!(o, Overlay::Highlight { quad, .. } if quad[0].midpoint(quad[2]).distance(c) < 1e-9));
    assert!(box_at(input) && box_at(output), "{ov:?}");
    if let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) {
        t.runs = vec![TextRun::new("Words that fill more than the frame holds. ".repeat(20), CharStyle { size: 20.0, ..Default::default() })];
    }
    assert_eq!(count(&thread_ports(&mut marks, &cx(&d, &sel, &p))), (2, 2, 2, 1), "an empty in port and the red plus");
    assert_eq!(port_states(&d, id, true), (PortState::Empty, PortState::Overflow));
    // Threaded on both sides: arrows (three strokes each), the out port's in place of the plus.
    let (a, b) = (d.alloc_id(), d.alloc_id());
    d.text_threads = vec![vec![a, id, b]];
    assert_eq!(port_states(&d, id, true), (PortState::Threaded, PortState::Threaded));
    assert_eq!(count(&thread_ports(&mut marks, &cx(&d, &sel, &p))), (2, 2, 6, 0));
    d.text_threads = vec![vec![id, a]];
    assert_eq!(port_states(&d, id, false), (PortState::Empty, PortState::Threaded));
    d.text_threads = vec![vec![a, id]];
    assert_eq!(port_states(&d, id, false), (PortState::Threaded, PortState::Empty));
    assert_eq!(port_states(&d, id, true), (PortState::Threaded, PortState::Overflow), "the last frame's text doesn't fit");
    sel.clear();
    assert!(thread_ports(&mut marks, &cx(&d, &sel, &p)).is_empty(), "only selected type shows them");
}

/// The out port shows whether the text fits as the hyphenation exceptions lay it out now: when
/// Preferences › Hyphenation › Exceptions change, the selected type is laid out again.
#[test]
fn the_out_port_follows_the_hyphenation_exceptions() {
    let _inputs = crate::testutil::changing_layout_inputs();
    struct Clear;
    impl Drop for Clear {
        fn drop(&mut self) {
            vectorcraft_text::set_hyphenation_exceptions("");
        }
    }
    let _clear = Clear;
    const WORDS: &str = "Extraordinarily comprehensive typographical considerations notwithstanding everything.";
    const NEVER: &str = "extraordinarily, comprehensive, typographical, considerations, notwithstanding";
    let (mut d, id) = crate::testutil::doc_with_area_type();
    // A 70 by 170 pt frame holds the hyphenated text, and the text without those breaks overflows
    // it.
    let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) else { panic!("not text") };
    t.runs = vec![TextRun::new(WORDS, CharStyle { size: 14.0, ..Default::default() })];
    t.para.hyphenate = true;
    t.kind = TextKind::Area { frame: craft_geom::PathData::from_bezpath(&Rect::new(0.0, 0.0, 70.0, 170.0).to_path(0.1)) };
    let (mut sel, p) = (Selection::default(), paint());
    sel.set([id]);
    let mut marks = PortMarks::default();
    let red = |ov: &[Overlay]| ov.iter().filter(|o| matches!(o, Overlay::Path { color: [230, 30, 30], .. })).count();
    vectorcraft_text::set_hyphenation_exceptions("");
    assert_eq!(red(&thread_ports(&mut marks, &cx(&d, &sel, &p))), 0, "the hyphenated text fits");
    vectorcraft_text::set_hyphenation_exceptions(NEVER);
    assert_eq!(red(&thread_ports(&mut marks, &cx(&d, &sel, &p))), 1, "the text without those breaks does not");
}

/// Past [`PORTS_MAX`] selected frames (select all of an opened PDF) no ports are drawn or clicked:
/// they would bury the canvas in boxes; up to it every frame has its two.
#[test]
fn a_huge_selection_of_type_shows_no_ports() {
    let (mut d, id) = crate::testutil::doc_with_area_type();
    let node = d.node(id).unwrap().clone();
    let l = d.layers[0].id;
    let mut sel = Selection::default();
    sel.set([id]);
    for _ in 0..PORTS_MAX {
        let copy = d.alloc_id();
        d.insert(Some(l), 1, Node::new(copy, node.kind.clone())).unwrap();
        sel.add(copy);
    }
    let p = paint();
    let Some(NodeKind::Text(t)) = d.node(id).map(|n| &n.kind) else { panic!("not text") };
    let out = port_centre(t, Port::Out, 1.0).unwrap();
    let mut marks = PortMarks::default();
    assert!(thread_ports(&mut marks, &cx(&d, &sel, &p)).is_empty());
    assert_eq!(port_at(&cx(&d, &sel, &p), out), None);
    sel.remove(id);
    let ports = thread_ports(&mut marks, &cx(&d, &sel, &p));
    assert_eq!(ports.iter().filter(|o| matches!(o, Overlay::Highlight { .. })).count(), 2 * PORTS_MAX, "at the limit");
}

/// Type in perspective has no ports, as it can't thread ([`crate::select::is_threadable`]): none
/// are drawn with any tool, the Type tools included, and it doesn't count toward [`PORTS_MAX`].
#[test]
fn type_in_perspective_has_no_ports_and_doesnt_count() {
    let (mut d, id) = crate::testutil::doc_with_area_type();
    d.node_mut(id).unwrap().extras_mut().perspective = Some(Box::new(vectorcraft_doc::PerspectiveAttachment::new("left", 0.0)));
    let (mut sel, p) = (Selection::default(), paint());
    sel.set([id]);
    let mut marks = PortMarks::default();
    assert!(thread_ports(&mut marks, &cx(&d, &sel, &p)).is_empty(), "no ports on type in perspective");
    let boxes = |o: &[Overlay]| o.iter().filter(|o| matches!(o, Overlay::Highlight { color: [255, 255, 255, 255], .. })).count();
    assert_eq!(boxes(&TypeTool::new("type").overlays(&cx(&d, &sel, &p))), 0, "nor with the Type tool");
    // With PORTS_MAX frames that have ports selected besides it, theirs still show.
    let mut node = d.node(id).unwrap().clone();
    node.extras_mut().perspective = None;
    let l = d.layers[0].id;
    for _ in 0..PORTS_MAX {
        let copy = d.alloc_id();
        d.insert(Some(l), 1, Node::new(copy, node.kind.clone())).unwrap();
        sel.add(copy);
    }
    assert_eq!(boxes(&thread_ports(&mut marks, &cx(&d, &sel, &p))), 2 * PORTS_MAX);
}

/// The Type tool draws the ports of the type it edits as of the rest of the selection: none past
/// [`PORTS_MAX`] selected frames, where they can't be clicked either.
#[test]
fn the_edited_types_ports_follow_the_limit_too() {
    let (mut d, id) = crate::testutil::doc_with_area_type();
    let node = d.node(id).unwrap().clone();
    let l = d.layers[0].id;
    let mut sel = Selection::default();
    sel.set([id]);
    for _ in 1..PORTS_MAX {
        let copy = d.alloc_id();
        d.insert(Some(l), 1, Node::new(copy, node.kind.clone())).unwrap();
        sel.add(copy);
    }
    let p = paint();
    let mut tool = TypeTool::new("type");
    tool.start_editing(id, 0);
    let boxes = |o: &[Overlay]| o.iter().filter(|o| matches!(o, Overlay::Highlight { color: [255, 255, 255, 255], .. })).count();
    assert_eq!(boxes(&tool.overlays(&cx(&d, &sel, &p))), 2 * PORTS_MAX, "at the limit, the edited one's included");
    assert_eq!(kept_frames(&tool), PORTS_MAX - 1, "the other frames' layouts are kept");
    let copy = d.alloc_id();
    d.insert(Some(l), 1, Node::new(copy, node.kind.clone())).unwrap();
    sel.add(copy);
    assert_eq!(boxes(&tool.overlays(&cx(&d, &sel, &p))), 0, "past it, not even the edited one's");
    assert_eq!(kept_frames(&tool), 0, "no ports drawn, no layouts kept");
}

/// How many other frames' layouts the Type tool keeps between overlays calls.
fn kept_frames(tool: &TypeTool) -> usize {
    tool.frames.lock().unwrap().len()
}

/// The value `f` returns, and how many layouts this thread started while it ran.
fn counted<T>(f: impl FnOnce() -> T) -> (T, u64) {
    let before = vectorcraft_text::test_fonts::layouts_on_this_thread();
    let v = f();
    (v, vectorcraft_text::test_fonts::layouts_on_this_thread() - before)
}

/// A way an edit ends, and its name.
type End = (&'static str, fn(&mut TypeTool, &ToolContext));

/// The Type tool keeps the edited text's layout while it edits, and lets it go however the edit
/// ends.
#[test]
fn the_edited_layout_goes_with_the_edit() {
    let (d, id) = doc_with_text("abc");
    let (sel, p) = (Selection::default(), paint());
    let c = cx(&d, &sel, &p);
    let ends: [End; 4] = [
        ("Escape", |tool, c| drop(tool.key(c, ToolKey::Escape, Mods::default()))),
        ("another tool", |tool, c| drop(tool.deactivate(c))),
        ("the stopEditing option", |tool, _| tool.set_option("stopEditing", &json!(true))),
        ("the type deleted", |tool, c| {
            let empty = Document::new(500.0, 500.0);
            drop(tool.overlays(&ToolContext { doc: &empty, ..cx(&empty, c.selection, c.paint) }));
        }),
    ];
    for (name, end) in ends {
        let mut tool = TypeTool::new("type");
        tool.start_editing(id, 0);
        tool.overlays(&c);
        assert!(tool.cache.lock().unwrap().is_some(), "{name}: kept while editing");
        end(&mut tool, &c);
        assert!(tool.cache.lock().unwrap().is_none(), "{name}");
    }
}

/// The question about missing fonts edits nothing, so the clicked type's layout is not kept, and the
/// edit in progress keeps its own.
#[test]
fn the_missing_font_question_keeps_no_layout_of_the_clicked_type() {
    let _inputs = crate::testutil::steady_layout_inputs();
    let mut d = Document::new(500.0, 500.0);
    let edited = add_styled_text(&mut d, 100.0, &[("Edited", "Source Sans 3", "Regular")]);
    let missing = add_styled_text(&mut d, 300.0, &[("Missing", NO_SUCH_FAMILY, "Regular")]);
    let (sel, p) = (Selection::default(), paint());
    let c = cx(&d, &sel, &p);
    let at = caret_at(&c, missing, 2);

    let mut tool = TypeTool::new("type");
    let (token, _) = asked(&click(&mut tool, &c, at.x, at.y));
    assert!(tool.cache.lock().unwrap().is_none(), "while the question is open");
    tool.set_option("missingFontEdit", &json!({"token": token, "ok": false}));
    assert!(tool.cache.lock().unwrap().is_none(), "after Cancel");

    tool.start_editing(edited, 0);
    tool.overlays(&c);
    asked(&click(&mut tool, &c, at.x, at.y));
    let (_, laid_out) = counted(|| tool.overlays(&c));
    assert_eq!((tool.editing, laid_out), (Some(edited), 0), "the edit in progress");
}

/// A click that moves the edit to other type lays that type out once: the overlays read the layout
/// the click was placed with.
#[test]
fn a_click_into_other_type_lays_it_out_once() {
    let _inputs = crate::testutil::steady_layout_inputs();
    let (d, ids) = area_frames(&["One", "Two"]);
    let (sel, p) = (Selection::default(), paint());
    let c = cx(&d, &sel, &p);
    let mut tool = TypeTool::new("type");
    tool.start_editing(ids[0], 0);
    tool.overlays(&c);
    let (_, laid_out) = counted(|| {
        tool.pointer(&c, &PointerEvent::new(PointerKind::Down, 55.0, 115.0));
        tool.overlays(&c)
    });
    assert_eq!(tool.editing, Some(ids[1]));
    assert_eq!(laid_out, 1);
}

/// A document with area type frames of `texts` (each 120 × 40 pt, one under the other) and their ids.
fn area_frames(texts: &[&str]) -> (Document, Vec<NodeId>) {
    let mut d = Document::new(500.0, 2000.0);
    let l = d.layers[0].id;
    let mut ids = Vec::new();
    for (i, s) in texts.iter().enumerate() {
        let id = d.alloc_id();
        let mut t = TextObject::point(Point::new(50.0, 50.0 + 60.0 * i as f64), s, CharStyle::default());
        t.kind = area_kind(120.0, 40.0);
        d.insert(Some(l), 0, Node::new(id, NodeKind::Text(Box::new(t)))).unwrap();
        ids.push(id);
    }
    (d, ids)
}

/// Area type in a `w` × `h` pt frame.
fn area_kind(w: f64, h: f64) -> TextKind {
    TextKind::Area { frame: craft_geom::PathData::from_bezpath(&Rect::new(0.0, 0.0, w, h).to_path(0.1)) }
}

fn text_mut(d: &mut Document, id: NodeId) -> &mut TextObject {
    match &mut d.node_mut(id).unwrap().kind {
        NodeKind::Text(t) => t,
        _ => panic!("not text"),
    }
}

const OVERFLOWS: &str = "This text is far too long to fit in a frame of one hundred and twenty by forty points.";

/// Where the in port and the out port of the first of [`area_frames`]' frames are.
const IN_PORT: Point = Point::new(50.0, 50.0 + PORT_RISE_PX);
const OUT_PORT: Point = Point::new(170.0, 90.0 - PORT_RISE_PX);
/// A point of the empty canvas right of those frames.
const EMPTY: Point = Point::new(300.0, 300.0);

/// Is the pointer loaded with text over empty canvas?
fn shows_loaded(tool: &TypeTool, c: &ToolContext) -> bool {
    tool.cursor(c, EMPTY, Mods::default()) == Cursor::LoadedText
}

fn threads(params: Value) -> Vec<Action> {
    vec![Action::Exec("text.thread.add".into(), params)]
}

/// With every Type tool, a click on either port of the type being edited keeps the typed text,
/// ends the editing and loads the text; the next click on empty canvas, a click on a closed path
/// or a drag threads it, before the frame from its in port, and starts no new type.
#[test]
fn a_click_on_a_port_ends_the_editing_and_loads_the_text() {
    let (mut d, ids) = area_frames(&["Hi"]);
    let id = ids[0];
    let path = d.alloc_id();
    let square = craft_geom::shapes::rectangle(Rect::new(300.0, 100.0, 400.0, 200.0));
    d.insert(Some(d.layers[0].id), 0, Node::path(path, square, vectorcraft_doc::Appearance::default_art())).unwrap();
    let (mut sel, p) = (Selection::default(), paint());
    sel.set([id]);
    let c = cx(&d, &sel, &p);
    for name in ["type", "verticalType", "areaType", "verticalAreaType", "typeOnPath", "verticalTypeOnPath"] {
        for (port, before) in [(OUT_PORT, false), (IN_PORT, true)] {
            let case = format!("{name}, in port {before}");
            let thread = |mut params: Value| {
                if before {
                    params["before"] = json!(true);
                }
                threads(params)
            };
            let mut tool = TypeTool::new(name);
            tool.start_editing(id, 0);
            assert!(!tool.text_input(&c, "x").is_empty(), "{case}: typing");
            assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Down, port.x, port.y)), [Action::Commit], "{case}: the typing is kept");
            assert!(tool.pointer(&c, &PointerEvent::new(PointerKind::Up, port.x, port.y)).is_empty(), "{case}");
            assert_eq!(tool.editing, None, "{case}");
            assert!(tool.busy() && !tool.wants_text() && !tool.edits_on_release(), "{case}");
            assert!(shows_loaded(&tool, &c), "{case}");
            assert_eq!(tool.cursor(&c, Point::new(350.0, 150.0), Mods::default()), Cursor::LoadedTextLink, "{case}: over the closed path");
            assert_eq!(click(&mut tool, &c, EMPTY.x, EMPTY.y), thread(json!({"from": id.0, "at": [EMPTY.x, EMPTY.y]})), "{case}");
            assert!(!tool.busy() && tool.editing.is_none() && !shows_loaded(&tool, &c), "{case}: the text is placed");

            assert!(click(&mut tool, &c, port.x, port.y).is_empty(), "{case}: no edit to end");
            assert_eq!(click(&mut tool, &c, 350.0, 150.0), thread(json!({"from": id.0, "to": path.0})), "{case}");

            assert!(click(&mut tool, &c, port.x, port.y).is_empty(), "{case}");
            tool.pointer(&c, &PointerEvent::new(PointerKind::Down, 200.0, 250.0));
            tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, 260.0, 330.0));
            assert!(tool.edits_on_release(), "{case}: the release threads the text");
            assert!(tool.overlays(&c).contains(&Overlay::Marquee(Rect::new(200.0, 250.0, 260.0, 330.0))), "{case}: the new frame's outline");
            assert_eq!(
                tool.pointer(&c, &PointerEvent::new(PointerKind::Up, 260.0, 330.0)),
                thread(json!({"from": id.0, "rect": [200.0, 250.0, 60.0, 80.0]})),
                "{case}"
            );
        }
    }
}

/// The loaded text is dropped when a command locks or hides the type it came from, also while the button that places
/// the text is down: the release threads nothing.
#[test]
fn text_loaded_from_type_that_is_locked_or_hidden_is_dropped() {
    let (d, ids) = area_frames(&["Hi"]);
    let id = ids[0];
    let (mut locked, mut hidden) = (d.clone(), d.clone());
    locked.node_mut(id).unwrap().locked = true;
    hidden.node_mut(id).unwrap().visible = false;
    let (mut sel, p) = (Selection::default(), paint());
    sel.set([id]);
    let before = cx(&d, &sel, &p);
    for (case, changed) in [("locked", &locked), ("hidden", &hidden)] {
        let after = cx(changed, &sel, &p);
        let mut tool = TypeTool::new("type");
        for pressed in [false, true] {
            assert!(click(&mut tool, &before, OUT_PORT.x, OUT_PORT.y).is_empty());
            assert!(tool.holds_loaded_text(), "{case}: loaded");
            if pressed {
                tool.pointer(&before, &PointerEvent::new(PointerKind::Down, EMPTY.x, EMPTY.y));
                let up = tool.pointer(&after, &PointerEvent::new(PointerKind::Up, EMPTY.x, EMPTY.y));
                assert_eq!(up, vec![], "{case}: the release threads nothing");
            } else {
                assert_eq!(tool.after_command(&after), vec![], "{case}");
            }
            assert!(!tool.holds_loaded_text() && !tool.busy(), "{case}, pressed {pressed}: the text is dropped");
        }
    }
}

/// The ports of type on a path load its text with a Type tool too.
#[test]
fn a_click_on_the_out_port_of_type_on_a_path_loads_its_text() {
    let (d, id) = crate::testutil::doc_with_path_type();
    let (mut sel, p) = (Selection::default(), paint());
    sel.set([id]);
    let c = cx(&d, &sel, &p);
    let port = port_centre(TypeTool::text(&c, id).unwrap(), Port::Out, 1.0).unwrap();
    let mut tool = TypeTool::new("typeOnPath");
    assert!(click(&mut tool, &c, port.x, port.y).is_empty());
    assert!(shows_loaded(&tool, &c));
    assert_eq!(click(&mut tool, &c, 30.0, 450.0), threads(json!({"from": id.0, "at": [30.0, 450.0]})));
}

/// Over a port of selected type the pointer is the arrow and no path is highlighted, as a press
/// there loads the text; a drag that selects text keeps the I-beam over one.
#[test]
fn the_pointer_over_a_port_is_the_arrow() {
    let (mut d, ids) = area_frames(&["Hi"]);
    let path = d.alloc_id();
    let square = craft_geom::shapes::rectangle(Rect::new(175.0, 60.0, 260.0, 120.0));
    d.insert(Some(d.layers[0].id), 0, Node::path(path, square, vectorcraft_doc::Appearance::default_art())).unwrap();
    let (mut sel, p) = (Selection::default(), paint());
    let mut tool = TypeTool::new("type");
    // On the path's left side, within reach of the out port.
    let beside = Point::new(175.0, OUT_PORT.y);
    let none = cx(&d, &sel, &p);
    assert_eq!(tool.hover_object(&none, beside, Mods::default()).map(|h| h.id), Some(path), "type that isn't selected has no ports");
    assert_ne!(tool.cursor(&none, OUT_PORT, Mods::default()), Cursor::Arrow);
    sel.set([ids[0]]);
    let c = cx(&d, &sel, &p);
    for port in [IN_PORT, OUT_PORT] {
        assert_eq!(tool.cursor(&c, port, Mods::default()), Cursor::Arrow);
    }
    assert!(tool.hover_object(&c, beside, Mods::default()).is_none());
    assert_eq!(tool.cursor(&c, Point::new(110.0, 70.0), Mods::default()), Cursor::Text, "inside the frame");
    tool.pointer(&c, &PointerEvent::new(PointerKind::Down, 110.0, 70.0));
    tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, OUT_PORT.x, OUT_PORT.y));
    assert!(tool.selecting);
    assert_eq!(tool.cursor(&c, OUT_PORT, Mods::default()), Cursor::Text);
}

/// Escape drops the loaded text and stays with the Type tool, and another tool drops it too.
#[test]
fn escape_or_another_tool_drops_the_text_a_type_tool_loaded() {
    let (d, ids) = area_frames(&["Hi"]);
    let (mut sel, p) = (Selection::default(), paint());
    sel.set([ids[0]]);
    let c = cx(&d, &sel, &p);
    let mut tool = TypeTool::new("type");
    click(&mut tool, &c, OUT_PORT.x, OUT_PORT.y);
    assert!(tool.claims_key(&c, ToolKey::Escape));
    assert!(tool.key(&c, ToolKey::Escape, Mods::default()).is_empty());
    assert!(!tool.claims_key(&c, ToolKey::Escape));
    assert!(!tool.busy() && !shows_loaded(&tool, &c));
    assert!(creates(&click(&mut tool, &c, EMPTY.x, EMPTY.y)), "the next click is an ordinary one");
    click(&mut tool, &c, OUT_PORT.x, OUT_PORT.y);
    assert!(shows_loaded(&tool, &c));
    tool.deactivate(&c);
    assert!(!tool.busy() && !shows_loaded(&tool, &c));
}

/// A dropped press on a port loads no text and goes back to the edit it ended. A dropped press
/// that places the text, or that puts it down on its port, leaves it loaded.
#[test]
fn a_dropped_press_on_a_port_goes_back_to_the_editing() {
    let (d, ids) = area_frames(&["Some words"]);
    let id = ids[0];
    let (mut sel, p) = (Selection::default(), paint());
    sel.set([id]);
    let c = cx(&d, &sel, &p);
    let mut tool = TypeTool::new("type");
    tool.start_editing(id, 0);
    (tool.anchor, tool.caret) = (1, 4);
    tool.pointer(&c, &PointerEvent::new(PointerKind::Down, OUT_PORT.x, OUT_PORT.y));
    assert_eq!(tool.editing, None);
    assert!(tool.drop_press(&c).is_empty());
    assert!(tool.pointer(&c, &PointerEvent::new(PointerKind::Up, OUT_PORT.x, OUT_PORT.y)).is_empty());
    assert_eq!((tool.editing, tool.anchor, tool.caret), (Some(id), 1, 4));
    assert!(!tool.busy() && !shows_loaded(&tool, &c));
    click(&mut tool, &c, OUT_PORT.x, OUT_PORT.y);
    for at in [EMPTY, OUT_PORT] {
        tool.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
        assert!(tool.drop_press(&c).is_empty());
        assert!(tool.pointer(&c, &PointerEvent::new(PointerKind::Up, at.x, at.y)).is_empty(), "the release threads nothing");
        assert!(shows_loaded(&tool, &c) && !tool.edits_on_release(), "pressed at {at:?}");
    }
    assert_eq!(click(&mut tool, &c, EMPTY.x, EMPTY.y), threads(json!({"from": id.0, "at": [EMPTY.x, EMPTY.y]})));
}

/// A press dropped after Select All in threaded text leaves the whole story selected, whether it
/// was on a port, in the edited frame's text or in another frame's.
#[test]
fn a_dropped_press_keeps_the_whole_story_selected() {
    let (mut d, ids) = area_frames(&["First", "Second"]);
    d.text_threads = vec![ids.clone()];
    let (mut sel, p) = (Selection::default(), paint());
    sel.set([ids[0]]);
    let c = cx(&d, &sel, &p);
    let mut tool = TypeTool::new("type");
    tool.start_editing(ids[0], 0);
    tool.set_option("selectAll", &json!({"story": ids.iter().map(|id| id.0).collect::<Vec<_>>()}));
    let selected = tool.options();
    assert!(tool.story_selected(&c));
    for (at, editing) in [(OUT_PORT, None), (Point::new(100.0, 60.0), Some(ids[0])), (Point::new(100.0, 120.0), Some(ids[1]))] {
        tool.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
        assert_eq!(tool.editing, editing, "pressed at {at:?}");
        assert!(!tool.story_selected(&c), "pressed at {at:?}");
        tool.drop_press(&c);
        assert_eq!(tool.options(), selected, "pressed at {at:?}");
        assert!(tool.story_selected(&c), "pressed at {at:?}");
    }
}

const DOUBLE_CLICK: [PointerKind; 5] = [PointerKind::Down, PointerKind::Up, PointerKind::Down, PointerKind::Up, PointerKind::DoubleClick];

/// A double-click on a port breaks the thread there, and does nothing on a side with no thread;
/// it edits no text and leaves none loaded.
#[test]
fn a_double_click_on_a_port_with_a_type_tool_breaks_the_thread() {
    let (mut d, ids) = area_frames(&["Hi", "", ""]);
    let (mut sel, p) = (Selection::default(), paint());
    sel.set([ids[0]]);
    let double_click = |d: &Document, at: Point| {
        let c = cx(d, &sel, &p);
        let mut tool = TypeTool::new("type");
        let out: Vec<Action> = DOUBLE_CLICK.into_iter().flat_map(|k| tool.pointer(&c, &PointerEvent::new(k, at.x, at.y))).collect();
        assert!(!tool.busy() && tool.editing.is_none() && !shows_loaded(&tool, &c));
        out
    };
    assert!(double_click(&d, IN_PORT).is_empty());
    assert!(double_click(&d, OUT_PORT).is_empty());
    d.text_threads = vec![vec![ids[1], ids[0], ids[2]]];
    for (at, port) in [(IN_PORT, "in"), (OUT_PORT, "out")] {
        assert_eq!(double_click(&d, at), [Action::Exec("text.thread.break".into(), json!({"id": ids[0].0, "port": port}))]);
    }
}

/// The first click in the text of a frame selects it, so its ports come under the pointer: the
/// double-click goes on to select the word there and the triple-click the paragraph.
#[test]
fn a_multiple_click_begun_in_the_text_selects_it_over_a_port() {
    let (d, ids) = area_frames(&[OVERFLOWS]);
    let id = ids[0];
    let (mut sel, p) = (Selection::default(), paint());
    let at = Point::new(OUT_PORT.x + 2.0, OUT_PORT.y);
    let mut tool = TypeTool::new("type");
    assert!(!click(&mut tool, &cx(&d, &sel, &p), at.x, at.y).is_empty());
    assert_eq!(tool.editing, Some(id));
    let word = edit::word_at(OVERFLOWS, tool.caret);
    assert!(word.end > word.start);
    sel.set([id]);
    let c = cx(&d, &sel, &p);
    assert!(port_at(&c, at).is_some(), "the frame's out port is there now");
    click(&mut tool, &c, at.x, at.y);
    assert!(tool.loaded.is_some(), "the second press is on the port");
    tool.pointer(&c, &PointerEvent::new(PointerKind::DoubleClick, at.x, at.y));
    assert_eq!((tool.editing, tool.sel()), (Some(id), (word.start, word.end)));
    assert!(!tool.busy());
    click(&mut tool, &c, at.x, at.y);
    tool.pointer(&c, &PointerEvent::new(PointerKind::TripleClick, at.x, at.y));
    assert_eq!((tool.editing, tool.sel()), (Some(id), (0, OVERFLOWS.len())));
    assert!(!tool.busy());
    // The third press a little off the port selects the paragraph too.
    let off = Point::new(OUT_PORT.x + 2.0, OUT_PORT.y - 6.5);
    let near = Point::new(at.x, OUT_PORT.y - 4.5);
    let mut tool = TypeTool::new("type");
    tool.start_editing(id, 0);
    tool.clicks = (Some(near), 1);
    click(&mut tool, &c, near.x, near.y);
    tool.pointer(&c, &PointerEvent::new(PointerKind::DoubleClick, near.x, near.y));
    assert!(port_at(&c, off).is_none());
    click(&mut tool, &c, off.x, off.y);
    assert_eq!(tool.sel(), (0, OVERFLOWS.len()));
    // The clicks of a double-click can be a few pixels apart, the second alone on the port.
    let mut tool = TypeTool::new("type");
    tool.start_editing(id, 0);
    click(&mut tool, &c, at.x, at.y - 5.75);
    assert_eq!(tool.editing, Some(id));
    click(&mut tool, &c, at.x, at.y);
    assert!(tool.loaded.is_some());
    tool.pointer(&c, &PointerEvent::new(PointerKind::DoubleClick, at.x, at.y));
    assert_eq!((tool.editing, tool.sel()), (Some(id), (word.start, word.end)));
}

/// A press on a port that repeats a click in the text there selects text when it drags, and a
/// double-click elsewhere leaves the text it loaded in the pointer.
#[test]
fn a_drag_from_a_port_after_a_click_in_the_text_there_selects() {
    let (d, ids) = area_frames(&[OVERFLOWS]);
    let id = ids[0];
    let (mut sel, p) = (Selection::default(), paint());
    sel.set([id]);
    let c = cx(&d, &sel, &p);
    let again = |drag: bool| {
        let mut tool = TypeTool::new("type");
        tool.start_editing(id, 0);
        tool.clicks = (Some(OUT_PORT), 1);
        tool.pointer(&c, &PointerEvent::new(PointerKind::Down, OUT_PORT.x, OUT_PORT.y));
        assert!(tool.loaded.is_some());
        if drag {
            tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, 55.0, 60.0));
        }
        let end = if drag { Point::new(55.0, 60.0) } else { OUT_PORT };
        tool.pointer(&c, &PointerEvent::new(PointerKind::Up, end.x, end.y));
        tool
    };
    let dragged = again(true);
    assert_eq!(dragged.editing, Some(id));
    assert!(dragged.caret < dragged.anchor && !dragged.busy(), "{:?}", (dragged.anchor, dragged.caret));
    let mut held = again(false);
    assert!(held.pointer(&c, &PointerEvent::new(PointerKind::DoubleClick, EMPTY.x, EMPTY.y)).is_empty());
    assert!(held.editing.is_none() && shows_loaded(&held, &c));
}

/// A character of one frame comes before the port of another selected frame that touches it, whether
/// or not that text is being edited, and with Type Object Selection by Path Only on too.
#[test]
fn a_press_on_a_character_beside_the_port_of_another_frame_edits_the_text() {
    let (mut d, ids) = area_frames(&["HHH", ""]);
    text_mut(&mut d, ids[0]).runs = vec![TextRun::new("HHH", CharStyle { size: 30.0, ..Default::default() })];
    // The second frame's in port is over the first frame's letters.
    text_mut(&mut d, ids[1]).xf = craft_geom::Affine::translate((90.0, 50.0));
    let (mut sel, p) = (Selection::default(), paint());
    sel.set(ids.clone());
    let mut c = cx(&d, &sel, &p);
    let at = Point::new(90.0, 50.0 + PORT_RISE_PX);
    assert_eq!(port_at(&c, at), Some((ids[1], Port::In)));
    for (editing, type_path_only) in [(false, false), (false, true), (true, false), (true, true)] {
        let case = format!("editing {editing}, by path only {type_path_only}");
        c.type_path_only = type_path_only;
        let mut tool = TypeTool::new("type");
        if editing {
            tool.start_editing(ids[0], 0);
        }
        click(&mut tool, &c, at.x, at.y);
        assert_eq!(tool.editing, Some(ids[0]), "{case}");
        assert!(tool.loaded.is_none() && tool.caret > 0, "{case}");
    }
}

/// The port of an empty frame in front of another frame's letters takes the press there, as the
/// letters behind the frame are not what a click edits.
#[test]
fn a_press_on_the_port_of_a_frame_in_front_of_other_type_loads_its_text() {
    let (mut d, ids) = area_frames(&["", "HHH"]);
    let front = text_mut(&mut d, ids[0]);
    front.xf = craft_geom::Affine::translate((90.0, 50.0));
    // Laid out, with no lines: the inside of the frame is blank.
    front.cached_bounds = Some(Rect::ZERO);
    let behind = text_mut(&mut d, ids[1]);
    behind.xf = craft_geom::Affine::translate((50.0, 50.0));
    behind.runs = vec![TextRun::new("HHH", CharStyle { size: 30.0, ..Default::default() })];
    let (mut sel, p) = (Selection::default(), paint());
    sel.set(ids.clone());
    let mut c = cx(&d, &sel, &p);
    // Inside the front frame, beside its left side.
    let at = Point::new(93.0, 50.0 + PORT_RISE_PX);
    assert_eq!(port_at(&c, at), Some((ids[0], Port::In)));
    for type_path_only in [false, true] {
        c.type_path_only = type_path_only;
        let mut tool = TypeTool::new("type");
        assert!(tool.on_character(&c, ids[1], at), "the letters behind reach there");
        click(&mut tool, &c, at.x, at.y);
        assert_eq!(tool.loaded.map(LoadedText::source), Some(ids[0]), "by path only {type_path_only}");
        assert_eq!(tool.editing, None, "by path only {type_path_only}");
    }
}

/// The out port of type on a closed path lies on the path below the first characters: a press on
/// their side of the path edits the text, and one on the path or past it loads it. How far that side
/// starts from the path is the same on screen for type scaled along or across the path.
#[test]
fn a_press_on_a_character_over_the_port_of_a_closed_path_edits_the_text() {
    let (mut d, id) = crate::testutil::doc_with_path_type();
    let corners = [Point::new(100.0, 300.0), Point::new(400.0, 300.0), Point::new(400.0, 600.0), Point::new(100.0, 600.0)];
    let mut path = craft_geom::BezPath::new();
    path.move_to(corners[0]);
    for p in &corners[1..] {
        path.line_to(*p);
    }
    path.close_path();
    let (mut sel, p) = (Selection::default(), paint());
    sel.set([id]);
    let port = Point::new(100.0 + PORT_RISE_PX, 300.0);
    for scale in [(1.0, 1.0), (1.0, 4.0), (4.0, 1.0)] {
        let xf = craft_geom::Affine::scale_non_uniform(scale.0, scale.1);
        let t = text_mut(&mut d, id);
        t.xf = xf;
        t.kind = TextKind::OnPath { path: craft_geom::PathData::from_bezpath(&(xf.inverse() * &path)), start: 0.0, end: None };
        t.runs = vec![TextRun::new("HHH", CharStyle { size: 30.0, ..Default::default() })];
        let c = cx(&d, &sel, &p);
        for (dy, edits) in [(-4.0, true), (-1.0, false), (0.0, false), (3.0, false)] {
            let case = format!("scaled {scale:?}, {dy} from the path");
            let at = Point::new(port.x, port.y + dy);
            assert!(port_at(&c, at).is_some(), "{case}: within the port's reach");
            let mut tool = TypeTool::new("typeOnPath");
            tool.start_editing(id, 3);
            assert_eq!(tool.cursor(&c, at, Mods::default()) == Cursor::Arrow, !edits, "{case}");
            click(&mut tool, &c, at.x, at.y);
            assert_eq!((tool.editing.is_some(), tool.loaded.is_some()), (edits, !edits), "{case}");
        }
    }
}

/// The port of a sheared frame takes a press on a letter up to the same distance on screen from the
/// frame's slanted side.
#[test]
fn a_port_of_a_sheared_frame_reaches_as_far_over_the_letters() {
    let (mut d, ids) = area_frames(&["HHH"]);
    let id = ids[0];
    let t = text_mut(&mut d, id);
    t.runs = vec![TextRun::new("HHH", CharStyle { size: 30.0, ..Default::default() })];
    // The left side runs down and right at 45 degrees.
    t.xf = craft_geom::Affine::new([1.0, 0.0, 1.0, 1.0, 50.0, 50.0]);
    let port = port_centre(t, Port::In, 1.0).unwrap();
    let (mut sel, p) = (Selection::default(), paint());
    sel.set([id]);
    let c = cx(&d, &sel, &p);
    // 1.8 px to the right of the side is under 1.5 px from it, and 3 px is over.
    for (dx, edits) in [(1.8, false), (3.0, true)] {
        let at = Point::new(port.x + dx, port.y);
        assert_eq!(port_at(&c, at), Some((id, Port::In)), "{dx}: within the port's reach");
        let mut tool = TypeTool::new("type");
        assert!(tool.on_character(&c, id, at), "{dx}: on the first letter");
        click(&mut tool, &c, at.x, at.y);
        assert_eq!((tool.editing.is_some(), tool.loaded.is_some()), (edits, !edits), "{dx}");
    }
}

/// The characters beside a port come before it: a press on the first letter, inside the frame,
/// puts the caret there and a drag from it selects text, with the I-beam shown. On the frame's
/// side the port takes the press.
#[test]
fn a_press_on_a_character_beside_a_port_edits_the_text() {
    let (mut d, ids) = area_frames(&["HHH", ""]);
    let id = ids[0];
    text_mut(&mut d, id).runs = vec![TextRun::new("HHH", CharStyle { size: 30.0, ..Default::default() })];
    let (mut sel, p) = (Selection::default(), paint());
    sel.set([id]);
    let c = cx(&d, &sel, &p);
    let letter = Point::new(IN_PORT.x + 4.0, IN_PORT.y);
    assert!(port_at(&c, letter).is_some(), "within the port's reach");
    for editing in [false, true] {
        let mut tool = TypeTool::new("type");
        if editing {
            tool.start_editing(id, 2);
        }
        assert_eq!(tool.cursor(&c, letter, Mods::default()), Cursor::Text, "editing {editing}");
        tool.pointer(&c, &PointerEvent::new(PointerKind::Down, letter.x, letter.y));
        assert_eq!((tool.editing, tool.caret), (Some(id), 0), "editing {editing}");
        tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, 165.0, letter.y));
        tool.pointer(&c, &PointerEvent::new(PointerKind::Up, 165.0, letter.y));
        assert_eq!(tool.sel(), (0, 3), "editing {editing}");
        assert!(!tool.busy());
        assert_eq!(tool.cursor(&c, IN_PORT, Mods::default()), Cursor::Arrow, "editing {editing}");
        click(&mut tool, &c, IN_PORT.x, IN_PORT.y);
        assert!(tool.loaded.is_some() && tool.editing.is_none(), "editing {editing}");
    }
    // A double-click whose presses started no edit (the question about the type's fonts is open)
    // breaks the thread on the port, not on the letter.
    d.text_threads = vec![vec![ids[1], id]];
    let c = cx(&d, &sel, &p);
    for (at, actions) in [(letter, 0), (IN_PORT, 1)] {
        let out = TypeTool::new("type").pointer(&c, &PointerEvent::new(PointerKind::DoubleClick, at.x, at.y));
        assert_eq!(out.len(), actions, "at {at:?}");
    }
}

/// With a frame inset, a press just inside the first letter's side is on the letter, though a point
/// nearer the frame's side by the distance a port takes from the letters is not.
#[test]
fn a_press_just_inside_an_inset_character_beside_a_port_edits_the_text() {
    let (mut d, ids) = area_frames(&["HHH"]);
    let id = ids[0];
    let t = text_mut(&mut d, id);
    t.runs = vec![TextRun::new("HHH", CharStyle { size: 24.0, ..Default::default() })];
    t.area.inset = 4.0;
    let (mut sel, p) = (Selection::default(), paint());
    sel.set([id]);
    let c = cx(&d, &sel, &p);
    let at = Point::new(IN_PORT.x + 5.0, IN_PORT.y);
    assert_eq!(port_at(&c, at), Some((id, Port::In)), "within the port's reach");
    let mut tool = TypeTool::new("type");
    assert!(tool.on_character(&c, id, at));
    click(&mut tool, &c, at.x, at.y);
    assert_eq!((tool.editing, tool.caret, tool.loaded.is_some()), (Some(id), 0, false));
}

/// `editAtPress` makes the next press edit the type under it on a port too, that press alone.
#[test]
fn edit_at_press_puts_the_caret_on_a_port_once() {
    let (d, ids) = area_frames(&["Hi"]);
    let (mut sel, p) = (Selection::default(), paint());
    sel.set([ids[0]]);
    let c = cx(&d, &sel, &p);
    let mut tool = TypeTool::new("type");
    tool.set_option("editAtPress", &json!(true));
    click(&mut tool, &c, OUT_PORT.x, OUT_PORT.y);
    assert_eq!(tool.editing, Some(ids[0]));
    assert!(!tool.busy());
    click(&mut tool, &c, IN_PORT.x, IN_PORT.y);
    assert_eq!(tool.editing, None);
    assert!(shows_loaded(&tool, &c));
}

/// The Type tools draw the ports of several different selected frames, with and without one of
/// them being edited, without laying any of them out again on the next frame, and draw the same
/// overlays as a tool that lays every frame out afresh.
#[test]
fn type_overlays_keep_the_selected_frames_layouts() {
    let _inputs = crate::testutil::steady_layout_inputs();
    let (d, ids) = area_frames(&["One", "Two words", "Three words here", OVERFLOWS]);
    let (mut sel, p) = (Selection::default(), paint());
    sel.set(ids.iter().copied());
    let c = cx(&d, &sel, &p);
    let mut probe = Vec::new();
    push_port(&mut probe, Point::ZERO, PortState::Overflow, [0, 0, 0], 1.0);
    let Some(Overlay::Line { color: red, .. }) = probe.last().cloned() else { panic!("the red plus is drawn with lines") };
    let red_plus = |o: &[Overlay]| o.iter().filter(|o| matches!(o, Overlay::Line { color, .. } if *color == red)).count();
    for editing in [None, Some(ids[0])] {
        let mut tool = TypeTool::new("areaType");
        if let Some(id) = editing {
            tool.start_editing(id, 0);
        }
        let (first, n) = counted(|| tool.overlays(&c));
        assert!(n > 0, "{editing:?}: the first frame lays the frames out");
        let (second, n) = counted(|| tool.overlays(&c));
        assert_eq!(n, 0, "{editing:?}: the next frame lays none out again");
        assert_eq!(first, second, "{editing:?}");
        let mut fresh = TypeTool::new("areaType");
        if let Some(id) = editing {
            fresh.start_editing(id, 0);
        }
        assert_eq!(second, fresh.overlays(&c), "{editing:?}: what laying out afresh draws");
        assert!(red_plus(&second) > 0, "{editing:?}: the overflowing frame's out port shows its red plus");
    }
}

/// After Select All in threaded text, the story's other frames are highlighted without laying them
/// out again on the next frame.
#[test]
fn type_overlays_keep_a_selected_storys_layouts() {
    let _inputs = crate::testutil::steady_layout_inputs();
    let (mut d, ids) = area_frames(&["Story one ", "story two ", "story three ", "story four"]);
    d.text_threads.push(ids.clone());
    let (mut sel, p) = (Selection::default(), paint());
    sel.set([ids[0]]);
    let story = json!({ "story": ids.iter().map(|id| id.0).collect::<Vec<_>>() });
    let c = cx(&d, &sel, &p);
    let mut tool = TypeTool::new("areaType");
    tool.start_editing(ids[0], 0);
    tool.set_option("selectAll", &story);
    assert_eq!(tool.story_others(&c).len(), 3);
    let highlights = |o: &[Overlay]| o.iter().filter(|o| matches!(o, Overlay::TextSelection { .. })).count();
    let (first, n) = counted(|| tool.overlays(&c));
    assert!(n > 0);
    let (second, n) = counted(|| tool.overlays(&c));
    assert_eq!(n, 0, "the story's other frames are not laid out again");
    assert_eq!(first, second);
    let mut fresh = TypeTool::new("areaType");
    fresh.start_editing(ids[0], 0);
    fresh.set_option("selectAll", &story);
    assert_eq!(second, fresh.overlays(&c), "what laying out afresh draws");
    assert!(highlights(&second) >= 4, "every frame's text is highlighted: {}", highlights(&second));
}

/// A kept layout is used only while its frame's text object is unchanged: editing the text,
/// changing the frame and undoing both lay out just the frames that changed, a frame that is no
/// longer drawn is dropped, and choosing another tool drops them all.
#[test]
fn type_overlays_lay_out_again_only_the_frames_that_changed() {
    let _inputs = crate::testutil::steady_layout_inputs();
    let (mut d, ids) = area_frames(&["One", "Two", "Three", OVERFLOWS]);
    let (mut sel, p) = (Selection::default(), paint());
    sel.set(ids.iter().copied());
    let mut tool = TypeTool::new("areaType");
    let fresh = |d: &Document, sel: &Selection| TypeTool::new("areaType").overlays(&cx(d, sel, &p));
    tool.overlays(&cx(&d, &sel, &p));
    let start = d.clone();
    // Edit the text of one frame.
    text_mut(&mut d, ids[1]).runs[0].text = OVERFLOWS.into();
    let (o, n) = counted(|| tool.overlays(&cx(&d, &sel, &p)));
    assert_eq!(n, 1, "only the edited frame");
    assert_eq!(o, fresh(&d, &sel));
    // Make another frame tall enough for its text.
    text_mut(&mut d, ids[3]).kind = area_kind(120.0, 400.0);
    let (o, n) = counted(|| tool.overlays(&cx(&d, &sel, &p)));
    assert_eq!(n, 1, "only the changed frame");
    assert_eq!(o, fresh(&d, &sel));
    // Undo puts both back.
    let (o, n) = counted(|| tool.overlays(&cx(&start, &sel, &p)));
    assert_eq!(n, 2, "the two frames undo changed");
    assert_eq!(o, fresh(&start, &sel));
    // A smaller selection keeps only its frames; the others are laid out again when selected again.
    let mut one = Selection::default();
    one.set([ids[0]]);
    assert_eq!(counted(|| tool.overlays(&cx(&start, &one, &p))).1, 0);
    assert_eq!(kept_frames(&tool), 1);
    let (o, n) = counted(|| tool.overlays(&cx(&start, &sel, &p)));
    assert_eq!(n, 3);
    assert_eq!(o, fresh(&start, &sel));
    tool.deactivate(&cx(&start, &sel, &p));
    assert_eq!(kept_frames(&tool), 0, "another tool chosen");
}

/// A story of more frames than [`FRAME_LAYOUTS_MAX`] keeps that many layouts, lays the rest out on
/// each call, and draws what laying every frame out afresh draws.
#[test]
fn type_overlays_keep_at_most_frame_layouts_max() {
    let _inputs = crate::testutil::steady_layout_inputs();
    let texts = vec!["a "; FRAME_LAYOUTS_MAX + 3];
    let (mut d, ids) = area_frames(&texts);
    d.text_threads.push(ids.clone());
    let (mut sel, p) = (Selection::default(), paint());
    sel.set([ids[0]]);
    let story = json!({ "story": ids.iter().map(|id| id.0).collect::<Vec<_>>() });
    let c = cx(&d, &sel, &p);
    let mut tool = TypeTool::new("areaType");
    tool.start_editing(ids[0], 0);
    tool.set_option("selectAll", &story);
    let first = tool.overlays(&c);
    assert_eq!(kept_frames(&tool), FRAME_LAYOUTS_MAX);
    let (second, n) = counted(|| tool.overlays(&c));
    assert_eq!(n, 2, "the two other frames past the limit");
    assert_eq!(kept_frames(&tool), FRAME_LAYOUTS_MAX);
    assert_eq!(first, second);
}

#[test]
fn frame_layouts_follow_fonts_and_hyphenation_exceptions() {
    let _inputs = crate::testutil::changing_layout_inputs();
    // Other tests can load system fonts; this assertion needs its own process-wide database.
    #[cfg(not(target_arch = "wasm32"))]
    if std::env::var("VECTORCRAFT_FONT_CACHE_TEST_CHILD").as_deref() != Ok("1") {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "text::tests::frame_layouts_follow_fonts_and_hyphenation_exceptions", "--nocapture", "--test-threads=1"])
            .env("VECTORCRAFT_FONT_CACHE_TEST_CHILD", "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("test result: ok. 1 passed; 0 failed;"),
            "isolated font cache test failed:\n{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr),
        );
        return;
    }
    let (mut d, ids) = area_frames(&["One", "Two", "Three ", "four"]);
    d.text_threads.push(vec![ids[2], ids[3]]);
    let (mut sel, p) = (Selection::default(), paint());
    sel.set([ids[0], ids[1], ids[2]]);
    let c = cx(&d, &sel, &p);
    let mut tool = TypeTool::new("areaType");
    tool.start_editing(ids[2], 0);
    tool.set_option("selectAll", &json!({ "story": [ids[2].0, ids[3].0] }));
    tool.overlays(&c);
    assert_eq!(counted(|| tool.overlays(&c)).1, 0);
    // Two selected frames, the story's other frame and the edited one.
    let font = vectorcraft_text::test_fonts::variable_font().unwrap();
    assert!(FontDb::global().add_font(font) > 0, "the test font is new to this process");
    assert_eq!(counted(|| tool.overlays(&c)).1, 4, "a font added after the layouts refreshes them");
    assert_eq!(counted(|| tool.overlays(&c)).1, 0);
    vectorcraft_text::set_hyphenation_exceptions(&vectorcraft_text::hyphenation_exceptions());
    assert_eq!(counted(|| tool.overlays(&c)).1, 4, "new hyphenation exceptions refresh them");
}

/// Times the Type tool's overlays on 200 selected area type frames of about 400 characters, one of
/// them edited, and on a 5-frame story after Select All, laying every frame out on each call as the
/// tool did before it kept their layouts (base) against keeping them (kept). Run with
/// `cargo test --release -p vectorcraft-tools --lib type_overlays_timing -- --ignored --nocapture`.
#[test]
#[ignore = "timing, run by hand"]
fn type_overlays_timing() {
    let _inputs = crate::testutil::steady_layout_inputs();
    use std::time::Instant;
    let words = "The quick brown fox jumps over the lazy dog while seven wizards box. ".repeat(6);
    let texts: Vec<String> = (0..200).map(|i| format!("{i} {words}")).collect();
    let (mut d, ids) = area_frames(&texts.iter().map(String::as_str).collect::<Vec<_>>());
    for id in &ids {
        text_mut(&mut d, *id).kind = area_kind(200.0, 200.0);
    }
    let story: Vec<NodeId> = ids[..5].to_vec();
    d.text_threads.push(story.clone());
    let p = paint();
    let mut all = Selection::default();
    all.set(ids.iter().copied());
    let mut first = Selection::default();
    first.set([ids[0]]);
    // Before, the selected frames' layouts replaced the edited one's single kept layout; with only
    // the edited frame selected, it stayed.
    let cases = [("200 selected frames, one edited", &all, None, true), ("5-frame story, Select All", &first, Some(story), false)];
    for (name, sel, story, evicted) in cases {
        let c = cx(&d, sel, &p);
        let mut tool = TypeTool::new("areaType");
        tool.start_editing(ids[0], 0);
        if let Some(s) = &story {
            tool.set_option("selectAll", &json!({ "story": s.iter().map(|id| id.0).collect::<Vec<_>>() }));
        }
        let expected = tool.overlays(&c);
        tool.frames.lock().unwrap().clear();
        if evicted {
            *tool.cache.lock().unwrap() = None;
        }
        let (_, before) = counted(|| tool.overlays(&c));
        let (_, after) = counted(|| tool.overlays(&c));
        println!("{name}: {before} layouts per call before, {after} after");
        let calls = 20;
        let (mut base, mut kept) = (Vec::new(), Vec::new());
        for _ in 0..7 {
            let start = Instant::now();
            for _ in 0..calls {
                // Before: the other frames were laid out on every call.
                tool.frames.lock().unwrap().clear();
                if evicted {
                    *tool.cache.lock().unwrap() = None;
                }
                assert_eq!(tool.overlays(&c), expected);
            }
            base.push(start.elapsed().as_secs_f64() * 1000.0 / f64::from(calls));
            let start = Instant::now();
            for _ in 0..calls {
                assert_eq!(tool.overlays(&c), expected);
            }
            kept.push(start.elapsed().as_secs_f64() * 1000.0 / f64::from(calls));
        }
        let median = |v: &mut Vec<f64>| {
            v.sort_by(f64::total_cmp);
            v[v.len() / 2]
        };
        println!("{name}: base runs {base:.3?} ms per call, kept runs {kept:.3?} ms per call");
        println!("{name}: median base {:.3} ms, kept {:.3} ms per call", median(&mut base), median(&mut kept));
    }
}

/// Type on a path has its in port just before its start bracket and its out port just past its
/// end bracket, along the path, clear of the brackets.
#[test]
fn type_on_a_path_has_its_ports_beyond_its_brackets() {
    let (d, id) = crate::testutil::doc_with_path_type();
    let Some(NodeKind::Text(t)) = d.node(id).map(|n| &n.kind) else { panic!("not text") };
    let near = |a: Option<Point>, b: Point| a.is_some_and(|a| a.distance(b) < 1e-6);
    assert!(near(port_centre(t, Port::In, 1.0), Point::new(160.0 - PORT_RISE_PX, 300.0)), "{:?}", port_centre(t, Port::In, 1.0));
    assert!(near(port_centre(t, Port::Out, 1.0), Point::new(400.0 + PORT_RISE_PX, 300.0)), "{:?}", port_centre(t, Port::Out, 1.0));
    assert!(near(port_centre(t, Port::In, 0.5), Point::new(160.0 - PORT_RISE_PX / 2.0, 300.0)), "screen pixels at 200%");
}

/// Deleting around a selection removes only the surrounding text, keeps the reversed selection
/// direction, and leaves it for the following commit to replace.
#[test]
fn ime_delete_surrounding_preserves_a_reversed_selection() {
    let (mut d, _id, mut tool) = editing("abcd");
    let snap = d.clone();
    let (sel, p) = (Selection::default(), paint());
    tool.anchor = 3; // "bc", selected backwards
    tool.caret = 1;
    let acts = tool.ime_delete_surrounding(&cx(&d, &sel, &p), 1, 1, SurroundingUnit::Bytes);
    apply(&mut d, &snap, &acts);
    let NodeKind::Text(t) = &d.node(_id).unwrap().kind else { panic!() };
    assert_eq!(t.plain_text(), "bc", "the selection itself is preserved");
    assert_eq!((tool.caret, tool.anchor), (0, 2), "direction is kept, shifted left by the preceding deletion");
}

/// Deleting around a composition removes only the surrounding committed text, keeps the pre-edit
/// in place for the commit to replace, and remaps the composition range.
#[test]
fn ime_delete_surrounding_preserves_the_preedit() {
    let (mut d, id, mut tool) = editing("abcd");
    let snap = d.clone();
    let (sel, p) = (Selection::default(), paint());
    tool.caret = 2;
    tool.anchor = 2;
    let acts = tool.ime_preedit(&cx(&d, &sel, &p), "xy", None);
    apply(&mut d, &snap, &acts);
    assert_eq!(tool.preedit.as_ref().map(|p| p.range.clone()), Some(2..4));
    let acts = tool.ime_delete_surrounding(&cx(&d, &sel, &p), 1, 0, SurroundingUnit::Bytes);
    apply(&mut d, &snap, &acts);
    let NodeKind::Text(t) = &d.node(id).unwrap().kind else { panic!() };
    assert_eq!(t.plain_text(), "axycd", "only the byte before the composition is deleted");
    assert_eq!(tool.preedit.as_ref().map(|p| p.range.clone()), Some(1..3), "the composition stayed and moved left");
}

/// Edit-session identity changes only when editing starts afresh, not on ordinary edits or caret
/// moves; the owner keeps the document uid and target id.
#[test]
fn ime_target_is_stable_within_an_edit_session() {
    let (d, id, mut tool) = editing("abc");
    let (sel, p) = (Selection::default(), paint());
    let first = tool.ime_target(&cx(&d, &sel, &p)).expect("editing has an owner");
    assert_eq!((first.0, first.1), (0, id.0));
    tool.caret = 1;
    tool.anchor = 3;
    assert_eq!(tool.ime_target(&cx(&d, &sel, &p)), Some(first), "caret and selection moves keep the context");
    tool.start_editing(id, 0);
    let second = tool.ime_target(&cx(&d, &sel, &p)).expect("re-entering has an owner");
    assert_eq!((second.0, second.1), (first.0, first.1));
    assert_ne!(second.2, first.2, "a new edit session is a replacement epoch");
}

/// Deletion counts start at the caret, including when it is in a later styled run. Character
/// units count Unicode scalars; byte units round inward instead of cutting a multibyte scalar.
#[test]
fn ime_character_deletion_walks_styled_runs_backwards_from_the_caret() {
    use vectorcraft_doc::TextRun;
    for (caret, before, after, unit, expected, shifted, committed) in [
        (7, 1, 0, SurroundingUnit::Chars, "aéz!x", 3, "aéQz!x"),
        (8, 3, 0, SurroundingUnit::Chars, "a!x", 1, "aQ!x"),
        (7, 3, 0, SurroundingUnit::Bytes, "aé😀z!x", 7, "aé😀Qz!x"),
        (7, 1, 1, SurroundingUnit::Chars, "aé!x", 3, "aéQ!x"),
        (7, 4, 1, SurroundingUnit::Bytes, "aé!x", 3, "aéQ!x"),
        (9, 1, 1, SurroundingUnit::Chars, "aé😀z", 8, "aé😀zQ"),
    ] {
        let (mut d, id, mut tool) = editing("aé😀z!x");
        let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!() };
        t.runs = vec![
            TextRun::new("aé", CharStyle { size: 20.0, ..Default::default() }),
            TextRun::new("😀z", CharStyle { size: 24.0, ..Default::default() }),
            TextRun::new("!x", CharStyle { size: 28.0, ..Default::default() }),
        ];
        tool.caret = caret;
        tool.anchor = caret;
        let snap = d.clone();
        let (sel, p) = (Selection::default(), paint());
        let owner = tool.ime_target(&cx(&d, &sel, &p));
        let acts = tool.ime_delete_surrounding(&cx(&d, &sel, &p), before, after, unit);
        apply(&mut d, &snap, &acts);
        let NodeKind::Text(t) = &d.node(id).unwrap().kind else { panic!() };
        assert_eq!(t.plain_text(), expected, "caret={caret} before={before} after={after} unit={unit:?}");
        assert_eq!((tool.caret, tool.anchor), (shifted, shifted));
        assert_eq!(tool.ime_target(&cx(&d, &sel, &p)), owner, "deletion preserves the immutable edit target");
        let acts = tool.text_input(&cx(&d, &sel, &p), "Q");
        apply(&mut d, &snap, &acts);
        let NodeKind::Text(t) = &d.node(id).unwrap().kind else { panic!() };
        assert_eq!(t.plain_text(), committed, "the following commit uses the shifted caret");
    }
}

/// A recreated Type tool (a document switch, File › Revert) must not reuse the replacement epoch
/// of the same document and text node: a still-cached native IME context would look current.
#[test]
fn a_recreated_type_tool_gets_a_new_replacement_epoch() {
    let (d, id) = doc_with_text("Same");
    let (sel, p) = (Selection::default(), paint());
    let mut first = TypeTool::new("type");
    first.start_editing(id, 0);
    let a = first.ime_target(&cx(&d, &sel, &p)).expect("the first tool edits");
    let mut second = TypeTool::new("type");
    second.start_editing(id, 0);
    let b = second.ime_target(&cx(&d, &sel, &p)).expect("the recreated tool edits");
    assert_eq!((a.0, a.1), (b.0, b.1), "the owner key is the document and text node");
    assert_ne!(a.2, b.2, "edit sessions are numbered process-wide, not per tool");
}

#[test]
fn shift_enter_inserts_soft_return() {
    let (mut d, id, mut tool) = editing("Hello World");
    let (sel, p) = (Selection::default(), paint());
    tool.caret = 5;
    tool.anchor = 5;
    let snap = d.clone();
    let shift = Mods { shift: true, ..Default::default() };
    let acts = tool.key(&cx(&d, &sel, &p), ToolKey::Enter, shift);
    apply(&mut d, &snap, &acts);
    let NodeKind::Text(t) = &d.node(id).unwrap().kind else { panic!() };
    assert_eq!(t.plain_text(), "Hello\u{2028} World");
    // Plain Enter inserts standard newline
    let acts = tool.key(&cx(&d, &sel, &p), ToolKey::Enter, Mods::default());
    apply(&mut d, &snap, &acts);
    let NodeKind::Text(t) = &d.node(id).unwrap().kind else { panic!() };
    assert_eq!(t.plain_text(), "Hello\u{2028}\n World");
}

#[test]
fn soft_return_in_a_list_item_keeps_tab_within_the_paragraph() {
    use vectorcraft_doc::text::{Bullet, ParaList};

    let (mut d, id, mut tool) = editing("One");
    let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("text") };
    t.set_all_paras(vectorcraft_doc::ParaStyle { list: Some(ParaList::bulleted(Bullet::Dot)), ..Default::default() });
    tool.caret = 3;
    tool.anchor = 3;
    let snapshot = d.clone();
    let acts = key(&mut tool, &d, ToolKey::Enter, SHIFT);
    apply(&mut d, &snapshot, &acts);
    let NodeKind::Text(t) = &d.node(id).unwrap().kind else { panic!("text") };
    assert_eq!(t.plain_text(), "One\u{2028}");
    assert_eq!(t.paragraph_count(), 1);
    assert_eq!(t.para_at(0).list, Some(ParaList::bulleted(Bullet::Dot)));

    let acts = key(&mut tool, &d, ToolKey::Tab, Mods::default());
    assert!(acts.iter().any(
        |a| matches!(a, Action::Preview(cmd, p) if cmd == "text.editRange" && p["runs"][0]["text"].as_str().is_some_and(|s| s.ends_with('\t')))
    ));

    tool.caret = 0;
    tool.anchor = 0;
    let acts = key(&mut tool, &d, ToolKey::Tab, Mods::default());
    assert!(acts.iter().any(|a| matches!(a, Action::Exec(cmd, p) if cmd == "text.setFormat" && p["listLevel"] == 2)));
}

/// A family no computer has.
const NO_SUCH_FAMILY: &str = "Missing Test Family 7258";

/// Point type at (x, 100) whose runs are `runs` (text, family, style).
fn add_styled_text(d: &mut Document, x: f64, runs: &[(&str, &str, &str)]) -> NodeId {
    let id = d.alloc_id();
    let style =
        |family: &str, font_style: &str| CharStyle { size: 20.0, font_family: family.into(), font_style: font_style.into(), ..Default::default() };
    let mut t = TextObject::point(Point::new(x, 100.0), "", style(runs[0].1, runs[0].2));
    t.runs = runs.iter().map(|(text, family, font_style)| TextRun::new(*text, style(family, font_style))).collect();
    d.insert(Some(d.layers[0].id), 0, Node::new(id, NodeKind::Text(Box::new(t)))).unwrap();
    id
}

/// Where the caret before byte `b` of type `id` is drawn (document space).
fn caret_at(c: &ToolContext, id: NodeId, b: usize) -> Point {
    let t = TypeTool::text(c, id).unwrap();
    let lay = vectorcraft_text::layout(FontDb::global(), t);
    let (a, bb) = vectorcraft_text::caret_position(&lay, b);
    let at = t.xf * a.midpoint(bb);
    Point::new(at.x + 0.1, at.y)
}

/// A click on type that is a blend key, drawn a quarter turn from where it is stored, puts the
/// caret at the character drawn under the pointer.
#[test]
fn a_click_on_turned_blend_key_type_puts_the_caret_where_it_is_drawn() {
    let mut d = Document::new(500.0, 500.0);
    let id = d.alloc_id();
    let mut t = TextObject::point(Point::new(50.0, 106.0), "Hello", CharStyle { size: 20.0, ..Default::default() });
    // Centered on (100, 100).
    t.cached_bounds = Some(Rect::new(0.0, -16.0, 100.0, 4.0));
    let m = crate::testutil::add_turned_blend_key(&mut d, Node::new(id, NodeKind::Text(Box::new(t))));
    let (sel, p) = (Selection::default(), paint());
    let c = cx(&d, &sel, &p);
    for byte in [1, 4] {
        let at = m * caret_at(&c, id, byte);
        let mut tool = TypeTool::new("type");
        click(&mut tool, &c, at.x, at.y);
        assert_eq!((tool.editing, tool.caret), (Some(id), byte));
    }
}

/// Text dropped on type that is a blend key, drawn a quarter turn from where it is stored, goes in at the character
/// drawn under the pointer, and its caret lies across the turned line, through the pointer.
#[test]
fn text_dropped_on_turned_blend_key_type_goes_in_where_it_is_drawn() {
    let mut d = Document::new(500.0, 500.0);
    let id = d.alloc_id();
    let mut t = TextObject::point(Point::new(50.0, 106.0), "Hello", CharStyle { size: 20.0, ..Default::default() });
    // Centered on (100, 100).
    t.cached_bounds = Some(Rect::new(0.0, -16.0, 100.0, 4.0));
    let m = crate::testutil::add_turned_blend_key(&mut d, Node::new(id, NodeKind::Text(Box::new(t))));
    let (sel, p) = (Selection::default(), paint());
    let c = cx(&d, &sel, &p);
    let mut places = TypePlaces::default();
    for byte in [1, 4] {
        let at = m * caret_at(&c, id, byte);
        let place = places.at(&c, at).expect("type under the pointer");
        assert_eq!((place.id, place.byte), (id, byte));
        let (top, bottom) = place.caret.expect("the caret is drawn");
        assert!((top.y - bottom.y).abs() < 1e-3 && (top.x - bottom.x).abs() > 1.0, "a level caret: {top:?} {bottom:?}");
        assert!(top.midpoint(bottom).distance(at) < 0.2, "the caret of byte {byte} is at the pointer");
    }
    assert_eq!(places.at(&c, Point::new(400.0, 400.0)), None, "no type under the pointer");
}

/// The question a click asked → its token and fields.
fn asked(acts: &[Action]) -> (u64, Value) {
    match acts {
        [Action::Dialog(kind, p)] if kind == MISSING_FONT_EDIT => (p["token"].as_u64().unwrap(), p.clone()),
        _ => panic!("expected only the missing-font question: {acts:?}"),
    }
}

/// A click on type set in a family that isn't available asks first and starts no edit; OK starts
/// it with the caret where the type was clicked, and the font the type names stays as it is.
#[test]
fn a_click_on_type_in_a_missing_font_asks_before_editing() {
    let mut d = Document::new(500.0, 500.0);
    let id = add_styled_text(&mut d, 100.0, &[("Hello", NO_SUCH_FAMILY, "Regular")]);
    let mut tool = TypeTool::new("type");
    let (sel, p) = (Selection::default(), paint());
    let c = cx(&d, &sel, &p);
    let at = caret_at(&c, id, 3);
    let (token, q) = asked(&click(&mut tool, &c, at.x, at.y));
    assert_eq!(
        (q["id"].as_u64(), &q["missing"], &q["style"], &q["more"]),
        (Some(id.0), &json!([format!("{NO_SUCH_FAMILY} Regular")]), &json!([]), &json!(0))
    );
    assert_eq!(tool.editing, None);
    assert!(!tool.waiting());
    // OK: the next poll starts the edit at the clicked character.
    tool.set_option("missingFontEdit", &json!({"token": token, "ok": true}));
    assert!(tool.waiting());
    let acts = tool.poll(&c, false);
    assert_eq!(acts, vec![Action::Exec("select.set".into(), json!({"ids": [id.0]}))]);
    assert_eq!((tool.editing, tool.caret, tool.anchor), (Some(id), 3, 3));
    assert!(!tool.waiting());
    let NodeKind::Text(t) = &d.node(id).unwrap().kind else { panic!("text") };
    assert_eq!(t.runs[0].style.font_family, NO_SUCH_FAMILY);
    // A click within the type being edited moves the caret without asking again.
    let at = caret_at(&c, id, 1);
    let acts = click(&mut tool, &c, at.x, at.y);
    assert!(!acts.iter().any(|a| matches!(a, Action::Dialog(..))), "{acts:?}");
    assert_eq!((tool.editing, tool.caret), (Some(id), 1));
}

/// `tool.setOption` checks each option first: the answer to the question is a whole-number token
/// and a true or false `ok`, so a client can give it through that command.
#[test]
fn the_answer_to_the_missing_font_question_passes_the_option_check() {
    let tool = TypeTool::new("type");
    assert_eq!(tool.check_option("missingFontEdit", &json!({"token": 7, "ok": true})), Ok(()));
    assert_eq!(tool.check_option("missingFontEdit", &json!({"token": 7, "ok": false})), Ok(()));
    for bad in [json!({"token": "7", "ok": true}), json!({"token": 7, "ok": 1}), json!({"ok": true}), json!({"token": -1, "ok": true}), json!(null)] {
        assert_eq!(
            tool.check_option("missingFontEdit", &bad),
            Err("`missingFontEdit` must be {token, ok} with a whole number and true or false".to_string()),
            "{bad}"
        );
    }
}

/// Cancel starts no edit, and the edit in progress on other type goes on; an answer that names
/// another question, or one given to a document changed since, starts nothing either. An answer
/// naming another question leaves the open question as it was.
#[test]
fn cancel_or_a_stale_answer_starts_no_edit_in_missing_fonts() {
    let (mut d, first, mut tool) = editing("First");
    tool.caret = 2;
    let other = add_styled_text(&mut d, 300.0, &[("Second", NO_SUCH_FAMILY, "Bold")]);
    let (sel, p) = (Selection::default(), paint());
    let c = cx(&d, &sel, &p);
    let at = caret_at(&c, other, 2);
    let (token, _) = asked(&click(&mut tool, &c, at.x, at.y));
    assert_eq!((tool.editing, tool.caret), (Some(first), 2), "the edit in progress goes on while the question is open");
    tool.set_option("missingFontEdit", &json!({"token": token + 1, "ok": true}));
    assert!(!tool.waiting(), "another question's answer");
    tool.set_option("missingFontEdit", &json!({"token": token, "ok": false}));
    assert!(tool.poll(&c, false).is_empty());
    assert_eq!((tool.editing, tool.caret), (Some(first), 2));
    // OK after the document changed: nothing starts.
    let (token, _) = asked(&click(&mut tool, &c, at.x, at.y));
    tool.set_option("missingFontEdit", &json!({"token": token, "ok": true}));
    let changed = ToolContext { revision: (0, 1), ..cx(&d, &sel, &p) };
    assert!(tool.poll(&changed, false).is_empty());
    assert_eq!(tool.editing, Some(first));
    assert!(!tool.waiting());
    // An answer naming another question leaves the open one answerable: its OK still starts the edit.
    let (token, _) = asked(&click(&mut tool, &c, at.x, at.y));
    tool.set_option("missingFontEdit", &json!({"token": token + 1, "ok": false}));
    tool.set_option("missingFontEdit", &json!({"token": token + 1, "ok": true}));
    assert!(!tool.waiting(), "another question's answer");
    tool.set_option("missingFontEdit", &json!({"token": token, "ok": true}));
    assert!(tool.waiting());
    let acts = tool.poll(&c, false);
    assert!(acts.contains(&Action::Exec("select.set".into(), json!({"ids": [other.0]}))), "{acts:?}");
    assert_eq!((tool.editing, tool.caret), (Some(other), 2));
}

/// Every new edit of such type asks again, after an earlier OK too, and a style the family lacks
/// asks as a missing family does; type in available fonts is edited at once.
#[test]
fn each_new_edit_of_type_in_unavailable_fonts_asks() {
    let mut d = Document::new(500.0, 500.0);
    let styled = add_styled_text(&mut d, 100.0, &[("Wide", "Source Sans 3", "Ultra Condensed Oblique 7258")]);
    let plain = add_styled_text(&mut d, 300.0, &[("Plain", "Source Sans 3", "Regular")]);
    let mut tool = TypeTool::new("type");
    let (sel, p) = (Selection::default(), paint());
    let c = cx(&d, &sel, &p);
    let at = caret_at(&c, styled, 1);
    let (token, q) = asked(&click(&mut tool, &c, at.x, at.y));
    assert_eq!((&q["missing"], &q["style"]), (&json!([]), &json!(["Source Sans 3 Ultra Condensed Oblique 7258"])));
    tool.set_option("missingFontEdit", &json!({"token": token, "ok": true}));
    tool.poll(&c, false);
    assert_eq!(tool.editing, Some(styled));
    // Other type in an available font is edited at once.
    let to = caret_at(&c, plain, 2);
    let acts = click(&mut tool, &c, to.x, to.y);
    assert!(acts.contains(&Action::Exec("select.set".into(), json!({"ids": [plain.0]}))), "{acts:?}");
    assert_eq!(tool.editing, Some(plain));
    // Back to the first type: a new edit, so the question comes again.
    asked(&click(&mut tool, &c, at.x, at.y));
    assert_eq!(tool.editing, Some(plain));
}

/// The whole story counts: type with one run in a missing font asks even when the click lands in a
/// run in an available font, and the question names each font once.
#[test]
fn a_story_with_one_run_in_a_missing_font_asks() {
    let mut d = Document::new(500.0, 500.0);
    let id = add_styled_text(
        &mut d,
        100.0,
        &[("Here ", "Source Sans 3", "Regular"), ("gone ", NO_SUCH_FAMILY, "Regular"), ("again", NO_SUCH_FAMILY, "Regular")],
    );
    let mut tool = TypeTool::new("type");
    let (sel, p) = (Selection::default(), paint());
    let c = cx(&d, &sel, &p);
    let at = caret_at(&c, id, 1);
    let (_, q) = asked(&click(&mut tool, &c, at.x, at.y));
    assert_eq!(q["missing"], json!([format!("{NO_SUCH_FAMILY} Regular")]));
    assert_eq!(tool.editing, None);
}

/// A numbered tab in a composite font draws its marker in the part of the tab, so that part's missing
/// font is listed. A tab without a number draws nothing.
#[test]
fn the_marker_of_a_lone_tab_in_a_composite_font_counts_as_missing() {
    use vectorcraft_doc::text::{NumberStyle, ParaList};

    let mut font = vectorcraft_doc::CompositeFont::new("Marker Parts 7258", "Source Sans 3", "Regular");
    font.parts.roman.font = NO_SUCH_FAMILY.into();
    let _fonts = FontDb::global().lend_composite_fonts(&[font]);
    let mut d = Document::new(500.0, 500.0);
    let id = add_styled_text(&mut d, 100.0, &[("\t", "Marker Parts 7258", "Regular")]);
    assert_eq!(missing::unavailable_fonts(&d, id), (vec![], 0));
    let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) else { panic!("the type") };
    t.para.list = Some(ParaList::numbered(NumberStyle::Arabic));
    let expected = (NO_SUCH_FAMILY.to_string(), "Regular".to_string(), vectorcraft_text::FontMatch::Missing);
    assert_eq!(missing::unavailable_fonts(&d, id), (vec![expected.clone()], 0));

    // The marker is drawn before the type after the tab, so its font comes first.
    let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) else { panic!("the type") };
    let mut later = t.runs[0].clone();
    later.text = "Later".into();
    later.style.font_family = "Later Family 7258".into();
    t.runs.push(later);
    let second = ("Later Family 7258".to_string(), "Regular".to_string(), vectorcraft_text::FontMatch::Missing);
    assert_eq!(missing::unavailable_fonts(&d, id), (vec![expected, second], 0));
}

/// Type set in a CSS generic family is edited without a question, and a press dropped while the
/// question is open leaves the edit in progress as it was.
#[test]
fn generic_families_and_a_dropped_press_ask_nothing_more() {
    let mut d = Document::new(500.0, 500.0);
    let generic = add_styled_text(&mut d, 100.0, &[("Generic", "sans-serif", "Regular")]);
    let missing = add_styled_text(&mut d, 300.0, &[("Missing", NO_SUCH_FAMILY, "Regular")]);
    let mut tool = TypeTool::new("type");
    let (sel, p) = (Selection::default(), paint());
    let c = cx(&d, &sel, &p);
    let at = caret_at(&c, generic, 1);
    let acts = click(&mut tool, &c, at.x, at.y);
    assert!(acts.contains(&Action::Exec("select.set".into(), json!({"ids": [generic.0]}))), "{acts:?}");
    let to = caret_at(&c, missing, 1);
    asked(&tool.pointer(&c, &PointerEvent::new(PointerKind::Down, to.x, to.y)));
    assert!(tool.drop_press(&c).is_empty());
    assert_eq!(tool.editing, Some(generic));
}

/// A deferred paste whose runs match the document still owns its paragraphs and ruby.
#[test]
fn deferred_paste_keeps_attributes_for_typing_and_deletion() {
    for delete in [false, true] {
        let (d, id, mut tool) = editing("ab");
        let (sel, p) = (Selection::default(), paint());
        let c = cx(&d, &sel, &p);
        let t = TypeTool::text(&c, id).unwrap();
        let para = vectorcraft_doc::ParaStyle { left_indent: 9.0, ..t.para.clone() };
        let ruby = vectorcraft_doc::RubySpan::new(0, 1, "aye");
        let fragment = TypeFragment { runs: t.runs.clone(), paras: vec![para.clone()], ruby: vec![ruby.clone()] };
        tool.anchor = 0;
        tool.caret = 2;
        tool.replace(&c, "", Some(fragment));
        assert_eq!(tool.current(&c).unwrap().para_at(0), &para);
        assert_eq!(tool.current(&c).unwrap().ruby.as_slice(), std::slice::from_ref(&ruby));
        let actions = if delete { tool.delete_ranges(&c, &[(1, 2)]) } else { tool.replace(&c, "!", None) };
        let Action::Preview(_, params) = actions.last().unwrap() else { panic!("preview") };
        assert_eq!(serde_json::from_value::<Vec<vectorcraft_doc::ParaStyle>>(params["paras"].clone()).unwrap(), [para]);
        assert_eq!(serde_json::from_value::<Vec<vectorcraft_doc::RubySpan>>(params["ruby"].clone()).unwrap(), [ruby]);
        // An external text edit invalidates the session.
        let mut changed = d.clone();
        let NodeKind::Text(t) = &mut changed.node_mut(id).unwrap().kind else { panic!("text") };
        t.runs[0].text = "external".into();
        let changed_cx = cx(&changed, &sel, &p);
        tool.replace(&changed_cx, "?", None);
        assert!(!tool.typing.as_ref().unwrap().pasted);
        assert!(tool.current(&changed_cx).unwrap().ruby.is_empty());
    }
}

/// Pasting type of a scaled object over itself begins no typing session, and pasting it into its
/// own run splits nothing off.
#[test]
fn pasting_scaled_type_back_keeps_its_runs() {
    use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};

    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    for scale in [0.72, 2.0] {
        let (mut d, id, mut tool) = editing("ab");
        let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("text") };
        t.xf = craft_geom::Affine::scale(scale);
        let style = &mut t.runs[0].style;
        style.fill = vectorcraft_doc::pattern::pattern_paint("Dots");
        style.stroke = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Contour, stops.clone()))));
        let (sel, p) = (Selection::default(), paint());
        let c = cx(&d, &sel, &p);
        let t = TypeTool::text(&c, id).unwrap();
        tool.clipboard = t.fragment_to_document(edit::copy_range(t, 0, 2));
        (tool.anchor, tool.caret) = (0, 2);
        let copied = tool.copied_type(&c);
        assert_eq!(tool.replace(&c, "", Some(copied.clone())), vec![], "at {scale}");
        assert!(tool.typing.is_none());

        (tool.anchor, tool.caret) = (1, 1);
        assert!(!tool.replace(&c, "", Some(copied)).is_empty());
        let runs = &tool.typing.as_ref().unwrap().cur;
        assert_eq!(runs.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), ["aabb"], "at {scale}");
    }
}

/// Pasted type at the end of a scaled object joins the final run when its attributes match.
#[test]
fn pasting_scaled_type_at_end_keeps_final_run() {
    use vectorcraft_color::{Color, ContourGradient, Gradient, GradientKind, GradientPaint, GradientStop, Paint};

    let (mut d, id, mut tool) = editing("ab");
    let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("text") };
    t.xf = craft_geom::Affine::scale(0.72);
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    let mut contour = GradientPaint::new(Gradient::new(GradientKind::Contour, stops));
    contour.contour = None;
    let mut first = t.runs[0].style.clone();
    first.stroke = Paint::Gradient(Box::new(contour.clone()));
    contour.contour = Some(ContourGradient::default());
    let mut last = first.clone();
    last.stroke = Paint::Gradient(Box::new(contour));
    t.runs = vec![TextRun::new("a", first), TextRun::new("b", last.clone())];

    let (sel, p) = (Selection::default(), paint());
    let c = cx(&d, &sel, &p);
    let t = TypeTool::text(&c, id).unwrap();
    tool.clipboard = t.fragment_to_document(edit::copy_range(t, 1, 2));
    (tool.anchor, tool.caret) = (2, 2);
    let copied = tool.copied_type(&c);
    assert!(!tool.replace(&c, "", Some(copied)).is_empty());
    let runs = &tool.typing.as_ref().unwrap().cur;
    assert_eq!(runs.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), ["a", "bb"]);
    assert_eq!(runs[1].style, last);
}

/// Pending runs remain authoritative until their preview is applied; an outside edit still wins.
#[test]
fn deferred_typing_uses_pending_runs_but_rejects_stale_text() {
    let (mut d, id, mut tool) = editing("ab");
    let snapshot = d.clone();
    let (sel, p) = (Selection::default(), paint());
    tool.set_option("select", &json!({"start": 1, "end": 1}));
    tool.text_input(&cx(&d, &sel, &p), "x");
    let pending = ToolContext { deferred_text_preview: true, ..cx(&d, &sel, &p) };
    assert_eq!(tool.plain(&pending), "axb");
    assert_eq!(tool.plain_segments(&pending).unwrap().concat(), "axb");
    assert_eq!(tool.current(&pending).unwrap().plain_text(), "axb");
    let deletion = tool.ime_delete_surrounding(&pending, 1, 0, crate::SurroundingUnit::Bytes);
    assert!(!deletion.iter().any(|a| matches!(a, Action::Commit | Action::Begin(_))));
    assert_eq!(tool.plain(&pending), "ab");
    tool.text_input(&pending, "x");
    tool.set_option("insertFont", &json!({"family": "Insertion Font", "style": "Bold"}));
    let actions = tool.text_input(&pending, "B");
    assert!(!actions.iter().any(|a| matches!(a, Action::Commit | Action::Begin(_))));
    apply(&mut d, &snapshot, &actions);
    let NodeKind::Text(text) = &d.node(id).unwrap().kind else { panic!("text") };
    assert_eq!(text.plain_text(), "axBb");
    assert_eq!(text.runs[1].style.font_family, "Insertion Font");

    let NodeKind::Text(text) = &mut d.node_mut(id).unwrap().kind else { panic!("text") };
    text.runs = vec![TextRun::new("q", CharStyle::default())];
    let changed = d.clone();
    assert_eq!(tool.plain(&cx(&d, &sel, &p)), "q");
    assert_eq!(tool.plain_segments(&cx(&d, &sel, &p)).unwrap().concat(), "q");
    assert_eq!(tool.ime_delete_surrounding(&cx(&d, &sel, &p), 1, 0, crate::SurroundingUnit::Bytes), vec![]);
    let actions = tool.text_input(&cx(&d, &sel, &p), "!");
    assert!(actions.contains(&Action::Begin("Typing".into())));
    apply(&mut d, &changed, &actions);
    let NodeKind::Text(text) = &d.node(id).unwrap().kind else { panic!("text") };
    assert_eq!(text.plain_text(), "q!");
}

/// Pending text cannot recreate a target removed from the document.
#[test]
fn deferred_typing_refuses_a_removed_target() {
    let (mut d, id, mut tool) = editing("ab");
    let (sel, p) = (Selection::default(), paint());
    tool.text_input(&cx(&d, &sel, &p), "x");
    let pending = ToolContext { deferred_text_preview: true, ..cx(&d, &sel, &p) };
    assert_eq!(tool.current(&pending).unwrap().plain_text(), "xab");
    d.remove(id).unwrap();
    let pending = ToolContext { deferred_text_preview: true, ..cx(&d, &sel, &p) };
    assert!(tool.current(&pending).is_none());
    assert!(tool.plain_segments(&pending).is_none());
    assert_eq!(tool.ime_delete_surrounding(&pending, 1, 0, crate::SurroundingUnit::Bytes), vec![]);
    assert_eq!(tool.text_input(&pending, "B"), vec![]);
    assert_eq!(tool.editing, None);
    assert!(d.node(id).is_none());
}

/// Rejected text and malformed options cannot leak an insertion font into later typing.
#[test]
fn insert_font_does_not_survive_rejected_or_malformed_input() {
    for rejected_text in [false, true] {
        let (mut d, id, mut tool) = editing("abc");
        let snapshot = d.clone();
        let (sel, p) = (Selection::default(), paint());
        let own = TypeTool::text(&cx(&d, &sel, &p), id).unwrap().runs[0].style.clone();
        tool.set_option("insertFont", &json!({"family": "Insertion Font", "style": "Bold"}));
        if rejected_text {
            assert_eq!(tool.text_input(&cx(&d, &sel, &p), "\0"), vec![]);
        } else {
            tool.set_option("insertFont", &json!({"family": 12, "style": "Bold"}));
        }
        let actions = tool.text_input(&cx(&d, &sel, &p), "!");
        apply(&mut d, &snapshot, &actions);
        let NodeKind::Text(text) = &d.node(id).unwrap().kind else { panic!("text") };
        assert_eq!(text.runs, [TextRun::new("!abc", own)]);
    }
}

#[test]
fn ordinary_same_text_replacement_replays_paragraphs_and_ruby() {
    let (mut d, id, mut tool) = editing("a\nb");
    let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("text") };
    t.set_paragraph_styles(vec![
        vectorcraft_doc::ParaStyle { left_indent: 10.0, ..Default::default() },
        vectorcraft_doc::ParaStyle { left_indent: 20.0, ..Default::default() },
    ]);
    t.ruby = vec![vectorcraft_doc::RubySpan::new(0, 1, "aye")];
    let ruby = t.ruby.clone();
    let (sel, p) = (Selection::default(), paint());
    tool.anchor = 1;
    tool.caret = 2;
    let actions = tool.replace(&cx(&d, &sel, &p), "\n", None);
    let Action::Preview(_, params) = actions.last().unwrap() else { panic!("preview") };
    assert!(params["end"].as_u64().unwrap() > params["start"].as_u64().unwrap(), "the repeated newline remains in the edit");
    let paras: Vec<vectorcraft_doc::ParaStyle> = serde_json::from_value(params["paras"].clone()).unwrap();
    assert_eq!(paras, tool.current(&cx(&d, &sel, &p)).unwrap().paragraph_styles());
    assert_eq!(paras[0], paras[1]);
    assert_eq!(serde_json::from_value::<Vec<vectorcraft_doc::RubySpan>>(params["ruby"].clone()).unwrap(), ruby);
}

#[test]
fn canceling_composition_keeps_prior_same_text_paragraph_edit() {
    let (mut d, id, mut tool) = editing("a\nb");
    let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("text") };
    t.set_paragraph_styles(vec![vectorcraft_doc::ParaStyle::default(), vectorcraft_doc::ParaStyle { left_indent: 20.0, ..Default::default() }]);
    let (sel, p) = (Selection::default(), paint());
    let c = ToolContext { deferred_text_preview: true, ..cx(&d, &sel, &p) };
    tool.anchor = 1;
    tool.caret = 2;
    tool.replace(&c, "\n", None);
    tool.ime_preedit(&c, "x", None);
    let actions = tool.ime_preedit(&c, "", None);
    assert!(!actions.contains(&Action::Cancel));
    assert_eq!(tool.current(&c).unwrap().para_at(1), tool.current(&c).unwrap().para_at(0));
}

/// Retyping the selected characters as they are is no step, and the Undo of the step before it still puts the caret where
/// that step changed the text.
#[test]
fn undo_after_retyped_text_puts_the_caret_where_the_text_changed() {
    let (mut d, id, mut tool) = editing("abc def");
    let mut before = d.clone();
    let NodeKind::Text(t) = &mut before.node_mut(id).unwrap().kind else { panic!("text") };
    edit::replace_range(&mut t.runs, 0, 4, "");
    tool.start_editing(id, 4);
    tool.caret = 7;
    type_in(&mut tool, &mut d, "def");
    assert_eq!((plain_of(&d, id).as_str(), tool.anchor, tool.caret), ("abc def", 7, 7));
    assert!(tool.typing.is_none());
    history_step(&mut tool, &before, id, "edit.undo");
    assert_eq!((tool.anchor, tool.caret), (0, 0));
}

/// Marking the selected characters as they are begins no typing session. Type laid out again in other fonts keeps that
/// marking while the text stays as it was, and ends it when the text flowed, so the commit replaces no other characters.
#[test]
fn a_relayout_that_changes_the_text_ends_the_marking_of_unchanged_text() {
    for flowed in [false, true] {
        let (mut d, id, mut tool) = editing("one two");
        let (mut sel, p) = (Selection::default(), paint());
        sel.set([id]);
        tool.anchor = 4;
        tool.caret = 7;
        assert_eq!(tool.ime_preedit(&cx(&d, &sel, &p), "two", None), vec![]);
        assert!(tool.composing());
        if flowed {
            let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("text") };
            edit::replace_range(&mut t.runs, 0, 4, "");
            assert_eq!(t.plain_text(), "two");
        }
        tool.notify(&cx(&d, &sel, &p), "text.relayout");
        assert_eq!(tool.composing(), !flowed);
        let snap = d.clone();
        let acts = tool.text_input(&cx(&d, &sel, &p), "!");
        apply(&mut d, &snap, &acts);
        assert_eq!(plain_of(&d, id), if flowed { "two!" } else { "one !" });
    }
}

#[test]
fn canceling_composition_keeps_story_deletions() {
    let (mut d, id, mut tool) = editing("abc");
    let frame = TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 100.0)) };
    let NodeKind::Text(first) = &mut d.node_mut(id).unwrap().kind else { panic!("text") };
    first.kind = frame.clone();
    let other = d.alloc_id();
    let mut second = TextObject::point(Point::ZERO, "def", CharStyle::default());
    second.kind = frame;
    d.insert(Some(d.layers[0].id), 1, Node::new(other, NodeKind::Text(Box::new(second)))).unwrap();
    d.text_threads = vec![vec![id, other]];
    let (sel, p) = (Selection::default(), paint());
    let c = ToolContext { deferred_text_preview: true, ..cx(&d, &sel, &p) };
    tool.set_option("selectAll", &json!({"story": [id.0, other.0]}));
    tool.replace(&c, "abc", None);
    tool.ime_preedit(&c, "x", None);
    let actions = tool.ime_preedit(&c, "", None);
    assert!(!actions.contains(&Action::Cancel));
    let Action::Preview(_, params) = actions.last().unwrap() else { panic!("preview") };
    assert_eq!(params["clear"], json!([other.0]));
}

/// Backspace at a paragraph's start joins it to the one above, whose paragraph style its characters
/// take, in the session's text as in the document's, and typing goes on in that style.
#[test]
fn a_paragraph_joined_while_typing_takes_the_style_above() {
    let (mut d, id, mut tool) = editing("One\nTwo");
    let chars = json!({"size": 36.0}).as_object().cloned().unwrap();
    d.para_styles.push(vectorcraft_doc::TextStyleDef { char_attrs: chars, ..vectorcraft_doc::TextStyleDef::new("Body", Default::default()) });
    let styles = TypeStyles::of(&d);
    let (normal, body) = (styles.base(None), styles.base(Some("Body")));
    assert_eq!((normal.size, body.size), (12.0, 36.0));
    let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("text") };
    t.runs = vec![TextRun::new("One\n", normal.clone()), TextRun::new("Two", body)];
    t.set_paragraph_styles(vec![Default::default(), vectorcraft_doc::ParaStyle { style_name: Some("Body".into()), ..Default::default() }]);
    let (sel, p) = (Selection::default(), paint());
    let c = ToolContext { deferred_text_preview: true, ..cx(&d, &sel, &p) };
    (tool.caret, tool.anchor) = (4, 4);
    let joined = tool.key(&c, ToolKey::Backspace, Mods::default());
    assert_eq!(joined.first(), Some(&Action::Begin("Typing".into())));
    assert_eq!(tool.current(&c).unwrap().runs, [TextRun::new("OneTwo", normal.clone())]);
    let typed = tool.text_input(&c, "x");
    assert!(!typed.contains(&Action::Begin("Typing".into())), "one typing session");
    assert_eq!(tool.current(&c).unwrap().runs, [TextRun::new("OnexTwo", normal)]);
}

/// Two breaks an input method deletes at once join their paragraphs straight to the first: "Six" keeps
/// the size set on it, though the style of the paragraph between has the same. Deleted from the last
/// break back, it would end in the size of "One".
#[test]
fn deleting_two_breaks_keeps_an_override_of_the_last_paragraph() {
    let (mut d, id, mut tool) = editing("One\nTwo\nSix");
    for (name, size) in [("Body", 24.0), ("Big", 36.0)] {
        let chars = json!({"size": size}).as_object().cloned().unwrap();
        d.para_styles.push(vectorcraft_doc::TextStyleDef { char_attrs: chars, ..vectorcraft_doc::TextStyleDef::new(name, Default::default()) });
    }
    let styles = TypeStyles::of(&d);
    let (normal, body) = (styles.base(None), styles.base(Some("Body")));
    let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("text") };
    t.runs = vec![TextRun::new("One\n", normal.clone()), TextRun::new("Two\nSix", body.clone())];
    let para = |name: &str| vectorcraft_doc::ParaStyle { style_name: Some(name.into()), ..Default::default() };
    t.set_paragraph_styles(vec![Default::default(), para("Body"), para("Big")]);
    let (sel, p) = (Selection::default(), paint());
    let c = ToolContext { deferred_text_preview: true, ..cx(&d, &sel, &p) };
    (tool.caret, tool.anchor) = (4, 4);
    tool.delete_ranges(&c, &[(3, 4), (7, 8)]);
    assert_eq!(tool.current(&c).unwrap().runs, [TextRun::new("OneTwo", normal), TextRun::new("Six", body)]);
    assert_eq!((tool.caret, tool.anchor), (3, 3));
}

/// Joining two paragraphs in one typing session keeps a size set on characters of the last one that
/// is also the size of the paragraph style between them, whichever way the breaks go, and the
/// session's text is what its preview gives the document. Without the replay in [`Typing::preview`]
/// the second join takes "Th" to 12 points, while the document keeps it at 24.
#[test]
fn paragraphs_joined_in_one_session_keep_an_override() {
    let (mut d, id, _) = editing("One\nTwo\nThree");
    for (name, size) in [("Mid", 24.0), ("Body", 36.0)] {
        let chars = json!({"size": size}).as_object().cloned().unwrap();
        d.para_styles.push(vectorcraft_doc::TextStyleDef { char_attrs: chars, ..vectorcraft_doc::TextStyleDef::new(name, Default::default()) });
    }
    let styles = TypeStyles::of(&d);
    let (normal, mid, body) = (styles.base(None), styles.base(Some("Mid")), styles.base(Some("Body")));
    assert_eq!((normal.size, mid.size, body.size), (12.0, 24.0, 36.0));
    let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("text") };
    t.runs =
        vec![TextRun::new("One\n", normal.clone()), TextRun::new("Two\n", mid.clone()), TextRun::new("Th", mid.clone()), TextRun::new("ree", body)];
    let para = |name: Option<&str>| vectorcraft_doc::ParaStyle { style_name: name.map(str::to_string), ..Default::default() };
    t.set_paragraph_styles(vec![para(None), para(Some("Mid")), para(Some("Body"))]);
    let base = t.clone();
    let (sel, p) = (Selection::default(), paint());
    let c = ToolContext { deferred_text_preview: true, ..cx(&d, &sel, &p) };
    let previewed = |actions: &[Action]| {
        let Some(Action::Preview(_, params)) = actions.last() else { panic!("preview") };
        let byte = |key: &str| usize::try_from(params[key].as_u64().unwrap()).unwrap();
        let runs: Vec<TextRun> = serde_json::from_value(params["runs"].clone()).unwrap();
        let paras = serde_json::from_value(params["paras"].clone()).unwrap();
        let mut t = base.clone();
        let new = edit::Replacement { runs: Some(&runs), paras: Some(paras), ..Default::default() };
        edit::replace_styled(&mut t, byte("start"), byte("end"), new, &styles);
        t.runs
    };
    let joined = [TextRun::new("OneTwo", normal.clone()), TextRun::new("Th", mid), TextRun::new("ree", normal)];
    for keys in [true, false] {
        let mut tool = TypeTool::new("type");
        tool.start_editing(id, 0);
        let actions = if keys {
            (tool.caret, tool.anchor) = (8, 8);
            let first = tool.key(&c, ToolKey::Backspace, Mods::default());
            assert_eq!(tool.current(&c).unwrap().runs, previewed(&first), "after the first join");
            (tool.caret, tool.anchor) = (4, 4);
            tool.key(&c, ToolKey::Backspace, Mods::default())
        } else {
            tool.delete_ranges(&c, &[(3, 4), (7, 8)])
        };
        assert_eq!(tool.current(&c).unwrap().runs, joined, "keys: {keys}");
        assert_eq!(previewed(&actions), joined, "keys: {keys}");
    }
}

/// A character inserted in a font of its own at the start of a paragraph takes the rest of its look
/// from that paragraph's style, as a typed one does, not from the paragraph above. Copied type
/// pasted there keeps its look.
#[test]
fn an_inserted_font_goes_with_the_paragraph_style_at_the_caret() {
    let (mut d, id, mut tool) = editing("One\nTwo");
    let chars = json!({"size": 36.0}).as_object().cloned().unwrap();
    d.para_styles.push(vectorcraft_doc::TextStyleDef { char_attrs: chars, ..vectorcraft_doc::TextStyleDef::new("Body", Default::default()) });
    let styles = TypeStyles::of(&d);
    let (normal, body) = (styles.base(None), styles.base(Some("Body")));
    let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("text") };
    t.runs = vec![TextRun::new("One\n", normal.clone()), TextRun::new("Two", body.clone())];
    t.set_paragraph_styles(vec![Default::default(), vectorcraft_doc::ParaStyle { style_name: Some("Body".into()), ..Default::default() }]);
    let snapshot = d.clone();
    let (sel, p) = (Selection::default(), paint());

    tool.set_option("select", &json!({"start": 4, "end": 4}));
    tool.set_option("insertFont", &json!({"family": "Insertion Font", "style": "Bold"}));
    let actions = tool.text_input(&cx(&d, &sel, &p), "x");
    apply(&mut d, &snapshot, &actions);
    let inserted = CharStyle { font_family: "Insertion Font".into(), font_style: "Bold".into(), ..body.clone() };
    let expected = [TextRun::new("One\n", normal.clone()), TextRun::new("x", inserted), TextRun::new("Two", body.clone())];
    assert_eq!(TypeTool::text(&cx(&d, &sel, &p), id).unwrap().runs, expected);

    let (_, _, mut tool) = editing("One\nTwo");
    let copied = TextRun::new("y", normal.clone());
    tool.set_option("select", &json!({"start": 4, "end": 4}));
    tool.set_option("copy", &json!([copied]));
    tool.text_input(&cx(&snapshot, &sel, &p), "y");
    let c = ToolContext { deferred_text_preview: true, ..cx(&snapshot, &sel, &p) };
    assert_eq!(tool.current(&c).unwrap().runs, [TextRun::new("One\ny", normal), TextRun::new("Two", body)]);
}

#[test]
fn canceling_composition_keeps_prior_same_text_ruby_edit() {
    let (mut d, id, mut tool) = editing("ab");
    let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("text") };
    t.ruby = vec![vectorcraft_doc::RubySpan::new(0, 1, "aye")];
    let runs = t.runs.clone();
    let (sel, p) = (Selection::default(), paint());
    let c = ToolContext { deferred_text_preview: true, ..cx(&d, &sel, &p) };
    tool.anchor = 0;
    tool.caret = 1;
    tool.replace(&c, "", None);
    tool.replace(&c, "a", None);
    assert_eq!(tool.current(&c).unwrap().runs, runs);
    assert!(tool.current(&c).unwrap().ruby.is_empty());
    tool.ime_preedit(&c, "x", None);
    let actions = tool.ime_preedit(&c, "", None);
    assert!(!actions.contains(&Action::Cancel));
    assert_eq!(tool.current(&c).unwrap().runs, runs);
    assert!(tool.current(&c).unwrap().ruby.is_empty());
}
